#!/bin/sh
set -eu
cd "$(dirname "$0")"
state=.try
listen=127.0.0.1:8791
wasm3=28ecb9af6d2040e474a70f7cb7f43666740141fb
mkdir -p "$state"

if [ ! -f "$state/libm3.a" ]; then
	rm -rf "$state/wasm3"
	git clone -q https://github.com/wasm3/wasm3 "$state/wasm3"
	git -C "$state/wasm3" checkout -q "$wasm3"
	(cd "$state/wasm3/source" && cc -O2 -c -Dd_m3HasWASI=0 ./*.c && ar rcs ../../libm3.a ./*.o)
fi

opm sync --locked
mkdir -p "$state/plugins"
opm build plugins/todo -target:freestanding_wasm32 -no-entry-point -o:size "-out:$state/plugins/todo.wasm"
opm build plugins/stats -target:freestanding_wasm32 -no-entry-point -o:size "-out:$state/plugins/stats.wasm"
opm build interface "-out:$state/todo"
opm build .opm/libs/zsp/zspd "-out:$state/zspd"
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
rm -f "$state/a/gate" "$state/b/gate"

"$state/todo" "$state/a" &
todo_a=$!
"$state/todo" "$state/b" &
todo_b=$!
wait "$todo_a" "$todo_b"
