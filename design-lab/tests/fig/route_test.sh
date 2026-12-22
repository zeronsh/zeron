#!/usr/bin/env bash
# Ctrl+V routing between lanes 12 and 21 on an assembled plugin that has both
# (e.g. loader.py --only 01,12,21). Only reads the plugin.
#   design-lab/tests/fig/route_test.sh ASSEMBLED_DESIGN_LAB
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
plugin="${1:?assembled design-lab folder}"
tab="$plugin/tab"
if [ ! -f "$tab/ext/p12_media.luau" ] || ! grep -q p12_media "$tab/parity_ext_index.luau" || ! grep -q p21_figma "$tab/parity_ext_index.luau"; then
	echo "route_test: skipped (lanes 12 and 21 are not both applied in $plugin)"
	exit 0
fi
args=()
for m in parity_ext parity_ext_index ext/p01_integration ext/p12_media media_clipboard ext/p21_figma fig_flow fig_sdk; do
	[ -f "$tab/$m.luau" ] && args+=("tab/$m" "$(cat "$tab/$m.luau")")
done
cd "$here"
luau route_test.luau -a "${args[@]}"
