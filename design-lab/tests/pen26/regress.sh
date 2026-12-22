#!/usr/bin/env bash
# Lane 26: the required regressions of a combined run (run.sh calls this when
# lane 09 is in the run; runner_controls.sh checks it).
#   regress.sh HARNESS FROM OUT   run every file of REQUIRED from FROM in HARNESS
#   regress.sh --list             print REQUIRED
# Each regression must print "regress <name>: P passed, F failed" with
# P + F equal to its stated check count, F = 0, P > 0, no "FAIL " line, no
# "skipped" line, and luau must exit 0. A listed file that is missing, or a
# regress_*.luau in FROM that is not listed, fails too. Exit 1 when any fails.
set -uo pipefail
# file:checks, one per regression (lane 09's flat fonts, see each file)
REQUIRED=(
	"regress_09_variable_optout.luau:3"
	"regress_09_url_rename.luau:3"
)
if [ "${1:-}" = --list ]; then
	printf '%s\n' "${REQUIRED[@]}"
	exit 0
fi
h="$1" from="$2" out="$3"
mkdir -p "$out"
passed=() failed=()
declare -A listed=()
for item in "${REQUIRED[@]}"; do
	file="${item%%:*}" want="${item##*:}"
	listed["$file"]=1
	if [ ! -f "$from/$file" ]; then
		failed+=("$file (missing from $from)")
		continue
	fi
	cp "$from/$file" "$h/$file"
	echo "== $file (regression, $want checks)"
	log="$out/regress-$file.log"
	rc=0
	(cd "$h" && luau "$h/$file") >"$log" 2>&1 || rc=$?
	cat "$log"
	counts="$(grep -E '^regress .*: [0-9]+ passed, [0-9]+ failed$' "$log" | tail -1 || true)"
	p="$(printf '%s' "$counts" | sed -nE 's/.*: ([0-9]+) passed, [0-9]+ failed$/\1/p')"
	f="$(printf '%s' "$counts" | sed -nE 's/.*: [0-9]+ passed, ([0-9]+) failed$/\1/p')"
	why=()
	[ "$rc" -ne 0 ] && why+=("luau exited $rc")
	grep -qE '^regress .*skipped' "$log" && why+=("skipped: $(grep -m1 -E '^regress .*skipped' "$log")")
	nf="$(grep -cE '^FAIL ' "$log" || true)"
	[ "$nf" -gt 0 ] && why+=("$nf FAIL line(s)")
	if [ -z "$counts" ]; then
		why+=("no count line")
	else
		[ "$f" -gt 0 ] && why+=("$f failed")
		[ "$p" -eq 0 ] && why+=("zero checks passed")
		[ $((p + f)) -ne "$want" ] && why+=("ran $((p + f)) of $want checks")
	fi
	if [ "${#why[@]}" -gt 0 ]; then
		failed+=("$file ($(IFS=';'; echo "${why[*]}" | sed 's/;/; /g'))")
	else
		passed+=("$file: $p of $want checks passed")
	fi
done
for f in "$from"/regress_*.luau; do
	[ -f "$f" ] || continue
	[ -n "${listed[$(basename "$f")]:-}" ] || failed+=("$(basename "$f") (not in regress.sh's REQUIRED list)")
done
for x in "${passed[@]}"; do echo "REGRESSION PASSED $x"; done
for x in "${failed[@]}"; do echo "REGRESSION FAILED $x"; done
echo "regressions: ${#REQUIRED[@]} required, ${#passed[@]} passed, ${#failed[@]} failed"
[ "${#failed[@]}" -eq 0 ]
