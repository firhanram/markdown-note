// The sync server: one Durable Object holds the account's vault lock and every note, sealed.
// It never sees a passphrase, a key, a note id or a note's text: notes arrive encrypted under
// blinded ids, and the token that authenticates requests is derived from the vault key.
import { DurableObject } from "cloudflare:workers";

const LOCK_HEX = 350;
const TOKEN = /^[0-9a-f]{64}$/;
const BLIND = /^[0-9a-f]{32}$/;
const DEVICE = /^[0-9A-Za-z_-]{1,64}$/;
const BASE64 = /^[A-Za-z0-9+/]*={0,2}$/;
// A Durable Object's SQLite rows hold at most 2 MB.
const MAX_NOTE = 1_900_000;
const MAX_PUSHES = 200;
const PAGE_ROWS = 500;
const PAGE_BYTES = 8 * 1024 * 1024;
const PROTOCOL = "mn-sync";

const CERTS_TTL = 60 * 60 * 1000;
const CERTS_RETRY = 60 * 1000;
// Clocks on a laptop and at the edge disagree a little.
const SKEW = 60;

export default {
  async fetch(request, env, ctx) {
    const url = new URL(request.url);
    if (!url.pathname.startsWith("/api/")) {
      return env.ASSETS ? env.ASSETS.fetch(request) : reply({ error: "not found" }, 404);
    }
    try {
      if (env.ACCESS_AUD) await checkAccess(request, env.ACCESS_TEAM_DOMAIN, env.ACCESS_AUD);
    } catch (e) {
      if (e instanceof Reject) return reply({ error: e.message }, e.status);
      throw e;
    }
    const vaults = ctx.exports.Vault;
    return vaults.get(vaults.idFromName("vault")).fetch(request);
  },
};

class Reject extends Error {
  constructor(status, message) {
    super(message);
    this.status = status;
  }
}

let certs = { domain: null, keys: new Map(), at: 0, tried: 0 };

/** The key Access signed with, from the team's published certificates. They rotate, so an
 * unknown key id fetches them again, but at most once a minute. */
async function accessKey(domain, kid) {
  const now = Date.now();
  const known = certs.domain === domain ? certs.keys.get(kid) : undefined;
  if (known && now - certs.at < CERTS_TTL) return known;
  if (certs.domain === domain && now - certs.tried < CERTS_RETRY) return known ?? null;
  certs.tried = now;
  let jwks;
  try {
    const res = await fetch(`https://${domain}/cdn-cgi/access/certs`);
    if (!res.ok) throw new Error(`status ${res.status}`);
    jwks = await res.json();
  } catch {
    if (known) return known;
    throw new Reject(503, "couldn't fetch the Cloudflare Access certificates");
  }
  const keys = new Map();
  for (const jwk of Array.isArray(jwks?.keys) ? jwks.keys : []) {
    if (jwk?.kty !== "RSA" || typeof jwk.kid !== "string") continue;
    try {
      const key = await crypto.subtle.importKey("jwk", jwk, { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256" }, false, ["verify"]);
      keys.set(jwk.kid, key);
    } catch {}
  }
  certs = { domain, keys, at: now, tried: now };
  return keys.get(kid) ?? null;
}

function unbase64url(text) {
  const b64 = text.replace(/-/g, "+").replace(/_/g, "/");
  return Uint8Array.from(atob(b64 + "=".repeat((4 - (b64.length % 4)) % 4)), (c) => c.charCodeAt(0));
}

/** Access already stands in front of the Worker; this checks the token it signs for each request
 * it lets through, so the API stays shut if Access is ever switched off or misconfigured. */
async function checkAccess(request, domain, aud) {
  const deny = () => new Reject(403, "not signed in through Cloudflare Access");
  const jwt = request.headers.get("cf-access-jwt-assertion");
  const parts = jwt?.split(".") ?? [];
  if (parts.length !== 3) throw deny();
  let header;
  let claims;
  let signature;
  try {
    const decode = (part) => JSON.parse(new TextDecoder().decode(unbase64url(part)));
    header = decode(parts[0]);
    claims = decode(parts[1]);
    signature = unbase64url(parts[2]);
  } catch {
    throw deny();
  }
  if (header?.alg !== "RS256" || typeof header.kid !== "string") throw deny();
  const key = await accessKey(domain, header.kid);
  if (!key) throw deny();
  const signed = new TextEncoder().encode(`${parts[0]}.${parts[1]}`);
  if (!(await crypto.subtle.verify("RSASSA-PKCS1-v1_5", key, signature, signed))) throw deny();
  const now = Date.now() / 1000;
  const audiences = Array.isArray(claims?.aud) ? claims.aud : [claims?.aud];
  if (!audiences.includes(aud) || claims.iss !== `https://${domain}`) throw deny();
  if (typeof claims.exp !== "number" || claims.exp + SKEW < now) throw deny();
  if (typeof claims.nbf === "number" && claims.nbf - SKEW > now) throw deny();
}

function reply(body, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json", "cache-control": "no-store" },
  });
}

/** The bearer token, from the Authorization header or, for a browser's WebSocket (which can't
 * set headers), from a `bearer.<token>` subprotocol. */
function bearer(request) {
  const header = request.headers.get("authorization");
  if (header?.startsWith("Bearer ")) return header.slice(7).trim();
  for (const p of (request.headers.get("sec-websocket-protocol") ?? "").split(",")) {
    const t = p.trim();
    if (t.startsWith("bearer.")) return t.slice(7);
  }
  return null;
}

async function sha256(text) {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  return [...new Uint8Array(digest)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

async function body(request) {
  try {
    return await request.json();
  } catch {
    throw new Reject(400, "the body is not JSON");
  }
}

const count = (n) => Number.isSafeInteger(n) && n >= 0;

function sealed(data) {
  return data === null || (typeof data === "string" && data.length <= MAX_NOTE && BASE64.test(data));
}

export class Vault extends DurableObject {
  constructor(ctx, env) {
    super(ctx, env);
    this.sql = ctx.storage.sql;
    this.sql.exec("CREATE TABLE IF NOT EXISTS meta (k TEXT PRIMARY KEY, v TEXT NOT NULL)");
    // `data` is NULL for a deleted note; the row stays so other devices learn of the delete.
    this.sql.exec("CREATE TABLE IF NOT EXISTS notes (id TEXT PRIMARY KEY, rev INTEGER NOT NULL, data TEXT)");
    this.sql.exec("CREATE INDEX IF NOT EXISTS notes_by_rev ON notes (rev)");
    ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair("ping", "pong"));
  }

  meta(k) {
    return this.sql.exec("SELECT v FROM meta WHERE k = ?", k).toArray()[0]?.v ?? null;
  }

  setMeta(k, v) {
    this.sql.exec("INSERT INTO meta (k, v) VALUES (?, ?) ON CONFLICT (k) DO UPDATE SET v = excluded.v", k, v);
  }

  head() {
    return Number(this.meta("rev") ?? 0);
  }

  async fetch(request) {
    const url = new URL(request.url);
    try {
      switch (`${request.method} ${url.pathname}`) {
        case "GET /api/lock":
          return reply({ lock: this.meta("lock"), epoch: this.meta("epoch") });
        case "PUT /api/lock":
          return await this.putLock(request);
        case "POST /api/sync":
          return await this.sync(request);
        case "GET /api/ws":
          return await this.socket(request, url);
        default:
          return reply({ error: "not found" }, 404);
      }
    } catch (e) {
      if (e instanceof Reject) return reply({ error: e.message }, e.status);
      throw e;
    }
  }

  /** Hashes the request's token. Awaited before any read it is compared with, so no other
   * request can run between that read and the write that depends on it. */
  async token(request) {
    const token = bearer(request);
    if (token === null || !TOKEN.test(token)) throw new Reject(401, "missing or malformed token");
    return sha256(token);
  }

  check(hash) {
    const auth = this.meta("auth");
    if (auth === null) throw new Reject(409, "no vault has been set up on this server yet");
    if (hash !== auth) throw new Reject(401, "wrong token");
  }

  /** The first lock stored claims the server for its vault; after that only that vault's token
   * may replace it (after a passphrase change). */
  async putLock(request) {
    const hash = await this.token(request);
    const { lock } = await body(request);
    if (typeof lock !== "string" || lock.length !== LOCK_HEX || !/^01[0-9a-f]+$/.test(lock)) {
      throw new Reject(400, "malformed lock");
    }
    if (this.meta("auth") === null) {
      const epoch = crypto.randomUUID();
      this.setMeta("auth", hash);
      this.setMeta("epoch", epoch);
      this.setMeta("lock", lock);
      return reply({ claimed: true, epoch });
    }
    this.check(hash);
    this.setMeta("lock", lock);
    return reply({ claimed: false, epoch: this.meta("epoch") });
  }

  /** One round trip: the changes after `since` (taken before the pushes are applied), then each
   * push accepted if the note is still at its base revision, or answered with what is there. */
  async sync(request) {
    const hash = await this.token(request);
    const { since, pushes = [] } = await body(request);
    if (!count(since)) throw new Reject(400, "since must be a revision");
    if (!Array.isArray(pushes) || pushes.length > MAX_PUSHES) {
      throw new Reject(400, `send at most ${MAX_PUSHES} pushes at once`);
    }
    for (const p of pushes) {
      if (typeof p?.id !== "string" || !BLIND.test(p.id) || !count(p.base) || !sealed(p.data ?? null)) {
        throw new Reject(400, "malformed push");
      }
    }
    this.check(hash);

    const head = this.head();
    const changes = [];
    let bytes = 0;
    let upto = head;
    let more = false;
    const rows = this.sql.exec("SELECT id, rev, data FROM notes WHERE rev > ? ORDER BY rev LIMIT ?", since, PAGE_ROWS + 1);
    for (const row of rows) {
      const size = row.data?.length ?? 0;
      if (changes.length === PAGE_ROWS || (changes.length > 0 && bytes + size > PAGE_BYTES)) {
        more = true;
        upto = changes[changes.length - 1].rev;
        break;
      }
      changes.push({ id: row.id, rev: row.rev, data: row.data });
      bytes += size;
    }

    let rev = head;
    const replies = [];
    for (const p of pushes) {
      const current = this.sql.exec("SELECT rev, data FROM notes WHERE id = ?", p.id).toArray()[0];
      const at = current?.rev ?? 0;
      if (at !== p.base) {
        replies.push({ stale: { id: p.id, rev: at, data: current?.data ?? null } });
        continue;
      }
      rev += 1;
      this.sql.exec(
        "INSERT INTO notes (id, rev, data) VALUES (?, ?, ?) ON CONFLICT (id) DO UPDATE SET rev = excluded.rev, data = excluded.data",
        p.id,
        rev,
        p.data ?? null,
      );
      replies.push({ rev });
    }
    if (rev !== head) {
      this.setMeta("rev", String(rev));
      this.notify(rev, request.headers.get("x-device"));
    }
    return reply({ epoch: this.meta("epoch"), head, upto, more, changes, replies });
  }

  /** A hibernating socket that only says when the newest revision moved, so devices know to
   * sync. Notes never travel over it. */
  async socket(request, url) {
    if (request.headers.get("upgrade")?.toLowerCase() !== "websocket") {
      throw new Reject(426, "expected a WebSocket upgrade");
    }
    this.check(await this.token(request));
    const device = url.searchParams.get("device") ?? request.headers.get("x-device");
    const [client, server] = Object.values(new WebSocketPair());
    this.ctx.acceptWebSocket(server, device && DEVICE.test(device) ? [device] : []);
    server.send(JSON.stringify({ rev: this.head() }));
    const offered = (request.headers.get("sec-websocket-protocol") ?? "").split(",").map((p) => p.trim());
    const headers = offered.includes(PROTOCOL) ? { "sec-websocket-protocol": PROTOCOL } : {};
    return new Response(null, { status: 101, webSocket: client, headers });
  }

  notify(rev, device) {
    const message = JSON.stringify({ rev });
    for (const ws of this.ctx.getWebSockets()) {
      if (device && this.ctx.getTags(ws).includes(device)) continue;
      try {
        ws.send(message);
      } catch {}
    }
  }

  webSocketMessage() {}

  webSocketClose(ws, code) {
    try {
      ws.close(code === 1005 || code === 1006 ? 1000 : code, "closing");
    } catch {}
  }
}
