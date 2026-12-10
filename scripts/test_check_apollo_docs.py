"""Checks for scripts/check-apollo-docs.sh, the apollo README gate.

Each test builds a small tree in a temp dir (two root READMEs, the logo, one
screenshot) and runs the gate on it with `sh check-apollo-docs.sh <root>`.
Image paths resolve from the root.
"""

from __future__ import annotations

import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path


PROJECT_ROOT = Path(__file__).resolve().parent.parent
GATE = PROJECT_ROOT / "scripts" / "check-apollo-docs.sh"
LOGO = PROJECT_ROOT / "assets" / "logo.png"
READMES = ("README.md", "README.zh-CN.md")

GOOD = """<img src="assets/logo.png" alt="logo" />
<img src="assets/screenshots/hero.png" alt="hero" />
![hero](assets/screenshots/hero.png)

```toml
[apollo.ui]
link_detect = "urls_and_paths"
host_hyperlinks = "always"

[apollo.ui.tab_style.active]
bg = "#83a598"
```

Verify `SHA256SUMS`. Start `apollo-server --session NAME server` or use `apollo --remote <host>`.
"""
WIKI = "https://github.com/ForYouzi/apollo-tui/wiki"
CREDIT = {"README.md": "Read the [herdr docs](https://herdr.dev/docs/) for everything apollo does not change.",
          "README.zh-CN.md": "apollo 没有改动的部分，请阅读 [herdr 文档](https://herdr.dev/zh-cn/docs/)。"}
MOVED = {"README.md": "Read the herdr docs for everything apollo does not change. See [herdr docs](https://herdr.dev/docs/).",
         "README.zh-CN.md": "apollo 没有改动的部分，请阅读 herdr 文档。参见 [herdr 文档](https://herdr.dev/zh-cn/docs/)。"}
TEXT = {"README.md": GOOD + f"[Wiki]({WIKI})\n" + CREDIT["README.md"] + "\n",
        "README.zh-CN.md": GOOD + f"[文档]({WIKI}/Home-zh-CN)\n" + CREDIT["README.zh-CN.md"] + "\n"}


class DocsGateTest(unittest.TestCase):
    def setUp(self) -> None:
        self.root = Path(tempfile.mkdtemp(prefix="apollo-docs-test-"))
        (self.root / "assets" / "screenshots").mkdir(parents=True)
        shutil.copy(LOGO, self.root / "assets" / "logo.png")
        (self.root / "assets" / "screenshots" / "hero.png").write_bytes(b"png")
        for name in READMES:
            self.write(name, TEXT[name])

    def tearDown(self) -> None:
        shutil.rmtree(self.root, ignore_errors=True)

    def write(self, name: str, text: str) -> None:
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    def gate(self) -> subprocess.CompletedProcess:
        return subprocess.run(["sh", str(GATE), str(self.root)], capture_output=True, text=True)

    def assert_fails(self, message: str) -> None:
        result = self.gate()
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn(message, result.stdout + result.stderr)
        self.assertNotIn("docs gate ok", result.stdout)

    def test_good_tree_passes(self) -> None:
        result = self.gate()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("docs gate ok", result.stdout)

    def test_each_required_term_is_named(self) -> None:
        for term in ("link_detect", "[apollo.ui.tab_style.active]", "host_hyperlinks", "apollo --remote", "SHA256SUMS", "apollo-server --session NAME server"):
            with self.subTest(term=term):
                self.write("README.zh-CN.md", TEXT["README.zh-CN.md"].replace(term, "x"))
                self.assert_fails(f"README.zh-CN.md: README lacks {term}")
                self.write("README.zh-CN.md", TEXT["README.zh-CN.md"])

    def test_missing_image_is_named(self) -> None:
        self.write("README.md", TEXT["README.md"] + '\n<img src="assets/screenshots/gone.png" />\n')
        self.assert_fails("README.md: missing image assets/screenshots/gone.png")
        self.write("README.md", TEXT["README.md"] + "\n![x](assets/screenshots/gone2.png)\n")
        self.assert_fails("README.md: missing image assets/screenshots/gone2.png")

    def test_remote_images_are_not_file_checked(self) -> None:
        self.write("README.md", TEXT["README.md"] + '\n<img src="https://img.shields.io/badge/x-y-z" />\n')
        self.assertEqual(self.gate().returncode, 0)

    def test_logo_hash_mismatch_fails(self) -> None:
        (self.root / "assets" / "logo.png").write_bytes(b"not the apollo icon")
        self.assert_fails("assets/logo.png is not the Apollo icon")

    def test_videos_are_rejected(self) -> None:
        for bad in (
            "https://github.com/user-attachments/assets/043ec09f",
            "<video src=x>",
            "demo.mp4",
            "demo.webm",
            "demo.mov",
            "demo.gif",
        ):
            with self.subTest(bad=bad):
                self.write("README.md", TEXT["README.md"] + f"\n{bad}\n")
                self.assert_fails("README.md: video or animation")
                self.write("README.md", TEXT["README.md"])

    def test_latest_release_links_are_rejected(self) -> None:
        # A preview is a pre-release; /releases/latest never lists one.
        self.write("README.md", TEXT["README.md"] + "\n[Download](https://github.com/o/r/releases/latest)\n")
        self.assert_fails("README.md: links releases/latest")

    def test_missing_readme_fails(self) -> None:
        (self.root / "README.zh-CN.md").unlink()
        self.assert_fails("README.zh-CN.md: missing")

    def test_each_readme_links_its_locale_wiki(self) -> None:
        self.write("README.zh-CN.md", TEXT["README.zh-CN.md"].replace("/Home-zh-CN)", ")"))
        self.assert_fails(f"README.zh-CN.md: README lacks the wiki link {WIKI}/Home-zh-CN")
        self.write("README.md", GOOD + CREDIT["README.md"] + "\n")
        self.assert_fails(f"README.md: README lacks the wiki link {WIKI}")

    def test_herdr_docs_link_only_as_the_exact_credit_sentence(self) -> None:
        for name in READMES:
            with self.subTest(name=name):
                for bad in (TEXT[name].replace(CREDIT[name], "Credits."),
                            TEXT[name].replace(CREDIT[name], MOVED[name]),
                            TEXT[name].replace(CREDIT[name], CREDIT[name] + " [more](https://herdr.dev/docs/x)"),
                            TEXT[name] + "[Docs](https://herdr.dev/docs/)\n",
                            TEXT[name] + CREDIT[name] + "\n"):
                    self.write(name, bad)
                    self.assert_fails(f"{name}: needs the exact credit sentence once and no other herdr.dev docs link")
                self.write(name, TEXT[name])

    def test_shellcheck_clean_posix_sh(self) -> None:
        shellcheck = shutil.which("shellcheck")
        if not shellcheck:
            self.skipTest("shellcheck not installed")
        result = subprocess.run([shellcheck, "-s", "sh", str(GATE)], capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stdout)


class GuidanceTest(unittest.TestCase):
    def test_readmes_describe_the_current_apollo_prefix(self) -> None:
        for name in READMES:
            with self.subTest(name=name):
                text = (PROJECT_ROOT / name).read_text(encoding="utf-8")
                self.assertIn("`Ctrl+Q`", text)
                self.assertNotIn("`Ctrl+B`", text, "do not describe the old stock prefix as Apollo's default")

    def test_reference_config_docs_distinguish_gallery_width_from_default(self) -> None:
        for name in (*READMES, "wiki/Configuration.md", "wiki/Configuration-zh-CN.md"):
            with self.subTest(name=name):
                text = (PROJECT_ROOT / name).read_text(encoding="utf-8")
                self.assertIn("`sidebar_width = 40`", text, "name the capture-only override")
                paragraph = next(p for p in text.split("\n\n") if "`sidebar_width = 40`" in p)
                self.assertRegex(paragraph, r"\b56 (?:columns|列)", "distinguish the shipped width beside the override")

    def test_project_uses_claude_cli_without_unused_editor_or_upstream_policy_files(self) -> None:
        for name in (".zed/settings.json", ".pi/extensions/github-issues-autocomplete",
                     ".agents/skills/apollo-throwaway-repro", ".github/APPROVED_CONTRIBUTORS",
                     ".github/MAINTAINERS", "assets/sponsors"):
            self.assertFalse((PROJECT_ROOT / name).exists(), name)
        for name in ("CLAUDE.md", "AGENTS.md", "LICENSE", "NOTICE", "install.sh", "install.ps1",
                     "crates/apollo-app/src/integration/assets/pi/apollo-agent-state.ts", "skills/apollo/SKILL.md"):
            self.assertTrue((PROJECT_ROOT / name).is_file(), name)

    def test_readmes_document_the_paired_download_and_named_runtime(self) -> None:
        for name in READMES:
            text = (PROJECT_ROOT / name).read_text(encoding="utf-8")
            for cmd in ("shasum -a 256 -c SHA256SUMS", "apollo-server --session NAME server", "apollo --session NAME server stop"):
                self.assertIn(cmd, text, name)
        agents = (PROJECT_ROOT / "AGENTS.md").read_text(encoding="utf-8")
        self.assertIn("--bin apollo --bin apollo-server", agents)

    def test_issue_forms_match_apollo_contributor_policy(self) -> None:
        forms = PROJECT_ROOT / '.github' / 'ISSUE_TEMPLATE'
        self.assertTrue((forms / 'feature.yml').is_file(), 'Apollo feature requests need a local issue form')
        for path in forms.glob('*.yml'):
            text = path.read_text(encoding='utf-8')
            self.assertNotIn('github.com/herdrdev/herdr', text, path.name)
            self.assertNotIn('APPROVED_CONTRIBUTORS', text, path.name)

    def test_instruction_entry_points_resolve_to_one_apollo_guide(self) -> None:
        guide = (PROJECT_ROOT / "AGENTS.md").read_text(encoding="utf-8")
        claude = (PROJECT_ROOT / "CLAUDE.md").read_text(encoding="utf-8")
        self.assertEqual(claude.splitlines().count("@AGENTS.md"), 1)
        self.assertIn("[AGENTS.md](AGENTS.md)", claude)
        self.assertIn("[CLAUDE.md](CLAUDE.md)", guide)
        contributing = (PROJECT_ROOT / "CONTRIBUTING.md").read_text(encoding="utf-8")
        for text in (guide, contributing):
            self.assertIn("ForYouzi/apollo-tui", text)
            self.assertIn("python3 scripts/check-wiki.py", text)
        self.assertIn("`wiki/` is the only documentation source", guide)
        self.assertIn("generation-1", guide)
        self.assertIn("scripts/apollo-env.sh", guide)
        self.assertIn("Never retag an existing version", guide)
        self.assertNotIn("does not accept unsolicited", contributing.lower())


if __name__ == "__main__":
    unittest.main()
