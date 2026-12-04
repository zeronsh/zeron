#!/usr/bin/env bash

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
command -v cargo >/dev/null 2>&1 || PATH="$HOME/.cargo/bin:$PATH"
PROFILE="${PROFILE:-release}"
ARCH="$(uname -m)"
VERSION="$(grep -m1 '^version' "$ROOT/Cargo.toml" | sed 's/.*"\(.*\)".*/\1/')"
ZGX_VERSION="${ZGX_VERSION:-}"
if [[ -n "$ZGX_VERSION" ]]; then
  [[ "$ZGX_VERSION" == "$VERSION" || "$ZGX_VERSION" =~ ^"$VERSION"-(beta|dev)\.[0-9]+$ ]] ||
    { echo "ZGX_VERSION $ZGX_VERSION isn't the workspace's $VERSION, a beta of it or a staging build of it" >&2; exit 1; }
  [[ -f "${ZGX_ENGINE:-}" ]] || { echo "ZGX_ENGINE: a zeron-engine binary, or a release's linux tarball" >&2; exit 1; }
  if [[ "$ZGX_ENGINE" != /* ]]; then
    ZGX_ENGINE="$(cd "$(dirname "$ZGX_ENGINE")" && pwd)/$(basename "$ZGX_ENGINE")"
  fi
  VERSION="$ZGX_VERSION"
fi
OUT_DIR="$ROOT/target/package"
STAGE="$OUT_DIR/zeron-$VERSION-linux-$ARCH"
TARBALL="$STAGE.tar.gz"

cd "$ROOT"
if [[ -n "$ZGX_VERSION" ]]; then
  if [[ "$ZGX_ENGINE" == *.tar.gz ]]; then
    UNPACK="$OUT_DIR/.stable"
    rm -rf "$UNPACK" && mkdir -p "$UNPACK"
    tar -xzf "$ZGX_ENGINE" -C "$UNPACK" --strip-components=1
    ENGINE_BIN="$UNPACK/zeron-engine"
  else
    ENGINE_BIN="$ZGX_ENGINE"
  fi
  [[ -x "$ENGINE_BIN" ]] || { echo "no zeron-engine in $ZGX_ENGINE" >&2; exit 1; }
  # The interface hands `zeron headless` and the engine's other subcommands to
  # this engine, as scripts/package-zgx-macos.sh requires of macOS's. (Check the
  # marker BEFORE running `--version`: an engine from before the shared command
  # line starts normally on any argument and would hang packaging.)
  LC_ALL=C grep -aq "Multi-device controller for coding agents" "$ENGINE_BIN" ||
    { echo "the engine predates the shared command line" >&2; exit 1; }
  probe_engine() {
    if command -v timeout >/dev/null 2>&1; then
      timeout -s KILL 10 "$ENGINE_BIN" "$@"
    elif command -v gtimeout >/dev/null 2>&1; then
      gtimeout -s KILL 10 "$ENGINE_BIN" "$@"
    elif command -v python3 >/dev/null 2>&1; then
      python3 -c 'import subprocess, sys
r = subprocess.run(sys.argv[1:], capture_output=True, text=True, timeout=10)
sys.stdout.write(r.stdout)
sys.exit(r.returncode)' "$ENGINE_BIN" "$@"
    else
      echo "timeout, gtimeout, or python3 is required to probe $ENGINE_BIN safely" >&2
      exit 1
    fi
  }
  ENGINE_VERSION="$(probe_engine --version | sed -n 's/^zeron-engine //p')"
  [[ "$ENGINE_VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-(beta|dev)\.[0-9]+)?$ ]] ||
    { echo "$ENGINE_BIN didn't say its version" >&2; exit 1; }
  ENGINE_BUILTINS_DIGEST=""
  if LC_ALL=C grep -aq -- "--builtin-plugins-digest" "$ENGINE_BIN" ||
     LC_ALL=C grep -aq "zeron-builtins-v1" "$ENGINE_BIN"; then
    ENGINE_BUILTINS_DIGEST="$(probe_engine --builtin-plugins-digest | tr -d '\r\n')"
    [[ "$ENGINE_BUILTINS_DIGEST" =~ ^[0-9a-f]{64}$ ]] ||
      { echo "$ENGINE_BIN didn't report a valid --builtin-plugins-digest (got '$ENGINE_BUILTINS_DIGEST'); rebuild zeron-engine from this checkout" >&2; exit 1; }
  fi
  # A workspace of its own (its own lock, patches). Built from its folder:
  # cargo reads .cargo/config.toml by where it runs, not by the manifest, and
  # the build's flags are there (Luau's NDEBUG), as scripts/package-zgx-macos.sh.
  (cd "$ROOT/apps/zgx" && ZERON_BETA_VERSION="$ZGX_VERSION" cargo build --release --locked --features beta \
    --manifest-path "$ROOT/apps/zgx/Cargo.toml" --target-dir "$ROOT/apps/zgx/target")
  BIN="$ROOT/apps/zgx/target/release/zeron-zgx"
  [[ "$("$BIN" --version)" == "zeron $ZGX_VERSION" ]] ||
    { echo "$BIN isn't the $ZGX_VERSION app (it says '$("$BIN" --version)')" >&2; exit 1; }
  if LC_ALL=C grep -aq "Luau was built with its asserts" "$BIN"; then
    echo "$BIN was built with Luau's asserts: LUAU_CXXFLAGS=-DNDEBUG (apps/zgx/.cargo/config.toml) didn't reach it" >&2
    exit 1
  fi
  STAGING_MARKS='staging\.zeron\.sh|zeron-edge-staging|client_01KWD0E9SYPV2WE4QN9TP9DP0W'
  for bin in "$BIN" "$ENGINE_BIN"; do
    if LC_ALL=C grep -aqE "$STAGING_MARKS" "$bin"; then
      echo "$bin carries staging's edge or sign-in client:" >&2
      LC_ALL=C grep -aoE "$STAGING_MARKS" "$bin" | sort -u >&2
      exit 1
    fi
  done
elif [[ "$PROFILE" == "release" ]]; then
  CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 LUAU_CXXFLAGS=-DNDEBUG \
    cargo build --release -p zeron
  BIN="$ROOT/target/release/zeron"
else
  cargo build -p zeron
  BIN="$ROOT/target/debug/zeron"
fi
ENGINE_BIN="${ENGINE_BIN:-$(dirname "$BIN")/zeron-engine}"
if [[ "$PROFILE" == "release" ]] && LC_ALL=C grep -aqE 'VM[\\/]src[\\/]l[a-z]+\.cpp' "$ENGINE_BIN"; then
  echo "$ENGINE_BIN was built with Luau's asserts: build it with LUAU_CXXFLAGS=-DNDEBUG" >&2
  exit 1
fi

rm -rf "$STAGE" "$TARBALL"
mkdir -p "$STAGE"
install -m 755 "$BIN" "$STAGE/zeron"
install -m 755 "$ENGINE_BIN" "$STAGE/zeron-engine"
install -m 644 "$ROOT/dist/zeron.desktop" "$STAGE/zeron.desktop"
install -m 644 "$ROOT/dist/zeron.png" "$STAGE/zeron.png"
install -m 644 "$ROOT/LICENSE" "$ROOT/THIRD_PARTY_NOTICES.md" "$STAGE/"
mkdir -p "$STAGE/licenses/fonts"
cp "$ROOT/assets/fonts/licenses/"* "$STAGE/licenses/fonts/"
cp "$ROOT/crates/voice/NOTICE.md" "$STAGE/licenses/speech-models.txt"
if [[ -n "$ZGX_VERSION" ]]; then
  rsync -a --exclude '.zgx/' --exclude '/tests/' --exclude '.lock' --exclude '.DS_Store' \
    "$ROOT/apps/zgx/ui/" "$STAGE/ui/"
  # Exclude all dot-named files and directories in built-in plugins to match
  # runtime plugin hashing/snapshot inspection (`crates/engine/src/plugins/files.rs`).
  rsync -a --exclude '.*' \
    "$ROOT/apps/zgx/plugins-builtin/" "$STAGE/plugins-builtin/"
  # Marker distinguishing a zgx Linux desktop package from a legacy (non-zgx)
  # Linux package even if `package-manifest.json` or `plugins-builtin/` is damaged.
  printf '%s\n' "$ZGX_VERSION" >"$STAGE/zgx-package"
  # Each ships the canonical SDK, as scripts/package-zgx-macos.sh.
  for dir in "$STAGE/plugins-builtin/"*/; do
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
  file_sha256() {
    if command -v sha256sum >/dev/null 2>&1; then
      sha256sum "$1" | awk '{print $1}'
    else
      shasum -a 256 "$1" | awk '{print $1}'
    fi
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
      digest="$(file_sha256 "$base/$rel")"
      if [[ "$first" -eq 0 ]]; then printf ', '; fi
      first=0
      printf '"%s": "%s"' "$esc" "$digest"
    done < <(cd "$base" && find . -type f | sed 's|^\./||' | LC_ALL=C sort)
    printf '}'
  }
  {
    printf '{\n  "engine_version": "%s",\n  "ui": ' "$ENGINE_VERSION"
    json_files_array "$STAGE/ui"
    printf ',\n  "ui_sha256": '
    json_files_sha256_object "$STAGE/ui"
    printf ',\n  "builtins": {\n'
    first_plugin=1
    for dir in "$STAGE/plugins-builtin/"*/; do
      name="$(basename "$dir")"
      if [[ "$first_plugin" -eq 0 ]]; then printf ',\n'; fi
      first_plugin=0
      printf '    "%s": ' "$name"
      json_files_array "$dir"
    done
    printf '\n  },\n  "builtins_sha256": {\n'
    first_plugin=1
    for dir in "$STAGE/plugins-builtin/"*/; do
      name="$(basename "$dir")"
      if [[ "$first_plugin" -eq 0 ]]; then printf ',\n'; fi
      first_plugin=0
      printf '    "%s": ' "$name"
      json_files_sha256_object "$dir"
    done
    printf '\n  }\n}\n'
  } >"$STAGE/package-manifest.json"
  if [[ -n "${ENGINE_BUILTINS_DIGEST:-}" ]]; then
    command -v python3 >/dev/null 2>&1 ||
      { echo "python3 is required to verify staged built-in plugins digest against $ENGINE_BIN" >&2; exit 1; }
    STAGED_BUILTINS_DIGEST="$(python3 - "$STAGE/package-manifest.json" <<'PY'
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
      echo "built-in plugins digest mismatch: $ENGINE_BIN embeds $ENGINE_BUILTINS_DIGEST, but staged package-manifest.json hashes to $STAGED_BUILTINS_DIGEST" >&2
      echo "Supply a ZGX_ENGINE built with the same apps/zgx/plugins-builtin and apps/zgx/plugins-sdk, or rebuild zeron-engine from this checkout." >&2
      exit 1
    fi
  fi
  cp "$ROOT/apps/zgx/fonts/"*-OFL.txt "$STAGE/licenses/fonts/"
  rm -rf "$OUT_DIR/.stable"
fi

cat >"$STAGE/install.sh" <<'INSTALL'
#!/usr/bin/env bash
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
VERSION="__VERSION__"
APP_ROOT="$HOME/.zeron/app"
case "$VERSION" in
  *-beta.*) DEST="$APP_ROOT/beta-$VERSION" ;;
  *) DEST="$APP_ROOT/$VERSION" ;;
esac
mkdir -p "$APP_ROOT"
HERE_REAL="$(cd "$HERE" && pwd -P)"
DEST_REAL=""
if [ -e "$DEST" ]; then
  DEST_REAL="$(cd "$DEST" && pwd -P 2>/dev/null || true)"
fi
if [ "$HERE_REAL" != "$DEST_REAL" ]; then
  STAGE="$(mktemp -d "$APP_ROOT/.install-$VERSION-XXXXXX")"
  cleanup_stage() { rm -rf "$STAGE"; }
  trap cleanup_stage EXIT
  cp -R "$HERE/." "$STAGE/"
  if ! "$STAGE/zeron" --version >/dev/null; then
    echo "Zeron could not start; see the loader error above. Install the missing runtime libraries (including ALSA, libasound.so.2), then retry." >&2
    exit 1
  fi
  BACKUP=""
  if [ -e "$DEST" ] || [ -L "$DEST" ]; then
    BACKUP="$(mktemp -d "$APP_ROOT/.old-$VERSION-XXXXXX")"
    mv "$DEST" "$BACKUP/prev"
  fi
  if ! mv "$STAGE" "$DEST"; then
    if [ -n "$BACKUP" ] && [ -e "$BACKUP/prev" ] && [ ! -e "$DEST" ]; then
      mv "$BACKUP/prev" "$DEST" || true
    fi
    if [ -n "$BACKUP" ]; then
      rm -rf "$BACKUP"
    fi
    exit 1
  fi
  trap - EXIT
  if [ -n "$BACKUP" ]; then
    rm -rf "$BACKUP"
  fi
elif ! "$DEST/zeron" --version >/dev/null; then
  echo "Zeron could not start; see the loader error above. Install the missing runtime libraries (including ALSA, libasound.so.2), then retry." >&2
  exit 1
fi
ln -sfn "$DEST" "$APP_ROOT/current"
mkdir -p "$HOME/.local/bin"
ln -sfn "$APP_ROOT/current/zeron" "$HOME/.local/bin/zeron"

install_desktop_entry() {
  src="$1"
  app="$2"
  [ -f "$src/zeron.desktop" ] && [ -f "$src/zeron.png" ] || return 1
  case "${XDG_DATA_HOME:-}" in
    /*) data_home="$XDG_DATA_HOME" ;;
    *) data_home="$HOME/.local/share" ;;
  esac
  apps_dir="$data_home/applications"
  icon_dir="$data_home/icons/hicolor/1024x1024/apps"
  bin="$app/current/zeron"
  icon="$app/current/zeron.png"
  case "$bin" in
    *[!A-Za-z0-9_./-]*)
      exec_bin="\"$(printf '%s' "$bin" | sed -e 's/\\/\\\\\\\\/g' -e 's/["`$]/\\\\&/g' -e 's/%/%%/g')\""
      ;;
    *) exec_bin="$bin" ;;
  esac
  try_bin="$(printf '%s' "$bin" | sed 's/\\/\\\\/g')"
  icon_val="$(printf '%s' "$icon" | sed 's/\\/\\\\/g')"

  mkdir -p "$apps_dir" "$icon_dir" || return 1
  entry_tmp="$apps_dir/.zeron.desktop.$$"
  while IFS= read -r line || [ -n "$line" ]; do
    case "$line" in
      Exec=*) printf 'Exec=%s %%u\n' "$exec_bin" ;;
      TryExec=*) printf 'TryExec=%s\n' "$try_bin" ;;
      Icon=*) printf 'Icon=%s\n' "$icon_val" ;;
      *) printf '%s\n' "$line" ;;
    esac
  done <"$src/zeron.desktop" >"$entry_tmp" || { rm -f "$entry_tmp"; return 1; }
  mv -f "$entry_tmp" "$apps_dir/zeron.desktop" || { rm -f "$entry_tmp"; return 1; }
  cp "$src/zeron.png" "$icon_dir/.zeron.png.$$" \
    && mv -f "$icon_dir/.zeron.png.$$" "$icon_dir/zeron.png" || return 1

  command -v update-desktop-database >/dev/null 2>&1 \
    && update-desktop-database "$apps_dir" >/dev/null 2>&1 || true
  [ -f "$data_home/icons/hicolor/icon-theme.cache" ] \
    && command -v gtk-update-icon-cache >/dev/null 2>&1 \
    && gtk-update-icon-cache -q -t -f "$data_home/icons/hicolor" >/dev/null 2>&1 || true
  return 0
}
install_desktop_entry "$HERE" "$APP_ROOT" \
  || echo "warn: could not install the desktop entry — Zeron won't appear in application launchers"

echo "Installed Zeron $VERSION. It updates itself from now on."
case ":$PATH:" in
  *":$HOME/.local/bin:"*) ;;
  *) echo "Add ~/.local/bin to your PATH to run \`zeron\` from a terminal." ;;
esac
INSTALL
sed -i "s/__VERSION__/$VERSION/" "$STAGE/install.sh"
chmod 755 "$STAGE/install.sh"

tar -czf "$TARBALL" -C "$OUT_DIR" "$(basename "$STAGE")"
rm -rf "$STAGE"
echo "packaged: $TARBALL"
tar -tzf "$TARBALL"
