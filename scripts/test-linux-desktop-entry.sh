#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
VERSION=9.9.9
fail() { echo "FAIL: $*" >&2; exit 1; }

PKG="zeron-$VERSION-linux-x86_64"
mkdir -p "$WORK/site/releases" "$WORK/pkg/$PKG/ui/ds" "$WORK/shim"
printf '#!/bin/sh\nexit 0\n' >"$WORK/pkg/$PKG/zeron"
chmod 755 "$WORK/pkg/$PKG/zeron"
cp "$ROOT/dist/zeron.desktop" "$WORK/pkg/$PKG/zeron.desktop"
printf 'not-really-a-png' >"$WORK/pkg/$PKG/zeron.png"
printf 'return "ok"\n' >"$WORK/pkg/$PKG/ui/ds/transcript.luau"
printf '{"version":"%s","os":"linux","ui":["ds/transcript.luau"]}\n' "$VERSION" >"$WORK/pkg/$PKG/package-manifest.json"
echo "$VERSION" >"$WORK/site/releases/latest.txt"
tar -czf "$WORK/site/releases/$PKG.tar.gz" -C "$WORK/pkg" "$PKG"
printf '#!/bin/sh\ncase "$1" in -s) echo Linux ;; -m) echo x86_64 ;; *) exec /usr/bin/uname "$@" ;; esac\n' >"$WORK/shim/uname"
chmod 755 "$WORK/shim/uname"

sed -n "/<<'INSTALL'/,/^INSTALL\$/p" "$ROOT/scripts/package-linux.sh" | sed '1d;$d' \
  | sed "s/__VERSION__/$VERSION/" >"$WORK/pkg/$PKG/install.sh"
chmod 755 "$WORK/pkg/$PKG/install.sh"

fn_body() { sed -n '/^install_desktop_entry() {$/,/^}$/p' "$1"; }
[ -n "$(fn_body "$ROOT/edge/src/install.sh")" ] || fail "install_desktop_entry not found"
[ "$(fn_body "$ROOT/edge/src/install.sh")" = "$(fn_body "$ROOT/scripts/package-linux.sh")" ] \
  || fail "install_desktop_entry differs between edge/src/install.sh and scripts/package-linux.sh"

mkdir -p "$WORK/tmp"
run_curl() {
  local home="$1"; shift
  env -i HOME="$home" USER=tester PATH="$WORK/shim:/usr/bin:/bin" TMPDIR="$WORK/tmp" "$@" \
    ZERON_BASE_URL="file://$WORK/site" sh "$ROOT/edge/src/install.sh" >"$WORK/out.log" 2>&1 \
    || { cat "$WORK/out.log" >&2; fail "curl installer exited non-zero"; }
  [ -z "$(ls -A "$WORK/tmp")" ] || fail "curl installer left files in TMPDIR: $(ls -A "$WORK/tmp")"
}
run_tarball() {
  local home="$1"; shift
  env -i HOME="$home" USER=tester PATH="/usr/bin:/bin" TMPDIR="$WORK/tmp" "$@" \
    bash "$WORK/pkg/$PKG/install.sh" >"$WORK/out.log" 2>&1 \
    || { cat "$WORK/out.log" >&2; fail "tarball installer exited non-zero"; }
  [ -z "$(ls -A "$WORK/tmp")" ] || fail "tarball installer left files in TMPDIR: $(ls -A "$WORK/tmp")"
}

check() {
  local home="$1" data="$2" entry="$2/applications/zeron.desktop"
  [ -f "$entry" ] || fail "missing $entry"
  [ -f "$data/icons/hicolor/1024x1024/apps/zeron.png" ] || fail "missing hicolor icon"
  grep -qxF "TryExec=$home/.zeron/app/current/zeron" "$entry" || fail "TryExec: $(grep '^TryExec' "$entry")"
  grep -qxF "Icon=$home/.zeron/app/current/zeron.png" "$entry" || fail "Icon: $(grep '^Icon' "$entry")"
  grep -qxF "StartupWMClass=zeron" "$entry" || fail "StartupWMClass changed"
  [ "$(grep -c '^\[Desktop Entry\]' "$entry")" = 1 ] || fail "duplicated entry"
  [ "$(grep -c '^Exec=' "$entry")" = 1 ] || fail "Exec lines"
  [ -z "$(find "$data" -name '.zeron*')" ] || fail "temp files left behind"
  [ ! -e "$data/icons/hicolor/icon-theme.cache" ] || fail "created a hicolor icon cache"
  if command -v desktop-file-validate >/dev/null 2>&1; then
    desktop-file-validate "$entry" || fail "desktop-file-validate"
  fi
}

for installer in curl tarball; do
  run() { "run_$installer" "$@"; }

  home="$WORK/$installer-a/home"; mkdir -p "$home"
  run "$home"
  check "$home" "$home/.local/share"
  grep -qxF "Exec=$home/.zeron/app/current/zeron %u" "$home/.local/share/applications/zeron.desktop" \
    || fail "$installer: Exec line"
  before="$(cat "$home/.local/share/applications/zeron.desktop")"
  # Remove a listed UI module while keeping the zeron binary executable, then
  # rerun the same-version installer and confirm the missing module is restored.
  [ -f "$home/.zeron/app/$VERSION/ui/ds/transcript.luau" ] \
    || fail "$installer: initial install missing ui/ds/transcript.luau"
  rm -f "$home/.zeron/app/$VERSION/ui/ds/transcript.luau"
  [ -x "$home/.zeron/app/$VERSION/zeron" ] \
    || fail "$installer: zeron executable missing before repair test"
  run "$home"
  check "$home" "$home/.local/share"
  [ -f "$home/.zeron/app/$VERSION/ui/ds/transcript.luau" ] \
    || fail "$installer: same-version reinstall did not restore removed ui/ds/transcript.luau"
  grep -qxF 'return "ok"' "$home/.zeron/app/$VERSION/ui/ds/transcript.luau" \
    || fail "$installer: restored ui/ds/transcript.luau had unexpected contents"
  [ -z "$(find "$home/.zeron/app" -maxdepth 1 -name '.*')" ] \
    || fail "$installer: left hidden staging/backup dirs in $home/.zeron/app"
  [ "$before" = "$(cat "$home/.local/share/applications/zeron.desktop")" ] || fail "$installer: re-run changed the entry"

  home="$WORK/$installer-b/home"; mkdir -p "$home"
  run "$home" XDG_DATA_HOME="$WORK/$installer-b/xdg"
  check "$home" "$WORK/$installer-b/xdg"
  [ ! -e "$home/.local/share/applications" ] || fail "$installer: wrote outside XDG_DATA_HOME"
  home="$WORK/$installer-c/home"; mkdir -p "$home"
  run "$home" XDG_DATA_HOME=relative/dir
  check "$home" "$home/.local/share"

  home="$WORK/$installer-d/h o\$me\"x%y"; mkdir -p "$home"
  run "$home"
  check "$home" "$home/.local/share"
  want="Exec=\"$WORK/$installer-d/"'h o\\$me\\"x%%y'"/.zeron/app/current/zeron\" %u"
  grep -qxF "$want" "$home/.local/share/applications/zeron.desktop" \
    || fail "$installer: Exec quoting: $(grep '^Exec=' "$home/.local/share/applications/zeron.desktop")"
  echo "ok: $installer installer"
done
