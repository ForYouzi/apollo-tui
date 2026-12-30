#!/bin/sh
# installed by apollo
# managed by apollo; reinstalling or updating the integration overwrites this file.
# add custom hooks beside this file instead of editing it.
# APOLLO_INTEGRATION_ID=mastracode
# APOLLO_INTEGRATION_VERSION=4

set -eu

action="${1:-}"
hook_input_file="$(mktemp "${TMPDIR:-/tmp}/apollo-mastracode-hook.XXXXXX")" || exit 0
trap 'rm -f "$hook_input_file"' EXIT HUP INT TERM
cat >"$hook_input_file" 2>/dev/null || true

case "$action" in
  session|working|idle|blocked) ;;
  *) exit 0 ;;
esac

[ "${APOLLO_ENV:-}" = "1" ] || exit 0
[ -n "${APOLLO_PANE_ID:-}" ] || exit 0
command -v python3 >/dev/null 2>&1 || exit 0

APOLLO_ACTION="$action" APOLLO_HOOK_INPUT_FILE="$hook_input_file" python3 - 2>/dev/null <<'PY' || true
import json
import os
import subprocess
import time

source = "apollo:mastracode"
action = os.environ.get("APOLLO_ACTION", "")
pane_id = os.environ.get("APOLLO_PANE_ID")
hook_input_file = os.environ.get("APOLLO_HOOK_INPUT_FILE")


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
if isinstance(session_id, str) and session_id:
    agent_session_id = session_id
else:
    agent_session_id = None
if action == "session":
    if not agent_session_id:
        raise SystemExit(0)
    report = ["report-agent-session", pane_id, "--session-start-source", "startup"]
else:
    report = ["report-agent", pane_id, "--state", action]
command = [
    os.environ.get("APOLLO_BIN_PATH") or "apollo", "pane", *report,
    "--source", source, "--agent", "mastracode", "--seq", str(time.time_ns()),
]
if agent_session_id:
    command += ["--agent-session-id", agent_session_id]

# A state must not overtake the session it belongs to.
detach(wait=1 if action == "session" else 0)
subprocess.run(command, timeout=5, check=False)
PY
