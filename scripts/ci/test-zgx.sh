#!/usr/bin/env bash
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
known="$root/scripts/ci/zgx-known-failures.txt"

listed() { sed -n "s/^$1: //p" "$known"; }

case "${1:-}" in
  rust)
    skips=()
    while IFS= read -r name; do skips+=(--skip "$name"); done < <(listed rust)
    cd "$root/apps/zgx"
    exec cargo test --locked --bin zeron-zgx -- --exact ${skips[@]+"${skips[@]}"}
    ;;
  tests)
    skips=()
    while IFS= read -r name; do skips+=(--skip "$name"); done < <(listed tests)
    cd "$root/apps/zgx"
    exec cargo test --locked --no-fail-fast --test '*' -- --exact ${skips[@]+"${skips[@]}"}
    ;;
  ui)
    zgx="${2:-zgx}"
    log="$(mktemp)"
    cd "$root/apps/zgx"
    status=0
    "$zgx" test ui 2>&1 | tee "$log" | grep -vE '^warning: Luau was built with its asserts' || status=$?
    failed="$(sed -n 's/^FAIL \(.*\) ([^()]*)$/\1/p' "$log" | sort -u)"
    expected="$(listed luau | sort -u)"
    new="$(comm -23 <(printf '%s\n' "$failed") <(printf '%s\n' "$expected") | sed '/^$/d')"
    fixed="$(comm -13 <(printf '%s\n' "$failed") <(printf '%s\n' "$expected") | sed '/^$/d')"
    ran="$(grep -cE '^(ok|FAIL) ' "$log" || true)"
    echo "zgx test ui: $ran tests, $(printf '%s' "$failed" | grep -c . || true) failed"
    if [ -n "$fixed" ]; then
      echo "::notice::known zgx UI failures that passed (delete them from scripts/ci/zgx-known-failures.txt):"
      printf '  %s\n' "$fixed"
    fi
    if [ -n "$new" ]; then
      echo "::error::zgx UI tests that failed and aren't known failures:"
      printf '  %s\n' "$new"
      exit 1
    fi
    if [ "$ran" -eq 0 ] || { [ "$status" -ne 0 ] && [ -z "$failed" ]; }; then
      echo "::error::zgx test ui exited $status with no test failures to show for it"
      exit 1
    fi
    ;;
  *)
    echo "usage: $0 rust | tests | ui [zgx]" >&2
    exit 2
    ;;
esac
