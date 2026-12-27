// Starts the sync server in Miniflare and runs the Rust client's end-to-end test against it,
// over real HTTP and WebSocket connections: node test/e2e.mjs
import { spawnSync } from "node:child_process";
import { readFile } from "node:fs/promises";
import { Miniflare } from "miniflare";

const mf = new Miniflare({
  port: 0,
  workers: [
    {
      config: {
        name: "markdown-note",
        compatibilityDate: "2026-12-01",
        exports: { Vault: { type: "durable-object", storage: "sqlite" } },
        manifest: {
          mainModule: "index.js",
          modules: {
            "index.js": { type: "esm", contents: await readFile(new URL("../worker/index.js", import.meta.url), "utf8") },
          },
        },
      },
    },
  ],
});
const url = (await mf.ready).toString().replace(/\/$/, "");
const run = await new Promise((resolve) => {
  const child = spawnSync("cargo", ["test", "--quiet", "e2e", "--", "--ignored", "--nocapture"], {
    cwd: new URL("../..", import.meta.url),
    env: { ...process.env, MARKDOWN_NOTE_SYNC_URL: url },
    stdio: "inherit",
  });
  resolve(child.status ?? 1);
});
await mf.dispose();
process.exit(run);
