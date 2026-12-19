#!/bin/sh
set -eu
cd "$(dirname "$0")"
out=${1:-.try}
opm sync --locked
odin=${ODIN:-$(opm toolchain which)}
foreign=$(cd "${ZGX_FOREIGN:-.opm/foreign}" && pwd)
collections="-collection:pkg=$PWD/.opm/pkg -collection:libs=$PWD/.opm/libs -collection:foreign=$foreign"
native="$collections -define:ODIN_NBIO_QUEUE_SIZE=256 -define:ZGX_SHARED=true -extra-linker-flags:-Wl,-rpath,$foreign/zgx/linux-amd64/shared"

(cd ../.. && cargo build --quiet --release --locked -p zeron-plugin-host)
mkdir -p "$out/plugins"
for plugin in plugins/*/; do
	name=$(basename "$plugin")
	"$odin" build "$plugin" $collections -target:wasi_wasm64p32 -o:size "-out:$out/plugins/$name.wasm"
done
"$odin" build interface $native "-out:$out/todo"
"$odin" build .opm/libs/zsp/zspd $collections -define:ODIN_NBIO_QUEUE_SIZE=256 "-out:$out/zspd"
if [ "${2:-}" = test ]; then
	"$odin" build test $native "-out:$out/todo_test"
fi
