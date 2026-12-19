#!/bin/sh
set -eu
cd "$(dirname "$0")"
state=.try
listen=127.0.0.1:8791
./build.sh "$state"
zspd="$state/zspd"

if [ ! -d "$state/a" ]; then
	relay=$("$zspd" key "$state/relay" | cut -c1-64)
	space=$("$zspd" create "$state/a")
	"$zspd" relay "$state/a" "$relay" "ws://$listen"
	"$zspd" admit "$state/a" "$("$zspd" key "$state/b")" 1
	"$zspd" join "$state/b" "$space" "$relay" "ws://$listen"
fi

"$zspd" serve "$state/relay" "--listen=$listen" --no-udp &
relay_pid=$!
trap 'kill "$relay_pid" 2>/dev/null' EXIT

"$state/todo" "$state/a" &
todo_a=$!
"$state/todo" "$state/b" &
todo_b=$!
wait "$todo_a" "$todo_b"
