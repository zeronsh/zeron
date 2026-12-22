#!/bin/sh
# Lane 03: unit tests of design-lab/file_io.rs (the ZGX host's file rules) as
# a standalone test binary. One rustc call, no Cargo, scratch on disk.
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
base=${DEVTMP:-$HOME/Documents/dev/tmp}
mkdir -p "$base"
work=$(mktemp -d "$base/file-io-test-XXXX")
trap 'rm -rf "$work"' EXIT
printf 'include!("%s/file_io.rs");\n' "$here" > "$work/root.rs"
rustc --edition 2024 --test -O -o "$work/t" "$work/root.rs" 2>&1
mkdir -p "$work/scratch"
LAB_FILES_TEST_DIR="$work/scratch" "$work/t" --test-threads 2
