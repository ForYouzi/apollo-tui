#!/bin/sh
# managed by apollo; reinstalling the integration replaces this file.
# APOLLO_INTEGRATION_ID=letta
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

# SessionStart stdout is injected into Letta's next user message. Keep every
# path silent, including successful reports and malformed hook input.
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
    conversation_id = payload.get("conversation_id")
    agent_id = payload.get("agent_id")
    if not isinstance(conversation_id, str) or not conversation_id:
        raise ValueError
    if conversation_id == "default":
        if not isinstance(agent_id, str) or not agent_id:
            raise ValueError
        session_id = "default:" + agent_id
    else:
        session_id = conversation_id

    command = os.environ.get("APOLLO_BIN_PATH") or "apollo"
    args = [
        command, "pane", "report-agent-session", os.environ["APOLLO_PANE_ID"],
        "--source", "apollo:letta", "--agent", "letta",
        "--agent-session-id", session_id, "--seq", str(time.time_ns()),
        "--session-start-source", "new" if payload.get("is_new_session") else "resume",
    ]
    detach()
    subprocess.run(args, timeout=5, check=False)
except Exception:
    pass
' 2>/dev/null || true
