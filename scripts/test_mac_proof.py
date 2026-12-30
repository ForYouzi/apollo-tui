"""Runs scripts/mac-proof.sh in a small repository, with stand-ins for the long checks."""

import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parent / "mac-proof.sh"

JUST = r'''#!/bin/sh
echo "just $*" >> "$CALLS"
[ "$1" != "$FAILS" ] || exit 1
[ "$1" != "$CHANGES" ] || echo more >> Cargo.toml
case "$1" in
  ci-tests)
    printf '     \033[32;1mSummary\033[0m [   1.2s] 7 tests run: 7 passed, 2 skipped\n'
    printf 'Ran 3 tests in 0.1s\nRan 1 test in 0.1s\n' ;;
  frames) printf 'palette: 9 frames\nstart-agent: 6 frames\n' ;;
esac
'''
CARGO = r'''#!/bin/sh
echo "cargo $*" >> "$CALLS"
mkdir -p target/debug
printf '#!/bin/sh\necho "apollo 1.2.3 (%s)"\n' "$(printf %.12s "$APOLLO_BUILD_COMMIT_OVERRIDE")" > target/debug/apollo
chmod +x target/debug/apollo
'''
PYTHON = r'''#!/bin/sh
echo "python3 $* in $APOLLO_TEST_BIN_DIR" >> "$CALLS"
echo 'Ran 5 tests in 0.1s'
'''
ACCEPT = r'''#!/bin/sh
echo "accept $* pane=${APOLLO_PANE_ID-none} tmux=${TMUX-none}" >> "$CALLS"
printf 'ok 1 a\nok 2 b\nskip 3 c\n'
'''


@unittest.skipIf(os.name == "nt", "it is a proof for a Mac")
class MacProofTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="apollo-mac-proof-")
        self.addCleanup(temp.cleanup)
        root = Path(temp.name).resolve()
        self.repo, self.tools, self.core = root / "repo", root / "tools", root / "core"
        self.calls = root / "calls"
        self.calls.touch()
        for name, text in {
            "tools/just": JUST,
            "tools/cargo": CARGO,
            "tools/python3": PYTHON,
            "tools/uname": '#!/bin/sh\n[ "$1" = -s ] && echo "${SYSTEM:-Darwin}" || echo arm64\n',
            "tools/sw_vers": "#!/bin/sh\necho 27.2\n",
            "core/apollo-core": "#!/bin/sh\necho apollo-core 0.1.0\n",
            "repo/scripts/apollo-accept.sh": ACCEPT,
        }.items():
            path = root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text)
            path.chmod(0o755)
        shutil.copy(SCRIPT, self.repo / "scripts")
        (self.repo / "Cargo.toml").write_text('[workspace.package]\nversion = "1.2.3"\n')
        (self.repo / ".gitignore").write_text("target/\n")
        self.git("init", "-q")
        self.git("add", "-A")
        self.git("-c", "user.name=t", "-c", "user.email=t@example.org", "commit", "-qm", "test: one")
        self.commit = self.git("rev-parse", "HEAD").strip()

    def git(self, *args):
        env = {**os.environ, "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_SYSTEM": os.devnull}
        command = ["git", "-C", str(self.repo), *args]
        return subprocess.run(command, env=env, check=True, capture_output=True, text=True).stdout

    def prove(self, **env):
        base = {
            "PATH": f"{self.tools}:{os.environ['PATH']}",
            "HOME": str(self.repo.parent),
            "CALLS": str(self.calls),
            "APOLLO_TEST_CORE": str(self.core),
            "FAILS": "",
            "CHANGES": "",
        }
        script = str(self.repo / "scripts/mac-proof.sh")
        return subprocess.run(["bash", script], env={**base, **env}, capture_output=True, text=True)

    def assert_refused(self, why, **env):
        result = self.prove(**env)
        self.assertEqual(result.returncode, 2, result.stdout)
        self.assertIn(why, result.stderr)
        self.assertEqual(self.calls.read_text(), "", "nothing ran")

    def test_it_runs_every_check_and_prints_the_commit_and_the_numbers(self):
        result = self.prove(APOLLO_PANE_ID="w1:p1", TMUX="/tmp/tmux-501/default,1,0")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(self.calls.read_text().splitlines(), [
            "just lint",
            "just ci-tests",
            "just frames",
            "cargo build --locked --features apollo --bins",
            f"python3 -m unittest scripts.test_apollo_install in {self.repo}/target/debug",
            f"accept {self.repo}/target/debug/apollo --core {self.core} pane=none tmux=none",
        ])
        for line in [
            f"Mac proof of {self.commit}",
            "- macOS 27.2 on arm64, apollo-core 0.1.0",
            "- lint: passed",
            "- tests: 7 tests run: 7 passed, 2 skipped",
            "- tests of scripts: 4 run",
            "- frames: 15 in 2 scenes",
            f"- program: apollo 1.2.3 ({self.commit[:12]})",
            "- installer: 5 tests run",
            "- acceptance: 2 ok, 0 not ok, 1 skipped",
            "All passed.",
        ]:
            self.assertIn(f"{line}\n", result.stdout)

    def test_a_failed_check_hides_no_later_one(self):
        for name, listed in [("lint", "- lint"), ("ci-tests", "- tests"), ("frames", "- frames")]:
            with self.subTest(name):
                self.calls.write_text("")
                result = self.prove(FAILS=name)
                self.assertEqual(result.returncode, 1)
                self.assertIn(f"NOT PROVEN. Failed:\n{listed}\n", result.stdout)
                self.assertIn("accept ", self.calls.read_text())

    def test_it_proves_only_a_clean_commit_on_a_mac_with_core(self):
        self.assert_refused("this needs a Mac", SYSTEM="Linux")
        self.assert_refused("set APOLLO_TEST_CORE", APOLLO_TEST_CORE="")
        (self.repo / "new file").touch()
        self.assert_refused("new file")

    def test_a_change_during_the_checks_is_no_proof(self):
        result = self.prove(CHANGES="ci-tests")
        self.assertEqual(result.returncode, 1)
        self.assertIn("- files changed during the checks\n", result.stdout)


if __name__ == "__main__":
    unittest.main()
