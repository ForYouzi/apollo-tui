"""Hermes plugin installed by Apollo to tell core which conversation is open."""

# APOLLO_INTEGRATION_ID=hermes
# APOLLO_INTEGRATION_VERSION=@VERSION@

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import threading

_AGENT = "hermes"
_INTERACTIVE_PLATFORMS = {"cli", "tui", "desktop", "acp"}
_SHELLS = {"sh", "bash", "dash", "zsh", "fish", "ksh", "mksh", "csh", "tcsh", "cmd", "powershell", "pwsh"}
_told = None
_telling = threading.Lock()


def _apc() -> str | None:
    if os.name == "nt":
        folder = os.path.join(os.environ.get("LOCALAPPDATA", ""), "Programs", "apollo-core")
        installed = os.path.join(folder, "apollo-core.exe")
    else:
        installed = os.path.expanduser("~/.local/bin/apc")
    return shutil.which("apc") or (installed if os.path.exists(installed) else None)


def _ask(apc: str, *calls: tuple[str, dict]) -> dict:
    """Sends calls to core and answers their results by number."""
    lines = [
        json.dumps({
            "jsonrpc": "2.0", "id": number, "method": f"terminal.{method}",
            "params": {"terminal": os.environ["APC_TERMINAL_ID"], **params},
        })
        for number, (method, params) in enumerate(calls, 1)
    ]
    options = {"creationflags": subprocess.CREATE_NO_WINDOW} if os.name == "nt" else {}
    done = subprocess.run(
        [apc, "connect"],
        input="\n".join(lines) + "\n",
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        encoding="utf-8",
        start_new_session=True,
        timeout=5,
        check=True,
        **options,
    )
    answers = [json.loads(line) for line in done.stdout.splitlines() if line]
    return {answer["id"]: answer.get("result") or {} for answer in answers}


def _is_shell(process: dict) -> bool:
    name = re.split(r"[\\/]", (process.get("argv") or [""])[0])[-1]
    return re.sub(r"\.exe$", "", name.lstrip("-"), flags=re.I) in _SHELLS


def _tell(session_id: str) -> None:
    """Writes the conversation on the terminal, and gives core the command that opens it again."""
    global _told
    apc = _apc()
    if apc is None:
        return
    seen = _ask(apc, ("processes", {}), ("get", {}))
    processes = {process["pid"]: process for process in seen[1].get("processes", [])}
    labels = seen[2].get("labels", {})
    # This agent and what started it, the nearest first.
    above, process = [], processes.get(os.getpid())
    while process and len(above) < 64:
        above.append(process)
        process = processes.get(process.get("parent"))
    # Inside of another agent that has a conversation here, this one says nothing.
    other = labels.get("apollo.conversation-pid")
    if not above or any(str(process["pid"]) == other for process in above[1:]):
        return
    calls = [("label", {"labels": {
        "apollo.conversation": f"{_AGENT}/{session_id}",
        "apollo.conversation-pid": str(os.getpid()),
        "apollo.conversation-folder": "",
    }})]
    # What is there for the one before this must not start this one.
    again = [("resume", {"argv": None})] if labels.get("apollo.resume") else []
    try:
        resume = dict(json.loads(labels.get("apollo.resume", "")))
    except (TypeError, ValueError):
        resume = {}
    for number, process in enumerate(above):
        if number and not _is_shell(process):
            break
        mine = (process["pid"], process["started_ms"]) == (resume.get("pid"), resume.get("started_ms"))
        if mine and resume.get("agent") == _AGENT and resume.get("argv"):
            argv, done = [], False
            for word in resume["argv"]:
                # Only the first place: a later one is what the person wrote.
                argv.append(word if done else word.replace("{conversation}", session_id, 1))
                done = done or "{conversation}" in word
            again = [("resume", {"argv": argv, "pid": process["pid"], "key": f"{_AGENT}/{session_id}"})]
            break
    _ask(apc, *calls, *again)
    _told = session_id


def _run(session_id: str) -> None:
    with _telling:
        if session_id == _told:
            return
        try:
            _tell(session_id)
        except Exception:
            pass


def _report_session(**kwargs) -> None:
    if not os.environ.get("APC_TERMINAL_ID") or kwargs.get("platform") not in _INTERACTIVE_PLATFORMS:
        return
    session_id = kwargs.get("session_id")
    if isinstance(session_id, str) and re.fullmatch(r"[\w.:][\w.:-]{0,199}", session_id, re.A):
        # On its own thread: neither Hermes nor its exit waits for core.
        threading.Thread(target=_run, args=(session_id,), daemon=True).start()


def _session_observed(**kwargs) -> None:
    if kwargs.get("platform") == "cli":
        _report_session(**kwargs)


def register(ctx):
    ctx.register_hook("on_session_start", _report_session)
    ctx.register_hook("on_session_reset", _report_session)
    ctx.register_hook("pre_llm_call", _session_observed)
