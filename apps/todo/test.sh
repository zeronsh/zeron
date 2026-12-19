#!/bin/sh
set -eu
cd "$(dirname "$0")"
out=.try
run=$out/test
listen=127.0.0.1:${TODO_TEST_RELAY_PORT:-8793}
./build.sh "$out" test
zspd="$out/zspd"

rm -rf "$run"
mkdir -p "$run"
relay=$("$zspd" key "$run/relay" | cut -c1-64)
space=$("$zspd" create "$run/a")
"$zspd" relay "$run/a" "$relay" "ws://$listen"
"$zspd" admit "$run/a" "$("$zspd" key "$run/b")" 1
"$zspd" join "$run/b" "$space" "$relay" "ws://$listen" >/dev/null

"$zspd" serve "$run/relay" "--listen=$listen" --no-udp >"$run/relay.log" 2>&1 &
relay_pid=$!
trap 'kill "$relay_pid" 2>/dev/null' EXIT

"$out/todo_test" "$PWD/$out/todo" "$PWD/$out/plugins" "$PWD/$run/a" "$PWD/$run/b"
