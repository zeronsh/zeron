#!/usr/bin/env bash
# Sample a stationary region on a private, scale-1 wlroots test display.
set -euo pipefail
[[ $# == 5 && $1 =~ ^ad[0-9]+$ ]] || {
    echo "usage: $0 adN x y width even-height" >&2
    exit 2
}
dir=$(mktemp -d "${DEVTMP:?}/lab-probe-XXXXXX")
trap 'rm -f "$dir"/{clip.h,clip.c,probe}; rmdir "$dir"' EXIT
xml=("${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/wayland-protocols-wlr-*/wlr-protocols/unstable/wlr-screencopy-unstable-v1.xml)
wayland-scanner client-header "${xml[0]}" "$dir/clip.h"
wayland-scanner private-code "${xml[0]}" "$dir/clip.c"
cc -O2 -I"$dir" "$(dirname "$0")/frame_probe.c" "$dir/clip.c" -lwayland-client -o "$dir/probe"
agent-display run "$1" -- timeout 30 "$dir/probe" "${@:2}"
