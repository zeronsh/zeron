#!/usr/bin/env bash

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
command -v cargo >/dev/null 2>&1 || PATH="$HOME/.cargo/bin:$PATH"
die() { echo "$*" >&2; exit 1; }

WORKSPACE="$(grep -m1 '^version' "$ROOT/Cargo.toml" | sed 's/.*"\(.*\)".*/\1/')"
VERSION="${ZGX_VERSION:-}"
[[ "$VERSION" =~ ^([0-9]+\.[0-9]+\.[0-9]+)(-beta\.([0-9]+))?$ ]] ||
  die "ZGX_VERSION must be <x.y.z> or <x.y.z>-beta.<n>, not '$VERSION'"
CORE="${BASH_REMATCH[1]}"
NUMBER="${BASH_REMATCH[3]}"
[[ "$CORE" == "$WORKSPACE" ]] || die "ZGX_VERSION $VERSION isn't the workspace's $WORKSPACE or a beta of it"
ARCH="$(uname -m)"
OUT_DIR="$ROOT/target/package-zgx"
APP="$OUT_DIR/Zeron.app"
DMG="$OUT_DIR/zeron-$VERSION-macos-$ARCH.dmg"
APP_TARBALL="$OUT_DIR/zeron-$VERSION-macos-$ARCH-app.tar.gz"
ENTITLEMENTS="$ROOT/dist/macos/Zeron.entitlements"
read -r -a CARGO_EXTRA <<<"${CARGO_FLAGS:-}"
mkdir -p "$OUT_DIR"

ENGINE_SRC="${ZGX_ENGINE:-}"
[[ -n "$ENGINE_SRC" ]] || die "ZGX_ENGINE: a built engine, a Zeron.app, its app tarball or its Zeron Engine"
if [[ "$ENGINE_SRC" != /* && -e "$ENGINE_SRC" ]]; then
  ENGINE_SRC="$(cd "$(dirname "$ENGINE_SRC")" && pwd)/$(basename "$ENGINE_SRC")"
fi
ENGINE_BIN="$ENGINE_SRC"
if [[ "$ENGINE_SRC" == *.tar.gz ]]; then
  UNPACK="$OUT_DIR/.stable"
  rm -rf "$UNPACK" && mkdir -p "$UNPACK"
  tar -xzf "$ENGINE_SRC" -C "$UNPACK"
  ENGINE_SRC="$UNPACK/Zeron.app"
fi
[[ -d "$ENGINE_SRC" ]] && ENGINE_BIN="$ENGINE_SRC/Contents/MacOS/Zeron Engine"
[[ -x "$ENGINE_BIN" ]] || die "no engine at $ENGINE_BIN"
ENGINE_VERSION="$("$ENGINE_BIN" --version | sed -n 's/^zeron-engine //p')"
[[ "$ENGINE_VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-beta\.[0-9]+)?$ ]] || die "$ENGINE_BIN didn't say its version"
LC_ALL=C grep -aq "Multi-device controller for coding agents" "$ENGINE_BIN" ||
  die "the $ENGINE_VERSION engine predates the shared command line"
ENGINE_BUILTINS_DIGEST=""
if LC_ALL=C grep -aq -- "--builtin-plugins-digest" "$ENGINE_BIN" ||
   LC_ALL=C grep -aq "zeron-builtins-v1" "$ENGINE_BIN"; then
  ENGINE_BUILTINS_DIGEST="$("$ENGINE_BIN" --builtin-plugins-digest | tr -d '\r\n')"
  [[ "$ENGINE_BUILTINS_DIGEST" =~ ^[0-9a-f]{64}$ ]] ||
    die "$ENGINE_BIN didn't report a valid --builtin-plugins-digest (got '$ENGINE_BUILTINS_DIGEST'); rebuild zeron-engine from this checkout"
fi
! LC_ALL=C grep -aqE 'VM[\\/]src[\\/]l[a-z]+\.cpp' "$ENGINE_BIN" ||
  die "$ENGINE_BIN was built with Luau's asserts: build it with LUAU_CXXFLAGS=-DNDEBUG"

ZGX_BIN="${ZGX_BIN:-}"
if [[ -z "$ZGX_BIN" ]]; then
  target_dir="${ZGX_TARGET_DIR:-$ROOT/apps/zgx/target}"
  [[ "$target_dir" == /* ]] || target_dir="$PWD/$target_dir"
  (cd "$ROOT/apps/zgx" && ZERON_BETA_VERSION="$VERSION" cargo build --release ${CARGO_EXTRA[@]+"${CARGO_EXTRA[@]}"} \
    --features beta --target-dir "$target_dir")
  ZGX_BIN="$target_dir/release/zeron-zgx"
fi
[[ "$("$ZGX_BIN" --version)" == "zeron $VERSION" ]] ||
  die "$ZGX_BIN isn't the $VERSION app (it says '$("$ZGX_BIN" --version)')"
! LC_ALL=C grep -aq "Luau was built with its asserts" "$ZGX_BIN" ||
  die "$ZGX_BIN was built with Luau's asserts: LUAU_CXXFLAGS=-DNDEBUG (apps/zgx/.cargo/config.toml) didn't reach it"
STAGING_MARKS='staging\.zeron\.sh|zeron-edge-staging|client_01KWD0E9SYPV2WE4QN9TP9DP0W'
for bin in "$ZGX_BIN" "$ENGINE_BIN"; do
  if LC_ALL=C grep -aqE "$STAGING_MARKS" "$bin"; then
    echo "$bin carries staging's edge or sign-in client:" >&2
    LC_ALL=C grep -aoE "$STAGING_MARKS" "$bin" | sort -u >&2
    exit 1
  fi
done

rm -rf "$APP" "$DMG" "$APP_TARBALL"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
install -m 755 "$ZGX_BIN" "$APP/Contents/MacOS/zeron"
install -m 755 "$ENGINE_BIN" "$APP/Contents/MacOS/Zeron Engine"
STABLE_BUILD=9999
if [[ -n "$NUMBER" ]]; then
  (( 10#$NUMBER < STABLE_BUILD )) || die "beta number $NUMBER must stay below $STABLE_BUILD, the release's build"
fi
PLIST="$APP/Contents/Info.plist"
sed "s/__VERSION__/$CORE/" "$ROOT/dist/macos/Info.plist" >"$PLIST"
plutil -replace CFBundleVersion -string "$CORE.${NUMBER:-$STABLE_BUILD}" "$PLIST"
plutil -replace ZeronEngineVersion -string "$ENGINE_VERSION" "$PLIST"
plutil -replace ZeronVersion -string "$VERSION" "$PLIST"
plutil -replace LSMinimumSystemVersion -string "13.0" "$PLIST"
plutil -convert xml1 "$PLIST"
plutil -lint "$PLIST" >/dev/null

rsync -a --exclude '.zgx/' --exclude '/tests/' --exclude '.lock' --exclude '.DS_Store' \
  "$ROOT/apps/zgx/ui/" "$APP/Contents/Resources/ui/"
# Exclude all dot-named files and directories in built-in plugins to match
# runtime plugin hashing/snapshot inspection (`crates/engine/src/plugins/files.rs`).
rsync -a --exclude '.*' \
  "$ROOT/apps/zgx/plugins-builtin/" "$APP/Contents/Resources/plugins-builtin/"
for dir in "$APP/Contents/Resources/plugins-builtin/"*/; do
  cp "$ROOT/apps/zgx/plugins-sdk/zeron.luau" "$dir/zeron.luau"
done
json_files_array() {
  local base="$1"
  local first=1
  printf '['
  while IFS= read -r rel; do
    [[ -n "$rel" ]] || continue
    local esc="${rel//\\/\\\\}"
    esc="${esc//\"/\\\"}"
    if [[ "$first" -eq 0 ]]; then printf ', '; fi
    first=0
    printf '"%s"' "$esc"
  done < <(cd "$base" && find . -type f | sed 's|^\./||' | LC_ALL=C sort)
  printf ']'
}
json_files_sha256_object() {
  local base="$1"
  local first=1
  printf '{'
  while IFS= read -r rel; do
    [[ -n "$rel" ]] || continue
    local esc="${rel//\\/\\\\}"
    esc="${esc//\"/\\\"}"
    local digest
    digest="$(shasum -a 256 "$base/$rel" | awk '{print $1}')"
    if [[ "$first" -eq 0 ]]; then printf ', '; fi
    first=0
    printf '"%s": "%s"' "$esc" "$digest"
  done < <(cd "$base" && find . -type f | sed 's|^\./||' | LC_ALL=C sort)
  printf '}'
}
{
  printf '{\n  "engine_version": "%s",\n  "ui": ' "$ENGINE_VERSION"
  json_files_array "$APP/Contents/Resources/ui"
  printf ',\n  "ui_sha256": '
  json_files_sha256_object "$APP/Contents/Resources/ui"
  printf ',\n  "builtins": {\n'
  first_plugin=1
  for dir in "$APP/Contents/Resources/plugins-builtin/"*/; do
    name="$(basename "$dir")"
    if [[ "$first_plugin" -eq 0 ]]; then printf ',\n'; fi
    first_plugin=0
    printf '    "%s": ' "$name"
    json_files_array "$dir"
  done
  printf '\n  },\n  "builtins_sha256": {\n'
  first_plugin=1
  for dir in "$APP/Contents/Resources/plugins-builtin/"*/; do
    name="$(basename "$dir")"
    if [[ "$first_plugin" -eq 0 ]]; then printf ',\n'; fi
    first_plugin=0
    printf '    "%s": ' "$name"
    json_files_sha256_object "$dir"
  done
  printf '\n  }\n}\n'
} >"$APP/Contents/Resources/package-manifest.json"
if [[ -n "$ENGINE_BUILTINS_DIGEST" ]]; then
  command -v python3 >/dev/null 2>&1 ||
    die "python3 is required to verify staged built-in plugins digest against $ENGINE_BIN"
  STAGED_BUILTINS_DIGEST="$(python3 - "$APP/Contents/Resources/package-manifest.json" <<'PY'
import hashlib, json, struct, sys
with open(sys.argv[1], "r", encoding="utf-8") as fh:
    manifest = json.load(fh)
builtins_sha = manifest.get("builtins_sha256") or {}
h = hashlib.sha256()
h.update(b"zeron-builtins-v1\n")
for plugin_id in sorted(builtins_sha.keys(), key=lambda s: s.encode("utf-8")):
    files = builtins_sha[plugin_id]
    pid_b = plugin_id.encode("utf-8")
    for rel_path in sorted(files.keys(), key=lambda s: s.encode("utf-8")):
        rel_b = rel_path.encode("utf-8")
        dig_b = str(files[rel_path]).lower().encode("utf-8")
        h.update(struct.pack("<Q", len(pid_b)))
        h.update(pid_b)
        h.update(struct.pack("<Q", len(rel_b)))
        h.update(rel_b)
        h.update(struct.pack("<Q", len(dig_b)))
        h.update(dig_b)
print(h.hexdigest())
PY
)"
  if [[ "$STAGED_BUILTINS_DIGEST" != "$ENGINE_BUILTINS_DIGEST" ]]; then
    die "built-in plugins digest mismatch: $ENGINE_BIN embeds $ENGINE_BUILTINS_DIGEST, but staged package-manifest.json hashes to $STAGED_BUILTINS_DIGEST; supply a matching ZGX_ENGINE or rebuild zeron-engine from this checkout"
  fi
fi

mkdir -p "$APP/Contents/Resources/licenses/fonts"
cp "$ROOT/assets/fonts/licenses/"* "$ROOT/apps/zgx/fonts/"*-OFL.txt "$APP/Contents/Resources/licenses/fonts/"
cp "$ROOT/THIRD_PARTY_NOTICES.md" "$ROOT/LICENSE" "$APP/Contents/Resources/licenses/"
cp "$ROOT/crates/voice/NOTICE.md" "$APP/Contents/Resources/licenses/speech-models.txt"
rsync -a "$ROOT/apps/zgx/licenses/merman/" "$APP/Contents/Resources/licenses/merman/"

"$ROOT/scripts/macos-app-icon.sh" "$APP/Contents/Resources"

if [[ -n "${CODESIGN_IDENTITY:-}" ]]; then
  codesign --entitlements "$ENTITLEMENTS" --force --options runtime --timestamp --sign "$CODESIGN_IDENTITY" --identifier sh.zeron.app.engine "$APP/Contents/MacOS/Zeron Engine"
  codesign --entitlements "$ENTITLEMENTS" --force --options runtime --timestamp --sign "$CODESIGN_IDENTITY" "$APP"
else
  codesign --force --entitlements "$ENTITLEMENTS" --sign - --identifier sh.zeron.app.engine "$APP/Contents/MacOS/Zeron Engine"
  codesign --force --entitlements "$ENTITLEMENTS" --sign - "$APP"
fi
codesign --verify --strict --verbose=2 "$APP"

notarize() {
  xcrun notarytool submit "$1" \
    --key "$NOTARY_KEY_PATH" --key-id "$NOTARY_KEY_ID" \
    --issuer "$NOTARY_ISSUER_ID" --wait
}
NOTARIZE=false
[[ -n "${NOTARY_KEY_PATH:-}" && -n "${NOTARY_KEY_ID:-}" && -n "${NOTARY_ISSUER_ID:-}" ]] && NOTARIZE=true

if $NOTARIZE; then
  ZIP="$OUT_DIR/zeron-notarize.zip"
  ditto -c -k --keepParent "$APP" "$ZIP"
  notarize "$ZIP"
  rm -f "$ZIP"
  xcrun stapler staple "$APP"
fi

tar -czf "$APP_TARBALL" -C "$OUT_DIR" Zeron.app
echo "packaged: $APP_TARBALL"
echo "size: $(du -sh "$APP" | cut -f1) ($(du -sk "$APP" | cut -f1) KB) · interface $(du -h "$APP/Contents/MacOS/zeron" | cut -f1) · engine $(du -h "$APP/Contents/MacOS/Zeron Engine" | cut -f1)"

if [[ "${ZGX_DMG:-1}" == "0" ]]; then
  exit 0
fi

python3 -c 'import dmgbuild' 2>/dev/null ||
  python3 -m pip install --quiet --user dmgbuild 2>/dev/null ||
  python3 -m pip install --quiet --user --break-system-packages dmgbuild

BG_TIFF="$OUT_DIR/dmg-background.tiff"
tiffutil -cathidpicheck "$ROOT/dist/macos/dmg-background.png" \
  "$ROOT/dist/macos/dmg-background@2x.png" -out "$BG_TIFF" >/dev/null 2>&1

VOLUME="Zeron${NUMBER:+ Beta}" APP="$APP" DMG="$DMG" BG_TIFF="$BG_TIFF" python3 - <<'PY'
import os
import dmgbuild

app = os.environ["APP"]
dmgbuild.build_dmg(
    filename=os.environ["DMG"],
    volume_name=os.environ["VOLUME"],
    settings={
        "format": "UDZO",
        "files": [app],
        "symlinks": {"Applications": "/Applications"},
        "icon": os.path.join(app, "Contents/Resources/zeron.icns"),
        "background": os.environ["BG_TIFF"],
        "show_status_bar": False,
        "show_tab_view": False,
        "show_toolbar": False,
        "show_pathbar": False,
        "show_sidebar": False,
        "default_view": "icon-view",
        # Window and icon geometry must match scripts/dmg-background.py.
        "window_rect": ((200, 120), (660, 400)),
        "icon_size": 104,
        "text_size": 12,
        "icon_locations": {"Zeron.app": (165, 195), "Applications": (495, 195)},
    },
)
PY
rm -f "$BG_TIFF"
if $NOTARIZE; then
  notarize "$DMG"
  xcrun stapler staple "$DMG"
fi
echo "packaged: $DMG"
