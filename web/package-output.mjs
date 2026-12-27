// Writes cf's Build Output (.cloudflare/output/v1) for `cf deploy --prebuilt`: the sync server
// from worker/, which is plain JavaScript and needs no bundler, and the browser build as its
// static assets. Usage: node package-output.mjs <assets dir>
import { copyFile, mkdir } from "node:fs/promises";
import path from "node:path";
import {
  cleanBuildOutputDir,
  getWorkerBundleDir,
  writeAssets,
  writeRootConfig,
  writeWorkerConfig,
} from "@cloudflare/build-output-utils";
import { loadAndParseConfig } from "@cloudflare/config";

const assets = process.argv[2];
if (!assets) {
  console.error("usage: node package-output.mjs <assets dir>");
  process.exit(2);
}

const root = path.dirname(new URL(import.meta.url).pathname);
const buildContext = { isPreview: false, mode: "production" };
const { config } = await loadAndParseConfig(path.join(root, "cloudflare.config.ts"), buildContext);
const { entrypoint, ...worker } = config.worker;

await cleanBuildOutputDir(root);
const bundle = getWorkerBundleDir(root);
await mkdir(bundle, { recursive: true });
await copyFile(path.join(root, "worker", "index.js"), path.join(bundle, "index.js"));
await writeWorkerConfig({
  root,
  config: worker,
  manifest: { type: "complete", mainModule: "index.js", modules: { "index.js": { type: "esm" } } },
});
await writeAssets({ root, sourceDirectory: path.resolve(assets) });
await writeRootConfig({ root, buildContext, producer: { name: "markdown-note", version: "1" } });
