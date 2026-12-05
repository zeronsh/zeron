#!/usr/bin/env bash
set -uo pipefail
dir=${APT_DEB_DIR:-$HOME/apt-debs}
mkdir -p "$dir/partial"
export DEBIAN_FRONTEND=noninteractive
ts() { while IFS= read -r l; do printf '[%(%T)T] %s\n' -1 "$l"; done; }
log() { printf '[%(%T)T] apt-install: %s\n' -1 "$*"; }

printf '%s\n' force-unsafe-io 'path-exclude=/usr/share/doc/*' 'path-exclude=/usr/share/man/*' \
  'path-exclude=/usr/share/locale/*' 'path-exclude=/usr/share/info/*' | sudo tee /etc/dpkg/dpkg.cfg.d/90ci >/dev/null
sudo rm -f /var/lib/man-db/auto-update

APT=(-y -o Acquire::Retries=3 -o Acquire::http::Timeout=15 -o Acquire::Languages=none
     -o "Dir::Cache::archives=$dir" -o APT::Sandbox::User=root -o DPkg::Lock::Timeout=120)
[ "${APT_RECOMMENDS:-0}" = 1 ] || APT+=(--no-install-recommends)

log "cached debs: $(ls "$dir"/*.deb 2>/dev/null | wc -l)"
log "update"
sudo timeout 120 apt-get update -qq -o Acquire::Retries=3 -o Acquire::http::Timeout=15 \
  -o Dir::Etc::sourcelist="sources.list.d/ubuntu.sources" -o Dir::Etc::sourceparts="-" 2>&1 | ts

debs() { ls "$dir"/*.deb 2>/dev/null | wc -l; }
ok=0
stalled=0
for attempt in $(seq 1 12); do
  before=$(debs)
  log "download attempt $attempt ($before debs so far)"
  sudo timeout 150 apt-get install "${APT[@]}" --download-only "$@" 2>&1 | ts
  if [ "${PIPESTATUS[0]}" = 0 ]; then ok=1; break; fi
  if [ "$(debs)" -gt "$before" ]; then stalled=0; else stalled=$((stalled + 1)); fi
  [ "$stalled" -ge 4 ] && break
done
[ "$ok" = 1 ] || { log "download failed"; exit 1; }
log "install"
sudo apt-get install "${APT[@]}" -qq "$@" 2>&1 | ts
rc=${PIPESTATUS[0]}
log "done rc=$rc"
exit "$rc"
