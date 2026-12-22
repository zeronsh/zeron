#!/usr/bin/env bash
# Runs the file format <-> Vu tests with the Luau CLI against the generated plugin.
# Fixtures (the design-assets documents and examples) are wrapped as Luau
# modules in a scratch dir on disk ($FORMAT_TEST_TMP), since the CLI has no io.
set -euo pipefail
names="$(dirname "$(readlink -f "$0")")/../../saved_names.py"
EXT="$(sed -n 's/^EXT = "\(.*\)"$/\1/p' "$names")"
KIT="$(sed -n 's/^KIT_PREFIX = "\(.*\)"$/\1/p' "$names")"
here="$(cd "$(dirname "$0")" && pwd)"
assets="${DESIGN_ASSETS:-$HOME/Documents/dev/design-assets/out}"
base="${FORMAT_TEST_TMP:-$here/../../build}"
mkdir -p "$base"
tmp="$(mktemp -d "$base/test-format-XXXXXXXX")"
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
for f in "$assets"/data/*$EXT; do
	wrap "$f" "doc_$(basename "$f" "$EXT" | sed "s/^$KIT//" | tr '.-' '__')"
done
for f in "$assets"/editor/goodies/shader-library/examples/*$EXT.json; do
	wrap "$f" "ex_$(basename "$f" "$EXT.json" | tr '.-' '__')"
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
