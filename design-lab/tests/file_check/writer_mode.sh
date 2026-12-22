#!/usr/bin/env bash
# Lane 26: lane 09's design file fonts writer mode in a harness copy of
# engine/type_fonts.luau (never the plugin itself), whatever the built default.
#   writer_mode.sh TYPE_FONTS REQUEST
# REQUEST: empty = as built, 1 = version 2.0.2 flat, 0 = grouped. Prints
#   writer mode: built <flat|grouped|unknown>, run <flat|grouped|as built> (<as built|overridden>)
# and sets the one "M.FLAT_FONTS = true|false" line to match. Fails on another
# request, or on an override when there is not exactly one such line.
set -uo pipefail
tf="$1" req="${2:-}"
lines="$(grep -cE '^M\.FLAT_FONTS = (true|false)$' "$tf" || true)"
built=unknown
if [ "$lines" -eq 1 ]; then
	built="$(grep -E '^M\.FLAT_FONTS = (true|false)$' "$tf" | sed -E 's/.* = //')"
	built="$([ "$built" = true ] && echo flat || echo grouped)"
fi
case "$req" in
"")
	echo "writer mode: built $built, run $([ "$built" = unknown ] && echo "as built" || echo "$built") (as built)"
	exit 0
	;;
0 | 1) ;;
*)
	echo "FAIL writer mode: FILE_CHECK_FLAT_FONTS='$req' (use 1 for flat, 0 for grouped, both, or leave it unset)"
	exit 2
	;;
esac
if [ "$lines" -ne 1 ]; then
	echo "FAIL writer mode: FILE_CHECK_FLAT_FONTS=$req but $tf has $lines 'M.FLAT_FONTS = true|false' lines (needs exactly one)"
	exit 1
fi
want="$([ "$req" = 1 ] && echo true || echo false)"
sed -i -E "s/^M\.FLAT_FONTS = (true|false)$/M.FLAT_FONTS = $want/" "$tf"
run="$([ "$req" = 1 ] && echo flat || echo grouped)"
echo "writer mode: built $built, run $run ($([ "$run" = "$built" ] && echo "as built" || echo "overridden"))"
