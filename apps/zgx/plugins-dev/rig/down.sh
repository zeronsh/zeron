#!/bin/sh
exec node "$(dirname "$0")/rig.mjs" down "$@"
