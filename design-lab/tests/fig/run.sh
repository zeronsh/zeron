#!/usr/bin/env bash
# Lane 21 (Figma) tests: generated fixtures, codecs, conversion, and the
# service calls in a private harness built from an assembled plugin.
#   [FIG_REAL_DIR=DIR] design-lab/tests/fig/run.sh [ASSEMBLED_DESIGN_LAB] [DOC_PAGES_LUAU]
# ASSEMBLED_DESIGN_LAB defaults to the pristine build; it is only read: lanes
# 01+21 are applied into a fresh folder under $DEVTMP. DOC_PAGES_LUAU (lane
# 02's engine/doc_pages.luau) runs the service test a second time with pages.
#   FIG_ASSEMBLED=PLUGIN_DIR design-lab/tests/fig/run.sh
# tests an assembly as it is (e.g. every lane combined), read only: no loader,
# and one service run with its own lanes (lane 02's pages included).
# FIG_KEEP_GOING=1 runs every suite even after one fails (exit status 1 then).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
lab="$(cd "$here/../.." && pwd)"
src="${1:-$(cd "$(dirname "$0")/../.." && pwd)/build/design-lab}"
pages="${2:-}"
devtmp="${DEVTMP:-$HOME/Documents/dev/tmp}"
work="$(mktemp -d -p "$devtmp" fig-tests-XXXX)"
rc=0
t() { "$@" || { rc=1; [ -n "${FIG_KEEP_GOING:-}" ] || exit 1; }; }
echo "work: $work"

python3 -B "$here/make_fixtures.py" "$work/fx" >/dev/null
rel() { python3 -c 'import os,sys;print(os.path.relpath(sys.argv[1], sys.argv[2]))' "$1" "$here"; }

plug="${FIG_ASSEMBLED:-$work/plugin/design-lab}"
if [ -n "${FIG_ASSEMBLED:-}" ]; then
	echo "assembled: $plug (read only)"
	[ -f "$plug/engine/fig_convert.luau" ] || { echo "no lane 21 in $plug"; exit 1; }
else
python3 -B "$lab/parity/loader.py" --src "$src" --out "$work/plugin" --only 01,21 --analyze

# a second application changes nothing
python3 -B - "$lab/parity" "$plug" <<'PY'
import hashlib, sys
from pathlib import Path
sys.path.insert(0, sys.argv[1])
import p21_figma
root = Path(sys.argv[2])
def digest():
    return {str(f): hashlib.sha256(f.read_bytes()).hexdigest() for f in sorted(root.rglob("*")) if f.is_file()}
before = digest()
def patch(*_a, **_k):
    raise SystemExit("p21_figma patched an already patched plugin")
p21_figma.apply(root, patch)
assert digest() == before, "second application changed files"
print("p21_figma: second application changes nothing")
PY
fi

cd "$here"
t luau codec_test.luau -a "$(rel "$plug/engine")" "$(rel "$work/fx")"
t luau convert_test.luau -a "$(rel "$plug/engine")" "$(rel "$plug/engine")" "$(rel "$work/fx")"
# real files saved by Figma (SOURCES.md), when FIG_REAL_DIR holds them
if [ -n "${FIG_REAL_DIR:-}" ]; then
	python3 -B "$here/real_fixtures.py" "$FIG_REAL_DIR" "$work/real"
	# lane 26's the file format loss report, from the assembly or lane 26's branch, when there is one
	if [ ! -f "$plug/engine/design_file_fidelity.luau" ]; then
		git -C "$lab" show "${FILE_CHECK_REF:-lab-4b15/26}:design-lab/overlay/engine/design_file_fidelity.luau" \
			>"$work/real/design_file_fidelity.luau" 2>/dev/null || rm -f "$work/real/design_file_fidelity.luau"
	fi
	t luau real_test.luau -a "$(rel "$plug/engine")" "$(rel "$plug/engine")" "$(rel "$work/real")"
else
	echo "real_test: skipped (FIG_REAL_DIR not set, see SOURCES.md)"
fi

# window code: no global zeron (the tab has none), checked statically and in a fake window
tab="$plug/tab"
if grep -nE '(^|[^.%w_"])zeron[.:]' "$tab/fig_flow.luau" "$tab/fig_sheet.luau" "$tab/fig_sdk.luau" "$tab/ext/p21_figma.luau"; then
	echo "lane 21 window code reads a global zeron"; exit 1
fi
t luau window_test.luau -a tab/fig_flow "$(cat "$tab/fig_flow.luau")" tab/fig_sdk "$(cat "$tab/fig_sdk.luau")" \
	tab/ext/p21_figma "$(cat "$tab/ext/p21_figma.luau")"

harness() {
	local h="$1"
	mkdir -p "$h/fx"
	cp -r "$plug/engine" "$h/engine"
	cp -r "$plug/tab" "$h/tab"   # (engine code may require ../tab modules)
	cp "$here/fake_designs.luau" "$h/engine/designs.luau"
	cp "$here/fake_images.luau" "$h/engine/images.luau"
	for f in raw_fig zip_fig old_fig badimg_fig bombs clipboard_luau clip_component keyed_fig keyed_changed_fig unkeyed_fig rekeyed_fig clip_other clip_conflict clip_nokey; do
		[ ! -f "$work/fx/$f.luau" ] || cp "$work/fx/$f.luau" "$h/fx/"
	done
	cp "$here/service_test.luau" "$h/"
	# a real file for the repeat-import check, when FIG_REAL_DIR gave them
	[ ! -f "$work/real/prototyping_swaps_and_instances.luau" ] || cp "$work/real/prototyping_swaps_and_instances.luau" "$h/fx/real_swaps.luau"
}
harness "$work/h"
if [ -n "${FIG_ASSEMBLED:-}" ]; then
	# other lanes there require doc_pages: one run, with the assembly's own pages
	t env -C "$work/h" luau service_test.luau
	exit $rc
fi
rm -f "$work/h/engine/doc_pages.luau"
t env -C "$work/h" luau service_test.luau
if [ -n "$pages" ]; then
	harness "$work/hp"
	cp "$pages" "$work/hp/engine/doc_pages.luau"
	t env -C "$work/hp" luau service_test.luau
fi
exit $rc
