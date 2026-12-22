#!/usr/bin/env bash
# Build the Lab's patched zeron-zgx the one way release Lab builds are made.
# setup.sh calls this; a worker that only changed native code can run it alone:
#   CARGO_TARGET_DIR=... design-lab/zgx_build.sh [extra cargo args]
# It prints the path of the built binary on its last line.
#
# - Luau without its asserts (-DNDEBUG): with them every script runs about a
#   fifth slower, and the binary says so on start ("Luau was built with its
#   asserts"). The 13 Dec 06:03 lane-01 binary was built without it.
# - apps/zgx's own release profile (thin LTO, one codegen unit), not the
#   faster-to-build lto=off / 16 units setup.sh used to force. Override with
#   CARGO_PROFILE_RELEASE_LTO / _CODEGEN_UNITS for a quick local iteration only.
set -euo pipefail
cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")/.."

export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/design-lab/build/target}"
case " ${LUAU_CXXFLAGS:-} " in
    *" -DNDEBUG "*) ;;
    *) export LUAU_CXXFLAGS="${LUAU_CXXFLAGS:-} -DNDEBUG" ;;
esac
export CARGO_PROFILE_RELEASE_STRIP="${CARGO_PROFILE_RELEASE_STRIP:-debuginfo}"

if ! native=$(python3 -B design-lab/native.py 2>/dev/null); then
    cargo fetch --locked --manifest-path apps/zgx/Cargo.toml --target "$(rustc -vV | sed -n 's/^host: //p')"
    native=$(python3 -B design-lab/native.py)
fi
# No beta feature: a beta window talks to the production engine.
cargo build --release --locked --config "$native" --manifest-path apps/zgx/Cargo.toml "$@"

built="$CARGO_TARGET_DIR/release/zeron-zgx"
[[ -x "$built" ]] || { echo "zgx_build.sh: $built was not built" >&2; exit 1; }
# The warning string is compiled in only when Luau kept its asserts.
if grep -aq "Luau was built with its asserts" "$built"; then
    echo "zgx_build.sh: $built has Luau asserts on; LUAU_CXXFLAGS did not reach luau0-src" >&2
    exit 1
fi
# Worktrees that share a target dir: cargo may take another one's crates for
# this one's (same names and versions), and call them fresh. The binary names
# the folders its crates were built in.
from=$(grep -aoE '/[A-Za-z0-9_./-]+/design-lab/build/native-[0-9a-f]+' "$built" | sort -u || true)
if [[ "$from" != "$PWD"/design-lab/build/native-* || "$from" == *$'\n'* ]]; then
    printf 'zgx_build.sh: %s was not built from %s alone, but from:\n%s\n' "$built" "$PWD" "${from:-nothing it names}" >&2
    exit 1
fi
echo "$built"
