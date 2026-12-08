"""Checks for scripts/apollo-screenshots.sh: tmux isolation and the privacy gate.

The gate runs on its own with `--privacy-check DIR`; these tests feed it files
in a temp dir. Files that should fail carry the caller's real user name, which
stays in the temp dir and never reaches the output.
"""

from __future__ import annotations

import getpass
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

from scripts.test_apollo_accept import ISOLATED_SOCKET, REAL_CONFIG, TMUX_CALL, code_lines


PROJECT_ROOT = Path(__file__).resolve().parent.parent
SHOTS = PROJECT_ROOT / "scripts" / "apollo-screenshots.sh"
BASH = shutil.which("bash") or "/bin/bash"


class ScreenshotScriptGrepTest(unittest.TestCase):
    def test_every_tmux_call_uses_the_isolated_socket(self) -> None:
        offenders = [
            f"{number}: {line.strip()}"
            for number, line in code_lines(SHOTS)
            for match in TMUX_CALL.finditer(line)
            if not match.group("rest").startswith(ISOLATED_SOCKET)
        ]
        self.assertEqual(offenders, [])

    def test_gallery_keeps_prior_scenes_and_adds_focus_scenes(self) -> None:
        loop = next(
            line for _, line in code_lines(SHOTS) if line.startswith("for name in ")
        )
        rendered = set(loop.split(" in ", 1)[1].split(";", 1)[0].split())
        expected = {
            "hero", "prefix", "links", "workspace-tree", "command-palette",
            "shortcut-help", "navigator", "split", "zoom", "remote",
            "ledger-overview", "ledger-folded", "ledger-long-names",
            "ledger-reconnecting", "focus-single", "focus-preview", "focus-blocked",
        }
        self.assertEqual(rendered, expected)

    def test_script_never_names_the_real_apollo_config(self) -> None:
        offenders = [
            f"{number}: {line.strip()}"
            for number, line in code_lines(SHOTS)
            if REAL_CONFIG.search(line)
        ]
        self.assertEqual(offenders, [])


class PrivacyGateTest(unittest.TestCase):
    def setUp(self) -> None:
        self.dir = Path(tempfile.mkdtemp(prefix="apollo-shots-test-"))

    def tearDown(self) -> None:
        shutil.rmtree(self.dir, ignore_errors=True)

    # A fixed fake home: the gate must catch whatever HOME it runs with, and
    # a runner's own home (on Windows it also holds the user name) would
    # make the reported rule depend on the machine.
    FAKE_HOME = "/opt/apollo-gate-test-home"

    def gate(self, home: str | None = None, **files: str) -> subprocess.CompletedProcess:
        for name, text in files.items():
            (self.dir / name.replace("_", ".")).write_text(text, encoding="utf-8")
        env = {"PATH": "/usr/bin:/bin:/usr/sbin:/sbin", "HOME": home or self.FAKE_HOME}
        return subprocess.run(
            [BASH, str(SHOTS), "--privacy-check", str(self.dir)],
            capture_output=True,
            text=True,
            env=env,
        )

    def assert_blocked(self, rule: str, text: str) -> None:
        result = self.gate(shot_ansi=text)
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn(rule, result.stdout + result.stderr)
        self.assertNotIn("privacy ok", result.stdout)

    def test_clean_demo_capture_passes(self) -> None:
        result = self.gate(
            hero_ansi="demo@apollo:~/apollo-demo$ git status\n"
            "\x1b]8;;file:///private/tmp/apollo-accept.AbC123/home/apollo-demo/notes.txt\x1b\\"
            "notes.txt\x1b]8;;\x1b\\\n",
            hero_svg="<svg><text>demo@example.invalid /home/demo/x</text></svg>",
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("privacy ok", result.stdout)

    def test_demo_at_right_after_an_sgr_passes(self) -> None:
        result = self.gate(shot_ansi="\x1b[0mdemo@apollo:~$ \x1b[1mdemo@demo-host:~$\n")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_real_user_name_is_blocked_and_not_echoed(self) -> None:
        user = getpass.getuser()
        result = self.gate(shot_ansi=f"prompt {user} $\n")
        self.assertEqual(result.returncode, 1)
        self.assertIn("user name", result.stdout + result.stderr)
        self.assertNotIn(user, result.stdout + result.stderr)

    def test_real_home_is_blocked(self) -> None:
        self.assert_blocked("real HOME", f"cwd {self.FAKE_HOME}/x\n")

    def test_user_dirs_are_blocked(self) -> None:
        self.assert_blocked("/Users/", "file:///Users/alice/x\n")
        self.assert_blocked("/home/", "cd /home/alice\n")

    def test_foreign_at_sign_is_blocked(self) -> None:
        self.assert_blocked("@", "alice@box:~$\n")

    def test_token_looking_string_is_blocked(self) -> None:
        self.assert_blocked("token", "export GH=ghp_" + "a1B2" * 9 + "\n")

    def test_empty_dir_fails(self) -> None:
        result = self.gate()
        self.assertEqual(result.returncode, 1)


if __name__ == "__main__":
    unittest.main()
