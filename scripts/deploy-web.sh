#!/bin/sh
# Builds the browser version and deploys it to Cloudflare as a static-assets Worker.
set -eu
cd "$(dirname "$0")/.."
scripts/build-web.sh
printf '%s\n' '.rune-web-build-manifest' '*.d.ts' > target/web/.assetsignore
cd web
[ -d node_modules ] || npm install --silent
npx cf deploy ../target/web "$@"
