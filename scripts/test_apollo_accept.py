"""Checks for scripts/apollo-accept.sh and its helper scripts/apollo-env.sh.

The grep checks keep the acceptance script off the caller's tmux server and
apollo config. The helper checks source apollo-env.sh in bash with a fake HOME;
each run makes (and its trap removes) one /tmp/apollo-accept.* root.
"""

from __future__ import annotations

import os
import re
import shutil
import subprocess
import tempfile
import time
import unittest
from pathlib import Path


PROJECT_ROOT = Path(__file__).resolve().parent.parent
ACCEPT = PROJECT_ROOT / "scripts" / "apollo-accept.sh"
ENV_HELPER = PROJECT_ROOT / "scripts" / "apollo-env.sh"
BASH = shutil.which("bash") or "/bin/bash"

# tmux (or "$TMUX_BIN") run as a command: at a command position, after any
# `NAME=value` or `env ...` prefix. Every such call must name the isolated socket.
TMUX_CALL = re.compile(
    r"""(?:^|[;&|({]|\$\(|\b(?:then|do|else|exec|command)\s)\s*"""
    r"""(?:\w+=\S*\s+)*(?:env(?:\s+-\S+(?:\s+[A-Z_]+)?)*\s+)?"""
    r"""(?:tmux|"\$TMUX_BIN")\s+(?P<rest>.*)"""
)
ISOLATED_SOCKET = '-S "$T'
REAL_CONFIG = re.compile(r"(?:\$\{?(?:REAL_)?HOME\}?|~)/\.config")


def code_lines(path: Path):
    for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
        if not line.lstrip().startswith("#"):
            yield number, line


def process_gone(pid: int) -> bool:
    state = subprocess.run(
        ["ps", "-o", "stat=", "-p", str(pid)], capture_output=True, text=True
    ).stdout.strip()
    return state == "" or state.startswith("Z")


def agent_row_found(edge: str, sign: str, name: str, status: str, *screen: str) -> subprocess.CompletedProcess:
    """Runs the real wait_agent_row on a screen."""
    helper = re.search(r"(?ms)^HERE_EDGE=.*?^wait_agent_row\(\) \{\n.*?^\}", ENV_HELPER.read_text(encoding="utf-8")).group()
    script = """cap() { printf '%s\\n' "$SCREEN"; }
date() { echo 0; }
sleep() { exit 1; }
""" + helper + """
wait_agent_row ui "${!1}$2" "$3" "$4" 0
"""
    rows = "\n".join(" " * 120 + row for row in ("│", *screen, "│"))
    return subprocess.run([BASH, "-c", script, "fixture", edge, sign, name, status], timeout=60,
                          env={**os.environ, "SCREEN": rows, "LC_ALL": "C.UTF-8"})


class AcceptScriptGrepTest(unittest.TestCase):
    def test_sentinel_compares_only_the_file_timestamp(self) -> None:
        result = subprocess.run(
            [BASH, "-c", """source scripts/apollo-env.sh || exit 1
apollo_env_init
[[ $SENTINEL_MTIME =~ ^[0-9]+$ ]] || exit 2
apollo_sentinel_check || exit 3
touch -t 200101010000 "$SENTINEL_CONFIG" || exit 4
if apollo_sentinel_check; then exit 5; fi
"""], cwd=PROJECT_ROOT, capture_output=True, text=True, timeout=60,
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(result.stdout.strip(), "config.toml-mtime")

    def test_acceptance_regressions_run_in_the_maintenance_gate(self) -> None:
        recipe = (PROJECT_ROOT / "justfile").read_text(encoding="utf-8").split("maintenance-test:\n", 1)[1].split("\n\n", 1)[0]
        self.assertIn("scripts.test_apollo_accept", recipe)

    @unittest.skipIf(os.name == "nt", "acceptance uses Unix shell fixtures")
    def test_workspace_header_waits_match_real_case_folder_rows(self) -> None:
        text = ACCEPT.read_text(encoding="utf-8")
        samples = {
            "no presented workspace preview": "│> tree-alpha ",
            "could not preview other workspace": "│> tree-beta ",
        }
        for message, row in samples.items():
            line = next(line for line in text.splitlines() if message in line)
            pattern = re.search(r"wait_for tree '([^']+)'", line).group(1)
            result = subprocess.run(
                ["grep", "-Eq", "--", pattern], input=row + "\n", encoding="utf-8",
                env={**os.environ, "LC_ALL": "C.UTF-8"},
            )
            self.assertEqual(result.returncode, 0, f"{message}: {pattern}")

    @unittest.skipIf(os.name == "nt", "acceptance uses Unix shell fixtures")
    def test_reorder_frame_checks_folder_headers_without_changing_server_labels(self) -> None:
        text = ACCEPT.read_text(encoding="utf-8")
        function = re.search(r"(?ms)^reorder_frame_matches\(\) \{\n.*?^\}", text).group()
        fixture = "│  workspaces grouped\n│  order-A \n│    >_ shell\n│> order-B \n"
        script = 'cap() { printf "%s" "$FRAME"; }\n' + function + '\nreorder_frame_matches "$1"\n'
        cases = [(fixture, "order-A,order-B", 0), (fixture, "order-B,order-A", 1)]
        cases += [(fixture.replace("", glyph), "order-A,order-B", 1) for glyph in ("»", "▼")]
        for locale in ("C", "C.UTF-8"):
            for frame, order, expected in cases:
                with self.subTest(locale=locale, frame=frame, order=order):
                    result = subprocess.run(
                        [BASH, "-c", script, "fixture", order], capture_output=True, encoding="utf-8",
                        env={**os.environ, "LC_ALL": locale, "FRAME": frame},
                    )
                    self.assertEqual(result.returncode, expected, result.stdout + result.stderr)

    @unittest.skipIf(os.name == "nt", "acceptance uses Unix shell fixtures")
    def test_wait_for_sets_byte_locale_in_the_real_helper(self) -> None:
        helper = re.search(r"(?ms)^wait_for\(\) \{\n.*?^\}", ACCEPT.read_text(encoding="utf-8")).group()
        script = '''date() { echo 0; }
cap() { echo fixture; }
grep() { [ "$LC_ALL" = C ]; }
sleep() { exit 88; }
''' + helper + '\nwait_for fixture fixture 0\n'
        result = subprocess.run([BASH, "-c", script], capture_output=True, encoding="utf-8", timeout=5,
                                env={**os.environ, "LC_ALL": "C.UTF-8"})
        self.assertEqual(result.returncode, 0, "wait_for must set LC_ALL=C on grep")

    @unittest.skipIf(os.name == "nt", "acceptance uses Unix shell fixtures")
    def test_navigator_waits_reject_partial_utf8_boundaries(self) -> None:
        text = ACCEPT.read_text(encoding="utf-8")
        for label in ("nav-destination", "nav-local-recover"):
            line = next(line for line in text.splitlines() if f' / {label} / $dest' in line)
            pattern = re.search(r'wait_for \w+ "([^"]+)"', line).group(1).replace("$dest", "w1:p2")
            for suffix, expected in [("", 0), (" ", 0), ("│", 0), ("●", 1), ("┃", 1), ("x", 1)]:
                with self.subTest(label=label, suffix=suffix):
                    result = subprocess.run(["grep", "-Eq", "--", pattern], input=f" / {label} / w1:p2{suffix}\n",
                                            encoding="utf-8", env={**os.environ, "LC_ALL": "C"})
                    self.assertEqual(result.returncode, expected)

    @unittest.skipIf(os.name == "nt", "acceptance uses Unix shell fixtures")
    def test_agent_waits_match_whole_closing_dividers(self) -> None:
        for suffix, expected in [("", 0), (" ", 0), ("▕", 0), (" ▕", 0), ("▖", 1), ("●", 1), ("┃", 1)]:
            for name, status in [(suffix, ""), ("", suffix)]:
                with self.subTest(name=name, status=status):
                    result = agent_row_found("HERE_EDGE", "", "demo", "Working",
                                             "│▌  󰏿 demo" + name, "│▌    Working · 12m" + status)
                    self.assertEqual(result.returncode, expected)

    @unittest.skipIf(os.name == "nt", "acceptance uses Unix shell fixtures")
    def test_agent_waits_match_the_name_and_the_status_below_it(self) -> None:
        def found(edge: str, name: str, status: str, *screen: str, sign: str = "") -> bool:
            return agent_row_found(edge, sign, name, status, *screen).returncode == 0

        here = ("│▌  󰏿 builder", "│▌    Working · 12m")
        self.assertTrue(found("HERE_EDGE", "builder", "Working", *here))
        self.assertTrue(found("HERE_EDGE", "builder", "Working", here[0], "│▌    Working"))
        self.assertTrue(found("HERE_EDGE", "builder", "Working", here[0], "│▌    Working · shop · 12m"))
        self.assertFalse(found("OTHER_EDGE", "builder", "Working", *here), "it is focused")
        self.assertFalse(found("SELECTED", "builder", "Working", *here), "it is not selected")
        self.assertFalse(found("HERE_EDGE", "build", "Working", *here), "the whole name")
        self.assertFalse(found("HERE_EDGE", "builder", "Idle", *here))
        self.assertFalse(found("HERE_EDGE", "builder", "Working", here[0], "│", here[1]))
        for edge in ("SELECTED", "ANY_EDGE"):
            self.assertTrue(found(edge, "Fix it", "Needs you", "│▎> 󰏿 Fix it", "│▎    Needs you · <1m"))
        child = ("│▎  ↳ 󰏿 tests", "│▎      Working · <1m")
        self.assertTrue(found("OTHER_EDGE", "tests", "Working", *child, sign=" ↳"))
        self.assertFalse(found("OTHER_EDGE", "tests", "Working", *child), "it is below its starter")

    @unittest.skipIf(os.name == "nt", "acceptance uses Unix shell fixtures")
    def test_close_and_machine_waits_preserve_real_workspace_case(self) -> None:
        text = ACCEPT.read_text(encoding="utf-8")
        close = re.search(r"(?ms)^check_tree_close_preview\(\) \{\n.*?^\}", text).group()
        fold = re.search(r"(?ms)^check_keyboard_machine_fold\(\) \{\n.*?^\}", text).group()
        close_waits = re.findall(r"wait_for tree '([^']+)'", close)
        fold_wait = re.search(r"if ! wait_for fold '([^']+)' 30", fold).group(1)
        for pattern, row in [(close_waits[1], "│> beta-edited "), (fold_wait, "│  fold-child ")]:
            result = subprocess.run(["grep", "-Eq", pattern], input=row, text=True, env={**os.environ, "LC_ALL": "C"})
            self.assertEqual(result.returncode, 0, pattern)
        self.assertIn('index($NF,"fold-child")', fold)

    def test_persistence_fixture_resets_the_prior_remote_selection(self) -> None:
        text = ACCEPT.read_text(encoding="utf-8")
        helper = re.search(r"(?ms)^check_sidebar_restart_persistence\(\) \{\n.*?^\}", text).group()
        reset = 'apollo_env_run "$APOLLO" machine disable "$demo_machine"'
        self.assertIn(reset, helper)
        self.assertLess(helper.index(reset), helper.index('window persist "$APOLLO"'))
        self.assertIn('if runs remote; then', helper)

    @unittest.skipIf(os.name == "nt", "acceptance uses Unix shell fixtures")
    def test_a_missing_core_is_rejected_before_startup(self) -> None:
        with tempfile.TemporaryDirectory() as root:
            system = {"HOME": root, "PATH": "/usr/bin:/bin"}
            cases = [
                (["--core", root], system, root),
                ([], {**system, "APOLLO_TEST_CORE": root}, root),
                ([], system, "PATH"),
            ]
            for arguments, env, place in cases:
                with self.subTest(place=place, arguments=arguments):
                    result = subprocess.run(
                        [BASH, str(ACCEPT), "/usr/bin/true", *arguments],
                        env=env, capture_output=True, text=True, timeout=5,
                    )
                    self.assertEqual(result.returncode, 2)
                    self.assertIn("no apollo-core in ", result.stderr)
                    self.assertIn("PATH" if place == "PATH" else "~", result.stderr)
                    self.assertEqual(result.stdout, "")

    def test_every_tmux_call_uses_the_isolated_socket(self) -> None:
        offenders = []
        for path in (ACCEPT, ENV_HELPER):
            for number, line in code_lines(path):
                for match in TMUX_CALL.finditer(line):
                    if not match.group("rest").startswith(ISOLATED_SOCKET):
                        offenders.append(f"{path.name}:{number}: {line.strip()}")
        self.assertEqual(offenders, [])

    def test_accept_script_never_names_the_real_apollo_config(self) -> None:
        offenders = [
            f"{number}: {line.strip()}"
            for number, line in code_lines(ACCEPT)
            if REAL_CONFIG.search(line)
        ]
        self.assertEqual(offenders, [])


@unittest.skipIf(os.name == "nt", "isolation helper uses Unix paths and process signals")
class AcceptEnvHelperTest(unittest.TestCase):
    def setUp(self) -> None:
        self.scratch = Path(tempfile.mkdtemp(prefix="apollo-env-test-"))
        self.home = self.scratch / "home"
        self.home.mkdir()

    def tearDown(self) -> None:
        shutil.rmtree(self.scratch, ignore_errors=True)

    def run_helper(self, body: str, **extra_env: str) -> subprocess.CompletedProcess:
        env = {"PATH": "/usr/bin:/bin:/usr/sbin:/sbin", "HOME": str(self.home)}
        env.update(extra_env)
        script = f'. "$1" || exit 99\n{body}'
        return subprocess.run(
            [BASH, "-c", script, "helper", str(ENV_HELPER)],
            env=env,
            capture_output=True,
            text=True,
            timeout=60,
        )

    def root_of(self, result: subprocess.CompletedProcess) -> Path:
        line = next(l for l in result.stdout.splitlines() if l.startswith("T="))
        return Path(line[2:])

    def test_trap_removes_the_root_and_ignores_an_inherited_stop_hook(self) -> None:
        marker = self.scratch / "hook-ran"
        hook = self.scratch / "hook.sh"
        hook.write_text(f"#!/bin/sh\ntouch '{marker}'\n")
        hook.chmod(0o755)
        result = self.run_helper(
            'apollo_env_init\necho "T=$T"\n', APOLLO_ENV_STOP_HOOK=str(hook)
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(marker.exists(), "an inherited stop hook ran")
        self.assertFalse(self.root_of(result).exists(), "the trap left $T behind")

    def test_isolated_env_marks_ssh_and_drops_git_vars(self) -> None:
        result = self.run_helper(
            'apollo_env_init\necho "T=$T"\napollo_env_run /usr/bin/env\n',
            GIT_DIR=str(self.scratch),
            GIT_INDEX_FILE=str(self.scratch / "index"),
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        lines = result.stdout.splitlines()
        self.assertIn("SSH_CONNECTION=127.0.0.1 1 127.0.0.1 2", lines)
        self.assertEqual([l for l in lines if l.startswith("GIT_")], [])
        root = str(self.root_of(result))
        home = next(l for l in lines if l.startswith("HOME="))
        self.assertTrue(home.startswith(f"HOME={root}/"), home)

    def test_guard_path_rejects_dotdot_outside_and_links_out(self) -> None:
        outside = self.scratch / "outside"
        outside.mkdir()
        result = self.run_helper(
            f"""apollo_env_init
echo "T=$T"
( guard_path "$T/a/b/file" ) && echo inside-ok
( guard_path "$T/a/../../x" ) || echo dotdot-rejected
( guard_path "{self.scratch}/elsewhere/x" ) || echo outside-rejected
ln -s "{outside}" "$T/link"
( guard_path "$T/link/sub/x" ) || echo link-rejected
"""
        )
        self.assertEqual(
            [l for l in result.stdout.splitlines() if not l.startswith("T=")],
            ["inside-ok", "dotdot-rejected", "outside-rejected", "link-rejected"],
            result.stderr,
        )
        self.assertFalse((self.scratch / "elsewhere").exists())
        self.assertFalse((outside / "sub").exists(), "guard created a dir through a link")

    def test_trap_signals_only_pids_whose_start_time_still_matches(self) -> None:
        result = self.run_helper(
            """apollo_env_init
sleep 60 >/dev/null 2>&1 &
matching=$!
sleep 60 >/dev/null 2>&1 &
reused=$!
apollo_record_pid "$matching"
# As if the pid were reused by a process started at another time.
printf '%s|%s\n' "$reused" "Thu Jan  1 00:00:00 1970" >>"$APOLLO_PID_FILE"
echo "PIDS=$matching $reused"
"""
        )
        line = next(l for l in result.stdout.splitlines() if l.startswith("PIDS="))
        matching, reused = (int(p) for p in line[5:].split())
        try:
            deadline = time.monotonic() + 5
            while not process_gone(matching) and time.monotonic() < deadline:
                time.sleep(0.1)
            self.assertTrue(process_gone(matching), "recorded pid survived the trap")
            self.assertFalse(process_gone(reused), "trap signalled a reused pid")
        finally:
            for pid in (matching, reused):
                try:
                    os.kill(pid, 9)
                except ProcessLookupError:
                    pass

    def test_sanitize_works_before_init_and_hides_home_and_user(self) -> None:
        result = self.run_helper('printf "%s\\n" "$HOME/x $(id -un) end" | sanitize\n')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, "~/x <user> end\n")
        self.assertEqual(result.stderr, "")

    def test_osc8_has_matches_only_the_exact_uri_with_a_terminator(self) -> None:
        sample = self.scratch / "bytes"
        sample.write_bytes(
            b"\x1b]8;;https://a.example\x1b\\a\x1b]8;;\x1b\\ "
            b"\x1b]8;id=7;https://b.example/x\x07b\x1b]8;;\x07 "
            b"\x1b]8;;https://c.example/longer\x1b\\c "
            b"https://d.example "
        )
        cases = {
            "https://a.example": "0",
            "https://b.example/x": "0",
            "https://c.example": "1",
            "https://d.example": "1",
        }
        body = "".join(
            f'osc8_has "$1" "{uri}"; echo "$?"\n'.replace("$1", str(sample))
            for uri in cases
        )
        result = self.run_helper(body)
        self.assertEqual(result.stdout.split(), list(cases.values()), result.stderr)


if __name__ == "__main__":
    unittest.main()
