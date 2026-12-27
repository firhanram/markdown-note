#!/bin/sh
# Builds the browser version and deploys it to Cloudflare with the sync server, as one Worker:
# the app as static assets, /api/* handled by worker/index.js and its Durable Object.
set -eu
cd "$(dirname "$0")/.."
scripts/build-web.sh
printf '%s\n' '.rune-web-build-manifest' '*.d.ts' > target/web/.assetsignore
cd web
[ -d node_modules ] || npm install --silent
node package-output.mjs ../target/web
npx cf deploy --prebuilt "$@"
