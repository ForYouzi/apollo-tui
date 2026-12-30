#!/bin/sh
# installed by apollo
# managed by apollo; reinstalling or updating the integration overwrites this file.
# add custom hooks beside this file instead of editing it.
# APOLLO_INTEGRATION_ID=grok
# APOLLO_INTEGRATION_VERSION=4

set -eu

action="${1:-}"
hook_input_file="$(mktemp "${TMPDIR:-/tmp}/apollo-grok-hook.XXXXXX")" || exit 0
trap 'rm -f "$hook_input_file"' EXIT HUP INT TERM
cat >"$hook_input_file" 2>/dev/null || true

case "$action" in
  session) ;;
  *) exit 0 ;;
esac

[ "${APOLLO_ENV:-}" = "1" ] || exit 0
[ -n "${APOLLO_PANE_ID:-}" ] || exit 0
command -v python3 >/dev/null 2>&1 || exit 0

APOLLO_HOOK_INPUT_FILE="$hook_input_file" python3 - 2>/dev/null <<'PY' || true
import json
import os
import subprocess
import time

source = "apollo:grok"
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
            hook_input = json.loads(content)
    except Exception:
        hook_input = {}


def first_text(*keys):
    for key in keys:
        value = hook_input.get(key)
        if isinstance(value, str) and value:
            return value
    return None


# Backstop: only report on session-start payloads. Grok emits
# "session_start" and accepts the Claude/Cursor spellings, so tolerate all
# three; a missing field is allowed for forward compatibility.
hook_event_name = first_text("hook_event_name", "hookEventName")
if hook_event_name not in (None, "session_start", "SessionStart", "sessionStart"):
    raise SystemExit(0)
session_start_source = first_text("source")

# Grok injects GROK_SESSION_ID into every hook process; prefer it and fall
# back to the event payload's session id fields.
session_id = os.environ.get("GROK_SESSION_ID") or first_text("session_id", "sessionId")
agent_session_id = session_id if isinstance(session_id, str) and session_id else None
if not agent_session_id:
    raise SystemExit(0)

command = [
    os.environ.get("APOLLO_BIN_PATH") or "apollo",
    "pane", "report-agent-session", pane_id,
    "--source", source, "--agent", "grok",
    "--agent-session-id", agent_session_id, "--seq", str(time.time_ns()),
]
if session_start_source:
    command += ["--session-start-source", session_start_source]

detach()
subprocess.run(command, timeout=5, check=False)
PY
