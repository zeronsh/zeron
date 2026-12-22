#!/usr/bin/env bash
# Lane 28 acceptance (IDs 208-212, review links) against any assembled design-lab, offline:
#   acceptance28.sh ASSEMBLED_DESIGN_LAB [PLAYWRIGHT_CORE_DIR [CHROMIUM_BINARY]]
# ASSEMBLED_DESIGN_LAB is a loader output folder (it has service.luau and engine/). It is never
# written: the suites run in a private hard-linked copy under $DEVTMP whose zeron.luau is replaced
# by the in-memory one (review_support.luau). No engine, network, account or display is used;
# Chromium (optional) starts through review_browser.cjs: the binary, private HOME, sandbox on,
# fixture origin only. Needs lane 27 (thread_feedback) and lane 29 (workspace) in the assembly.
set -euo pipefail
src=${1:?ASSEMBLED_DESIGN_LAB}; pw=${2:-}; chrome=${3:-}
here=$(cd "$(dirname "$0")" && pwd)
luau=${LUAU_BIN:-$(mise which luau 2>/dev/null || command -v luau)}
[ -f "$src/service.luau" ] && [ -d "$src/engine" ] || { echo "not an assembled design-lab: $src" >&2; exit 2; }
for m in review_share review_web image_crop thread_feedback web_workspace; do
  [ -f "$src/engine/$m.luau" ] || { echo "incomplete assembly: engine/$m.luau missing" >&2; exit 2; }
done
work=$(mktemp -d "${DEVTMP:-$HOME/Documents/dev/tmp}/acc28-XXXX")
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/build" "$work/tests"
cp -al "$src" "$work/build/design-lab" 2>/dev/null || cp -a "$src" "$work/build/design-lab"
for f in review_support.luau review_test.luau review_share_test.luau review_accept_test.luau review_host_bridge.luau \
         review_web_fixture.luau review_link_ui_test.luau; do
  cp "$here/$f" "$work/tests/"
done
if [ -f "$here/workspace_db.luau" ]; then cp "$here/workspace_db.luau" "$work/tests/"
else git -C "$here" show lab-4b15/29:design-lab/tests/workspace_db.luau > "$work/tests/workspace_db.luau"; fi
fail=0
run() { # name, command...
  local name=$1; shift
  local out; out=$("$@" 2>&1) && echo "pass  $name: $(printf '%s\n' "$out" | tail -1)" || { echo "FAIL  $name"; printf '%s\n' "$out" | grep -E "^FAIL|^ +\./|error" | head -12; fail=1; }
}
cd "$work"
"$luau" tests/review_web_fixture.luau > "$work/fixture.json"
# the in-memory zeron, in a new file (the hard link to the assembly is dropped first)
rm -f build/design-lab/zeron.luau
printf 'return function() return require("../../tests/review_support").zeron end\n' > build/design-lab/zeron.luau
run "review_test (208 versioned bundle, 211 threads back to the Lab)" "$luau" tests/review_test.luau
run "review_share_test (208-212 on the review core)" "$luau" tests/review_share_test.luau
run "review_accept_test (208-212 on the real service, lanes 12/27/29)" "$luau" tests/review_accept_test.luau
T=build/design-lab/tab
run "review_link_ui_test (owner panel and palette rows)" "$luau" tests/review_link_ui_test.luau -a \
  "$(cat $T/review_link.luau)" "$(cat $T/kit.luau)" "$(cat $T/look.luau)" "$(cat $T/icon_paths.luau)" "$(cat $T/ext/p28_review.luau)"
if [ -n "$pw" ]; then
  run "review_browser_check (hardened Chromium, origin guard)" node "$here/review_browser_check.cjs" --playwright "$pw" ${chrome:+--chrome "$chrome"}
  run "review_web_e2e (review page, desktop and phone, dark and light)" node "$here/review_web_e2e.cjs" --fixture "$work/fixture.json" --playwright "$pw" ${chrome:+--chrome "$chrome"}
fi
[ "$fail" = 0 ] && echo "acceptance28: ok" || { echo "acceptance28: FAILED"; exit 1; }
