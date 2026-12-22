#!/usr/bin/env bash
# Lane 26: controls for run.sh's own gates, on stand-in files only (no
# plugin, no corpus). run.sh runs them first; a failed control fails the run.
#   runner_controls.sh SCRATCH
# regress.sh: a clean set passes; a failure, a FAIL line alone, a failed
# count alone, a missing file, a skip (alone or beside a full count), a crash
# (before or after a full count), zero checks, a partial or excess count, no
# count line and an unlisted regression each fail it.
# writer_mode.sh + probe_writer_mode.luau: either mode can be run whichever is
# built, the mode at run time is the one asked for, and a missing or doubled
# switch or an unknown request fails.
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
s="$1"
rm -rf -- "$s"
mkdir -p "$s"
passed=0 failed=0
ok() { passed=$((passed + 1)); }
bad() { failed=$((failed + 1)); echo "FAIL runner control: $1"; }

# ── regress.sh ──
mapfile -t req < <(bash "$here/regress.sh" --list)
[ "${#req[@]}" -ge 1 ] && ok || bad "regress.sh lists no required regression"
fake() { # dir file body
	printf '%s\n' "$3" >"$1/$2"
}
setup() { # case: a FROM folder of stand-ins that pass, one changed by the case
	local d="$s/rg-$1"
	mkdir -p "$d/from" "$d/h" "$d/out"
	local first=1
	for item in "${req[@]}"; do
		local file="${item%%:*}" n="${item##*:}"
		local body="print(\"regress fake: $n passed, 0 failed\")"
		if [ "$first" = 1 ]; then
			case "$1" in
			fail) body="print(\"FAIL fake check\") print(\"regress fake: $((n - 1)) passed, 1 failed\")" ;;
			failcount) body="print(\"regress fake: $((n - 1)) passed, 1 failed\")" ;;
			failline) body="print(\"FAIL fake check\") print(\"regress fake: $n passed, 0 failed\")" ;;
			missing) body="" ;;
			skip) body="print(\"regress fake: skipped (no lane 09)\")" ;;
			crash) body="error(\"fake crash\")" ;;
			crashlate) body="print(\"regress fake: $n passed, 0 failed\") error(\"fake crash after counting\")" ;;
			skipcount) body="print(\"regress fake: skipped part\") print(\"regress fake: $n passed, 0 failed\")" ;;
			zero) body="print(\"regress fake: 0 passed, 0 failed\")" ;;
			partial) body="print(\"regress fake: $((n - 1)) passed, 0 failed\")" ;;
			extra) body="print(\"regress fake: $((n + 1)) passed, 0 failed\")" ;;
			nocount) body="print(\"nothing counted\")" ;;
			esac
			first=0
		fi
		[ -n "$body" ] && fake "$d/from" "$file" "$body"
	done
	[ "$1" = unlisted ] && fake "$d/from" "regress_zz_unlisted.luau" 'print("regress fake: 1 passed, 0 failed")'
	echo "$d"
}
run_case() { # case expected-rc(0|nonzero)
	local d rc=0
	d="$(setup "$1")"
	bash "$here/regress.sh" "$d/h" "$d/from" "$d/out" >"$d/log" 2>&1 || rc=$?
	if [ "$2" = 0 ]; then
		[ "$rc" -eq 0 ] && grep -q "regressions: ${#req[@]} required, ${#req[@]} passed, 0 failed" "$d/log" && ok ||
			bad "regress.sh on a clean set: exit $rc, $(tail -1 "$d/log")"
	else
		[ "$rc" -ne 0 ] && grep -q "^REGRESSION FAILED" "$d/log" && ok ||
			bad "regress.sh with '$1' should fail: exit $rc, $(tail -1 "$d/log")"
	fi
}
run_case clean 0
for c in fail failcount failline missing skip skipcount crash crashlate zero partial extra nocount unlisted; do
	run_case "$c" nonzero
done

# ── writer_mode.sh and the probe ──
mode_case() { # name built-line request expected-rc(0|nonzero) expected-built expected-run expected-how expected-runtime
	local d="$s/md-$1" rc=0
	mkdir -p "$d/engine"
	{
		echo "local M = {}"
		[ -n "$2" ] && printf '%b\n' "$2"
		echo "return M"
	} >"$d/engine/type_fonts.luau"
	bash "$here/writer_mode.sh" "$d/engine/type_fonts.luau" "$3" >"$d/log" 2>&1 || rc=$?
	if [ "$4" != 0 ]; then
		[ "$rc" -ne 0 ] && grep -q "^FAIL writer mode" "$d/log" && ok || bad "writer_mode.sh '$1' should fail: exit $rc, $(cat "$d/log")"
		return
	fi
	[ "$rc" -eq 0 ] && grep -qx "writer mode: built $5, run $6 ($7)" "$d/log" && ok ||
		bad "writer_mode.sh '$1': exit $rc, '$(cat "$d/log")', wanted 'writer mode: built $5, run $6 ($7)'"
	cp "$here/probe_writer_mode.luau" "$d/"
	local got
	got="$(cd "$d" && luau "$d/probe_writer_mode.luau" 2>&1)"
	[ "$got" = "FLAT_FONTS=$8" ] && ok || bad "probe after '$1': $got, wanted FLAT_FONTS=$8"
}
mode_case built-grouped-as-built 'M.FLAT_FONTS = false' "" 0 grouped grouped "as built" false
mode_case built-grouped-run-flat 'M.FLAT_FONTS = false' 1 0 grouped flat overridden true
mode_case built-grouped-run-grouped 'M.FLAT_FONTS = false' 0 0 grouped grouped "as built" false
mode_case built-flat-as-built 'M.FLAT_FONTS = true' "" 0 flat flat "as built" true
mode_case built-flat-run-grouped 'M.FLAT_FONTS = true' 0 0 flat grouped overridden false
mode_case built-flat-run-flat 'M.FLAT_FONTS = true' 1 0 flat flat "as built" true
mode_case no-switch-as-built '' "" 0 unknown "as built" "as built" nil
mode_case no-switch-run-flat '' 1 nonzero
mode_case doubled-switch 'M.FLAT_FONTS = false\nM.FLAT_FONTS = false' 1 nonzero
mode_case unknown-request 'M.FLAT_FONTS = false' 2 nonzero

echo "runner controls: $passed passed, $failed failed"
[ "$failed" -eq 0 ]
