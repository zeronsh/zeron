#!/usr/bin/env bash
# Lane 26: differential the file format corpus and export-check tests.
# Applies lanes 01 and 26 to a private copy of an assembled plugin, builds a
# harness of its engine modules with in-memory database stand-ins, wraps the
# real corpus (design-assets data/*design file, shader-library examples and their GLSL
# companions) as Luau modules, and runs every test_*.luau here with the Luau
# CLI. The corpus files are hashed before and after: they must not change.
# First runner_controls.sh checks the runner's own gates on stand-ins. In a
# combined run (FILE_CHECK_PLUGIN, lanes with 09, or FILE_CHECK_REQUIRE_09=1) lane 09
# must be present and regress.sh's required regressions must each run their
# exact check count and pass. FILE_CHECK_FLAT_FONTS=1|0|both runs lane 09's flat or
# grouped design file fonts writer (or both, one run each) whatever is built; the
# summary gives the built and the run mode, read back at run time.
set -euo pipefail
names="$(dirname "$(readlink -f "$0")")/../../saved_names.py"
EXT="$(sed -n 's/^EXT = "\(.*\)"$/\1/p' "$names")"
KIT="$(sed -n 's/^KIT_PREFIX = "\(.*\)"$/\1/p' "$names")"
here="$(cd "$(dirname "$0")" && pwd)"
# FILE_CHECK_FLAT_FONTS=both: the whole run once per writer mode (grouped, then
# flat), whichever is built; fails when either fails.
if [ "${FILE_CHECK_FLAT_FONTS:-}" = both ]; then
	r0=0 r1=0
	echo "######## writer mode: grouped (FILE_CHECK_FLAT_FONTS=0)"
	FILE_CHECK_FLAT_FONTS=0 bash "$0" "$@" || r0=$?
	echo "######## writer mode: flat (FILE_CHECK_FLAT_FONTS=1)"
	FILE_CHECK_FLAT_FONTS=1 bash "$0" "$@" || r1=$?
	echo "both writer modes: grouped exit $r0, flat exit $r1"
	[ "$r0" -eq 0 ] && [ "$r1" -eq 0 ]
	exit $?
fi
lab="$(cd "$here/../.." && pwd)"
src="${FILE_CHECK_SRC:-$(cd "$(dirname "$0")/../.." && pwd)/build/design-lab}"
assets="${DESIGN_ASSETS:-$HOME/Documents/dev/design-assets/out}"
base="${FILE_CHECK_TMP:-$HOME/Documents/dev/tmp}"
mkdir -p "$base"
tmp="$(mktemp -d "$base/file_check-XXXXXXXX")"
# FILE_CHECK_KEEP=1 keeps the harness folder for a closer look
if [ -z "${FILE_CHECK_KEEP:-}" ]; then trap 'rm -rf -- "$tmp"' EXIT; else echo "harness kept: $tmp"; fi
# The runner's own gates first (stand-in files only): a failed control fails the run.
controls_rc=0
bash "$here/runner_controls.sh" "$tmp/controls" >"$tmp/controls.log" 2>&1 || controls_rc=$?
grep -E '^FAIL ' "$tmp/controls.log" || true
controls="$(tail -1 "$tmp/controls.log" || true)"
echo "$controls"

# FILE_CHECK_SHARED: overlay files the assembled plugin already has that a
# combined run should take from this tree (the loader keeps assembled copies;
# only build.py would refresh them), e.g. engine/design_file.luau with lane 02's pages.
# They are swapped into a small staged copy of the source (no fonts).
# A loader without the three-way overlay merge (01 before 46f5bd1f7) keeps
# the assembled copies of shared overlay files lane 26 changes: stage them.
if [ -z "${FILE_CHECK_PLUGIN:-}" ] && ! grep -q merge_changed_overlay "$lab/parity/loader.py"; then
	FILE_CHECK_SHARED="${FILE_CHECK_SHARED:-} engine/import_design_file.luau"
fi
if [ -n "${FILE_CHECK_SHARED:-}" ]; then
	mkdir -p "$tmp/src"
	rsync -a --exclude fonts --exclude pack "$src/" "$tmp/src/"
	for f in $FILE_CHECK_SHARED; do
		cp "$lab/overlay/$f" "$tmp/src/$f"
	done
	src="$tmp/src"
fi
# FILE_CHECK_PLUGIN: an already assembled plugin folder (build.py's output, or
# build_parity.py's emulation of it) to test as is, with no loader step.
# Otherwise FILE_CHECK_LANES: lanes applied with 26, e.g. 01,02,13,14,26.
if [ -n "${FILE_CHECK_PLUGIN:-}" ]; then
	plugin="$FILE_CHECK_PLUGIN"
	[ -f "$plugin/engine/design_file_check.luau" ] || { echo "FAIL $plugin has no engine/design_file_check.luau"; exit 1; }
else
	python3 -B "$lab/parity/loader.py" --src "$src" --out "$tmp/plugin" --only "${FILE_CHECK_LANES:-01,26}" >/dev/null
	plugin="$tmp/plugin/design-lab"
fi
h="$tmp/h"
mkdir -p "$h/engine" "$h/fixtures"
cp "$plugin/engine/"*.luau "$h/engine/"
chmod -R u+w "$h" # a read-only package snapshot stays read-only; only the copies are written
# lane 23's timeline codec, which engine/design_file_check uses for motion in copies
if [ -f "$plugin/tab/timeline.luau" ]; then mkdir -p "$h/tab" && cp "$plugin/tab/timeline.luau" "$h/tab/" && chmod u+w "$h/tab/timeline.luau"; fi
cp "$here/stub_designs.luau" "$h/engine/designs.luau"
cp "$here/stub_images.luau" "$h/engine/images.luau"
cp "$lab/tests/file_format/json.luau" "$h/engine/json.luau"
cp "$here/"test_*.luau "$h/"
cp "$here/"file_check_*.luau "$h/" # helpers the tests share
# Lanes 14 and 09 supply these modules; stand-ins only when the source has none.
[ -f "$h/engine/linked.luau" ] || cp "$here/stub_linked.luau" "$h/engine/linked.luau"
tf_from=plugin
[ -f "$h/engine/type_fonts.luau" ] || { cp "$here/stub_type_fonts.luau" "$h/engine/type_fonts.luau"; tf_from=stand-in; }
# Lane 09's design file fonts writer mode, in this harness copy only (the plugin is
# never changed): FILE_CHECK_FLAT_FONTS=1 version 2.0.2 flat, 0 grouped, unset as built
# (both: see above), whatever the built default. writer_mode.sh reports the
# built and the run mode; the probe reads TypeFonts.FLAT_FONTS at run time and
# the run fails when it is not the mode asked for.
mode="$(bash "$here/writer_mode.sh" "$h/engine/type_fonts.luau" "${FILE_CHECK_FLAT_FONTS:-}")" || { echo "$mode"; exit 1; }
cp "$here/probe_writer_mode.luau" "$h/"
probe="$(cd "$h" && luau "$h/probe_writer_mode.luau" 2>&1 | tail -1 || true)"
want_probe=""
case "${FILE_CHECK_FLAT_FONTS:-}" in
1) want_probe="FLAT_FONTS=true" ;;
0) want_probe="FLAT_FONTS=false" ;;
"") case "$mode" in *"built flat,"*) want_probe="FLAT_FONTS=true" ;; *"built grouped,"*) want_probe="FLAT_FONTS=false" ;; esac ;;
esac
mode="$mode; at run time TypeFonts.$probe ($tf_from type_fonts)"
echo "$mode"
if [ -n "$want_probe" ] && [ "$probe" != "$want_probe" ]; then
	echo "FAIL writer mode at run time is $probe, wanted $want_probe"
	exit 1
fi

corpus=("$assets"/data/*$EXT "$assets"/editor/goodies/shader-library/examples/*$EXT.json)
before="$(sha256sum "${corpus[@]}")"

fx="$h/fixtures"
wrap() { # src module
	{ printf 'return [=========['; cat "$1"; printf ']=========]\n'; } >"$fx/$2.luau"
}
{
	echo "return {"
	for f in "$assets"/data/*$EXT; do
		n="doc_$(basename "$f" "$EXT" | sed "s/^$KIT//" | tr '.-' '__')"
		wrap "$f" "$n"
		echo "  $n = require(\"./$n\"),"
	done
	for f in "$assets"/editor/goodies/shader-library/examples/*$EXT.json; do
		n="ex_$(basename "$f" "$EXT.json" | tr '.-' '__')"
		wrap "$f" "$n"
		echo "  $n = require(\"./$n\"),"
	done
	echo "}"
} >"$fx/all.luau"
# GLSL companions the corpus references, by url
i=0
{
	echo "return {"
	grep -oh '"url": *"goodies/[^"]*\.glsl"' "${corpus[@]}" | sed 's/.*"\(goodies[^"]*\)"/\1/' | sort -u | while read -r url; do
		f="$assets/editor/$url"
		[ -f "$f" ] || continue
		i=$((i + 1))
		wrap "$f" "c_$i"
		echo "  [\"$url\"] = require(\"./c_$i\"),"
	done
	echo "}"
} >"$fx/companions.luau"

# A real font file for lane 09's store (read only; skipped when absent)
font="${FILE_CHECK_FONT:-/usr/share/fonts/ttf-ia-writer/iAWriterMonoS-Bold.ttf}"
if [ -f "$font" ]; then
	{ printf 'return "'; base64 -w0 "$font"; printf '"\n'; } >"$fx/font_ttf.luau"
else
	echo 'return nil' >"$fx/font_ttf.luau"
fi

# Lane 03's restricted-font fixture (an installable and an fsType 2 font)
python3 -B "$here/font_fixtures.py" "$fx/font_synth.luau"

# FILE_CHECK_HASHES=FILE writes the SHA-256 of every input: corpus, companions, font
if [ -n "${FILE_CHECK_HASHES:-}" ]; then
	{
		sha256sum "${corpus[@]}"
		grep -oh '"url": *"goodies/[^"]*\.glsl"' "${corpus[@]}" | sed 's/.*"\(goodies[^"]*\)"/\1/' | sort -u |
			while read -r url; do [ -f "$assets/editor/$url" ] && sha256sum "$assets/editor/$url"; done
		[ -f "$font" ] && sha256sum "$font"
	} | sed "s#  $assets/#  #" >"$FILE_CHECK_HASHES"
	echo "input hashes: $(wc -l <"$FILE_CHECK_HASHES") written to $FILE_CHECK_HASHES"
fi

# A suite fails when luau exits nonzero, when it prints a line starting
# "FAIL ", when its count line ("<name>: N passed, M failed") has M > 0, or
# when it prints neither a count line nor a skip line. Suites print counts and
# exit 0, so the exit status alone would hide their failures. Skips (a whole
# suite, or an indented part of one) are listed separately.
status=0
failed_suites=() skipped_suites=() partial_skips=() passed_suites=()
for t in "$h"/test_*.luau; do
	name="$(basename "$t")"
	echo "== $name"
	out="$tmp/out-$name.log"
	rc=0
	luau "$t" >"$out" 2>&1 || rc=$?
	cat "$out"
	counts="$(grep -E '^[^ ].*: [0-9]+ passed, [0-9]+ failed$' "$out" | tail -1 || true)"
	nfail="$(printf '%s' "$counts" | sed -nE 's/.*: [0-9]+ passed, ([0-9]+) failed$/\1/p')"
	skip="$(grep -E '^[^ ].*skipped' "$out" | head -1 || true)"
	while IFS= read -r line; do partial_skips+=("$name:$line"); done < <(grep -E '^ +.*skipped' "$out" || true)
	why=""
	if [ "$rc" -ne 0 ]; then why="luau exited $rc"
	elif grep -qE '^FAIL ' "$out"; then why="$(grep -cE '^FAIL ' "$out") FAIL line(s)"
	elif [ -n "$nfail" ] && [ "$nfail" -gt 0 ]; then why="$nfail failed"
	elif [ -z "$counts" ] && [ -z "$skip" ]; then why="no count line"
	fi
	if [ -n "$why" ]; then
		failed_suites+=("$name ($why)")
		status=1
	elif [ -z "$counts" ]; then
		skipped_suites+=("$name: $skip")
	else
		passed_suites+=("$name: ${counts#*: }")
	fi
done
# Required regressions (regress.sh's list) in a combined run: with an
# assembled plugin (FILE_CHECK_PLUGIN), lanes that include 09, or
# FILE_CHECK_REQUIRE_09=1. There lane 09 must be present, and every listed
# regression must run its exact check count and pass.
combined=0
[ -n "${FILE_CHECK_PLUGIN:-}" ] && combined=1
case ",${FILE_CHECK_LANES:-01,26}," in *,09,*) combined=1 ;; esac
[ "${FILE_CHECK_REQUIRE_09:-0}" = 1 ] && combined=1
regress_lines=()
if [ "$combined" = 1 ]; then
	if [ "$tf_from" != plugin ] || ! grep -q 'function M.from_design_file_fonts' "$h/engine/type_fonts.luau"; then
		regress_lines+=("REGRESSION FAILED lane 09 is not in this combined run (engine/type_fonts.luau: $tf_from, no from_design_file_fonts)")
		regress_lines+=("regressions: $(bash "$here/regress.sh" --list | wc -l) required, 0 passed, all failed")
		status=1
	else
		rrc=0
		bash "$here/regress.sh" "$h" "$here" "$tmp/regress" >"$tmp/regress.log" 2>&1 || rrc=$?
		grep -vE '^(REGRESSION (PASSED|FAILED) |regressions: )' "$tmp/regress.log" || true
		while IFS= read -r line; do regress_lines+=("$line"); done < <(grep -E '^(REGRESSION (PASSED|FAILED) |regressions: )' "$tmp/regress.log")
		[ "$rrc" -ne 0 ] && status=1
		[ "${#regress_lines[@]}" -eq 0 ] && { regress_lines+=("REGRESSION FAILED regress.sh printed no result (exit $rrc)"); status=1; }
	fi
else
	regress_lines+=("regressions: not required (lane 09 is not in this run: lanes ${FILE_CHECK_LANES:-01,26}; set FILE_CHECK_REQUIRE_09=1 to require them)")
fi
[ "$controls_rc" -ne 0 ] && status=1
echo "== summary"
echo "$mode"
echo "$controls"
for x in "${passed_suites[@]}"; do echo "PASSED $x"; done
for x in "${failed_suites[@]}"; do echo "FAILED $x"; done
for x in "${skipped_suites[@]}"; do echo "SKIPPED $x"; done
for x in "${partial_skips[@]}"; do echo "PARTLY SKIPPED $x"; done
echo "suites: ${#passed_suites[@]} passed, ${#failed_suites[@]} failed, ${#skipped_suites[@]} skipped (${#partial_skips[@]} partial skips)"
for x in "${regress_lines[@]}"; do echo "$x"; done

after="$(sha256sum "${corpus[@]}")"
if [ "$before" != "$after" ]; then
	echo "FAIL corpus files changed during the run"
	status=1
else
	echo "corpus files unchanged: $(echo "$before" | wc -l) hashed before and after"
fi
exit $status
