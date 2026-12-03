#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
unset ZERON_APP ZERON_ORIGIN ZERON_MANAGED_ENGINE ZERON_DATA_DIR ZERON_IPC_PORT \
  ZERON_EDGE_URL ZERON_WORKOS_CLIENT_ID ZERON_CALLBACK_PORT ZERON_IPC_TOKEN ZERON_IPC_TOKEN_FILE

(cd "$ROOT" && LUAU_CXXFLAGS=-DNDEBUG cargo build --release -p zeron --bin zeron-engine)
cd "$ROOT/apps/zgx"
ZERON_ZGX_ENGINE_BIN="$ROOT/target/release/zeron-engine" exec cargo run --release -- "${@:-main}"
