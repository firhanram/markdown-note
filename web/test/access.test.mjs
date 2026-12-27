// The Worker's own check of Cloudflare Access tokens, against a key made up for the test.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { readFile } from "node:fs/promises";
import { generateKeyPairSync, sign } from "node:crypto";
import { Miniflare } from "miniflare";

const WORKER = new URL("../worker/index.js", import.meta.url);
const DOMAIN = "team.cloudflareaccess.com";
const AUD = "f".repeat(64);
const KID = "key-1";

const signer = generateKeyPairSync("rsa", { modulusLength: 2048 });
const stranger = generateKeyPairSync("rsa", { modulusLength: 2048 });
let certFetches = 0;

let mf;
let base;

before(async () => {
  const jwk = { ...signer.publicKey.export({ format: "jwk" }), kid: KID, alg: "RS256", use: "sig" };
  mf = new Miniflare({
    workers: [
      {
        config: {
          name: "markdown-note",
          compatibilityDate: "2026-12-01",
          env: {
            ACCESS_TEAM_DOMAIN: { type: "text", value: DOMAIN },
            ACCESS_AUD: { type: "text", value: AUD },
          },
          exports: { Vault: { type: "durable-object", storage: "sqlite" } },
          manifest: {
            mainModule: "index.js",
            modules: { "index.js": { type: "esm", contents: await readFile(WORKER, "utf8") } },
          },
        },
        dev: {
          outboundService: {
            type: "fetcher",
            handler: (request) => {
              if (request.url !== `https://${DOMAIN}/cdn-cgi/access/certs`) return new Response("", { status: 404 });
              certFetches += 1;
              return Response.json({ keys: [jwk] });
            },
          },
        },
      },
    ],
  });
  base = (await mf.ready).toString().replace(/\/$/, "");
});

after(() => mf?.dispose());

const part = (value) => Buffer.from(JSON.stringify(value)).toString("base64url");

function token({ key = signer.privateKey, kid = KID, ...overrides } = {}) {
  const now = Math.floor(Date.now() / 1000);
  const claims = { aud: [AUD], iss: `https://${DOMAIN}`, iat: now, nbf: now, exp: now + 600, ...overrides };
  const head = `${part({ alg: "RS256", kid, typ: "JWT" })}.${part(claims)}`;
  return `${head}.${sign("sha256", Buffer.from(head), key).toString("base64url")}`;
}

function lock(jwt) {
  const headers = jwt ? { "cf-access-jwt-assertion": jwt } : {};
  return mf.dispatchFetch(`${base}/api/lock`, { headers });
}

test("the API answers only requests Access signed for this application", async () => {
  assert.equal((await lock(token())).status, 200);

  const refused = {
    "no token": null,
    "garbage": "not.a.jwt",
    "another key": token({ key: stranger.privateKey }),
    "another application": token({ aud: ["e".repeat(64)] }),
    "another team": token({ iss: "https://other.cloudflareaccess.com" }),
    "expired": token({ exp: Math.floor(Date.now() / 1000) - 3600 }),
    "not yet valid": token({ nbf: Math.floor(Date.now() / 1000) + 3600 }),
    "unknown key id": token({ kid: "key-2" }),
  };
  for (const [why, jwt] of Object.entries(refused)) {
    const res = await lock(jwt);
    assert.equal(res.status, 403, why);
    assert.match((await res.json()).error, /Cloudflare Access/, why);
  }
});

test("the certificates are cached, and an unknown key id refetches them at most once a minute", async () => {
  const before = certFetches;
  for (let i = 0; i < 3; i++) assert.equal((await lock(token())).status, 200);
  for (let i = 0; i < 3; i++) assert.equal((await lock(token({ kid: "key-3" }))).status, 403);
  assert.ok(certFetches - before <= 1, `fetched the certificates ${certFetches - before} times`);
});

test("pages outside the API are not checked", async () => {
  const res = await mf.dispatchFetch(`${base}/index.html`);
  assert.notEqual(res.status, 403);
});
