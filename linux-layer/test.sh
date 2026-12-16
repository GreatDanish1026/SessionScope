#!/bin/sh
# Builds, installs for this user and runs the layer under vkcube: one run with
# SESSIONSCOPE_LAYER=1 (layer on) and one without (layer must stay out).
# Works on Bazzite (desktop mode) or WSLg. Needs vkcube (vulkan-tools).
set -e
cd "$(dirname "$0")"
make -s
make -s install
rm -f "${XDG_STATE_HOME:-$HOME/.local/state}/sessionscope/layer.log"
FRAMES="$HOME/.local/share/sessionscope/bin/sessionscope-frames"
# lsfg-vk (Lossless Scaling) is an always-on implicit layer: it would add its
# generated frames, and plain vkcube crashes under it. Keep it out of the test.
export DISABLE_LSFG=1

echo "== layer on: vkcube for 900 frames, reader running alongside"
"$FRAMES" > /tmp/ss-frames.txt 2>&1 &
reader=$!
SESSIONSCOPE_LAYER=1 vkcube --c 900 > /tmp/ss-vkcube.txt 2>&1 || echo "vkcube exit $?"
sleep 4.5
kill -INT $reader 2>/dev/null || true
wait $reader 2>/dev/null || true
cat /tmp/ss-frames.txt
echo "== layer.log"
cat "${XDG_STATE_HOME:-$HOME/.local/state}/sessionscope/layer.log"
echo "== left in /dev/shm (should be none)"
ls /dev/shm | grep sessionscope || echo none

echo "== layer off: vkcube without SESSIONSCOPE_LAYER must not reach the layer"
LOG="${XDG_STATE_HOME:-$HOME/.local/state}/sessionscope/layer.log"
before=$(wc -l < "$LOG")
vkcube --c 30 > /dev/null 2>&1 || echo "vkcube exit $?"
after=$(wc -l < "$LOG")
[ "$before" = "$after" ] && echo "not loaded (good)" || echo "LOADED without SESSIONSCOPE_LAYER"
