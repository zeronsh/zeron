#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
OUT="$1"
RES="$2"
mkdir -p "$OUT" "$RES"
python3 "$ROOT/scripts/android/svg2vd.py" "$RES"
if ! command -v rsvg-convert >/dev/null; then
  echo "note: rsvg-convert not found — skipped icon rasterization"
  exit 0
fi
for svg in "$ROOT"/apps/ios/Zeron/Assets.xcassets/{ToolIcons,FileIcons}/*.imageset/*.svg; do
  name="$(basename "$(dirname "$svg")" .imageset)"
  png="$OUT/$name.png"
  [[ "$png" -nt "$svg" ]] && continue
  rsvg-convert -w 72 -h 72 --keep-aspect-ratio "$svg" -o "$png"
done
