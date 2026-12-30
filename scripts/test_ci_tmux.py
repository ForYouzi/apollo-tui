"""Exercise the actual macOS CI tmux setup and cleanup without network access."""

import hashlib
import io
import os
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile
import textwrap
import unittest

ROOT = Path(__file__).resolve().parent.parent
WORKFLOW = ROOT / ".github/workflows/ci.yml"
DIGEST = "548ea629c0439c44d8fdae413af509aa26e1ede9fc579fd9bdd731ef7d918aa9"


def step(name):
    text = WORKFLOW.read_text(encoding="utf-8")
    section = text.split(f"      - name: {name}\n", 1)[1]
    section = section.split("\n      - name:", 1)[0]
    return textwrap.dedent(section.split("        run: |\n", 1)[1])


class WiringTest(unittest.TestCase):
    def test_setup_is_pinned_and_preserves_every_acceptance_gate(self):
        text = WORKFLOW.read_text(encoding="utf-8")
        check, mac = text.split("  check:\n", 1)[1].split("\n  windows-installer:\n", 1)[0].split("\n  mac-tests:\n", 1)
        self.assertIn("    steps: &checks\n", check)
        self.assertIn("os: [macos-latest]\n", mac)
        self.assertIn("    steps: *checks\n", mac)
        self.assertNotIn("brew install tmux", check)
        self.assertIn("scripts.test_ci_tmux", (ROOT / "justfile").read_text())
        setup = step("Install pinned tmux")
        self.assertIn(DIGEST, setup)
        self.assertIn("tmux/tmux-builds/releases/download/v3.8a/tmux-3.8a-macos-arm64.tar.gz", setup)
        for flag in ("--proto '=https'", "--proto-redir '=https'", "--tlsv1.2", "--max-time 120"):
            self.assertIn(flag, setup)
        header = check.split("- name: Install pinned tmux\n", 1)[1].split("run: |", 1)[0]
        self.assertIn("timeout-minutes: 5", header)
        self.assertIn("runner.os == 'macOS'", header)
        # Setup must succeed before acceptance, and cleanup always runs after it.
        self.assertLess(check.index("- name: Install pinned tmux"), check.index("- name: Standalone apollo acceptance"))
        acceptance = check.split("- name: Standalone apollo acceptance\n", 1)[1].split("\n      - name:", 1)[0]
        self.assertIn("steps.tmux.outcome == 'success'", acceptance)
        self.assertIn('scripts/apollo-accept.sh "$PWD/target/debug/apollo" --core "$APOLLO_TEST_CORE"', acceptance)
        cleanup = check.split("- name: Standalone apollo acceptance\n", 1)[1].split("- name: Clean up pinned tmux\n", 1)[1]
        self.assertTrue(cleanup.lstrip().startswith("if: ${{ always() && runner.os == 'macOS' }}"))


@unittest.skipIf(os.name == "nt", "macOS bootstrap executes Unix shell commands")
class BootstrapTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="apollo-ci-tmux-test-")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.runner = self.root / "runner"
        self.runner.mkdir()
        self.tools = self.root / "tools"
        self.tools.mkdir()
        self.archive = self.root / "fixture.tar.gz"
        self.log = self.root / "calls"
        self.envfile = self.root / "github-env"
        self.pathfile = self.root / "github-path"
        self.envfile.touch()
        self.pathfile.touch()
        self.write_tool("curl", '''#!/bin/sh
printf 'curl\\n' >> "$CALLS"
[ "${DOWNLOAD_FAIL:-0}" != 1 ] || exit 22
while [ "$#" -gt 0 ]; do
  if [ "$1" = --output ]; then cp "$ARCHIVE" "$2"; exit; fi
  shift
done
exit 2
''')
        self.write_tool("file", '#!/bin/sh\nprintf "%s\\n" "${FILE_KIND:-Mach-O 64-bit executable arm64}"\n')
        self.binary = b'''#!/bin/sh
printf 'tmux %s\\n' "$*" >> "$CALLS"
if [ "$1" = -V ]; then printf '%s\\n' "${TMUX_VERSION:-tmux 3.8a}"; exit; fi
[ -z "${TMUX:-}" ] || exit 91
[ -n "${TMUX_TMPDIR:-}" ] || exit 92
case " $* " in
  *" new-session "*) [ "${SMOKE_FAIL:-0}" != 1 ] ;;
  *" display-message "*) printf '3.8a:bootstrap:80x24\\n' ;;
  *" capture-pane "*) printf 'APOLLO_CI_TMUX_OK\\n' ;;
esac
'''
        self.make_archive()
        self.env = {**os.environ, "PATH": str(self.tools) + os.pathsep + os.environ["PATH"],
                    "RUNNER_TEMP": str(self.runner), "GITHUB_ENV": str(self.envfile),
                    "GITHUB_PATH": str(self.pathfile), "ARCHIVE": str(self.archive),
                    "CALLS": str(self.log), "TMUX": "operator-socket,1,1"}

    def write_tool(self, name, text):
        path = self.tools / name
        path.write_text(text)
        path.chmod(0o755)

    def make_archive(self, kind="regular", extra=False):
        with tarfile.open(self.archive, "w:gz") as archive:
            member = tarfile.TarInfo("wrong-name" if kind == "wrong-name" else "tmux")
            member.mode = 0o755
            if kind in ("symlink", "hardlink"):
                member.type = tarfile.SYMTYPE if kind == "symlink" else tarfile.LNKTYPE
                member.linkname = "/bin/sh"
                archive.addfile(member)
            elif kind == "oversized":
                member.size = 16 * 1024 * 1024 + 1
                archive.addfile(member, io.BytesIO(b"x" * member.size))
            else:
                member.size = len(self.binary)
                archive.addfile(member, io.BytesIO(self.binary))
            if extra:
                archive.addfile(tarfile.TarInfo("unexpected"))

    def setup_script(self):
        # Only the release digest differs; exercise the checked-in setup verbatim.
        digest = hashlib.sha256(self.archive.read_bytes()).hexdigest()
        return step("Install pinned tmux").replace(DIGEST, digest)

    def run_setup(self, **env):
        result = subprocess.run([shutil.which("bash") or "/bin/bash", "-c", self.setup_script()],
                                env={**self.env, **env}, capture_output=True, text=True, timeout=15)
        if self.log.exists():
            for call in self.log.read_text().splitlines():
                if " -S " in call:
                    socket = Path(call.split(" -S ", 1)[1].split(" ", 1)[0])
                    self.assertFalse(socket.parent.exists(), "private smoke directory leaked")
        return result

    def run_cleanup(self, directory=""):
        return subprocess.run([shutil.which("bash") or "/bin/bash", "-c", step("Clean up pinned tmux")],
                              env={**self.env, "APOLLO_CI_TMUX_DIR": directory},
                              capture_output=True, text=True, timeout=5)

    def assert_failed_cleanly(self, result):
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(self.envfile.read_text(), "")
        self.assertEqual(self.pathfile.read_text(), "")
        self.assertEqual(list(self.runner.iterdir()), [])

    def test_verified_binary_is_published_then_removed(self):
        result = self.run_setup()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        prefix = self.envfile.read_text().strip().split("=", 1)[1]
        self.assertEqual(self.pathfile.read_text().strip(), prefix)
        self.assertTrue((Path(prefix) / "tmux").is_file())
        calls = self.log.read_text().splitlines()
        self.assertTrue(any("new-session" in line for line in calls))
        self.assertTrue(any("kill-server" in line for line in calls))
        for call in calls:
            if call.startswith("tmux ") and call != "tmux -V":
                self.assertIn(" -S /tmp/apollo-tmux-smoke.", call)
                self.assertNotIn("operator-socket", call)
        self.assertEqual(self.run_cleanup(prefix).returncode, 0)
        self.assertEqual(list(self.runner.iterdir()), [])

    def test_corrupt_download_is_not_executed(self):
        self.write_tool("curl", '#!/bin/sh\nwhile [ "$1" != --output ]; do shift; done\nprintf bad > "$2"\n')
        self.assert_failed_cleanly(self.run_setup())
        self.assertFalse(self.log.exists(), "unverified binary was executed")

    def test_archive_rejects_links_and_extra_members(self):
        for kind, extra in (("symlink", False), ("hardlink", False), ("wrong-name", False),
                            ("oversized", False), ("regular", True)):
            with self.subTest(kind=kind, extra=extra):
                self.make_archive(kind, extra)
                self.assert_failed_cleanly(self.run_setup())
                self.assertNotIn("tmux ", self.log.read_text())

    def test_download_architecture_version_and_smoke_fail_closed(self):
        for env in ({"DOWNLOAD_FAIL": "1"}, {"FILE_KIND": "ELF executable"},
                    {"TMUX_VERSION": "tmux 0.0"}, {"SMOKE_FAIL": "1"}):
            with self.subTest(env=env):
                self.assert_failed_cleanly(self.run_setup(**env))

    def test_cleanup_noops_when_unset_and_rejects_escaping_paths(self):
        outside = self.root / "outside"
        outside.mkdir()
        (outside / "keep").write_text("user data")
        link = self.runner / "apollo-ci-tmux.link"
        link.symlink_to(outside, target_is_directory=True)
        self.assertEqual(self.run_cleanup().returncode, 0)
        for path in (str(outside), str(link), str(self.runner / "../outside"), str(self.runner)):
            with self.subTest(path=path):
                self.assertNotEqual(self.run_cleanup(path).returncode, 0)
                self.assertEqual((outside / "keep").read_text(), "user data")
