#!/usr/bin/env bash
set -euo pipefail
# Its real path: a plugin's files are where the window finds them only by
# that (zgx resolves a replacement's folder through links).
root="$(cd "$(dirname "$0")/../.." && pwd -P)"
known="$root/scripts/ci/zgx-known-failures.txt"

listed() { sed -n "s/^$1: //p" "$known"; }

# The Luau UI tests of each of Zeron's own plugins that has some
# (apps/zgx/plugins-builtin/<id>/tests/*.test.luau), run by `zgx test` in a
# copy of the app made for them: ui/ without its own tests, the plugin's
# tests in tests/, and the other files of its tests/ (fixtures, worlds)
# beside app.luau, where `mount()` finds fixtures. The plugin is loaded as
# the window loads a bundled built-in, trusted with the app modules its
# manifest names (`app_modules`): its overrides.luau, put in by a zgx.json.
# A test then reaches the plugin's app-side modules as the app does
# (`@account/plugins`), with `plugins.on` off until its fixture says. A
# plugin with an app/ folder (its modules run as the app's code) gets an
# alias of its id naming it, so its tests and fixtures require those
# modules as `@<id>/…`, the very files its index.luau loads (its
# tests/.luaurc says the same to `zgx check`).
plugin_tests() {
  zgx="$1"
  local failed_stage=0
  for tests in "$root"/apps/zgx/plugins-builtin/*/tests; do
    ls "$tests"/*.test.luau >/dev/null 2>&1 || continue
    plugin="$(dirname "$tests")"
    id="$(basename "$plugin")"
    if [ -n "${ZGX_PLUGINS:-}" ] && ! grep -qw -- "$id" <<<"$ZGX_PLUGINS"; then
      continue
    fi
    # Distinguish an intentionally empty `ZGX_TESTS` selection from a staging
    # failure (e.g. full tmpfs / cp error) so selected plugin tests can never
    # be silently skipped.
    local selected=0
    for file in "$tests"/*.test.luau; do
      [ -e "$file" ] || continue
      name="$(basename "$file" .test.luau)"
      if [ -n "${ZGX_TESTS:-}" ] && ! grep -qw -- "$name" <<<"$ZGX_TESTS"; then
        continue
      fi
      selected=$((selected + 1))
    done
    [ "$selected" -gt 0 ] || continue

    stage=""
    local staged_ok=1
    if ! stage="$(mktemp -d)" \
      || ! cp -R "$root/apps/zgx/ui/." "$stage/" \
      || ! rm -rf "$stage/tests" \
      || ! mkdir "$stage/tests" \
      || ! copy_tests "$tests" "$stage/tests" \
      || [ "${copied_tests:-0}" -ne "$selected" ]; then
      staged_ok=0
    fi
    if [ "$staged_ok" -eq 1 ] && [ -d "$plugin/app" ]; then
      if ! python3 - "$stage/.luaurc" "$id" "$plugin/app" <<'PY'
import json, sys
path, alias, app = sys.argv[1], sys.argv[2], sys.argv[3]
config = json.load(open(path))
config.setdefault("aliases", {})[alias] = app
json.dump(config, open(path, "w"), indent="\t")
PY
      then
        staged_ok=0
      fi
    fi
    if [ "$staged_ok" -eq 1 ]; then
      for file in "$tests"/*.luau; do
        [ -e "$file" ] || continue
        case "$file" in *.test.luau) continue ;; esac
        if [ -e "$stage/$(basename "$file")" ]; then
          echo "FAIL $(basename "$file") is the app's too: name $id's fixture its own ($file)"
          continue
        fi
        if ! cp "$file" "$stage/"; then
          staged_ok=0
          break
        fi
      done
    fi
    if [ "$staged_ok" -eq 1 ] && [ -f "$plugin/overrides.luau" ]; then
      if ! python3 - "$plugin" "$stage/zgx.json" <<'PY'
import json, sys
plugin, out = sys.argv[1], sys.argv[2]
manifest = json.load(open(f"{plugin}/zeron-plugin.json"))
modules = manifest.get("app_modules") or []
json.dump({
    "expose": {"hooks": {m: "override" for m in modules}},
    "plugins": {manifest["id"]: {
        "path": f"{plugin}/overrides.luau",
        "allow": [f"override-module:{m}" for m in modules],
    }},
}, open(out, "w"), indent=2)
PY
      then
        staged_ok=0
      fi
    fi
    if [ "$staged_ok" -ne 1 ]; then
      echo "== plugins-builtin/$id/tests"
      echo "FAIL $id's tests failed to stage (plugins-builtin/$id/tests)"
      [ -n "$stage" ] && rm -rf "$stage"
      failed_stage=1
      continue
    fi
    echo "== plugins-builtin/$id/tests"
    plugin_status=0
    out="$("$zgx" test "$stage" 2>&1)" || plugin_status=$?
    printf '%s\n' "$out"
    # Confirm the runner actually ran tests AND finished the suite normally
    # (`zgx test` prints `<p> passed, <f> failed` and exits 0 or 1 on normal
    # completion; exit > 1 or missing summary indicates an abnormal exit/crash).
    # Surface abnormal termination unconditionally so an allowlisted FAIL line
    # printed before a crash can never mask an incomplete suite.
    summary="$(grep -E '^[0-9]+ passed, [0-9]+ failed$' <<<"$out" | tail -n 1 || true)"
    if ! grep -qE '^(ok|FAIL) ' <<<"$out"; then
      echo "FAIL $id's tests didn't run (plugins-builtin/$id/tests)"
    elif [ -z "$summary" ] || [ "$plugin_status" -gt 1 ] || { [ "$plugin_status" -eq 1 ] && [[ "$summary" == *", 0 failed" ]]; }; then
      echo "FAIL $id's test runner exited $plugin_status abnormally (plugins-builtin/$id/tests)"
    fi
    rm -rf "$stage"
  done
  return "$failed_stage"
}

# The *.test.luau of folder $1 into $2: those ZGX_TESTS names, or all.
copy_tests() {
  copied_tests=0
  for file in "$1"/*.test.luau; do
    [ -e "$file" ] || continue
    name="$(basename "$file" .test.luau)"
    if [ -n "${ZGX_TESTS:-}" ] && ! grep -qw -- "$name" <<<"$ZGX_TESTS"; then
      continue
    fi
    cp "$file" "$2/" || return 1
    copied_tests=$((copied_tests + 1))
  done
  return 0
}

# ui/'s own tests: all of them in place, or ZGX_TESTS's in a copy of ui/.
# Returns 0 on pass or intentional no-op (when ZGX_TESTS selects only bundled
# plugin tests), 1 on normal test failure, 66 on staging failure, or zgx's
# abnormal exit code (>1).
app_tests() {
  zgx="$1"
  if [ -z "${ZGX_TESTS:-}" ]; then
    "$zgx" test ui
    return
  fi
  local selected=0
  for file in "$root/apps/zgx/ui/tests"/*.test.luau; do
    [ -e "$file" ] || continue
    name="$(basename "$file" .test.luau)"
    if ! grep -qw -- "$name" <<<"$ZGX_TESTS"; then
      continue
    fi
    selected=$((selected + 1))
  done
  # Preserve the intentional no-op when ZGX_TESTS selects only bundled-plugin tests.
  if [ "$selected" -eq 0 ]; then
    return 0
  fi
  stage=""
  if ! stage="$(mktemp -d)" \
    || ! cp -R "$root/apps/zgx/ui/." "$stage/" \
    || ! rm -rf "$stage/tests" \
    || ! mkdir "$stage/tests" \
    || ! copy_tests "$root/apps/zgx/ui/tests" "$stage/tests" \
    || [ "${copied_tests:-0}" -ne "$selected" ]; then
    echo "FAIL app tests failed to stage (apps/zgx/ui/tests)"
    [ -n "$stage" ] && rm -rf "$stage"
    return 66
  fi
  status=0
  "$zgx" test "$stage" || status=$?
  rm -rf "$stage"
  return "$status"
}

# Judges the log $1 of a run that exited $2 (and plugin staging $3) against the known failures.
judge() {
  log="$1"
  status="$2"
  plugin_status="${3:-0}"
  # `FAIL <name> (<file>)`
  failed="$(sed -n 's/^FAIL \(.*\) ([^()]*)$/\1/p' "$log" | sort -u)"
  expected="$(listed luau | sort -u)"
  new="$(comm -23 <(printf '%s\n' "$failed") <(printf '%s\n' "$expected") | sed '/^$/d')"
  fixed="$(comm -13 <(printf '%s\n' "$failed") <(printf '%s\n' "$expected") | sed '/^$/d')"
  ran="$(grep -cE '^(ok|FAIL) ' "$log" || true)"
  echo "zgx test ui: $ran tests, $(printf '%s' "$failed" | grep -c . || true) failed"
  # A targeted run doesn't reach every known failure.
  if [ -n "$fixed" ] && [ -z "${ZGX_TESTS:-}${ZGX_PLUGINS:-}" ]; then
    echo "::notice::known zgx UI failures that passed (delete them from scripts/ci/zgx-known-failures.txt):"
    printf '  %s\n' "$fixed"
  fi
  # Failed abnormally (staging failure, no tests ran, runner error/signal/crash):
  # never let the known-failure allowlist mask an incomplete run.
  if [ "$plugin_status" -ne 0 ]; then
    echo "::error::zgx bundled plugin test staging failed (exit $plugin_status)"
    exit 1
  fi
  if [ "$status" -eq 66 ]; then
    echo "::error::zgx app test staging failed (apps/zgx/ui/tests)"
    exit 1
  fi
  if [ "$status" -gt 1 ]; then
    echo "::error::zgx test ui exited $status abnormally"
    exit 1
  fi
  if [ "$ran" -eq 0 ] || { [ "$status" -ne 0 ] && [ -z "$failed" ]; }; then
    echo "::error::zgx test ui exited $status with no test failures to show for it"
    exit 1
  fi
  if [ -n "$new" ]; then
    echo "::error::zgx UI tests that failed and aren't known failures:"
    printf '  %s\n' "$new"
    exit 1
  fi
}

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
    app_tests "$zgx" 2>&1 | tee "$log" | { grep -vE '^warning: Luau was built with its asserts' || true; } || status=$?
    plugin_status=0
    plugin_tests "$zgx" 2>&1 | tee -a "$log" | { grep -vE '^warning: Luau was built with its asserts' || true; } || plugin_status=$?
    judge "$log" "$status" "$plugin_status"
    rm -f "$log"
    ;;
  plugins)
    zgx="${2:-zgx}"
    log="$(mktemp)"
    cd "$root/apps/zgx"
    plugin_status=0
    plugin_tests "$zgx" 2>&1 | tee "$log" | { grep -vE '^warning: Luau was built with its asserts' || true; } || plugin_status=$?
    judge "$log" 0 "$plugin_status"
    rm -f "$log"
    ;;
  *)
    echo "usage: $0 rust | tests | ui [zgx] | plugins [zgx]" >&2
    exit 2
    ;;
esac
