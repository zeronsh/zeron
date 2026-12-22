#!/bin/sh
# Lane 03: design-lab/companions.rs (the file format companions a picked design file names)
# on synthetic projects, as a small Cargo crate with the two crates it uses,
# offline, scratch on disk. Never reads anything but the fixtures it makes.
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
base=${DEVTMP:-$HOME/Documents/dev/tmp}
mkdir -p "$base"
work=$(mktemp -d "$base/design-assets-test-XXXX")
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/src" "$work/scratch"
cat > "$work/Cargo.toml" <<TOML
[package]
name = "companions_test"
version = "0.0.0"
edition = "2024"
[dependencies]
base64 = "0.22"
serde_json = "1"
TOML
printf 'include!("%s/companions.rs");\ninclude!("%s/tests/companions_test.rs");\n' "$here" "$here" > "$work/src/lib.rs"
cd "$work"
COMPANIONS_TEST_DIR="$work/scratch" CARGO_TARGET_DIR="$work/target" cargo test --offline -q -j 2 -- --test-threads 2
