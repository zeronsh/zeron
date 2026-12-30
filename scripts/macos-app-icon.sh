#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
RESOURCES="$1"

if ! xcrun --find actool >/dev/null 2>&1; then
  export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer
fi

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

ICONSET="$WORK/zeron.iconset"
mkdir "$ICONSET"
for size in 16 32 128 256 512; do
  sips -z "$size" "$size" "$ROOT/dist/macos/icon-1024.png" --out "$ICONSET/icon_${size}x${size}.png" >/dev/null
  retina=$((size * 2))
  sips -z "$retina" "$retina" "$ROOT/dist/macos/icon-1024.png" --out "$ICONSET/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$RESOURCES/zeron.icns"

mkdir "$WORK/car"
xcrun actool "$ROOT/dist/macos/Zeron.icon" \
  --compile "$WORK/car" \
  --platform macosx \
  --minimum-deployment-target 13.0 \
  --app-icon Zeron \
  --output-partial-info-plist "$WORK/partial.plist" >/dev/null
mv "$WORK/car/Assets.car" "$RESOURCES/Assets.car"
