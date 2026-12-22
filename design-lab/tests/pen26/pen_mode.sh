#!/usr/bin/env bash
# Lane 26: lane 09's .pen fonts writer mode in a harness copy of
# engine/type_fonts.luau (never the plugin itself), whatever the built default.
#   pen_mode.sh TYPE_FONTS REQUEST
# REQUEST: empty = as built, 1 = Pen 2.0.2 flat, 0 = grouped. Prints
#   writer mode: built <flat|grouped|unknown>, run <flat|grouped|as built> (<as built|overridden>)
# and sets the one "M.PEN_FLAT = true|false" line to match. Fails on another
# request, or on an override when there is not exactly one such line.
set -uo pipefail
tf="$1" req="${2:-}"
lines="$(grep -cE '^M\.PEN_FLAT = (true|false)$' "$tf" || true)"
built=unknown
if [ "$lines" -eq 1 ]; then
	built="$(grep -E '^M\.PEN_FLAT = (true|false)$' "$tf" | sed -E 's/.* = //')"
	built="$([ "$built" = true ] && echo flat || echo grouped)"
fi
case "$req" in
"")
	echo "writer mode: built $built, run $([ "$built" = unknown ] && echo "as built" || echo "$built") (as built)"
	exit 0
	;;
0 | 1) ;;
*)
	echo "FAIL writer mode: PEN26_PEN_FLAT='$req' (use 1 for flat, 0 for grouped, both, or leave it unset)"
	exit 2
	;;
esac
if [ "$lines" -ne 1 ]; then
	echo "FAIL writer mode: PEN26_PEN_FLAT=$req but $tf has $lines 'M.PEN_FLAT = true|false' lines (needs exactly one)"
	exit 1
fi
want="$([ "$req" = 1 ] && echo true || echo false)"
sed -i -E "s/^M\.PEN_FLAT = (true|false)$/M.PEN_FLAT = $want/" "$tf"
run="$([ "$req" = 1 ] && echo flat || echo grouped)"
echo "writer mode: built $built, run $run ($([ "$run" = "$built" ] && echo "as built" || echo "overridden"))"
