#!/bin/sh
# Headless smoke test: start the GUI under Xvfb and check it is still running
# after a few seconds (shared libraries load, WebKit starts, no panic).
#   ci/gui-smoke.sh path/to/mlsgui
set -eu
bin=$1
Xvfb :99 -screen 0 1280x860x24 >/dev/null 2>&1 &
xvfb=$!
trap 'kill $xvfb 2>/dev/null || true' EXIT
sleep 2
# Software rendering only (no GPU on CI or on typical remote X/VNC sessions).
export DISPLAY=:99 WEBKIT_DISABLE_COMPOSITING_MODE=1 LIBGL_ALWAYS_SOFTWARE=1
set +e
timeout 15 "$bin" > gui-smoke.log 2>&1
rc=$?
set -e
cat gui-smoke.log
if [ $rc -eq 124 ]; then
    echo "GUI still running after 15 s: OK"
else
    echo "GUI exited early with status $rc"; exit 1
fi
if grep -q "panicked" gui-smoke.log; then echo "panic in log"; exit 1; fi
