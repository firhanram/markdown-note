// Runs the sync server in Miniflare: npm test
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { readFile } from "node:fs/promises";
import { Miniflare } from "miniflare";

const WORKER = new URL("../worker/index.js", import.meta.url);
const TOKEN = "a".repeat(64);
const OTHER = "b".repeat(64);
const LOCK = "01" + "c".repeat(348);
const id = (n) => n.toString(16).padStart(32, "0");

let mf;
let base;

before(async () => {
  mf = new Miniflare({
    workers: [
      {
        config: {
          name: "markdown-note",
          compatibilityDate: "2026-12-01",
          exports: { Vault: { type: "durable-object", storage: "sqlite" } },
          manifest: {
            mainModule: "index.js",
            modules: { "index.js": { type: "esm", contents: await readFile(WORKER, "utf8") } },
          },
        },
      },
    ],
  });
  base = (await mf.ready).toString().replace(/\/$/, "");
});

after(() => mf?.dispose());

function call(method, path, { token = TOKEN, json, device } = {}) {
  const headers = { "content-type": "application/json" };
  if (token) headers.authorization = `Bearer ${token}`;
  if (device) headers["x-device"] = device;
  return mf.dispatchFetch(base + path, { method, headers, body: json === undefined ? undefined : JSON.stringify(json) });
}

async function sync(since, pushes = [], opts = {}) {
  const res = await call("POST", "/api/sync", { ...opts, json: { since, pushes } });
  return { status: res.status, ...(await res.json()) };
}

test("the first lock claims the server and only its token may replace it", async () => {
  let res = await call("GET", "/api/lock", { token: null });
  assert.deepEqual(await res.json(), { lock: null, epoch: null });

  assert.equal((await sync(0)).status, 409, "nothing to sync before a vault exists");

  res = await call("PUT", "/api/lock", { json: { lock: LOCK } });
  const claimed = await res.json();
  assert.equal(claimed.claimed, true);
  assert.match(claimed.epoch, /^[0-9a-f-]{36}$/);

  res = await call("PUT", "/api/lock", { token: OTHER, json: { lock: "01" + "d".repeat(348) } });
  assert.equal(res.status, 401);
  res = await call("PUT", "/api/lock", { json: { lock: "nope" } });
  assert.equal(res.status, 400);

  const relocked = "01" + "e".repeat(348);
  res = await call("PUT", "/api/lock", { json: { lock: relocked } });
  assert.deepEqual(await res.json(), { claimed: false, epoch: claimed.epoch });
  res = await call("GET", "/api/lock", { token: null });
  assert.deepEqual(await res.json(), { lock: relocked, epoch: claimed.epoch });
});

test("pushes are checked against their base revision and pulls page through changes", async () => {
  assert.equal((await sync(0, [], { token: OTHER })).status, 401);
  assert.equal((await sync(0, [{ id: "../x", base: 0, data: "AA==" }])).status, 400);
  assert.equal((await sync(-1)).status, 400);

  let r = await sync(0, [
    { id: id(1), base: 0, data: "AQ==" },
    { id: id(2), base: 0, data: "Ag==" },
  ]);
  assert.equal(r.status, 200);
  assert.deepEqual(r.changes, []);
  assert.deepEqual(r.replies, [{ rev: 1 }, { rev: 2 }]);
  assert.equal(r.upto, 0, "changes are taken before the pushes land");

  r = await sync(0, [{ id: id(1), base: 0, data: "Aw==" }]);
  assert.deepEqual(r.replies, [{ stale: { id: id(1), rev: 1, data: "AQ==" } }]);
  assert.deepEqual(r.changes.map((c) => c.rev), [1, 2]);
  assert.equal(r.upto, 2);
  assert.equal(r.more, false);

  r = await sync(2, [{ id: id(1), base: 1, data: null }]);
  assert.deepEqual(r.replies, [{ rev: 3 }]);
  r = await sync(2);
  assert.deepEqual(r.changes, [{ id: id(1), rev: 3, data: null }], "a delete stays as a tombstone");
  assert.equal(r.head, 3);
});

test("big pulls come in pages", async () => {
  const pushes = Array.from({ length: 200 }, (_, i) => ({ id: id(1000 + i), base: 0, data: "AA==" }));
  for (let i = 0; i < 3; i++) {
    const batch = pushes.map((p) => ({ ...p, id: id(Number.parseInt(p.id, 16) + i * 1000) }));
    assert.equal((await sync(0, batch)).status, 200);
  }
  let since = 3;
  let seen = 0;
  let pages = 0;
  for (;;) {
    const r = await sync(since);
    seen += r.changes.length;
    pages += 1;
    since = r.upto;
    if (!r.more) break;
  }
  assert.equal(seen, 600);
  assert.equal(pages, 2);
});

test("sockets hear about revisions from other devices", async () => {
  const open = async (device) => {
    const res = await mf.dispatchFetch(`${base}/api/ws?device=${device}`, {
      headers: { upgrade: "websocket", "sec-websocket-protocol": `mn-sync, bearer.${TOKEN}` },
    });
    assert.equal(res.status, 101);
    assert.equal(res.headers.get("sec-websocket-protocol"), "mn-sync");
    const ws = res.webSocket;
    const heard = [];
    ws.addEventListener("message", (e) => heard.push(JSON.parse(e.data)));
    ws.accept();
    return { ws, heard };
  };
  const refused = await mf.dispatchFetch(`${base}/api/ws`, {
    headers: { upgrade: "websocket", "sec-websocket-protocol": `mn-sync, bearer.${OTHER}` },
  });
  assert.equal(refused.status, 401);

  const desk = await open("desk");
  const web = await open("web");
  const head = (await sync(0)).head;
  await sync(head, [{ id: id(7), base: 0, data: "AA==" }], { device: "web" });
  await new Promise((r) => setTimeout(r, 200));
  assert.deepEqual(desk.heard, [{ rev: head }, { rev: head + 1 }]);
  assert.deepEqual(web.heard, [{ rev: head }], "the device that pushed is not told about its own push");
  desk.ws.close();
  web.ws.close();
});
