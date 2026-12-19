#!/bin/sh
set -u
if [ -z "${DISPLAY:-}" ] && [ -z "${ZERON_PLUGIN_TEST_UNDER_XVFB:-}" ] && command -v xvfb-run >/dev/null; then
	ZERON_PLUGIN_TEST_UNDER_XVFB=1 exec xvfb-run -a "$0" "$@"
fi
: "${ZGX_SRC:?set ZGX_SRC to the zgx checkout plugin/ is generated from and its plugins come from}"
ZGX_SRC=$(cd "$ZGX_SRC" && pwd)
export ZGX_SRC
export ODIN="${ODIN:-odin}"
cd "$(dirname "$0")/.."

failed=""
step() {
	name=$1
	shift
	echo "== $name"
	if "$@"; then
		echo "== $name: passed"
	else
		echo "== $name: FAILED"
		failed="$failed $name"
	fi
}

step host-staticlib cargo build --release --locked -p zeron-plugin-host
step generated-edge cargo test --locked -p zeron-plugin-generate
step plugins cargo test --release --locked -p zeron-plugin-tests -- --test-threads=1 --nocapture

if [ -n "$failed" ]; then
	echo "plugin/test.sh: failed:$failed"
	exit 1
fi
echo "plugin/test.sh: all passed"
