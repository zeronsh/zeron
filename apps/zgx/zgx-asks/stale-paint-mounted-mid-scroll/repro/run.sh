#!/bin/zsh
set -e
HERE=${0:A:h}
TMP=$(mktemp -d)
cp -R ui $TMP/ui
git show dd32e339:apps/zgx/ui/ds/transcript.luau > $TMP/ui/ds/transcript.luau
swiftc -O -o $TMP/pxdiff $HERE/pxdiff.swift
mkdir -p $TMP/eng $TMP/home
ZGX_CHECK=0 ZERON_ZGX_UI=$TMP/ui ZERON_ZGX_ENGINE_SPAWN=0 ZERON_ZGX_ENGINE_PORT=27897 \
	ZERON_ZGX_ENGINE_DATA=$TMP/eng HOME=$TMP/home \
	./target/release/zeron-zgx fixture=chat_fixture.luau --inspect >$TMP/host.log 2>&1 &
P=$!
trap "kill $P 2>/dev/null; rm -rf $TMP" EXIT
sleep 3
i() { zgx inspect --app $P "$@"; }
snap() { i snapshot '#transcript' | grep -o '/var/[^ ]*png'; }
i command go_s1 >/dev/null; sleep 1
i type 'role:textbox "Message"' "did u call any show image tool" >/dev/null
i key Enter >/dev/null; sleep 1
i command engine_copy >/dev/null; i command start_reply >/dev/null
i command stream_words >/dev/null; i command end_reply >/dev/null; sleep 0.5
i hover 900,620 >/dev/null; i replay '#transcript' $HERE/up400.tape >/dev/null; sleep 0.4
i hover 400,345 >/dev/null; sleep 0.05
i replay '#transcript' $HERE/down400.tape >/dev/null; sleep 0.4
cp $(snap) $TMP/drawn.png
i switch partial_repaint off >/dev/null; i zoom in >/dev/null; sleep 0.25; i zoom reset >/dev/null; sleep 0.35
cp $(snap) $TMP/whole.png
i switch partial_repaint on >/dev/null
T=8 $TMP/pxdiff $TMP/drawn.png $TMP/whole.png
