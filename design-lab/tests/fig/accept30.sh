#!/usr/bin/env bash
# Lane 21 (Figma, 138-140) against lane 30's combined output: offline, read
# only (nothing under COMBINED is written), Luau CLI only.
#   [FIG_REAL_DIR=DIR] design-lab/tests/fig/accept30.sh COMBINED_DESIGN_LAB
# 1. which lane 21 commit the combined output carries, file by file;
# 2. that commit's own suites (and 12+21 paste routing) against it: what the build proves;
# 3. this checkout's suites against it (keep going): what the build lacks.
# Exit status: 0 when step 2 passes. Step 3 failures are reported, not fatal.
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
lab="$(cd "$here/../.." && pwd)"
combined="$(cd "${1:?combined design-lab folder}" && pwd)"
devtmp="${DEVTMP:-$HOME/Documents/dev/tmp}"
work="$(mktemp -d -p "$devtmp" fig-accept30-XXXX)"
echo "work: $work"

# 1. provenance: the newest lane 21 commit whose overlay files all equal the build's
files="engine/fig_codec.luau engine/fig_kiwi.luau engine/fig_convert.luau engine/fig_clip.luau
engine/ext/p21_figma.luau tab/fig_flow.luau tab/fig_sheet.luau tab/fig_sdk.luau tab/ext/p21_figma.luau"
built=""
for c in $(git -C "$lab" log --format=%H -- overlay/engine/fig_convert.luau overlay/engine/ext/p21_figma.luau \
	overlay/tab/fig_flow.luau overlay/tab/fig_sdk.luau overlay/tab/fig_sheet.luau); do
	same=1
	for f in $files; do
		if git -C "$lab" cat-file -e "$c:design-lab/overlay/$f" 2>/dev/null; then
			git -C "$lab" show "$c:design-lab/overlay/$f" | cmp -s - "$combined/$f" || { same=0; break; }
		elif [ -e "$combined/$f" ]; then
			same=0; break
		fi
	done
	if [ "$same" = 1 ]; then built="$c"; break; fi
done
head="$(git -C "$lab" rev-parse HEAD)"
code="$(git -C "$lab" log -1 --format=%H -- overlay parity/p21_figma.py)"
if [ -z "$built" ]; then
	echo "provenance: no lane 21 commit matches $combined"; exit 2
fi
echo "provenance: lane 21 $(git -C "$lab" log -1 --format='%h %s' "$built")"
if [ "$built" = "$code" ]; then
	echo "provenance: the build has this checkout's lane 21 code"
else
	echo "provenance: the build is older than this checkout's lane 21 code ($(git -C "$lab" rev-list --count "$built..$code" -- overlay) commits)"
fi

# 2. the build's own suites (its tests/fig, with this checkout's run.sh for the read-only mode)
mkdir -p "$work/built"
git -C "$lab" archive "$built" tests/fig | tar -x -C "$work/built"
cp "$here/run.sh" "$work/built/tests/fig/run.sh"
echo "== suites of $(git -C "$lab" rev-parse --short "$built") (proof for the build)"
FIG_ASSEMBLED="$combined" FIG_KEEP_GOING=1 DEVTMP="$work" bash "$work/built/tests/fig/run.sh" >"$work/built.log" 2>&1
proof=$?
# Ctrl+V routing between lanes 12 and 21 (140), when the build has both
bash "$work/built/tests/fig/route_test.sh" "$combined" >>"$work/built.log" 2>&1 || proof=1
grep -E '^(codec|convert|real|window|service|route)_test|^real (files|repeat)|^fixture-only|^page model|^FAIL' "$work/built.log"
if [ "$built" != "$code" ] || [ "$built" != "$head" ]; then
	echo "== suites of $(git -C "$lab" rev-parse --short HEAD) (checks the build predates)"
	FIG_ASSEMBLED="$combined" FIG_KEEP_GOING=1 DEVTMP="$work" bash "$here/run.sh" >"$work/head.log" 2>&1
	grep -E '^(codec|convert|real|window|service)_test:|^FAIL' "$work/head.log"
fi
echo "logs: $work/built.log $( [ -f "$work/head.log" ] && echo "$work/head.log")"
exit $proof
