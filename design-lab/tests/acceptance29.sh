#!/bin/bash
# Lane 29's own suites against an assembled Design Lab (lane 30's combined
# output or any other), offline: no engine, GUI, account or network.
#   design-lab/tests/acceptance29.sh ROOT [--e2e BRIDGE PLAYWRIGHT CHROME]
# ROOT is an assembled design-lab folder (read only). A private hard-linked
# copy is made under $DEVTMP; only its zeron.luau is swapped (unlinked first,
# never written through) for review_support's in-memory zeron.
# --e2e also runs the hardened headless browser e2e (web_workspace_e2e.py
# --host) against that copy: BRIDGE built from web_workspace_bridge.rs,
# PLAYWRIGHT a playwright-core folder, CHROME the real Chromium binary.
set -u
ROOT=$(realpath "${1:?usage: acceptance29.sh ROOT [--e2e BRIDGE PLAYWRIGHT CHROME]}")
shift
HERE=$(cd "$(dirname "$0")" && pwd)
DEVTMP=${DEVTMP:-$HOME/Documents/dev/tmp}
[ -f "$ROOT/service.luau" ] && [ -f "$ROOT/engine/web_workspace.luau" ] || { echo "not an assembly with lane 29: $ROOT" >&2; exit 2; }
W=$(mktemp -d -p "$DEVTMP" ws29-acc-XXXX)
mkdir -p "$W/build" "$W/tests"
cp -al "$ROOT" "$W/build/design-lab"
# Luau's require can't walk through a symlinked folder: swap our link for a
# hard-linked copy of its target (the target is never touched).
find "$W/build/design-lab" -type l | while read -r l; do
	t=$(realpath "$l"); rm "$l"; if [ -d "$t" ]; then cp -al "$t" "$l"; else cp -l "$t" "$l" 2>/dev/null || cp "$t" "$l"; fi
done
rm "$W/build/design-lab/zeron.luau"
printf 'return function() return require("../../tests/review_support").zeron end\n' > "$W/build/design-lab/zeron.luau"
for f in review_support workspace_db web_workspace_host workspace_test web_workspace_test web_workspace_share_test web_workspace_privacy_test web_workspace_site_test workspace_lease_test; do
	cp "$HERE/$f.luau" "$W/tests/"
done
# workspace_lease_test loads tab/workspace_lease.luau once per window VM
# from its source (the Luau CLI has no file reading): a string module.
mkdir "$W/tests/lease_vm"
if grep -q ']=====]' "$W/build/design-lab/tab/workspace_lease.luau"; then echo "workspace_lease.luau holds ]=====]" >&2; exit 2; fi
{ printf 'return [=====[\n'; cat "$W/build/design-lab/tab/workspace_lease.luau"; printf ']=====]\n'; } > "$W/tests/lease_vm/src.luau"

fails=0
run() { # name, command...
	local name=$1; shift
	local out; out=$("$@" 2>&1); local code=$?
	local sum; sum=$(printf '%s\n' "$out" | grep -E "^[0-9]+ passed|^ℹ (pass|fail) " | tr '\n' ' ')
	if [ $code -ne 0 ] || printf '%s' "$out" | grep -qE "^FAIL|[1-9][0-9]* failed|^ℹ fail [1-9]"; then
		fails=$((fails + 1)); echo "FAIL $name  $sum"; printf '%s\n' "$out" | grep -A2 "^FAIL\|not ok" | head -20
	else
		echo "ok   $name  $sum"
	fi
}
cd "$W"
for t in workspace_test workspace_lease_test web_workspace_test web_workspace_share_test web_workspace_privacy_test web_workspace_site_test; do
	run "$t" timeout 300 luau "tests/$t.luau"
done
# The browser client's logic (outbox, conflicts, lists, paints) on the source
# web/workspace.js; the served copy is its compacted form (p29_web_workspace.py).
run web_workspace_js_test node "$HERE/web_workspace_js_test.cjs"
if [ "${1:-}" = "--e2e" ]; then
	S=$(mktemp -d -p "$W" shots-XXXX)
	run web_workspace_e2e python3 -B "$HERE/web_workspace_e2e.py" --host "$W" --bridge "$2" --playwright "$3" --chrome "$4" --shots "$S"
	echo "screens: $S"
fi
echo "work dir: $W (delete when done)"
exit $fails
