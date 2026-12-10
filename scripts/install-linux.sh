#!/bin/sh
set -eu

BASE="${ZERON_BASE_URL:?set ZERON_BASE_URL to the release server base URL}"

os="$(uname -s)"
arch="$(uname -m)"
case "$os" in
  Linux) plat=linux ;;
  Darwin)
    echo "zeron install: on macOS, download the desktop app instead:" >&2
    echo "  $BASE/releases/latest.txt → $BASE/releases/zeron-<version>-macos-arm64.dmg" >&2
    exit 1
    ;;
  *)
    echo "zeron install: unsupported OS '$os' — only Linux for now." >&2
    exit 1
    ;;
esac
case "$arch" in
  x86_64 | amd64) arch=x86_64 ;;
  aarch64 | arm64) arch=aarch64 ;;
  *)
    echo "zeron install: unsupported architecture '$arch'." >&2
    exit 1
    ;;
esac

ver="$(curl -fsSL "$BASE/releases/latest.txt" | tr -d '[:space:]')"
case "$ver" in
  "" | -* | .* | *[!A-Za-z0-9._+-]*)
    echo "zeron install: could not resolve valid latest version '$ver'" >&2
    exit 1
    ;;
esac
dir_name="$ver"
file="zeron-$ver-$plat-$arch.tar.gz"
data_root="$HOME/.zeron"
app_root="$data_root/app"
releases_root="$app_root/.releases"

tmp=""
gen_root=""
cur_tmp=""
bin_tmp=""
eng_out=""
publishing=0
published=0
cleanup() {
  trap '' INT TERM HUP
  [ -n "$tmp" ] && rm -rf "$tmp" || true
  [ -n "$cur_tmp" ] && rm -f "$cur_tmp" || true
  [ -n "$bin_tmp" ] && rm -f "$bin_tmp" || true
  [ -n "$eng_out" ] && rm -f "$eng_out" || true
  if [ "$published" -eq 0 ] && [ -n "$gen_root" ]; then
    cur_now=""
    cur_now_real=""
    gen_now="$gen_root/$dir_name"
    gen_now_real=""
    [ -L "$app_root/current" ] && cur_now="$(readlink "$app_root/current" 2>/dev/null || true)"
    [ -e "$app_root/current" ] && cur_now_real="$(cd "$app_root/current" && pwd -P 2>/dev/null || true)"
    [ -d "$gen_now" ] && gen_now_real="$(cd "$gen_now" && pwd -P 2>/dev/null || true)"
    if [ "$cur_now" = "$gen_now" ] \
      || { [ -n "$cur_now_real" ] && [ "$cur_now_real" = "$gen_now_real" ]; }; then
      :
    elif [ "$publishing" -eq 1 ] && { [ -e "$app_root/current" ] || [ -L "$app_root/current" ]; } \
      && [ -z "$cur_now" ] && [ -z "$cur_now_real" ]; then
      :
    else
      rm -rf "$gen_root" || true
    fi
  fi
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
trap 'exit 129' HUP

dir_in_use() {
  d_check="$1"
  [ -n "$d_check" ] || return 1
  d_real="$(cd "$d_check" && pwd -P 2>/dev/null || true)"
  [ -n "$d_real" ] || return 1
  [ -d /proc ] && [ -L /proc/self/exe ] && [ -n "$(readlink /proc/self/exe 2>/dev/null || true)" ] || return 0
  for exe_link in /proc/[0-9]*/exe; do
    [ -L "$exe_link" ] || continue
    exe_path="$(readlink "$exe_link" 2>/dev/null || true)"
    exe_path="${exe_path% (deleted)}"
    case "$exe_path" in
      "$d_real" | "$d_real"/*) return 0 ;;
    esac
  done
  return 1
}

verify_staged_release() {
  v_target="$1"
  if ! "$v_target/zeron" --version </dev/null >/dev/null; then
    echo "zeron install: the downloaded executable could not start; see the loader error above." >&2
    echo "Install the missing runtime libraries (including ALSA, libasound.so.2), then rerun this installer." >&2
    return 1
  fi
  if [ -f "$v_target/package-manifest.json" ] || [ -f "$v_target/zgx-package" ] \
    || LC_ALL=C grep -aq -- "--verify-package" "$v_target/zeron" 2>/dev/null; then
    if ! "$v_target/zeron" --verify-package </dev/null >/dev/null; then
      echo "zeron install: the staged desktop package is incomplete or damaged; existing installation was not modified." >&2
      return 1
    fi
  elif [ -d "$v_target/ui" ] || [ -d "$v_target/plugins-builtin" ]; then
    if [ ! -d "$v_target/ui" ] || [ ! -f "$v_target/ui/intro.luau" ] \
      || [ ! -d "$v_target/plugins-builtin" ] \
      || [ ! -f "$v_target/zeron-engine" ] || [ -L "$v_target/zeron-engine" ] \
      || [ ! -x "$v_target/zeron-engine" ] || [ ! -s "$v_target/zeron-engine" ]; then
      echo "zeron install: the staged desktop package is incomplete or damaged; existing installation was not modified." >&2
      return 1
    fi
    eng_out="$(mktemp)"
    if command -v timeout >/dev/null 2>&1; then
      timeout -s KILL 10 "$v_target/zeron-engine" --version </dev/null >"$eng_out" || {
        rm -f "$eng_out"
        eng_out=""
        echo "zeron install: the staged desktop engine helper could not start; existing installation was not modified." >&2
        return 1
      }
    else
      "$v_target/zeron-engine" --version </dev/null >"$eng_out" || {
        rm -f "$eng_out"
        eng_out=""
        echo "zeron install: the staged desktop engine helper could not start; existing installation was not modified." >&2
        return 1
      }
    fi
    v_eng_ver="$(head -n 2 "$eng_out" 2>/dev/null || true)"
    rm -f "$eng_out"
    eng_out=""
    v_eng_num="${v_eng_ver#zeron-engine }"
    case "$v_eng_ver" in
      "zeron-engine "[0-9]*)
        case "$v_eng_num" in
          *[!A-Za-z0-9._+-]*)
            echo "zeron install: the staged desktop engine helper reported an invalid version; existing installation was not modified." >&2
            return 1
            ;;
        esac
        ;;
      *)
        echo "zeron install: the staged desktop engine helper reported an invalid version; existing installation was not modified." >&2
        return 1
        ;;
    esac
  fi
  return 0
}

if ! command -v flock >/dev/null 2>&1; then
  echo "zeron install: 'flock' (from util-linux) is required to install safely." >&2
  exit 1
fi

tmp="$(mktemp -d)"
echo "downloading zeron $ver ($plat-$arch)…"
curl -fSL --progress-bar "$BASE/releases/$file" -o "$tmp/$file"

mkdir -p "$app_root" "$releases_root"
exec 9>"$data_root/.install.lock"
flock 9

if [ -e "$app_root/current" ] && [ ! -L "$app_root/current" ]; then
  echo "zeron install: $app_root/current exists and is not a symlink; refusing to overwrite it." >&2
  exit 1
fi

gen_root="$(mktemp -d "$releases_root/$dir_name.gen-XXXXXX")"
gen_dest="$gen_root/$dir_name"
mkdir -p "$gen_dest"
tar -xzf "$tmp/$file" -C "$gen_dest" --strip-components=1

verify_staged_release "$gen_dest" || exit 1

cur_tmp="$app_root/.current.$$"
rm -f "$cur_tmp"
ln -s "$gen_dest" "$cur_tmp"
publishing=1
if ! mv -Tf "$cur_tmp" "$app_root/current"; then
  publishing=0
  echo "zeron install: could not update $app_root/current; existing installation was not modified." >&2
  exit 1
fi
cur_tmp=""
published=1
publishing=0

mkdir -p "$HOME/.local/bin"
bin_tmp="$HOME/.local/bin/.zeron.$$"
rm -f "$bin_tmp"
ln -s "$app_root/current/zeron" "$bin_tmp"
if ! mv -Tf "$bin_tmp" "$HOME/.local/bin/zeron"; then
  echo "zeron install: could not update $HOME/.local/bin/zeron; previous releases were left intact." >&2
  exit 1
fi
bin_tmp=""

cleanup_superseded_releases() {
  active_real="$(cd "$app_root/current" && pwd -P 2>/dev/null || true)"
  gen_real="$(cd "$gen_dest" && pwd -P)"
  [ "$active_real" = "$gen_real" ] || return 0
  for old_gen in "$releases_root/$dir_name.gen-"*; do
    [ -e "$old_gen" ] || [ -L "$old_gen" ] || continue
    [ "$old_gen" = "$gen_root" ] && continue
    old_real=""
    if [ -d "$old_gen/$dir_name" ]; then
      old_real="$(cd "$old_gen/$dir_name" && pwd -P 2>/dev/null || true)"
    fi
    [ -n "$active_real" ] && [ "$old_real" = "$active_real" ] && continue
    dir_in_use "$old_gen" && continue
    rm -rf "$old_gen" || echo "warn: could not remove superseded release at $old_gen" >&2
  done
  legacy_dest="$app_root/$dir_name"
  if [ -e "$legacy_dest" ] || [ -L "$legacy_dest" ]; then
    legacy_real=""
    if [ -d "$legacy_dest" ]; then
      legacy_real="$(cd "$legacy_dest" && pwd -P 2>/dev/null || true)"
    fi
    if [ -z "$legacy_real" ] || { [ "$legacy_real" != "$active_real" ] && ! dir_in_use "$legacy_dest"; }; then
      rm -rf "$legacy_dest" || echo "warn: could not remove superseded release at $legacy_dest" >&2
    fi
  fi
}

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
install_desktop_entry "$gen_dest" "$app_root" \
  || echo "warn: could not install the desktop entry — Zeron won't appear in application launchers"

service=manual
if command -v systemctl >/dev/null 2>&1 && [ -n "${XDG_RUNTIME_DIR:-}" ]; then
  mkdir -p "$HOME/.config/systemd/user"
  cat >"$HOME/.config/systemd/user/zeron.service" <<'UNIT'
[Unit]
Description=Zeron native headless engine
After=network-online.target
StartLimitIntervalSec=60
StartLimitBurst=5

[Service]
ExecStart=%h/.zeron/app/current/zeron headless
Restart=on-failure
RestartSec=5
EnvironmentFile=-%h/.zeron/env

[Install]
WantedBy=default.target
UNIT
  systemctl --user daemon-reload
  systemctl --user enable zeron
  systemctl --user restart zeron
  service=running
  loginctl enable-linger "$USER" 2>/dev/null \
    || sudo -n loginctl enable-linger "$USER" 2>/dev/null \
    || echo "warn: could not enable linger — the engine stops when you log out (run: sudo loginctl enable-linger $USER)"
else
  echo "warn: systemd user session not available — run the engine manually with: zeron headless"
fi

cleanup_superseded_releases

command -v claude >/dev/null 2>&1 || \
  echo "note: Claude Code CLI not found — install it with: curl -fsSL https://claude.ai/install.sh | bash"

case ":$PATH:" in
  *":$HOME/.local/bin:"*) path_hint="" ;;
  *) path_hint=' (add ~/.local/bin to your PATH)' ;;
esac

echo ""
echo "✓ zeron $ver installed$path_hint"
echo ""
case "$service" in
  running)
    echo "the engine is running with the new version (local-only unless sync is enabled)."
    echo "  systemctl --user status zeron    check the service"
    echo ""
    echo "optional sync (local sessions stay local):"
    echo "  systemctl --user stop zeron"
    echo "  zeron login"
    echo "  systemctl --user restart zeron"
    ;;
  manual)
    echo "next: run the local-only engine with \`zeron headless\`."
    echo "optional sync: run \`zeron login\` before starting the engine."
    ;;
esac
