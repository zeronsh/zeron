#!/usr/bin/env bash
# Runs tests/file_check/acc30_reload_motion.luau on lane 30's offline host
# (acceptance30) against an assembled plugin, from a private copy of the
# harness: lane 30's own folder is only read.
#   bash design-lab/tests/file_check/acc30_run.sh ACCEPTANCE30_DIR ASSEMBLED_DESIGN_LAB LABEL [REV]
# With REV, the harness comes from that commit of lane 30's checkout (git
# archive), not from its working tree, so a run names the host it used.
set -euo pipefail
src="$1"; plugin="$2"; label="$3"; rev="${4:-}"
here="$(cd "$(dirname "$0")" && pwd)"
work="$(mktemp -d "${P26_WORK:-${DEVTMP:-$HOME/Documents/dev/tmp}}/p26-acc30-XXXX")"
mkdir -p "$work/acceptance30"
if [ -n "$rev" ]; then
	top="$(git -C "$src" rev-parse --show-toplevel)"
	rel="$(realpath --relative-to="$top" "$src")"
	git -C "$top" archive --prefix=arch/ "$rev" "$rel" | tar -x -C "$work"
	rm -rf "$work/arch/$rel/out"
	cp -a "$work/arch/$rel/." "$work/acceptance30/"
	rm -rf "$work/arch"
	echo "harness: lane 30 $(git -C "$top" rev-parse "$rev") ($rel)"
else
	(cd "$src" && tar --exclude=out --exclude=__pycache__ -cf - .) | (cd "$work/acceptance30" && tar -xf -)
	echo "harness: lane 30 working tree (unpinned)"
fi
rm -f "$work/acceptance30/cases/"*.luau
cp "$here/acc30_reload_motion.luau" "$work/acceptance30/cases/p26_reload_motion.luau"
python3 -B "$work/acceptance30/run.py" --root "$plugin" --label "$label" --only p26_reload_motion --out "$work/results.json"
echo "results: $work/results.json"
# run.py exits 0 even when its JSON reports failures: the verdict comes from the saved results
python3 -I -B "$here/acc30_check.py" "$work/results.json" --case p26_reload_motion --checks 9
