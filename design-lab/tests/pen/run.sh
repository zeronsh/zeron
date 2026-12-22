#!/usr/bin/env bash
# Runs the Pen <-> Vu tests with the Luau CLI against the generated plugin.
# Fixtures (the pen-assets documents and examples) are wrapped as Luau
# modules in a scratch dir on disk ($PEN_TEST_TMP), since the CLI has no io.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
assets="${PEN_ASSETS:-$HOME/Documents/dev/pen-assets/out}"
base="${PEN_TEST_TMP:-$here/../../build}"
mkdir -p "$base"
tmp="$(mktemp -d "$base/test-pen-XXXXXXXX")"
trap 'rm -rf -- "$tmp"' EXIT
fx="$tmp/fixtures"
mkdir "$fx"
wrap() { # src name
	local src="$1" name="$2"
	{
		printf 'return [=========['
		cat "$src"
		printf ']=========]\n'
	} >"$fx/$name.luau"
	printf '%s\n' "$name" >>"$fx/index.txt"
}

: >"$fx/index.txt"
for f in "$assets"/data/*.pen; do
	wrap "$f" "doc_$(basename "$f" .pen | tr '.-' '__')"
done
for f in "$assets"/editor/goodies/shader-library/examples/*.pen.json; do
	wrap "$f" "ex_$(basename "$f" .pen.json | tr '.-' '__')"
done
{
	echo "return {"
	while read -r n; do echo "  $n = require(\"./$n\"),"; done <"$fx/index.txt"
	echo "}"
} >"$fx/all.luau"

rel="$(python3 -I -c 'import os,sys;print(os.path.relpath(sys.argv[1],sys.argv[2]))' "$fx" "$here")"
for t in "$here"/test_*.luau; do
	echo "== $(basename "$t")"
	luau "$t" -a "./$rel"
done
