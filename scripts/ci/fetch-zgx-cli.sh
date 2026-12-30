#!/usr/bin/env bash
set -euo pipefail

# Fetch prebuilt zgx CLI from https://ci-cache.zeron.sh/tools/, falling back to
# building from the rev pinned in apps/zgx/Cargo.toml (and uploading to R2 when
# CI_CACHE_WRITE_TOKEN is set on main).

root="$(cd "$(dirname "$0")/../.." && pwd)"
rev="${1:-$(sed -n 's/^zgx = .*rev = "\([0-9a-f]*\)".*/\1/p' "$root/apps/zgx/Cargo.toml")}"
test -n "$rev" || { echo "could not read zgx rev from apps/zgx/Cargo.toml" >&2; exit 1; }

os="${RUNNER_OS:-$(uname -s)}"
arch="${RUNNER_ARCH:-$(uname -m)}"
case "$arch" in
  x86_64|amd64) arch="X64" ;;
  arm64|aarch64) arch="ARM64" ;;
esac
case "$os" in
  Darwin) os="macOS" ;;
esac

dest="${ZGX_CLI_ROOT:-$HOME/zgx-cli}"
mkdir -p "$dest"
cache_base="${CI_CACHE_URL:-https://ci-cache.zeron.sh}"
artifact="zgx-cli-${os}-${arch}-${rev}.tar.gz"
url="${cache_base}/tools/${artifact}"

tmp="${RUNNER_TEMP:-/tmp}/${artifact}.download"
rm -f "$tmp"
if curl --proto '=https' --tlsv1.2 -fsSL --retry 2 --max-time 60 -o "$tmp" "$url" \
  && tar -xzf "$tmp" -C "$dest" \
  && [ -x "$dest/bin/zgx" ]; then
  rm -f "$tmp"
  echo "Restored prebuilt zgx CLI from ${url}"
  exit 0
fi
rm -f "$tmp"

echo "No prebuilt zgx CLI at ${url}; building from git rev ${rev}..."
rm -rf "$dest/bin"
target_dir="${RUNNER_TEMP:-/tmp}/zgx-cli-target"
CARGO_TARGET_DIR="$target_dir" cargo install --locked \
  --git https://github.com/zeronsh/zgx --rev "$rev" \
  zgx-script --bin zgx --features inspect --root "$dest"

if [ -n "${CI_CACHE_WRITE_TOKEN:-}" ]; then
  tarball="${RUNNER_TEMP:-/tmp}/${artifact}"
  tar -czf "$tarball" -C "$dest" bin/zgx
  if curl --proto '=https' --tlsv1.2 -fsS --connect-timeout 15 --max-time 120 -X PUT \
    -H "Authorization: Bearer ${CI_CACHE_WRITE_TOKEN}" \
    --data-binary "@${tarball}" "$url"; then
    echo "Uploaded prebuilt zgx CLI to ${url}"
  else
    echo "::warning::Failed to upload ${artifact} to ${url}"
  fi
  rm -f "$tarball"
fi
