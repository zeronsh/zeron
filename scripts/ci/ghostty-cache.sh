#!/usr/bin/env bash
set -euo pipefail

# Restore or save the Ghostty build cache using a configured artifact cache.

mode="${1:-}"
cache_base="${CI_CACHE_URL:-}"
case "$mode" in
  restore|save) ;;
  *) echo "usage: $0 restore | save" >&2; exit 2 ;;
esac
if [ -z "$cache_base" ]; then
  if [ "$mode" = restore ] && [ -n "${GITHUB_OUTPUT:-}" ]; then
    echo "hit=false" >> "$GITHUB_OUTPUT"
  fi
  exit 0
fi
root="$(cd "$(dirname "$0")/../.." && pwd)"
lock="$root/apps/zgx/Cargo.lock"
if command -v sha256sum >/dev/null 2>&1; then
  hash="$(sha256sum "$lock" | awk '{print $1}')"
else
  hash="$(shasum -a 256 "$lock" | awk '{print $1}')"
fi

cache_dir="$HOME/Library/Caches/zgx-ghostty"
artifact="zgx-ghostty-${hash}.tar.gz"
url="${cache_base}/blobs/${artifact}"
marker="${RUNNER_TEMP:-/tmp}/zgx-ghostty-r2-hit"

case "$mode" in
  restore)
    mkdir -p "$HOME/Library/Caches"
    tmp="${RUNNER_TEMP:-/tmp}/${artifact}.download"
    rm -f "$tmp"
    if curl --proto '=https' --tlsv1.2 -fsSL --retry 2 --max-time 90 -o "$tmp" "$url" \
      && tar -xzf "$tmp" -C "$HOME/Library/Caches" \
      && [ -d "$cache_dir" ]; then
      rm -f "$tmp"
      echo "Restored zgx-ghostty cache from ${url}"
      touch "$marker"
      if [ -n "${GITHUB_OUTPUT:-}" ]; then echo "hit=true" >> "$GITHUB_OUTPUT"; fi
    else
      rm -f "$tmp"
      echo "No zgx-ghostty cache at ${url}; build will compile libghostty"
      if [ -n "${GITHUB_OUTPUT:-}" ]; then echo "hit=false" >> "$GITHUB_OUTPUT"; fi
    fi
    ;;
  save)
    if [ -f "$marker" ]; then
      echo "zgx-ghostty cache already present in R2; skipping upload"
      exit 0
    fi
    if [ -z "${CI_CACHE_WRITE_TOKEN:-}" ] || [ ! -d "$cache_dir" ]; then
      exit 0
    fi
    if [ -z "$(find "$cache_dir" -type f -size +0c -print -quit)" ]; then
      echo "zgx-ghostty cache directory has no built files; skipping upload"
      exit 0
    fi
    tarball="${RUNNER_TEMP:-/tmp}/${artifact}"
    tar -czf "$tarball" -C "$HOME/Library/Caches" zgx-ghostty
    bytes="$(wc -c < "$tarball" | tr -d ' ')"
    if [ "$bytes" -gt 99614720 ]; then
      echo "::notice::zgx-ghostty archive is ${bytes} bytes (>95 MiB Worker body limit); relying on actions/cache fallback"
      rm -f "$tarball"
      exit 0
    fi
    if curl --proto '=https' --tlsv1.2 -fsS --connect-timeout 15 --max-time 120 -X PUT \
      -H "Authorization: Bearer ${CI_CACHE_WRITE_TOKEN}" \
      -H "If-None-Match: *" \
      --data-binary "@${tarball}" "$url"; then
      echo "Uploaded zgx-ghostty cache to ${url}"
    else
      echo "::notice::Skipped or failed upload of ${artifact} to ${url}"
    fi
    rm -f "$tarball"
    ;;
esac
