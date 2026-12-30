#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
MODE="${MODE:-local}"
EDGE_PORT="${EDGE_PORT:-27699}"
GUI_PORT="${GUI_PORT:-27861}"
SESSION_PORT_BASE="${SESSION_PORT_BASE:-27900}"
RUN="$(date +%s)"
ORG_ID="org_clouddev"
if [[ "$MODE" == boat ]]; then
  STATE="${STATE:-/tmp/zeron-cloud-dev/boat}"
  USER_ID="${USER_ID:-user_cdboat}"
else
  STATE="${STATE:-/tmp/zeron-cloud-dev/$RUN}"
  USER_ID="user_cd$RUN"
fi
BEARER="$USER_ID@$ORG_ID"
EDGE="http://127.0.0.1:$EDGE_PORT"
WRANGLER_PATTERN="wrangler dev -c wrangler.jsonc -c vault/wrangler.jsonc --port $EDGE_PORT"

case "$MODE" in local | boat) ;; *) echo "MODE must be local or boat" >&2; exit 1 ;; esac
grep -q '^VAULT_KEK=' "$ROOT/edge/vault/.dev.vars" 2>/dev/null || {
  echo "edge/vault/.dev.vars needs VAULT_KEK (see edge/vault/README.md)" >&2
  exit 1
}
if [[ "$MODE" == boat ]]; then
  grep -q '^BOAT_API_KEY=' "$ROOT/edge/.dev.vars" 2>/dev/null || {
    echo "MODE=boat needs BOAT_API_KEY in edge/.dev.vars" >&2
    exit 1
  }
  VERSION="$(cat "$ROOT/target/package-dev/latest.txt" 2>/dev/null || true)"
  TARBALL="$ROOT/target/package-dev/zeron-$VERSION-linux-x86_64.tar.gz"
  [[ -n "$VERSION" && -f "$TARBALL" ]] || {
    echo "MODE=boat needs a Linux build: run scripts/build-linux-dev.sh" >&2
    exit 1
  }
  command -v cloudflared >/dev/null || { echo "MODE=boat needs cloudflared" >&2; exit 1; }
fi
for port in $EDGE_PORT $GUI_PORT; do
  if lsof -nP -iTCP:"$port" -sTCP:LISTEN >/dev/null 2>&1; then
    echo "port $port is in use" >&2
    exit 1
  fi
done
mkdir -p "$STATE/gui" "$STATE/projects" "$STATE/sessions" "$STATE/bin"

log() { printf '[cloud-dev %s] %s\n' "$(date +%H:%M:%S)" "$*"; }
session_ids() {
  curl -s "$EDGE/cloud/$ORG_ID/sessions" -H "Authorization: Bearer $BEARER" |
    python3 -c 'import sys,json; [print(s["chatId"]) for s in json.load(sys.stdin).get("sessions", [])]' 2>/dev/null || true
}
GUI_PID=""
TUNNEL_PID=""
cleanup() {
  log "stopping"
  if [[ "$MODE" == boat ]] && curl -sf "$EDGE/health" >/dev/null 2>&1; then
    log "deleting this account's Boat session machines"
    for chat in $(session_ids); do
      curl -s -X DELETE "$EDGE/cloud/$ORG_ID/sessions/$chat" -H "Authorization: Bearer $BEARER" >/dev/null || true
    done
    for _ in $(seq 1 60); do
      [[ -z "$(session_ids)" ]] && break
      sleep 3
    done
    log "session machines left: $(session_ids | wc -l | tr -d ' ')"
  fi
  for pidfile in "$STATE"/sessions/*/pid; do
    [[ -f "$pidfile" ]] && kill "$(cat "$pidfile")" 2>/dev/null || true
  done
  if [[ -n "$GUI_PID" ]]; then
    kill "$GUI_PID" 2>/dev/null || true
    for _ in 1 2 3 4 5; do kill -0 "$GUI_PID" 2>/dev/null || break; sleep 1; done
    kill -9 "$GUI_PID" 2>/dev/null || true
  fi
  [[ -n "$TUNNEL_PID" ]] && kill "$TUNNEL_PID" 2>/dev/null || true
  pkill -f "$WRANGLER_PATTERN" 2>/dev/null || true
}
trap cleanup EXIT
trap 'exit 0' INT TERM

log "building zeron"
(cd "$ROOT" && cargo build -q -p zeron --bin zeron) > "$STATE/build.log" 2>&1 || {
  tail -40 "$STATE/build.log"
  exit 1
}

PROVIDER=fake
SANDBOX_EDGE="$EDGE"
if [[ "$MODE" == boat ]]; then
  PROVIDER=boat
  log "release $VERSION into the local edge's release bucket"
  for file in "$ROOT/target/package-dev/latest.txt" "$TARBALL"; do
    (cd "$ROOT/edge" && npx wrangler r2 object put "comet-native-releases/$(basename "$file")" \
      --file "$file" --local -c wrangler.jsonc) >> "$STATE/r2.log" 2>&1 || { tail -20 "$STATE/r2.log"; exit 1; }
  done
  log "tunnel to :$EDGE_PORT"
  cloudflared tunnel --no-autoupdate --url "$EDGE" > "$STATE/tunnel.log" 2>&1 &
  TUNNEL_PID=$!
  for _ in $(seq 1 60); do
    SANDBOX_EDGE="$(grep -oE 'https://[a-z0-9-]+\.trycloudflare\.com' "$STATE/tunnel.log" | head -1 || true)"
    [[ -n "$SANDBOX_EDGE" ]] && break
    sleep 1
  done
  [[ -n "$SANDBOX_EDGE" ]] || { tail -20 "$STATE/tunnel.log"; exit 1; }
  log "sandboxes reach the edge at $SANDBOX_EDGE"
fi

local_vars=()
[[ "$MODE" == local ]] && local_vars=(--var "CLOUD_PROJECTS_ROOT:$STATE/projects")
(umask 077 && openssl rand -hex 24 > "$STATE/admin-token")
local_vars+=(--var "ADMIN_TOKEN:$(cat "$STATE/admin-token")" --var "CLOUD_STARTING_CREDITS:600")
log "edge + vault on :$EDGE_PORT ($PROVIDER sandboxes)"
(cd "$ROOT/edge" && npx wrangler dev -c wrangler.jsonc -c vault/wrangler.jsonc --port "$EDGE_PORT" \
  --ip 127.0.0.1 --local-upstream "127.0.0.1:$EDGE_PORT" --var AUTH_MODE:dev --var "SANDBOX_PROVIDER:$PROVIDER" --var "CLOUD_EDGE_URL:$SANDBOX_EDGE" \
  ${local_vars[@]+"${local_vars[@]}"} > "$STATE/wrangler.log" 2>&1 &)
for _ in $(seq 1 90); do curl -sf "$EDGE/health" >/dev/null && break; sleep 2; done
curl -sf "$EDGE/health" >/dev/null || { tail -30 "$STATE/wrangler.log"; exit 1; }
if [[ "$MODE" == boat ]]; then
  for _ in $(seq 1 90); do
    served="$(curl -sf "$SANDBOX_EDGE/releases/latest.txt" || true)"
    [[ "$served" == "$VERSION" ]] && break
    sleep 2
  done
  [[ "$served" == "$VERSION" ]] || { echo "the tunnel doesn't serve release $VERSION (got '$served')" >&2; exit 1; }
  log "the tunnel serves release $VERSION"
fi

log "Zeron window as $USER_ID (data: $STATE/gui)"
gui_env=(ZERON_DATA_DIR="$STATE/gui/data" ZERON_IPC_PORT="$GUI_PORT" ZERON_EDGE_URL="$EDGE"
  ZERON_EDGE_TOKEN="$BEARER" ZERON_ORG_ID="$ORG_ID" ZERON_DEVICE_NAME="Cloud dev"
  ZERON_OPEN_ROUTE="${OPEN_ROUTE:-settings/cloud}" ZERON_NO_LOGIN_SHELL=1 RUST_LOG="${GUI_RUST_LOG:-warn}"
  ZERON_EMBED_ENGINE=1)
(cd "$STATE/gui" && env "${gui_env[@]}" "$ROOT/target/debug/zeron" > "$STATE/gui/ui.log" 2>&1 &
  echo $! > "$STATE/gui/pid")
GUI_PID="$(cat "$STATE/gui/pid")"

if [[ "$MODE" == boat ]]; then
  log "ready — use the Zeron window; Ctrl-C to stop (deletes session machines)"
  last=""
  while kill -0 "$GUI_PID" 2>/dev/null; do
    now="$(curl -s "$EDGE/cloud/$ORG_ID/sessions" -H "Authorization: Bearer $BEARER" | python3 -c '
import sys, json
try:
    for s in json.load(sys.stdin).get("sessions", []):
        error = " (" + s["error"] + ")" if s.get("error") else ""
        print(s["chatId"][:8] + " " + s["state"] + error)
except Exception:
    pass' 2>/dev/null || true)"
    [[ "$now" != "$last" && -n "$now" ]] && log "sessions: $(tr '\n' ';' <<< "$now")"
    last="$now"
    sleep 5
  done
  log "the Zeron window closed"
  exit 0
fi

cat > "$STATE/bin/security" <<'SECURITY'
#!/bin/sh
case "$1" in find-generic-password | find-internet-password | delete-generic-password) exit 44 ;; esac
exit 1
SECURITY
chmod +x "$STATE/bin/security"

next_port="$SESSION_PORT_BASE"
alive() { [[ -f "$1/pid" ]] && kill -0 "$(cat "$1/pid")" 2>/dev/null; }

start_session() {
  local id="$1" dir="$STATE/sessions/$1"
  mkdir -p "$dir/home" "$dir/data"
  if [[ ! -f "$dir/port" ]]; then
    while lsof -nP -iTCP:"$next_port" -sTCP:LISTEN >/dev/null 2>&1; do next_port=$((next_port + 1)); done
    echo "$next_port" > "$dir/port"
    next_port=$((next_port + 1))
  fi
  local -a env_args=()
  while IFS= read -r line; do env_args+=("$line"); done < "$dir/env"
  (cd "$dir" && env -i PATH="$STATE/bin:$PATH" HOME="$dir/home" USER="$USER" GIT_CONFIG_NOSYSTEM=1 \
    ZERON_NO_LOGIN_SHELL=1 ZERON_DATA_DIR="$dir/data" \
    ZERON_IPC_PORT="$(cat "$dir/port")" RUST_LOG=info "${env_args[@]}" \
    "$ROOT/target/debug/zeron" headless >> "$dir/engine.log" 2>&1 & echo $! > "$dir/pid")
  log "session machine up: chat $(grep '^ZERON_CLOUD_CHAT=' "$dir/env" | cut -d= -f2) ($id, :$(cat "$dir/port"), log $dir/engine.log)"
}

stop_session() {
  local id="$1" dir="$STATE/sessions/$1"
  kill "$(cat "$dir/pid")" 2>/dev/null || true
  rm -f "$dir/pid"
  log "session machine stopped: $id"
}

log "ready — use the Zeron window; Ctrl-C to stop"
while kill -0 "$GUI_PID" 2>/dev/null; do
  sandboxes="$(curl -sf "$EDGE/dev/cloud/fake-sandboxes" -H "Authorization: Bearer $BEARER" | python3 -c "
import json, os, sys
root = sys.argv[1]
for s in json.load(sys.stdin).get('sandboxes', []):
    env = s.get('env') or {}
    if not env.get('ZERON_CLOUD_CHAT'):
        continue
    d = os.path.join(root, s['id'])
    os.makedirs(d, exist_ok=True)
    path = os.path.join(d, 'env')
    if not os.path.exists(path):
        with open(path, 'w') as f:
            f.write(''.join(f'{k}={v}\n' for k, v in env.items() if k.startswith('ZERON_')))
    print(s['id'], s['state'])
" "$STATE/sessions" 2>/dev/null || true)"
  while read -r id state; do
    [[ -z "$id" ]] && continue
    dir="$STATE/sessions/$id"
    case "$state" in
      provisioning | ready) alive "$dir" || start_session "$id" ;;
      *) if alive "$dir"; then stop_session "$id"; fi ;;
    esac
  done <<< "$sandboxes"
  for dir in "$STATE"/sessions/*/; do
    id="$(basename "$dir")"
    if alive "$dir" && ! grep -q "^$id " <<< "$sandboxes"; then stop_session "$id"; fi
  done
  sleep 2
done
log "the Zeron window closed"
