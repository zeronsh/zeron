#!/usr/bin/env bash
# Real-host review run: lanes 28 (+27, 29) assembled, behind the host's own
# `zeron plugin design-review` loop, driven by headless Chromium.
#   run.sh RUN_DIR PLAYWRIGHT_CORE_DIR [CHROMIUM_BINARY] [SHOTS_DIR]
# Chromium, the host and the REPL run with a private HOME and minimal env
# (review_browser.cjs); a launcher script is never run, only the binary.
# RUN_DIR is a PRIVATE copy laid out as RUN_DIR/build/design-lab (an assembled
# plugin); its zeron.luau is replaced by the in-memory one, so never point it
# at a real or shared plugin. Builds the harness with heavy-run into
# $DEVTMP/review_host-target unless REVIEW_HOST is set.
set -euo pipefail
run=${1:?RUN_DIR}; pw=${2:?PLAYWRIGHT_CORE_DIR}; chrome=${3:-}; shots=${4:-}
# The luau binary itself (not a version-manager shim): the REPL runs with a private env.
luau_bin=${LUAU_BIN:-$(mise which luau 2>/dev/null || command -v luau)}
here=$(cd "$(dirname "$0")" && pwd)
tests=$(dirname "$here")
[ -f "$run/build/design-lab/service.luau" ] || { echo "no assembled plugin in $run/build/design-lab" >&2; exit 2; }
mkdir -p "$run/tests"
for f in review_support.luau review_host_bridge.luau workspace_db.luau; do
  [ -f "$tests/$f" ] && cp "$tests/$f" "$run/tests/"
done
[ -f "$run/tests/workspace_db.luau" ] || { echo "workspace_db.luau (lane 29's tests) is needed in $run/tests" >&2; exit 2; }
printf 'return function() return require("../../tests/review_support").zeron end\n' > "$run/build/design-lab/zeron.luau"
bin=${REVIEW_HOST:-}
if [ -z "$bin" ]; then
  target=${DEVTMP:-$HOME/Documents/dev/tmp}/review_host-target
  (cd "$here" && CARGO_TARGET_DIR=$target "$HOME/Documents/dev/tmp/locks/heavy-run" cargo build --offline -j 4)
  bin=$target/debug/review_host
fi
node "$tests/review_host_e2e.cjs" --host "$bin" --luau "$run" --luau-bin "$luau_bin" --playwright "$pw" ${chrome:+--chrome "$chrome"} ${shots:+--shots "$shots"}
