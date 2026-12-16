#!/usr/bin/env bash
# Smoke test: build the app, launch it with an optional document, keep it
# alive for a few seconds, then shut it down. Exercised locally via
# `make smoke [SECONDS=15] [-- ARGS...]`; the app window will flash briefly.
#
# Usage: scripts/smoke.sh [seconds] [extra app args...]
set -euo pipefail

SECONDS_TO_LIVE="${1:-6}"
shift || true

cd "$(dirname "$0")/.."

cargo build -q -p tw-app

LOG="$(mktemp /tmp/typst-writer-smoke.XXXXXX.log)"
./target/debug/typst-writer "$@" >"$LOG" 2>&1 &
PID=$!

sleep "$SECONDS_TO_LIVE"

if kill -0 "$PID" 2>/dev/null; then
    echo "SMOKE OK: alive after ${SECONDS_TO_LIVE}s"
    # Bring the window to front and capture evidence when asked
    # (TW_SMOKE_SHOT=/path/to.png make smoke).
    if [ -n "${TW_SMOKE_SHOT:-}" ]; then
        osascript -e "tell application \"System Events\" to set frontmost of \
            (first process whose unix id is $PID) to true" >/dev/null 2>&1 || true
        sleep 1
        screencapture -x "$TW_SMOKE_SHOT" 2>/dev/null || true
        echo "screenshot: $TW_SMOKE_SHOT"
    fi
    kill "$PID" 2>/dev/null || true
    wait "$PID" 2>/dev/null || true
    STATUS=0
else
    echo "SMOKE FAIL: process exited before ${SECONDS_TO_LIVE}s"
    STATUS=1
fi

echo "--- app log (head) ---"
head -5 "$LOG" || true
rm -f "$LOG"
exit $STATUS
