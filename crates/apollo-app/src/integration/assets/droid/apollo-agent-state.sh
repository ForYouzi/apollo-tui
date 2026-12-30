#!/bin/sh
# installed by apollo
# managed by apollo; reinstalling or updating the integration overwrites this file.
# add custom hooks beside this file instead of editing it.
# APOLLO_INTEGRATION_ID=droid
# APOLLO_INTEGRATION_VERSION=5

set -eu

action="${1:-}"
hook_input_file="$(mktemp "${TMPDIR:-/tmp}/apollo-droid-hook.XXXXXX")" || exit 0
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

source = "apollo:droid"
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

session_id = hook_input.get("session_id")
if not isinstance(session_id, str) or not session_id:
    raise SystemExit(0)

command = [
    os.environ.get("APOLLO_BIN_PATH") or "apollo",
    "pane", "report-agent-session", pane_id,
    "--source", source, "--agent", "droid",
    "--agent-session-id", session_id, "--seq", str(time.time_ns()),
]

detach()
subprocess.run(command, timeout=5, check=False)
PY
