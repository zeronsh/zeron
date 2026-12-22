#!/usr/bin/env bash
# Lane 23 live-session guard (reports/23-incident.md). Every input or capture on
# a private agent display goes through here, and nothing is sent unless:
#   1. the display's NAME in `agent-display list` is this run's unique name,
#   2. the zgx PID is a child of the launcher PID this run's own `agent-display run`
#      printed, alive, with ZERON_DATA_DIR = this run's profile and AGENT_DISPLAY = the id,
#   3. every window on the display belongs to that zgx PID,
#   4. the focused window belongs to it.
#
#   p23_live_guard.sh check ID NAME LAUNCHER_PID PROFILE          -> prints the zgx PID
#   p23_live_guard.sh do    ID NAME LAUNCHER_PID PROFILE SUB ARGS  -> check, then `agent-display SUB ID ARGS`
#   p23_live_guard.sh seat  ID NAME LAUNCHER_PID PROFILE ARGS      -> check, then `agent-display sway ID seat - cursor ARGS`
# SUB is one of click, key, type, move, drag, scroll, shot, windows. No other actions.
set -u
die() { echo "GUARD REFUSED: $*" >&2; exit 3; }

mode=${1:-}; id=${2:-}; name=${3:-}; lpid=${4:-}; profile=${5:-}
[ -n "$mode" ] && [ -n "$id" ] && [ -n "$name" ] && [ -n "$lpid" ] && [ -n "$profile" ] || die "usage: check|do|seat ID NAME LAUNCHER_PID PROFILE ..."
shift 5

row=$(agent-display list 2>/dev/null | awk -v id="$id" '$1 == id')
[ -n "$row" ] || die "display $id not listed"
[ "$(echo "$row" | awk '{print $2}')" = "$name" ] || die "display $id is named '$(echo "$row" | awk '{print $2}')', not '$name'"

kill -0 "$lpid" 2>/dev/null || die "launcher $lpid is gone"
zgx=$(pgrep -P "$lpid" -x zeron-zgx | head -1)
[ -n "$zgx" ] || die "no zeron-zgx child of launcher $lpid"
envs=$(tr '\0' '\n' < "/proc/$zgx/environ" 2>/dev/null)
echo "$envs" | grep -qx "ZERON_DATA_DIR=$profile" || die "zgx $zgx is not on profile $profile"
echo "$envs" | grep -qx "AGENT_DISPLAY=$id" || die "zgx $zgx is not on display $id"

wins=$(agent-display windows "$id" 2>/dev/null)
[ -n "$wins" ] || die "no windows on $id"
while IFS= read -r w; do
	[ -z "$w" ] && continue
	p=$(echo "$w" | grep -o 'pid [0-9]*' | awk '{print $2}')
	[ "$p" = "$zgx" ] || die "foreign window on $id: $w"
done <<< "$wins"
echo "$wins" | grep -q "^\* .*pid $zgx\$" || die "the focused window on $id is not zgx $zgx"

case "$mode" in
	check) echo "$zgx" ;;
	do)
		sub=${1:-}; shift || true
		case "$sub" in
			click|key|type|move|drag|scroll|shot|windows) exec agent-display "$sub" "$id" "$@" ;;
			*) die "action '$sub' is not allowed" ;;
		esac ;;
	seat) exec agent-display sway "$id" seat - cursor "$@" ;;
	*) die "unknown mode $mode" ;;
esac
