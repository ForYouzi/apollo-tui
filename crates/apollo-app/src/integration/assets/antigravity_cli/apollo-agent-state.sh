#!/bin/sh
# installed by apollo
# managed by apollo; reinstalling or updating the integration overwrites this file.
# add custom hooks beside this file instead of editing it.
# APOLLO_INTEGRATION_ID=antigravity_cli
# APOLLO_INTEGRATION_VERSION=5

# Session-only: this hook reports the Antigravity conversation so Apollo can
# resume the pane. Lifecycle state comes from Apollo's screen detection.

set -eu

# Antigravity CLI expects a JSON object on stdout and this hook never injects
# anything, so every exit path emits an empty object.
emit_and_exit() {
  printf '{}\n'
  exit 0
}

[ "${1:-}" = "session" ] || emit_and_exit
[ "${APOLLO_ENV:-}" = "1" ] || emit_and_exit
[ -n "${APOLLO_PANE_ID:-}" ] || emit_and_exit
command -v python3 >/dev/null 2>&1 || emit_and_exit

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

if not isinstance(payload, dict):
    raise SystemExit(0)

def text(name):
    value = payload.get(name)
    return value if isinstance(value, str) and value else None

session_id = text("conversationId")
if session_id is None:
    raise SystemExit(0)

command = [
    os.environ.get("APOLLO_BIN_PATH") or "apollo",
    "pane", "report-agent-session", os.environ["APOLLO_PANE_ID"],
    "--source", "apollo:antigravity_cli", "--agent", "agy",
    "--agent-session-id", session_id, "--seq", str(time.time_ns()),
]

transcript_path = text("transcriptPath")
if transcript_path is not None:
    command += ["--agent-session-path", transcript_path]

detach()
subprocess.run(command, timeout=5, check=False)
' 2>/dev/null || true

emit_and_exit
