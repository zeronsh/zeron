#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
VERSION=9.9.9
fail() { echo "FAIL: $*" >&2; exit 1; }

PKG="zeron-$VERSION-linux-x86_64"
mkdir -p "$WORK/site/releases" "$WORK/pkg/$PKG/ui/ds" "$WORK/shim"
cat >"$WORK/pkg/$PKG/zeron" <<'SHIM'
#!/bin/sh
dir="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
case "${1:-}" in
  --version) echo "zeron 9.9.9"; exit 0 ;;
  --verify-package)
    [ -f "$dir/package-manifest.json" ] && [ -f "$dir/ui/ds/transcript.luau" ] && exit 0
    echo "missing packaged UI file" >&2
    exit 1
    ;;
  *) exit 0 ;;
esac
SHIM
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

# Damaged desktop package: passes --version, fails --verify-package (missing UI module).
mkdir -p "$WORK/bad-site/releases" "$WORK/bad-pkg"
cp -R "$WORK/pkg/$PKG" "$WORK/bad-pkg/$PKG"
rm -f "$WORK/bad-pkg/$PKG/ui/ds/transcript.luau"
echo "$VERSION" >"$WORK/bad-site/releases/latest.txt"
tar -czf "$WORK/bad-site/releases/$PKG.tar.gz" -C "$WORK/bad-pkg" "$PKG"

# Legacy CLI-only package: no desktop markers, rejects unknown flags such as --verify-package.
mkdir -p "$WORK/legacy-site/releases" "$WORK/legacy-pkg/$PKG"
cat >"$WORK/legacy-pkg/$PKG/zeron" <<'SHIM'
#!/bin/sh
case "${1:-}" in
  --version) echo "zeron 9.9.9"; exit 0 ;;
  *) echo "unexpected argument $1" >&2; exit 2 ;;
esac
SHIM
chmod 755 "$WORK/legacy-pkg/$PKG/zeron"
cp "$ROOT/dist/zeron.desktop" "$WORK/legacy-pkg/$PKG/zeron.desktop"
printf 'not-really-a-png' >"$WORK/legacy-pkg/$PKG/zeron.png"
cp "$WORK/pkg/$PKG/install.sh" "$WORK/legacy-pkg/$PKG/install.sh"
echo "$VERSION" >"$WORK/legacy-site/releases/latest.txt"
tar -czf "$WORK/legacy-site/releases/$PKG.tar.gz" -C "$WORK/legacy-pkg" "$PKG"

fn_body() { sed -n '/^install_desktop_entry() {$/,/^}$/p' "$1"; }
[ -n "$(fn_body "$ROOT/edge/src/install.sh")" ] || fail "install_desktop_entry not found"
[ "$(fn_body "$ROOT/edge/src/install.sh")" = "$(fn_body "$ROOT/scripts/package-linux.sh")" ] \
  || fail "install_desktop_entry differs between edge/src/install.sh and scripts/package-linux.sh"

mkdir -p "$WORK/tmp"
run_curl() {
  local home="$1"; shift
  env -i HOME="$home" USER=tester PATH="$WORK/shim:/usr/bin:/bin" TMPDIR="$WORK/tmp" \
    ZERON_BASE_URL="file://$WORK/site" "$@" \
    sh "$ROOT/edge/src/install.sh" >"$WORK/out.log" 2>&1 \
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
run_curl_from() {
  local site="$1" home="$2"; shift 2
  env -i HOME="$home" USER=tester PATH="$WORK/shim:/usr/bin:/bin" TMPDIR="$WORK/tmp" \
    ZERON_BASE_URL="file://$site" "$@" \
    sh "$ROOT/edge/src/install.sh"
}
run_tarball_from() {
  local pkg_dir="$1" home="$2"; shift 2
  env -i HOME="$home" USER=tester PATH="/usr/bin:/bin" TMPDIR="$WORK/tmp" "$@" \
    bash "$pkg_dir/install.sh"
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

check_clean_app_root() {
  local home="$1" label="$2"
  [ -L "$home/.zeron/app/current" ] || fail "$label: current is not a symlink"
  [ "$(basename "$(readlink "$home/.zeron/app/current")")" = "$VERSION" ] \
    || fail "$label: current target basename is not $VERSION ($(readlink "$home/.zeron/app/current"))"
  [ "$(readlink "$home/.local/bin/zeron")" = "$home/.zeron/app/current/zeron" ] \
    || fail "$label: ~/.local/bin/zeron does not point to current/zeron"
  local gen_count
  gen_count="$(find "$home/.zeron/app/.releases" -mindepth 1 -maxdepth 1 -type d | wc -l | tr -d '[:space:]')"
  [ "$gen_count" = "1" ] || fail "$label: expected 1 generation in .releases, got $gen_count"
  [ -z "$(find "$home/.zeron/app" -maxdepth 1 -name '.*' ! -name '.releases')" ] \
    || fail "$label: left hidden temp dirs/files in $home/.zeron/app"
  [ -z "$(find "$home/.zeron/app/current" -maxdepth 1 -name '.install-*' -o -name '*.gen-*')" ] \
    || fail "$label: found nested staging dir inside active generation"
}

for installer in curl tarball; do
  run() { "run_$installer" "$@"; }

  home="$WORK/$installer-a/home"; mkdir -p "$home"
  run "$home"
  check "$home" "$home/.local/share"
  check_clean_app_root "$home" "$installer-initial"
  grep -qxF "Exec=$home/.zeron/app/current/zeron %u" "$home/.local/share/applications/zeron.desktop" \
    || fail "$installer: Exec line"
  before="$(cat "$home/.local/share/applications/zeron.desktop")"

  # 1. Remove a listed UI module while keeping the zeron binary executable, then
  #    rerun the same-version installer and confirm the missing module is restored.
  [ -f "$home/.zeron/app/current/ui/ds/transcript.luau" ] \
    || fail "$installer: initial install missing ui/ds/transcript.luau"
  rm -f "$home/.zeron/app/current/ui/ds/transcript.luau"
  [ -x "$home/.zeron/app/current/zeron" ] \
    || fail "$installer: zeron executable missing before repair test"
  run "$home"
  check "$home" "$home/.local/share"
  check_clean_app_root "$home" "$installer-repair"
  [ -f "$home/.zeron/app/current/ui/ds/transcript.luau" ] \
    || fail "$installer: same-version reinstall did not restore removed ui/ds/transcript.luau"
  grep -qxF 'return "ok"' "$home/.zeron/app/current/ui/ds/transcript.luau" \
    || fail "$installer: restored ui/ds/transcript.luau had unexpected contents"
  [ "$before" = "$(cat "$home/.local/share/applications/zeron.desktop")" ] || fail "$installer: re-run changed the entry"

  # 2. Staged damaged desktop package (passes --version, fails --verify-package)
  #    must be rejected BEFORE modifying the healthy installation.
  healthy_target="$(readlink "$home/.zeron/app/current")"
  if [ "$installer" = "curl" ]; then
    if run_curl_from "$WORK/bad-site" "$home" >"$WORK/bad.log" 2>&1; then
      fail "$installer: damaged staged desktop package unexpectedly succeeded"
    fi
  else
    if run_tarball_from "$WORK/bad-pkg/$PKG" "$home" >"$WORK/bad.log" 2>&1; then
      fail "$installer: damaged staged desktop package unexpectedly succeeded"
    fi
  fi
  [ "$(readlink "$home/.zeron/app/current")" = "$healthy_target" ] \
    || fail "$installer: damaged staged package altered current symlink"
  [ -f "$home/.zeron/app/current/ui/ds/transcript.luau" ] \
    || fail "$installer: damaged staged package damaged existing ui/ds/transcript.luau"
  check_clean_app_root "$home" "$installer-after-bad-stage"

  # 3. Concurrent overlapping same-version installers must serialize cleanly,
  #    never drop the live current/zeron path, and never nest generations.
  stop_probe="$WORK/$installer-stop-probe"
  probe_fail="$WORK/$installer-probe-fail"
  rm -f "$stop_probe" "$probe_fail"
  (
    while [ ! -f "$stop_probe" ]; do
      if [ ! -x "$home/.zeron/app/current/zeron" ] || [ ! -f "$home/.zeron/app/current/ui/ds/transcript.luau" ]; then
        echo "missing live path during reinstall" >"$probe_fail"
        exit 1
      fi
    done
  ) &
  probe_pid=$!
  if [ "$installer" = "curl" ]; then
    run_curl_from "$WORK/site" "$home" >"$WORK/conc1.log" 2>&1 &
    p1=$!
    run_curl_from "$WORK/site" "$home" >"$WORK/conc2.log" 2>&1 &
    p2=$!
  else
    run_tarball_from "$WORK/pkg/$PKG" "$home" >"$WORK/conc1.log" 2>&1 &
    p1=$!
    run_tarball_from "$WORK/pkg/$PKG" "$home" >"$WORK/conc2.log" 2>&1 &
    p2=$!
  fi
  wait "$p1" || { cat "$WORK/conc1.log" >&2; touch "$stop_probe"; wait "$probe_pid" || true; fail "$installer: concurrent installer 1 failed"; }
  wait "$p2" || { cat "$WORK/conc2.log" >&2; touch "$stop_probe"; wait "$probe_pid" || true; fail "$installer: concurrent installer 2 failed"; }
  touch "$stop_probe"
  wait "$probe_pid" || true
  [ ! -f "$probe_fail" ] || fail "$installer: live current path disappeared during same-version reinstall"
  check_clean_app_root "$home" "$installer-concurrent"

  # 4. Legacy $app_root/$VERSION damaged install is replaced cleanly via atomic current switch.
  home_leg="$WORK/$installer-legacy-migrate/home"
  mkdir -p "$home_leg/.zeron/app/$VERSION"
  cp -R "$WORK/bad-pkg/$PKG/." "$home_leg/.zeron/app/$VERSION/"
  ln -s "$home_leg/.zeron/app/$VERSION" "$home_leg/.zeron/app/current"
  run "$home_leg"
  check "$home_leg" "$home_leg/.local/share"
  check_clean_app_root "$home_leg" "$installer-legacy-migrate"
  [ -f "$home_leg/.zeron/app/current/ui/ds/transcript.luau" ] \
    || fail "$installer: legacy migration did not repair ui/ds/transcript.luau"
  [ ! -e "$home_leg/.zeron/app/$VERSION" ] \
    || fail "$installer: legacy $VERSION directory was not cleaned up after atomic switch"

  # 5. Publication failure when ~/.local/bin/zeron cannot be updated leaves previous generation intact.
  home_fail="$WORK/$installer-bin-fail/home"; mkdir -p "$home_fail"
  run "$home_fail"
  prev_target="$(readlink "$home_fail/.zeron/app/current")"
  rm -f "$home_fail/.local/bin/zeron"
  mkdir -p "$home_fail/.local/bin/zeron"
  if [ "$installer" = "curl" ]; then
    if run_curl_from "$WORK/site" "$home_fail" >"$WORK/binfail.log" 2>&1; then
      fail "$installer: expected failure when ~/.local/bin/zeron is a directory"
    fi
  else
    if run_tarball_from "$WORK/pkg/$PKG" "$home_fail" >"$WORK/binfail.log" 2>&1; then
      fail "$installer: expected failure when ~/.local/bin/zeron is a directory"
    fi
  fi
  [ -d "$prev_target" ] && [ -f "$prev_target/ui/ds/transcript.luau" ] \
    || fail "$installer: failed publication deleted previous generation $prev_target"
  [ -f "$home_fail/.zeron/app/current/ui/ds/transcript.luau" ] \
    || fail "$installer: current symlink broken after ~/.local/bin/zeron failure"

  # 5b. Non-symlink $app_root/current is refused cleanly without removing it or leaving staged dirs.
  home_curdir="$WORK/$installer-curdir/home"
  mkdir -p "$home_curdir/.zeron/app/current"
  printf 'keep\n' >"$home_curdir/.zeron/app/current/sentinel"
  if [ "$installer" = "curl" ]; then
    if run_curl_from "$WORK/site" "$home_curdir" >"$WORK/curdir.log" 2>&1; then
      fail "$installer: expected failure when current is a real directory"
    fi
  else
    if run_tarball_from "$WORK/pkg/$PKG" "$home_curdir" >"$WORK/curdir.log" 2>&1; then
      fail "$installer: expected failure when current is a real directory"
    fi
  fi
  [ -f "$home_curdir/.zeron/app/current/sentinel" ] \
    || fail "$installer: non-symlink current directory was modified"
  [ -z "$(find "$home_curdir/.zeron/app/.releases" -mindepth 1 -maxdepth 1 2>/dev/null)" ] \
    || fail "$installer: left staged generation behind after current refusal"

  # 6. Legacy CLI-only package (no desktop markers) succeeds with --version only.
  home_cli="$WORK/$installer-cli/home"; mkdir -p "$home_cli"
  if [ "$installer" = "curl" ]; then
    run_curl_from "$WORK/legacy-site" "$home_cli" >"$WORK/cli.log" 2>&1 \
      || { cat "$WORK/cli.log" >&2; fail "$installer: legacy CLI-only package failed"; }
  else
    run_tarball_from "$WORK/legacy-pkg/$PKG" "$home_cli" >"$WORK/cli.log" 2>&1 \
      || { cat "$WORK/cli.log" >&2; fail "$installer: legacy CLI-only package failed"; }
  fi
  check_clean_app_root "$home_cli" "$installer-legacy-cli"

  if [ "$installer" = "tarball" ]; then
    # 7. Running install.sh directly from active current directory verifies in place.
    run_tarball_from "$home/.zeron/app/current" "$home" >"$WORK/inplace-ok.log" 2>&1 \
      || { cat "$WORK/inplace-ok.log" >&2; fail "tarball: in-place healthy install.sh failed"; }
    rm -f "$home/.zeron/app/current/ui/ds/transcript.luau"
    if run_tarball_from "$home/.zeron/app/current" "$home" >"$WORK/inplace-bad.log" 2>&1; then
      fail "tarball: in-place damaged install.sh unexpectedly succeeded"
    fi
  fi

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
