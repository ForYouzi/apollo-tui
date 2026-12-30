#!/bin/sh
# installed by apollo
# managed by apollo; reinstalling or updating the integration overwrites this file.
# add custom hooks beside this file instead of editing it.
# APOLLO_INTEGRATION_ID=copilot
# APOLLO_INTEGRATION_VERSION=5

set -eu

hook_input_file="$(mktemp "${TMPDIR:-/tmp}/apollo-copilot-hook.XXXXXX")" || exit 0
trap 'rm -f "$hook_input_file"' EXIT HUP INT TERM
cat >"$hook_input_file" 2>/dev/null || true

[ "${APOLLO_ENV:-}" = "1" ] || exit 0
[ -n "${APOLLO_PANE_ID:-}" ] || exit 0
command -v python3 >/dev/null 2>&1 || exit 0

APOLLO_HOOK_INPUT_FILE="$hook_input_file" python3 - 2>/dev/null <<'PY' || true
import json
import os
import subprocess
import time

source = "apollo:copilot"
pane_id = os.environ.get("APOLLO_PANE_ID")
hook_input_file = os.environ.get("APOLLO_HOOK_INPUT_FILE")


def detach():
    # The rest runs on its own, so a slow apollo never holds up the agent.
    if os.fork():
        os._exit(0)
    os.setsid()
    null = os.open(os.devnull, os.O_RDWR)
    for fd in range(3):
        os.dup2(null, fd)


hook_input = {}
if hook_input_file:
    try:
        with open(hook_input_file, encoding="utf-8") as handle:
            content = handle.read()
        if content.strip():
            parsed = json.loads(content)
            if isinstance(parsed, dict):
                hook_input = parsed
    except Exception:
        hook_input = {}

def first_text(*keys):
    for key in keys:
        value = hook_input.get(key)
        if isinstance(value, str) and value:
            return value
    return None

def normalize_event(event):
    return event.replace("_", "").replace("-", "").lower()

event = first_text("hook_event_name", "hookEventName")
if event:
    if normalize_event(event) != "sessionstart":
        raise SystemExit(0)
elif "prompt" in hook_input or first_text("tool_name", "toolName", "notification_type", "notificationType", "stop_reason", "stopReason", "reason"):
    raise SystemExit(0)

session_id = hook_input.get("session_id")
if not isinstance(session_id, str) or not session_id:
    session_id = hook_input.get("sessionId")
if not isinstance(session_id, str) or not session_id:
    raise SystemExit(0)

command = [
    os.environ.get("APOLLO_BIN_PATH") or "apollo",
    "pane", "report-agent-session", pane_id,
    "--source", source, "--agent", "copilot",
    "--agent-session-id", session_id, "--seq", str(time.time_ns()),
]

detach()
subprocess.run(command, timeout=5, check=False)
PY
