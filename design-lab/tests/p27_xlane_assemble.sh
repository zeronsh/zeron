#!/bin/bash
# Pinned offline assembly for lane 27's cross-lane check (reports/27-acceptance.md).
#   p27_xlane_assemble.sh OUT R01 R27 R28 R29
# Lane 01's integrated tree at R01 with lanes 27, 28 and 29's own files replaced by
# their versions at R27/R28/R29, all from git objects of this repository (git
# archive / git show: no working tree is read or touched), then every lane
# assembled by lane 01's loader into OUT/out/design-lab. Run the check on it:
#   python3 -B design-lab/tests/p27_xlane_check.py --root OUT/out/design-lab \
#       --rev27 R27 --rev28 R28 --rev29 R29
# OUT must not exist; put it under $DEVTMP (~/Documents/dev/tmp), never /tmp.
set -euo pipefail
out=${1:?OUT}; r01=${2:?R01}; r27=${3:?R27}; r28=${4:?R28}; r29=${5:?R29}
repo=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
[ -e "$out" ] && { echo "$out exists" >&2; exit 2; }
# the swarm base whose overlay the loader merges lane overlays against
OB=734059718ea80cf7eade4d7b627a29d5a08c6fba
F27="overlay/engine/ext/p27_feedback.luau overlay/engine/thread_feedback.luau overlay/engine/thread_rules.luau overlay/tab/ext/p27_feedback.luau overlay/tab/thread_panel.luau parity/p27_feedback.py"
F28="overlay/engine/ext/p28_review.luau overlay/engine/review_share.luau overlay/engine/review_web.luau overlay/tab/ext/p28_review.luau overlay/tab/review_link.luau parity/p28_review_sharing.py"
F29="overlay/engine/ext/p29_workspace.luau overlay/engine/web_workspace.luau overlay/engine/workspace.luau overlay/tab/ext/p29_workspace.luau overlay/tab/workspace_lease.luau parity/p29_web_workspace.py web/workspace.css web/workspace.js"
mkdir -p "$out/int" "$out/base"
git -C "$repo" archive "$r01" design-lab | tar -x -C "$out/int"
git -C "$repo" archive "$OB" design-lab/overlay | tar -x -C "$out/base"
for n in 27 28 29; do
  r=$(eval echo \$r$n)
  for f in $(eval echo \$F$n); do
    mkdir -p "$(dirname "$out/int/design-lab/$f")"
    git -C "$repo" show "$r:design-lab/$f" > "$out/int/design-lab/$f"
  done
done
{
  for n in 01 27 28 29; do echo "$n $(git -C "$repo" rev-parse "$(eval echo \$r$n)")"; done
  echo "overlay base $OB"
  echo "image_crop in 01: $(git -C "$repo" log --oneline -1 "$r01" -- design-lab/overlay/engine/image_crop.luau)"
} > "$out/inputs.txt"
python3 -B "$out/int/design-lab/parity/loader.py" --out "$out/out" --overlay-base "$out/base/design-lab/overlay" --analyze > "$out/loader.out" 2>&1 \
  || { tail -5 "$out/loader.out" >&2; exit 1; }
tail -2 "$out/loader.out"
cat "$out/inputs.txt"
