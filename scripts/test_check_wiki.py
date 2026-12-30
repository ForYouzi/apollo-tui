"""Checks for scripts/check-wiki.py on small wiki/ trees, and the repository wiki."""
from __future__ import annotations
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

PROJECT_ROOT = Path(__file__).resolve().parent.parent
CHECKER = PROJECT_ROOT / "scripts" / "check-wiki.py"
ZH = "-zh-CN"
BEGIN, END = "<!-- BEGIN GENERATED: pages -->", "<!-- END GENERATED: pages -->"
GOOD = {
    "_Sidebar.md": "<details open>\n<summary><b>English</b></summary>\n\n**User guide**\n\n- [Home](Home)\n- [Usage](Usage)\n\n</details>\n\n"
                   "<details>\n<summary><b>简体中文</b></summary>\n\n**用户手册**\n\n- [首页](Home-zh-CN)\n- [用法](Usage-zh-CN)\n\n</details>\n",
    "Home.md": "# Home\n\n[简体中文](Home-zh-CN) · [Usage](Usage#start) · ![b](https://example.com/b.svg) · "
               f"[web](https://example.com) · [mail](mailto:a@example.com)\n\n## Pages\n\n{BEGIN}\n- [Usage](Usage)\n{END}\n",
    "Home-zh-CN.md": f"# 首页\n\n[English](Home) · [用法](Usage-zh-CN#开始)\n\n## 页面\n\n{BEGIN}\n- [用法](Usage-zh-CN)\n{END}\n",
    "Usage.md": "# Usage\n\n## Start\n\n```sh\n# not a heading\n[no](Missing) <b> [r][x]\n```\n\n"
                "[Home](Home) · [top](#usage) `<b>[x][y]`\n\nPlain [apollo.ui] text.\n",
    "Usage-zh-CN.md": "# 用法\n\n## 开始\n\n[首页](Home-zh-CN)\n",
}
PLAIN = "Plain [apollo.ui] text."
STALE = "stale navigation; run python3 scripts/check-wiki.py --write"

def run_checker(root: Path, *args: str) -> subprocess.CompletedProcess:
    return subprocess.run([sys.executable, str(CHECKER), *args, str(root)], capture_output=True, text=True, encoding="utf-8")

class CheckWikiTest(unittest.TestCase):
    def setUp(self) -> None:
        self.root = Path(tempfile.mkdtemp(prefix="apollo-wiki-test-"))
        for name, text in GOOD.items():
            self.write(name, text)

    def tearDown(self) -> None:
        shutil.rmtree(self.root, ignore_errors=True)

    def write(self, name: str, text: str) -> None:
        path = self.root / "wiki" / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    def mutate(self, name: str, old: str, new: str) -> None:
        self.assertIn(old, GOOD[name])
        self.write(name, GOOD[name].replace(old, new))

    def assert_fails(self, message: str) -> None:
        result = run_checker(self.root)
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn(message, result.stderr)

    def snapshot(self) -> dict[str, bytes]:
        return {p.name: p.read_bytes() for p in (self.root / "wiki").iterdir()}

    def test_good_tree_passes(self) -> None:
        result = run_checker(self.root)
        self.assertEqual((result.returncode, result.stdout), (0, "check-wiki: ok\n"), result.stderr)

    def test_missing_pair_fails_both_ways(self) -> None:
        for gone, other in (("Usage-zh-CN.md", "Usage.md"), ("Usage.md", "Usage-zh-CN.md")):
            with self.subTest(gone=gone):
                (self.root / "wiki" / gone).unlink()
                self.assert_fails(f"wiki/{other}: missing pair wiki/{gone}")
                self.write(gone, GOOD[gone])

    TARGET = "link target must be a bare page, #anchor or URL (no title)"
    HTML = "raw HTML is not allowed outside code"
    SHAPE = "unsupported line shape"
    CASES = (  # (page, old, new, expected message)
        ("Usage-zh-CN.md", "## 开始", "### 开始", "wiki/Usage.md: heading outline [1, 2] differs from wiki/Usage-zh-CN.md [1, 3]"),
        ("Usage.md", "](Home)", "](Gone)", "wiki/Usage.md:10: broken link Gone"),
        ("Usage.md", "](Home)", "](Home.md)", "wiki/Usage.md:10: link Home.md must omit .md"),
        ("Usage.md", "](Home)", "](ftp://e.com)", "wiki/Usage.md:10: unsupported link target ftp://e.com"),
        ("Home.md", "Usage#start", "Usage#stop", "wiki/Home.md:3: no heading #stop in Usage"),
        ("Usage.md", "](#usage)", "](#nope)", "wiki/Usage.md:10: no heading #nope in Usage"),
        ("Usage.md", "](Home)", '](Home "t")', f"wiki/Usage.md:10: {TARGET}"),
        ("Usage.md", "](Home)", "](Home 't')", f"wiki/Usage.md:10: {TARGET}"),
        ("Usage.md", PLAIN, "See [home][h].", "wiki/Usage.md:12: reference-style links are not allowed"),
        ("Usage.md", PLAIN, "See [Home][].", "wiki/Usage.md:12: reference-style links are not allowed"),
        ("Usage.md", PLAIN, "[h]: Home", "wiki/Usage.md:12: reference definitions are not allowed"),
        ("Usage.md", PLAIN, "[[x]](Home)", "wiki/Usage.md:12: unsupported link syntax"),
        ("Usage.md", PLAIN, "![logo](logo.png)", "wiki/Usage.md:12: images must use an absolute https URL"),
        ("Usage.md", PLAIN, "![logo](http://e.com/a.png)", "wiki/Usage.md:12: images must use an absolute https URL"),
        ("Usage.md", PLAIN, '<img src="https://e.com/a.png"/>', f"wiki/Usage.md:12: {HTML}"),
        ("Usage.md", PLAIN, '<a href="Home">x</a>', f"wiki/Usage.md:12: {HTML}"),
        ("Usage.md", PLAIN, "<https://example.com>", f"wiki/Usage.md:12: {HTML}"),
        ("Usage.md", PLAIN, "<!-- x -->", f"wiki/Usage.md:12: {HTML}"),
        ("Home.md", "[简体中文]", "<details> [简体中文]", f"wiki/Home.md:3: {HTML}"),
        ("_Sidebar.md", "- [Home](Home)", "- <i>x</i> [Home](Home)", f"wiki/_Sidebar.md:6: {HTML}"),
        ("Home.md", "[Usage](Usage#start)", "\\[Usage](Usage#start)", "wiki/Home.md:3: escaped brackets are not allowed"),
        ("Usage.md", PLAIN, "Use `\\[` here.", "wiki/Usage.md:12: escaped brackets are not allowed"),
        ("Usage.md", PLAIN, "> [ref]: Missing", "wiki/Usage.md:12: blockquotes are not allowed"),
        ("Usage.md", PLAIN, "  ## English-only section", "wiki/Usage.md:12: indented headings are not allowed"),
        ("Usage.md", PLAIN, "English only\n---", f"wiki/Usage.md:13: {SHAPE}"),
        ("Usage.md", PLAIN, "***", f"wiki/Usage.md:12: {SHAPE}"),
        ("Usage.md", PLAIN, "    [x](Home)", f"wiki/Usage.md:12: {SHAPE}"),
        ("Usage.md", PLAIN, "\t```\n[x](Home)", f"wiki/Usage.md:12: {SHAPE}"),
        ("Usage.md", PLAIN, "- ## hidden", f"wiki/Usage.md:12: {SHAPE}"),
        ("Usage.md", PLAIN, "- [h]: Gone", f"wiki/Usage.md:12: {SHAPE}"),
        ("Usage.md", PLAIN, "-\t## English only", "wiki/Usage.md:12: tabs are not allowed"),
        ("Usage.md", PLAIN, "Plain\ttext.", "wiki/Usage.md:12: tabs are not allowed"),
        ("Usage.md", PLAIN, "```\ncode\n  ```\n[x](Home)\n```", f"wiki/Usage.md:14: {SHAPE}"),
        ("Usage.md", PLAIN, "Run ``a`` now.", "wiki/Usage.md:12: multi-backtick code spans are not allowed"),
        ("Usage.md", PLAIN, "Run \\` [x](Gone) `b`.", "wiki/Usage.md:12: unbalanced code span"),
        ("Usage.md", PLAIN, "Run \\` [x](Gone) \\`.", "wiki/Usage.md:12: unbalanced code span"),
        ("Usage.md", PLAIN, "Run `a\nb` [x](Gone) `c`.", "wiki/Usage.md:12: unbalanced code span"),
        ("Usage.md", PLAIN, "Run `a\nb` [x](Gone) `c`.", "wiki/Usage.md:13: unbalanced code span"),
        ("_Sidebar.md", "](Usage-zh-CN)", "](https://example.com)", f"wiki/_Sidebar.md: {STALE}"),
        ("Home.md", "- [Usage](Usage)\n", "- [Usage](Usage#start)\n", f"wiki/Home.md: {STALE}"),
        ("Home-zh-CN.md", "- [用法](Usage-zh-CN)\n", "", f"wiki/Home-zh-CN.md: {STALE}"),
    )

    def test_each_mutation_fails_with_its_message(self) -> None:
        for page, old, new, message in self.CASES:
            with self.subTest(page=page, new=new):
                self.mutate(page, old, new)
                self.assert_fails(message)
                self.write(page, GOOD[page])

    def test_backtick_in_a_fence_info_string_is_not_a_fence(self) -> None:
        self.mutate("Usage.md", PLAIN, "```x```\n[x](Gone)")
        self.assert_fails("wiki/Usage.md:12: multi-backtick code spans are not allowed")
        self.assert_fails("wiki/Usage.md:13: broken link Gone")

    def test_tab_indented_closing_fence_is_code(self) -> None:
        self.mutate("Usage.md", PLAIN, "```\ncode\n\t```\n```\n[x](Gone)")
        self.assert_fails("wiki/Usage.md:16: broken link Gone")

    def test_two_space_list_continuation_passes(self) -> None:
        self.mutate("Usage.md", PLAIN, "- item\n  continued, see [Home](Home)")
        result = run_checker(self.root)
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_repeated_headings_take_the_next_free_suffix(self) -> None:
        self.write("Usage.md", GOOD["Usage.md"] + "\n## Start-1\n\n## Start\n")
        self.write("Usage-zh-CN.md", GOOD["Usage-zh-CN.md"] + "\n## 开始-1\n\n## 开始\n")
        self.mutate("Home.md", "Usage#start", "Usage#start-2")
        self.assertEqual(run_checker(self.root).returncode, 0)
        self.mutate("Home.md", "Usage#start", "Usage#start-3")
        self.assert_fails("wiki/Home.md:3: no heading #start-3 in Usage")

    def test_write_regenerates_stale_navigation(self) -> None:
        self.write("Extra.md", "# Extra\n")
        self.write("Extra-zh-CN.md", "# 额外\n")
        (self.root / "wiki" / "_Sidebar.md").unlink()
        self.assert_fails("wiki/_Sidebar.md: missing")
        self.assert_fails(f"wiki/Home.md: {STALE}")
        self.assert_fails(f"wiki/Home-zh-CN.md: {STALE}")
        result = run_checker(self.root, "--write")
        self.assertEqual((result.returncode, result.stdout), (0, "check-wiki: ok\n"), result.stderr)
        self.assertEqual(run_checker(self.root).returncode, 0)
        wiki = self.root / "wiki"
        self.assertEqual((wiki / "_Sidebar.md").read_text(encoding="utf-8"), GOOD["_Sidebar.md"]
                         .replace("- [Usage](Usage)\n", "- [Usage](Usage)\n- [Extra](Extra)\n")
                         .replace("- [用法](Usage-zh-CN)\n", "- [用法](Usage-zh-CN)\n- [额外](Extra-zh-CN)\n"))
        self.assertEqual((wiki / "Home.md").read_text(encoding="utf-8"),
                         GOOD["Home.md"].replace("- [Usage](Usage)\n", "- [Extra](Extra)\n- [Usage](Usage)\n"))
        self.assertEqual((wiki / "Home-zh-CN.md").read_text(encoding="utf-8"),
                         GOOD["Home-zh-CN.md"].replace("- [用法](Usage-zh-CN)\n", "- [额外](Extra-zh-CN)\n- [用法](Usage-zh-CN)\n"))

    def test_pages_markers_sit_once_each_in_order_outside_code_under_pages(self) -> None:
        block = f"{BEGIN}\n- [Usage](Usage)\n{END}\n"
        for bad in (GOOD["Home.md"].replace(block, "- [Usage](Usage)\n"),
                    GOOD["Home.md"].replace(block, f"```\n{block}```\n"),
                    GOOD["Home.md"].replace(f"## Pages\n\n{block}", f"{block}\n## Pages\n"),
                    GOOD["Home.md"].replace(block, f"{END}\n- [Usage](Usage)\n{BEGIN}\n"),
                    GOOD["Home.md"] + f"\n```\n{BEGIN}\n```\n",
                    # A fence line with an info string never closes a fence: the block is code.
                    GOOD["Home.md"].replace(block, f"```sh\n```sh\n{block}```\n")):
            with self.subTest(bad=bad):
                self.write("Home.md", bad)
                self.assert_fails(f"wiki/Home.md: needs {BEGIN} then {END}, once each, outside code, under ## Pages")

    def test_write_refuses_before_writing_anything(self) -> None:
        self.write("Extra.md", "# Extra\n")
        self.write("Extra-zh-CN.md", "# 额外\n")
        self.mutate("Home.md", f"## Pages\n\n{BEGIN}", f"{BEGIN}")
        before = self.snapshot()
        result = run_checker(self.root, "--write")
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("wiki/Home.md: needs", result.stderr)
        self.assertEqual(self.snapshot(), before)

    def test_unpublishable_pages_fail(self) -> None:
        (self.root / "wiki" / "_Sidebar.md").unlink()
        self.write("deep/Page.md", "# Deep\n")
        self.write(".Hidden.md", "# Hidden\n")
        self.assert_fails("wiki/_Sidebar.md: missing")
        self.assert_fails("wiki/deep/Page.md: nested pages are not published")
        self.assert_fails("wiki/.Hidden.md: page names must not start with '.'")

    def test_symlinked_page_fails(self) -> None:
        (self.root / "wiki" / "Usage-zh-CN.md").unlink()
        try:
            os.symlink(self.root / "outside.md", self.root / "wiki" / "Usage-zh-CN.md")
        except OSError:
            self.skipTest("symlinks unavailable")
        (self.root / "outside.md").write_text(GOOD["Usage-zh-CN.md"], encoding="utf-8")
        self.assert_fails("wiki/Usage-zh-CN.md: pages must be regular files, not symlinks")
        (self.root / "wiki" / "_Sidebar.md").unlink()
        os.symlink(self.root / "outside.md", self.root / "wiki" / "_Sidebar.md")
        self.assertEqual(run_checker(self.root, "--write").returncode, 1)
        self.assertEqual((self.root / "outside.md").read_text(encoding="utf-8"), GOOD["Usage-zh-CN.md"])

REQUIRED_PAGES = ["Home", "Wiki-Publication", "Install", "Usage", "Remote", "Configuration", "Keybindings"]

def snake(name: str) -> str:
    return re.sub(r"(?<=[a-z0-9])([A-Z])", r"_\1", name).lower()

class RepositoryWikiTest(unittest.TestCase):
    def read(self, name: str) -> str:
        return (PROJECT_ROOT / "wiki" / name).read_text(encoding="utf-8")

    def test_repository_wiki_passes(self) -> None:
        result = run_checker(PROJECT_ROOT)
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_spec_pages_exist_in_both_languages(self) -> None:
        self.assertEqual([f"{s}{z}.md" for s in REQUIRED_PAGES for z in ("", ZH)
                          if not (PROJECT_ROOT / "wiki" / f"{s}{z}.md").is_file()], [])

    def test_both_install_guides_verify_pair_and_address_the_named_listener(self) -> None:
        for page in ("Install.md", "Install-zh-CN.md"):
            text = self.read(page)
            for token in ("apollo-server --version", "apollo-server --session NAME server", "apollo --session NAME server stop",
                          "apollo --session NAME server", "apollo session list --json", "session.json", "session-history.json", "v3"):
                self.assertIn(token, text, page)
            self.assertLess(text.index("shasum -a 256 -c SHA256SUMS"), text.index("unzip "), page)
        for page in ("Usage.md", "Usage-zh-CN.md"):
            self.assertIn("apollo-server", self.read(page), page)
        for page in ("Remote.md", "Remote-zh-CN.md"):
            self.assertIn("releases/latest/download/install.sh", self.read(page), page)

    def test_deleting_install_safety_guidance_in_either_locale_fails(self) -> None:
        # Remove just the operative clause, leaving the commands and headings intact.
        clauses = (
            ("attaches to a compatible listener first", "已有服务兼容，就会优先连接"),
            ("A missing sibling is an error", "缺少该文件时会报错"),
            ("installs it there](Remote#add-a-machine) only after you confirm", "只有在你确认它显示的命令后，才会[在那里安装它]"),
            ("ends the named session’s panes and live processes", "终止指定会话的窗格及其活动进程"),
            ("don’t remove sockets or overwrite running executables", "不要删除套接字或覆盖运行中的程序"),
            ("Back up `session.json`", "备份到会话外的私有目录"),
            ("previous matching pair", "切回上一对匹配的程序"),
            ("restore the matching backed-up snapshot and history while the listener is stopped", "在服务停止时还原配套的快照和历史备份"),
        )
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            shutil.copytree(PROJECT_ROOT / "wiki", root / "wiki")
            for i, page in enumerate(("Install.md", "Install-zh-CN.md")):
                path = root / "wiki" / page
                original = self.read(page)
                for pair in clauses:
                    with self.subTest(page=page, clause=pair[i]):
                        self.assertIn(pair[i], original)
                        path.write_text(original.replace(pair[i], ""), encoding="utf-8")
                        result = run_checker(root)
                        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
                        self.assertIn(f"wiki/{page}: missing install safety guidance", result.stderr)
                    path.write_text(original, encoding="utf-8")

    def test_sidebar_english_open_chinese_folded(self) -> None:
        english, _, chinese = self.read("_Sidebar.md").partition("<details>\n<summary><b>简体中文</b></summary>")
        self.assertTrue(english.startswith("<details open>\n<summary><b>English</b></summary>"))
        self.assertTrue(chinese, "the Chinese section must be a folded <details>")
        self.assertEqual([t for t in re.findall(r"\]\(([^)]+)\)", english) if t.endswith(ZH)], [])
        self.assertEqual([t for t in re.findall(r"\]\(([^)]+)\)", chinese) if not t.endswith(ZH)], [])

    def test_sidebar_groups_every_page_once_in_its_own_language(self) -> None:
        en, zh = self.read("_Sidebar.md").split("<details>\n<summary><b>简体中文</b></summary>")
        for content, suffix, headings in [(en, "", ("User guide", "Build and contribute")),
                                          (zh, ZH, ("用户手册", "构建与贡献"))]:
            for heading in headings:
                self.assertIn(f"**{heading}**", content)
            links = re.findall(r"\]\(([^)]+)\)", content)
            expected = {p.stem for p in (PROJECT_ROOT / "wiki").glob("*.md")
                        if p.stem != "_Sidebar" and p.stem.endswith(ZH) == bool(suffix)}
            self.assertCountEqual(links, expected)
            self.assertIn("Development" + suffix, links)

    def test_configuration_documents_every_key_value_and_default(self) -> None:
        source = (PROJECT_ROOT / "crates/apollo-app/src/config/apollo.rs").read_text(encoding="utf-8")
        pills = (PROJECT_ROOT / "crates/apollo-app/src/client/shell/pills.rs").read_text(encoding="utf-8")
        block = lambda kind, name: re.search(rf"pub {kind} {name} \{{(.*?)\n\}}", source, re.S).group(1)
        fields = lambda struct: dict(re.findall(r"pub (\w+): (.+),", block("struct", struct)))
        names = {"type"}
        for struct in ("ApolloUiConfig", "ApolloTabStyles", "ApolloTabStyle", "ApolloPillConfig", "SidebarIconsConfig"):
            names |= set(fields(struct)) - {"kind"}
        for enum in ("HostHyperlinksConfig", "HostCwdConfig", "LinkDetectConfig", "ApolloPillKind"):
            names |= {snake(v) for v in re.findall(r"^\s+([A-Z]\w*),", block("enum", enum), re.M)}
        keys = {}
        body = re.search(r"impl Default for ApolloUiConfig \{(.*?)\n\}", source, re.S).group(1)
        # Only the Self fields, not the nested default pills. Conditional values
        # describe the Apollo client, not the server's unused client settings.
        for key, expr in re.findall(r"^ {12}(\w+): (.+)$", body, re.M):
            expr = expr.rstrip(",")
            if key == "sidebar_icons":
                self.assertEqual(expr, "SidebarIconsConfig::default()")
                self.assertTrue(all(ty == "Option<String>" for ty in fields("SidebarIconsConfig").values()))
                continue
            if m := re.fullmatch(r"(\w+Config)::default\(\)", expr):
                keys[key] = '`"%s"`' % snake(re.search(r"#\[default\]\s*(\w+)", block("enum", m.group(1))).group(1))
            elif m := re.fullmatch(r'Some\("([^"]*)"\.into\(\)\)', expr):
                keys[key] = f'`"{m.group(1)}"`'
            elif m := re.fullmatch(r'"(.*)"\.to_string\(\)', expr):
                keys[key] = f'`"{m.group(1)}"`'
            elif m := re.fullmatch(r'apollo\.then\(\|\| "([^"]*)"\.into\(\)\)', expr):
                keys[key] = f'`"{m.group(1)}"`'
            elif m := re.fullmatch(r'apollo\.then\(\|\| (\[.*\])\)', expr):
                keys[key] = f'`{m.group(1).replace(".into()", "")}`'
            elif m := re.search(rf"{key}: if apollo \{{\s*\w+Config::(\w+)", body):
                keys[key] = '`"%s"`' % snake(m.group(1))
            elif m := re.fullmatch(r'if apollo \{ "([^"]*)" \} else \{ "[^"]*" \}\.to_string\(\)', expr):
                keys[key] = f'`"{m.group(1)}"`'
            elif expr == "!apollo":
                keys[key] = "`false`"
            elif key not in ("tab_icons", "tab_style", "tab_bar_left", "tab_bar_right"):
                self.fail(f"unhandled Apollo default: {key} = {expr}")
        style_body = re.search(r"impl Default for ApolloTabStyles \{(.*?)\n\}", source, re.S).group(1)
        styles = dict(re.findall(r"(\w+): ApolloTabStyle \{(.*?)\n\s*\}", style_body, re.S))
        self.assertEqual(set(styles), set(fields("ApolloTabStyles")))
        self.assertEqual(list(fields("ApolloTabStyle")), ["fg", "bg", "bold"])
        pill = {f: "—" for f, ty in fields("ApolloPillConfig").items() if ty.startswith("Option<")}
        pill["format"] = '`"%s"`' % re.search(r'DEFAULT_DATETIME_FORMAT: &str = "([^"]+)"', pills).group(1)
        self.assertEqual(fields("ApolloPillConfig")["pad"], "i64")
        pill["pad"] = "`0`"
        self.assertIn("tab_icons: default_tab_icons()", body)
        icons = re.search(r"fn default_tab_icons\(\).*?\n    \[(.*?)\]", source, re.S).group(1)
        icons = [f'`{agent} = "{icon}"`' for agent, icon in re.findall(r'\("([^"]+)", "([^"]+)"\)', icons)]
        for page in ("Configuration.md", "Configuration-zh-CN.md"):
            text = self.read(page)
            self.assertEqual(sorted(n for n in names if not re.search(rf'`"?{n}"?`', text)), [], page)
            zh = page.endswith("-zh-CN.md")
            expected_keys = keys | {
                "tab_icons": ("、" if zh else ", ").join(icons),
                "sidebar_icons": "内置 Nerd Font 文件夹、笔记本电脑和服务器图标，以及 `>_`" if zh else "built-in Nerd Font folders, laptop and server, and `>_`",
                "tab_style": "下表中的颜色" if zh else "colors listed below",
                "tab_bar_left": "一个带样式的 `session` 胶囊标签" if zh else "one styled `session` pill",
                "tab_bar_right": "一个带样式的 `datetime` 胶囊标签" if zh else "one styled `datetime` pill",
            }
            self.assertEqual(set(expected_keys), set(fields("ApolloUiConfig")))
            parts = text.split("\n## ")
            rows = [dict(re.findall(r"^\| `(\w+)` \|.*\| ([^|]*?) \|$", part, re.M)) for part in parts]
            for section, expected in ((2, expected_keys), (4, pill)):
                self.assertEqual({k: rows[section].get(k) for k in expected}, expected, f"{page} section {section}")
            style_rows = dict((name, (fg, bg, bold)) for name, fg, bg, bold in re.findall(
                r"^\| `(\w+)` \| (.*?) \| (.*?) \| (.*?) \|$", parts[3], re.M))
            for name, values in styles.items():
                expected = []
                for field in fields("ApolloTabStyle"):
                    expr = re.search(rf"{field}: (.*),", values).group(1)
                    if expr == "None":
                        expected.append("未设置" if zh else "unset")
                    else:
                        value = re.fullmatch(r"Some\((.*)\)", expr).group(1).replace(".into()", "")
                        expected.append(f"`{value}`")
                self.assertEqual(style_rows.get(name), tuple(expected), f"{page} {name}")

    def test_keybindings_pages_share_one_generated_table(self) -> None:
        begin, end = "<!-- BEGIN GENERATED: keybindings -->", "<!-- END GENERATED: keybindings -->"
        tables = []
        for page in ("Keybindings.md", "Keybindings-zh-CN.md"):
            text = self.read(page)
            self.assertEqual((text.count(begin), text.count(end)), (1, 1), page)
            tables.append(text.split(begin, 1)[1].split(end, 1)[0])
        self.assertEqual(tables[0], tables[1])

    def test_publication_page_documents_rollout_and_verification(self) -> None:
        for page in ("Wiki-Publication.md", "Wiki-Publication-zh-CN.md"):
            text = self.read(page)
            for needle in ("`Home`", "Restrict editing to collaborators only", "ref: master",
                           "gh run list --workflow=publish-wiki.yml", '--event push --commit "$merge_sha"',
                           "apollo-tui.wiki.git", 'ls-tree -r "$merge_sha:wiki"', "ls-tree -r HEAD",
                           "LC_ALL=C sort", "diff <(", "exit 1"):
                self.assertIn(needle, text, page)
            for gone in ("cmp -s", "find ."):  # trees only: never read checked-out files
                self.assertNotIn(gone, text, page)

if __name__ == "__main__":
    unittest.main()
