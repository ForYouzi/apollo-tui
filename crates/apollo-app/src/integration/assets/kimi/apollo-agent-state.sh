#!/bin/sh
# managed by apollo; reinstalling the integration replaces this file.
# APOLLO_INTEGRATION_ID=kimi
# APOLLO_INTEGRATION_VERSION=9

action="${1:-}"
case "$action" in
  session|working|blocked|idle) ;;
  *) exit 0 ;;
esac

[ "${APOLLO_ENV:-}" = "1" ] || exit 0
[ -n "${APOLLO_PANE_ID:-}" ] || exit 0
command -v python3 >/dev/null 2>&1 || exit 0

python3 -c '
import json
import os
import subprocess
import sys
import time


def detach(wait):
    # The rest runs on its own, so a slow apollo never holds up the agent.
    child = os.fork()
    if child:
        deadline = time.monotonic() + wait
        while time.monotonic() < deadline and os.waitpid(child, os.WNOHANG) == (0, 0):
            time.sleep(0.01)
        os._exit(0)
    os.setsid()
    null = os.open(os.devnull, os.O_RDWR)
    for fd in range(3):
        os.dup2(null, fd)


action = sys.argv[1]
try:
    payload = json.load(sys.stdin)
except Exception:
    payload = {}

session_id = payload.get("session_id")
if not isinstance(session_id, str) or not session_id:
    session_id = None

pane_id = os.environ["APOLLO_PANE_ID"]
if action == "session":
    if session_id is None:
        raise SystemExit(0)
    report = ["report-agent-session", pane_id, "--session-start-source", "startup"]
else:
    report = ["report-agent", pane_id, "--state", action]
command = [
    os.environ.get("APOLLO_BIN_PATH") or "apollo", "pane", *report,
    "--source", "apollo:kimi", "--agent", "kimi", "--seq", str(time.time_ns()),
]
if session_id is not None:
    command += ["--agent-session-id", session_id]

# A state must not overtake the session it belongs to.
detach(wait=1 if action == "session" else 0)
subprocess.run(command, timeout=5, check=False)
' "$action" 2>/dev/null || true
