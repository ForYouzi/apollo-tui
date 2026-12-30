#!/bin/sh
# managed by apollo; reinstalling the integration replaces this file.
# APOLLO_INTEGRATION_ID=cursor
# APOLLO_INTEGRATION_VERSION=3

[ "${1:-}" = "session" ] || exit 0
[ "${APOLLO_ENV:-}" = "1" ] || exit 0
[ -n "${APOLLO_PANE_ID:-}" ] || exit 0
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
except Exception:
    raise SystemExit(0)

def first_text(*names):
    for name in names:
        value = payload.get(name)
        if isinstance(value, str) and value:
            return value
    return None

event = first_text("hook_event_name", "hookEventName")
if event not in (None, "sessionStart"):
    raise SystemExit(0)

session_id = first_text("session_id", "sessionId", "conversation_id", "conversationId")
if session_id is None:
    raise SystemExit(0)

command = [
    os.environ.get("APOLLO_BIN_PATH") or "apollo",
    "pane", "report-agent-session", os.environ["APOLLO_PANE_ID"],
    "--source", "apollo:cursor", "--agent", "cursor",
    "--agent-session-id", session_id, "--seq", str(time.time_ns()),
]
detach()
subprocess.run(command, timeout=5, check=False)
' 2>/dev/null || true
