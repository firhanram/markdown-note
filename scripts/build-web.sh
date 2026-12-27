#!/usr/bin/env bash
# Builds the browser version with Rune's web-build.sh: scripts/build-web.sh [OUT_DIR] [web-build.sh options]
set -euo pipefail
cd "$(dirname "$0")/.."

out=target/web
if [[ $# -gt 0 && $1 != -* ]]; then
    out=$1
    shift
fi

manifest=$(cargo metadata --format-version 1 --locked | python3 -c '
import json, sys
print(next(p["manifest_path"] for p in json.load(sys.stdin)["packages"] if p["name"] == "rune"))')
rune_root=$(dirname "$(dirname "$(dirname "$manifest")")")

bash "$rune_root/scripts/web-build.sh" markdown-note --out "$out" "$@"

# web-build.sh names every page "Rune"; the tab shows that until the app sets the note's title.
sed -i.bak 's|<title>Rune</title>|<title>Markdown Note</title>|' "$out/index.html"
rm -f "$out/index.html.bak"
