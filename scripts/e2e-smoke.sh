#!/usr/bin/env bash

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
command -v cargo >/dev/null 2>&1 || PATH="$HOME/.cargo/bin:$PATH"
EDGE_PORT="${ZERON_E2E_EDGE_PORT:-27640}"
EDGE_URL="http://localhost:${EDGE_PORT}"
TOKEN="${ZERON_E2E_USER:-alice}@org1"
ORG="org1"
A_PORT=27801
B_PORT=27802
A_DIR=/tmp/e2e-a
B_DIR=/tmp/e2e-b
LOG_DIR="$(mktemp -d /tmp/zeron-e2e-logs.XXXXXX)"

EDGE_PID=""
A_PID=""
B_PID=""
STATUS=1

cleanup() {
  [[ -f "$LOG_DIR/a.pid" ]] && A_PID="$(cat "$LOG_DIR/a.pid")"
  [[ -f "$LOG_DIR/b.pid" ]] && B_PID="$(cat "$LOG_DIR/b.pid")"
  for pid in "$A_PID" "$B_PID"; do
    if [[ -n "$pid" ]] && kill -0 "$pid" 2>/dev/null; then
      kill "$pid" 2>/dev/null || true
    fi
  done
  [[ -n "$EDGE_PID" ]] && kill -- -"$EDGE_PID" 2>/dev/null || true
  sleep 1
  for pid in "$A_PID" "$B_PID"; do
    [[ -n "$pid" ]] && kill -9 "$pid" 2>/dev/null || true
  done
  [[ -n "$EDGE_PID" ]] && kill -9 -- -"$EDGE_PID" 2>/dev/null || true
  rm -rf "$A_DIR" "$B_DIR"
  if [[ "$STATUS" -ne 0 ]]; then
    echo "--- engine A log (tail) ---"; tail -n 40 "$LOG_DIR/engine-a.log" 2>/dev/null || true
    echo "--- engine B log (tail) ---"; tail -n 40 "$LOG_DIR/engine-b.log" 2>/dev/null || true
    echo "--- edge log (tail) ---"; tail -n 40 "$LOG_DIR/edge.log" 2>/dev/null || true
  fi
  if [[ "${ZERON_E2E_KEEP_LOGS:-0}" != "1" ]]; then
    rm -rf "$LOG_DIR"
  else
    echo "logs kept in $LOG_DIR"
  fi
}
trap cleanup EXIT

wait_for() {
  local what="$1" timeout="$2"; shift 2
  local waited=0
  until "$@" >/dev/null 2>&1; do
    sleep 1
    waited=$((waited + 1))
    if [[ "$waited" -ge "$timeout" ]]; then
      echo "FAIL: timed out waiting for $what" >&2
      exit 1
    fi
  done
}

if curl -sf -m 3 "$EDGE_URL/health" | grep -q '"auth":"dev"'; then
  echo "edge: reusing healthy dev-mode worker on :$EDGE_PORT"
else
  echo "edge: starting wrangler dev on :$EDGE_PORT"
  set -m
  EDGE_VARS="--var AUTH_MODE:dev"
  if [[ -n "${ZERON_E2E_RELAY_A:-}${ZERON_E2E_RELAY_B:-}" && -z "${ZERON_E2E_EDGE_OFF:-}" ]]; then
    EDGE_VARS="$EDGE_VARS --var CHAT_RELAY_LAYER:1"
  fi
  bash -c "cd '$ROOT/edge' && exec npx wrangler dev --port '$EDGE_PORT' $EDGE_VARS" \
    >"$LOG_DIR/edge.log" 2>&1 &
  EDGE_PID=$!
  set +m
  wait_for "edge /health" 90 curl -sf -m 3 "$EDGE_URL/health"
fi

echo "build: zeron + e2e_driver"
(cd "$ROOT" && cargo build -q -p zeron)
(cd "$ROOT" && cargo build -q -p zeron-rpc --example e2e_driver)
ZERON="$ROOT/target/debug/zeron"
DRIVER="$ROOT/target/debug/examples/e2e_driver"

rm -rf "$A_DIR" "$B_DIR"
mkdir -p "$A_DIR" "$B_DIR"

start_engine() {
  ZERON_DATA_DIR="$1" ZERON_IPC_PORT="$2" ZERON_DEVICE_NAME="$3" \
    ZERON_EDGE_URL="$EDGE_URL" ZERON_EDGE_TOKEN="$TOKEN" ZERON_ORG_ID="$ORG" \
    ZERON_HARNESS=mock RUST_LOG=info,zeron_engine::doc_host::relay=debug ZERON_RELAY_LAYER="$5" ZERON_RELAY_SNAPSHOT_LIMIT=65536 \
    ZERON_RELAY_LEGACY_HOLD_SECS="${ZERON_E2E_LEGACY_HOLD_SECS:-}" \
    "$ZERON" headless >>"$4" 2>&1 &
}

start_engine "$A_DIR" "$A_PORT" "e2e-device-a" "$LOG_DIR/engine-a.log" "${ZERON_E2E_RELAY_A:-}"; A_PID=$!
start_engine "$B_DIR" "$B_PORT" "e2e-device-b" "$LOG_DIR/engine-b.log" "${ZERON_E2E_RELAY_B:-}"; B_PID=$!

wait_for "engine A ipc :$A_PORT" 60 bash -c "exec 3<>/dev/tcp/127.0.0.1/$A_PORT"
wait_for "engine B ipc :$B_PORT" 60 bash -c "exec 3<>/dev/tcp/127.0.0.1/$B_PORT"
echo "engines: A pid=$A_PID ipc=:$A_PORT  B pid=$B_PID ipc=:$B_PORT"

if [[ "${ZERON_E2E_RELAY_A:-}" == "1" && "${ZERON_E2E_RELAY_B:-}" == "1" && -z "${ZERON_E2E_EDGE_OFF:-}" ]]; then
  export ZERON_E2E_RELAY=1 ZERON_E2E_EDGE_URL="$EDGE_URL" ZERON_E2E_TOKEN="$TOKEN"
  echo "$A_PID" > "$LOG_DIR/a.pid"
  export ZERON_E2E_RESTART_A="$LOG_DIR/restart-a.sh"
  cat > "$ZERON_E2E_RESTART_A" <<RESTART
kill "\$(cat '$LOG_DIR/a.pid')"
while kill -0 "\$(cat '$LOG_DIR/a.pid')" 2>/dev/null; do sleep 0.2; done
$(declare -f start_engine)
EDGE_URL='$EDGE_URL' TOKEN='$TOKEN' ORG='$ORG' ZERON='$ZERON'
start_engine '$A_DIR' '$A_PORT' e2e-device-a '$LOG_DIR/engine-a.log' 1
echo \$! > '$LOG_DIR/a.pid'
RESTART
  if [[ "${ZERON_E2E_OLD_RETURNS:-}" == "1" ]]; then
    echo "$B_PID" > "$LOG_DIR/b.pid"
    export ZERON_E2E_RESTART_B="$LOG_DIR/restart-b.sh"
    cat > "$ZERON_E2E_RESTART_B" <<RESTART
if [[ "\$1" == stop ]]; then
  kill "\$(cat '$LOG_DIR/b.pid')"
  while kill -0 "\$(cat '$LOG_DIR/b.pid')" 2>/dev/null; do sleep 0.2; done
else
  ZERON_DATA_DIR='$B_DIR' ZERON_IPC_PORT='$B_PORT' ZERON_DEVICE_NAME=e2e-device-b \\
    ZERON_EDGE_URL='$EDGE_URL' ZERON_EDGE_TOKEN='$TOKEN' ZERON_ORG_ID='$ORG' \\
    ZERON_HARNESS=mock RUST_LOG=info ZERON_RELAY_LAYER= \\
    '${ZERON_E2E_OLD_BIN:-$ZERON}' headless >>'$LOG_DIR/engine-b.log' 2>&1 &
  echo \$! > '$LOG_DIR/b.pid'
fi
RESTART
  fi
fi

"$DRIVER" "$A_PORT" "$B_PORT" "$A_DIR" "$B_DIR"
STATUS=$?
exit "$STATUS"
