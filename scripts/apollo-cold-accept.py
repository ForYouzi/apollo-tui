"""Compare a stock observer across real stock and companion server restarts."""

import json
import pathlib
import re
import subprocess
import sys
import tempfile
import time
from contextlib import contextmanager


def isolated_env(root):
    paths = {
        "HOME": "home", "XDG_CONFIG_HOME": "config", "XDG_DATA_HOME": "data",
        "XDG_STATE_HOME": "state", "XDG_CACHE_HOME": "cache", "XDG_RUNTIME_DIR": "run",
        "TMPDIR": "tmp", "HERDR_CONFIG_PATH": "config.toml", "HERDR_SOCKET_PATH": "run/herdr.sock",
    }
    return {key: str(root / path) for key, path in paths.items()} | {
        "PATH": f"{root}/bin:/usr/bin:/bin:/usr/sbin:/sbin", "SHELL": "/bin/sh",
        "TERM": "xterm-256color", "HERDR_DISABLE_SOUND": "1", "LANG": "C",
        "SSH_CONNECTION": "127.0.0.1 1 127.0.0.1 2",
    }


def process_executable(pid):
    if sys.platform == "darwin":
        import ctypes

        path = ctypes.create_string_buffer(4096)
        if ctypes.CDLL("/usr/lib/libproc.dylib").proc_pidpath(pid, path, len(path)) <= 0:
            raise RuntimeError(f"cannot identify server process {pid}")
        return pathlib.Path(path.value.decode(sys.getfilesystemencoding(), "surrogateescape"))
    return pathlib.Path(f"/proc/{pid}/exe").resolve(strict=True)


def cold_lifecycle(root, server, stock, writer, recover):
    for name in ("bin", "home", "config", "data", "state", "cache", "run", "tmp", "work"):
        (root / name).mkdir(mode=0o700)
    (root / "bin/herdr").symlink_to(stock)
    (root / "config.toml").write_text("onboarding = false\n[session]\nresume_agents_on_restore = false\n")
    env = isolated_env(root)
    pids = []
    versions = set()

    def cli(binary, *args, missing=False):
        proc = subprocess.run([binary, *args], env=env, cwd=root / "work", stdin=subprocess.DEVNULL,
                              text=True, capture_output=True, timeout=12)
        if missing:
            assert proc.returncode == 1 and json.loads(proc.stderr)["error"]["code"] == "agent_not_found", args
        else:
            assert proc.returncode == 0, (args, proc.stderr.replace(str(root), "<fixture>"))
            if proc.stdout.strip():
                return json.loads(proc.stdout)

    @contextmanager
    def boot():
        child = subprocess.Popen([server, "server"], env=env, cwd=root / "work", stdin=subprocess.DEVNULL,
                                 stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            assert child.pid not in pids, "expected a new process for each cold boot"
            pids.append(child.pid)
            deadline = time.monotonic() + 15
            while not (root / "run/herdr-client.sock").is_socket():
                assert child.poll() is None and time.monotonic() < deadline, "server did not start"
                time.sleep(0.04)
            actual = process_executable(child.pid)
            assert actual.samefile(server), "running process is not the selected server executable"
            versions.add(subprocess.check_output([actual, "--version"], env=env, cwd=root / "work",
                                                 text=True, timeout=5).strip())
            status = cli(stock, "status", "server", "--json")
            assert child.poll() is None and status["running"] and status["version"] == "0.9.5"
            assert status["endpoint_compatible"] and status["compatible"]
            if recover:
                assert status["capabilities"]["live_handoff"] is False
            yield
            cli(stock, "server", "stop")
            assert child.wait(timeout=12) == 0, "server did not finish its normal shutdown"
        finally:
            if child.poll() is None:
                child.kill()
            child.wait(timeout=5)

    def report():
        cli(stock, "pane", "report-agent", pane, "--source", "test", "--agent", "pi", "--state", "working")

    def agent(target):
        row = cli(stock, "agent", "get", target)["result"]["agent"]
        assert row["pane_id"] == pane and row["agent"] == "pi", row
        return row.get("name")

    def bare_shell():
        panes = cli(stock, "pane", "list")["result"]["panes"]
        assert sum(p["pane_id"] == pane for p in panes) == 1, "original pane not restored"
        assert not any(a["pane_id"] == pane for a in cli(stock, "agent", "list")["result"]["agents"])
        for target in (pane, "reviewer"):
            cli(stock, "agent", "get", target, missing=True)

    with boot():
        pane = cli(stock, "workspace", "create", "--focus")["result"]["root_pane"]["pane_id"]
        report()
        cli(writer, "agent", "rename", pane, "reviewer")
        before = agent("reviewer")
        assert before == "reviewer"
    with boot():
        bare_shell()
    with boot():
        bare_shell()
        report()
        after = agent(pane)
        assert after == ("reviewer" if recover else None), ("unexpected name after cold restore", after)
        if recover:
            assert agent("reviewer") == after
            cli(writer, "agent", "rename", pane, "--clear")
            assert agent(pane) is None
        else:
            cli(stock, "agent", "get", "reviewer", missing=True)
    evidence = {"pane": pane, "server_pids": pids, "before_stop": before, "after_pi_report": after}
    if recover:
        with boot():
            bare_shell()
            report()
            evidence["after_clear_and_restart"] = agent(pane)
            assert evidence["after_clear_and_restart"] is None
            cli(stock, "agent", "get", "reviewer", missing=True)
    assert len(versions) == 1, "server build changed across restart"
    evidence["server"] = versions.pop()
    return evidence


def main():
    parent, stock, writer, companion = map(lambda value: pathlib.Path(value).resolve(strict=True), sys.argv[1:])
    with tempfile.TemporaryDirectory(dir=parent, prefix="versions-") as temp:
        root = pathlib.Path(temp)
        def version(binary):
            return subprocess.check_output([binary, "--version"], env=isolated_env(root), cwd=root,
                                           text=True, timeout=5).strip()
        reader_version = version(stock)
        assert reader_version == "herdr 0.9.5", "expected stock herdr 0.9.5"
        client_version, server_version = version(writer), version(companion)
        assert re.fullmatch(r"apollo [0-9]+\.[0-9]+\.[0-9]+ \(herdr 0\.9\.5 [0-9a-f]{7,12}\)", client_version), "expected a versioned Apollo client"
        assert server_version == client_version.replace("apollo ", "apollo-server ", 1), "expected a matching companion build"
    for role, server in (("stock", stock), ("companion", companion)):
        with tempfile.TemporaryDirectory(dir=parent, prefix=role + "-") as temp:
            evidence = cold_lifecycle(pathlib.Path(temp), server, stock, writer, role == "companion")
        assert evidence["server"] == (reader_version if role == "stock" else server_version)
        print(json.dumps({"check": "cold-agent-name", "runtime": role, "reader": reader_version,
                          "writer": client_version, **evidence}), flush=True)


if __name__ == "__main__":
    main()
