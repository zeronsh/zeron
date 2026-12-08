#!/usr/bin/env bash
# Builds the ZSP bundle the board page loads (its worker and node.wasm) into web/public/zsp, from the zsp odin.lock pins:
# its node compiled to WebAssembly, and its TypeScript bundled. Needs opm's toolchain (opm sync) and Node 24.15 or later.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../.." && pwd)
zsp="$root/.opm/pkg/github.com/zeronsh/zeron-state-protocol"
[ -d "$zsp/web" ] || { echo "no zsp in $zsp: run opm sync" >&2; exit 1; }
odin=$(cd "$root" && opm toolchain which)
work="$here/.build"
rm -rf "$work"
mkdir -p "$work"
# Built from a copy: the package cache is opm's.
cp -R "$zsp/web/." "$work/"
rm -rf "$work/node_modules" "$work/dist"
(cd "$zsp" && "$odin" build web/wasm -target:js_wasm32 -o:size -no-entry-point \
	-out:"$work/src/node.wasm" -collection:pkg="$root/.opm/pkg" \
	-extra-linker-flags:"--strip-all -z stack-size=262144 --stack-first")
(cd "$work" && npm ci --silent --no-audit --no-fund && node build.ts --out "$work/out" && mkdir -p "$here/public/zsp" && cp "$work/out/worker.js" "$work/out/node.wasm" "$here/public/zsp/")
rm -rf "$work"
