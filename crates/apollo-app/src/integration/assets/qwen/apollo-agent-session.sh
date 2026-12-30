#!/bin/sh
# managed by apollo; reinstalling the integration replaces this file.
# APOLLO_INTEGRATION_ID=qwen
# APOLLO_INTEGRATION_VERSION=3

[ "${1:-}" = "session" ] || exit 0
[ "${APOLLO_ENV:-}" = "1" ] || exit 0
[ -n "${APOLLO_PANE_ID:-}" ] || exit 0
if [ -n "${APOLLO_BIN_PATH:-}" ]; then
    [ -x "$APOLLO_BIN_PATH" ] || exit 0
else
    command -v apollo >/dev/null 2>&1 || exit 0
fi
command -v python3 >/dev/null 2>&1 || exit 0

python3 -c '
import json
import os
import subprocess
import sys
import time


def detach():
    # The rest runs on its own, so a slow apollo never holds up the agent.
    if os.fork():
        os._exit(0)
    os.setsid()
    null = os.open(os.devnull, os.O_RDWR)
    for fd in range(3):
        os.dup2(null, fd)


try:
    payload = json.load(sys.stdin)
    session_id = payload.get("session_id")
    source = payload.get("source")
    if not isinstance(session_id, str) or not session_id:
        raise ValueError
    command = os.environ.get("APOLLO_BIN_PATH") or "apollo"
    args = [
        command, "pane", "report-agent-session", os.environ["APOLLO_PANE_ID"],
        "--source", "apollo:qwen", "--agent", "qwen",
        "--agent-session-id", session_id, "--seq", str(time.time_ns()),
    ]
    if source in ("startup", "resume", "clear", "compact", "branch"):
        args.extend(["--session-start-source", source])
    detach()
    subprocess.run(args, timeout=5, check=False)
except Exception:
    pass
' 2>/dev/null || true
