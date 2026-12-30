#!/bin/bash
# Only in an offline, disposable root, with a genuine LinkWatch 1.1.1 portable fixture.
set -euo pipefail
[[ ${VERITY_ISOLATED_X11:-} == 1 && -f "$2" && -x "$1" ]]
export DISPLAY=:97
ulimit -c 0
Xvfb :97 -screen 0 1366x900x24 -nolisten tcp > /tmp/xvfb.log 2>&1 &
x=$!
trap 'kill "$x" 2>/dev/null || true' EXIT
sleep .3
openbox >/tmp/openbox.log 2>&1 &
sleep .3
python3 -IB tests/ui.py "$1" /tmp/linklaunch --platform xcb --launch "$2"
