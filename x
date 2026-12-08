#!/bin/sh
set -e
root=$(cd "$(dirname "$0")" && pwd)
(cd "$root" && cargo build --quiet --release --package x)
exec "$root/target/release/x" "$@"
