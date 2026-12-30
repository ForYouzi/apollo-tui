"""Checks for scripts/apollo-screenshots.sh: tmux isolation and the privacy gate.

The gate runs on its own with `--privacy-check DIR`; these tests feed it files
in a temp dir. Files that should fail carry the caller's real user name, which
stays in the temp dir and never reaches the output.
"""

from __future__ import annotations

import getpass
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from scripts.test_apollo_accept import ISOLATED_SOCKET, REAL_CONFIG, TMUX_CALL, code_lines


PROJECT_ROOT = Path(__file__).resolve().parent.parent
SHOTS = PROJECT_ROOT / "scripts" / "apollo-screenshots.sh"
BASH = shutil.which("bash") or "/bin/bash"


class ScreenshotScriptGrepTest(unittest.TestCase):
    @staticmethod
    def grep_row(pattern: str, row: str) -> subprocess.CompletedProcess:
        # Git for Windows grep 3.0 rejects non-BMP UTF-8 in multibyte mode.
        # Match complete literal byte sequences and keep Unicode out of argv.
        with tempfile.TemporaryDirectory(prefix="apollo-capture-pattern-") as root:
            Path(root, "pattern.txt").write_bytes((pattern + "\n").encode("utf-8"))
            return subprocess.run(
                ["grep", "-Eq", "-f", "pattern.txt"], cwd=root,
                input=row + "\n", encoding="utf-8",
                env={**os.environ, "LC_ALL": "C"},
            )

    def test_every_tmux_call_uses_the_isolated_socket(self) -> None:
        offenders = [
            f"{number}: {line.strip()}"
            for number, line in code_lines(SHOTS)
            for match in TMUX_CALL.finditer(line)
            if not match.group("rest").startswith(ISOLATED_SOCKET)
        ]
        self.assertEqual(offenders, [])

    @unittest.skipIf(os.name == "nt", "capture cleanup uses a Unix shell")
    def test_cleanup_stops_the_cores_of_both_computers(self) -> None:
        for path in (SHOTS, SHOTS.with_name("apollo-accept.sh")):
            text = path.read_text(encoding="utf-8")
            cleanup = "stop_servers() {" + text.split("stop_servers() {", 1)[1].split("\n}\n", 1)[0] + "\n}\n"
            script = '''tm() { echo "tmux:$*" >&3; }
remote_env_run() { echo "remote:$*" >&3; }
apollo_env_run() { echo "local:$*" >&3; }
''' + cleanup + "stop_servers 3>&1"
            with self.subTest(script=path.name):
                result = subprocess.run([BASH, "-c", script], capture_output=True, encoding="utf-8",
                                        env={**os.environ, "CORE": "core"})
                self.assertEqual(result.returncode, 0, result.stderr)
                # The other one has to end last: the core here dials it again and so starts it.
                self.assertEqual(result.stdout.splitlines(), [
                    "tmux:kill-server", "local:core server stop",
                    "remote:core server stop", "remote:env APC_SESSION=lab core server stop",
                ])

    def test_gallery_explicitly_sets_its_40_column_width(self) -> None:
        text = SHOTS.read_text(encoding="utf-8")
        self.assertIn("/^[[]ui[]]$/a", text)
        self.assertIn("sidebar_width = 40", text)

    @unittest.skipIf(os.name == "nt", "capture config assembly uses Unix shell fixtures")
    def test_capture_uses_safe_current_icons_without_changing_shipped_defaults(self) -> None:
        import tomllib
        text = SHOTS.read_text(encoding="utf-8")
        start = text.index("{\n    # This demo runs both endpoints")
        end = text.index('} >"$AE_CONFIG"', start) + len('} >"$AE_CONFIG"')
        with tempfile.TemporaryDirectory(prefix="apollo-capture-config-") as root:
            config = Path(root) / "capture.toml"
            fixture = PROJECT_ROOT / "crates/apollo-app/tests/fixtures/dot_configs_apollo.toml"
            result = subprocess.run([BASH, "-c", text[start:end]], capture_output=True, encoding="utf-8",
                env={**os.environ, "HERE": str(SHOTS.parent), "FIXTURE": str(fixture), "AE_CONFIG": str(config)})
            self.assertEqual(result.returncode, 0, result.stderr)
            staged = tomllib.loads(config.read_text(encoding="utf-8"))
            original = tomllib.loads(fixture.read_text(encoding="utf-8"))
            self.assertEqual(staged["ui"]["sidebar_width"], 40)
            self.assertEqual(staged["theme"], original["theme"])
            self.assertEqual(staged["keys"], original["keys"])
            self.assertEqual(original["apollo"]["ui"]["tab_icons"]["claude"], "")
            self.assertEqual(staged["apollo"]["ui"]["tab_icons"]["claude"], "")
            icons = tomllib.loads((SHOTS.parent / "fixtures/apollo-capture-icons.toml").read_text(encoding="utf-8"))
            self.assertEqual(set(icons), {"apollo"})
            self.assertEqual(set(icons["apollo"]), {"ui"})
            self.assertEqual(set(icons["apollo"]["ui"]), {"tab_icons"})
            for key, glyph in icons["apollo"]["ui"]["tab_icons"].items():
                self.assertRegex(key, r"^[a-z_]+$")
                self.assertEqual(len(glyph), 1)
                self.assertTrue(0xe000 <= ord(glyph) <= 0xf8ff or 0xf0000 <= ord(glyph) <= 0xffffd)

    def test_capture_requires_st_helens_faces_and_stages_them_privately(self) -> None:
        text = SHOTS.read_text(encoding="utf-8")
        preflight = text.split("# Resolve the fonts before isolation.", 1)[1].split("\n", 1)[1].split("# --- isolated world", 1)[0]
        staging = text.split('guard_dir "$T/render-fonts"', 1)[1].split('cat >"$T/render-fonts.conf"', 1)[0]
        styles = ["Regular", "Bold", "Italic", "Bold Italic"]
        for substitute in ["", "family", "icons", "signs", "marks", *styles]:
            with self.subTest(substitute=substitute), tempfile.TemporaryDirectory(prefix="apollo-font-check-") as root:
                # Invoke the actual shell preflight against a fake font matcher.
                # No installed fonts or shared cache is needed by CI.
                script = r'''
set -e
fc-match() {
    local format="$2" pattern="$3" family style file
    if [[ "$pattern" == Symbols* ]]; then
        family='Symbols Nerd Font Mono'; style='Regular'; file=icons
        [ "$SUBSTITUTE" != icons ] || family=Fallback
    elif [[ "$pattern" == Menlo:* ]]; then
        family=Menlo; style=Regular; file=signs
        [ "$SUBSTITUTE" != signs ] || family=Fallback
    elif [[ "$pattern" == 'Apple Symbols:'* ]]; then
        family='Apple Symbols'; style=Regular; file=marks
        [ "$SUBSTITUTE" != marks ] || family=Fallback
    else
        family='Rec Mono St.Helens'; style="${pattern#*:style=}"; file="$style"
        [ "$SUBSTITUTE" != family ] || family=Fallback
        [ "$SUBSTITUTE" != "$style" ] || style=Fallback
    fi
    case "$format" in
        '%{family}') printf '%s' "$family" ;;
        '%{style}') printf '%s' "$style" ;;
        '%{family}|%{style}') printf '%s|%s' "$family" "$style" ;;
        '%{file}') printf '%s/%s.ttf' "$T" "$file" ;;
        *) exit 70 ;;
    esac
}
fc-list() { :; }
die() { echo "$*" >&2; exit 2; }
guard_dir() { mkdir -p "$1"; }
''' + preflight + '\nguard_dir "$T/render-fonts"\n' + staging
                for face in ["icons", "signs", "marks", *styles]:
                    Path(root, face + ".ttf").write_bytes(face.encode("ascii"))
                result = subprocess.run([BASH, "-c", script], capture_output=True, encoding="utf-8",
                    env={**os.environ, "T": Path(root).as_posix(), "SUBSTITUTE": substitute})
                if substitute:
                    self.assertNotEqual(result.returncode, 0, "font substitution must fail")
                    missing = {"icons": "Symbols Nerd Font Mono", "signs": "Menlo",
                               "marks": "Apple Symbols"}.get(substitute, "Rec Mono St.Helens")
                    self.assertIn(missing, result.stderr)
                else:
                    self.assertEqual(result.returncode, 0, result.stderr)
                    staged = {p.name: p.read_bytes() for p in Path(root, "render-fonts").iterdir()}
                    self.assertEqual(staged, {"icons.ttf": b"icons", "text.ttf": b"Regular", "bold.ttf": b"Bold",
                                              "italic.ttf": b"Italic", "bold-italic.ttf": b"Bold Italic",
                                              "signs.ttc": b"signs", "marks.ttf": b"marks"})

    def test_the_rasterizer_asks_fontconfig_for_the_faces(self) -> None:
        # CoreText misses the upright faces of St.Helens, and nothing says so.
        calls = [line for _, line in code_lines(SHOTS) if '"$RSVG" -w 1600' in line]
        self.assertEqual(len(calls), 1)
        self.assertIn('PANGOCAIRO_BACKEND=fc FONTCONFIG_FILE="$T/render-fonts.conf"', calls[0])

    def test_gallery_renders_every_scene(self) -> None:
        loop = next(
            line for _, line in code_lines(SHOTS) if line.startswith("for name in ")
        )
        rendered = set(loop.split(" in ", 1)[1].split(";", 1)[0].split())
        expected = {
            "hero", "prefix", "links", "workspace-tree", "command-palette",
            "shortcut-help", "navigator", "split", "zoom", "remote",
            "ledger-overview", "ledger-folded", "ledger-long-names",
            "ledger-reconnecting", "focus-single", "focus-preview", "focus-blocked",
            "start-agent", "agent-children", "agent-message", "agent-keys", "background-agents",
        }
        self.assertEqual(rendered, expected)

    def test_capture_waits_match_layered_headers_and_item_markers(self) -> None:
        waits = {
            message: pattern or selected
            for pattern, selected, message in re.findall(
                r"(?:wait_for ui '([^']+)' \d+|select_tree_row ui '([^']+)').*?(?:scene_failed ui|die) \"([^\"]+)\"",
                SHOTS.read_text(encoding="utf-8"),
            )
        }
        examples = {
            "idle pane title missing": "│     Claude Code                 1s ",
            "single agent workspace missing": "│  apollo-demo              main",
            "scope action redirected input": "│    builder               ● working ",
            "cancel changed the original workspace": "│    builder               ● working ",
            "named workspace did not open": "│  named-demo ",
            "fixture workspaces did not round-trip": "│    builder               ● working ",
            "reviewer not previewed in index": "│ >  󰏿 reviewer              ! blocked",
            "preview moved input focus": "│    builder               ● working ",
            "blocked reviewer is not pinned": "│   󰏿 reviewer              ! blocked ",
            "builder not focused": "│    builder               ● working ",
            "builder is not the input pane": "│    builder               ● working ",
            "workspace selection is not visible": "│> apollo-demo              main",
            "builder is not selected": "│ >   builder               ● working",
            "review workspace not selected": "│> release-review           main",
            "folded review lost its urgency": "│  release-review      1·blocked",
            "folded index lost hidden urgency": "│  release-review      1·blocked",
            "workspace picker did not return": "│> apollo-demo              main",
            "folded workspace not selected": "│> release-review      1·blocked",
            "unfold did not restore the reviewer": "│    󰏿 reviewer              ! blocked",
            "long label did not preserve state": "│    integration-…         ● working ",
        }
        for message, row in examples.items():
            variants = [row]
            if message == "unfold did not restore the reviewer":
                variants.append(row.replace("│   ", "│ > ", 1))
            if row.startswith(("│ ", "│ ")):
                variants.append(row.replace("│ ", "│>", 1))
            for variant in variants:
                with self.subTest(message=message, row=variant):
                    result = self.grep_row(waits[message], variant)
                    self.assertEqual(result.returncode, 0, waits[message])
            if re.match(r"│[ >][]", row):
                result = self.grep_row(waits[message], row[:3] + " " + row[3:])
                self.assertEqual(result.returncode, 1, "header has only one marker cell")

    def test_unicode_capture_waits_do_not_depend_on_windows_pipe_encoding(self) -> None:
        with mock.patch("subprocess._text_encoding", return_value="cp1252"):
            self.test_capture_waits_match_layered_headers_and_item_markers()

    def test_unicode_capture_waits_do_not_depend_on_parent_c_locale(self) -> None:
        with mock.patch.dict(os.environ, {"LC_ALL": "C", "LANG": "C"}):
            self.test_capture_waits_match_layered_headers_and_item_markers()

    def test_non_bmp_capture_icons_do_not_cross_the_native_argv_boundary(self) -> None:
        run = subprocess.run
        def lossy_argv(args, **kwargs):
            if "-f" in args:
                pattern_file = Path(kwargs["cwd"], args[args.index("-f") + 1])
                self.assertNotIn(b"\r", pattern_file.read_bytes(), "patterns require LF on Windows too")
            args = ["".join(char if ord(char) <= 0xFFFF else "?" for char in arg) for arg in args]
            return run(args, **kwargs)
        with mock.patch("subprocess.run", side_effect=lossy_argv):
            self.test_capture_waits_match_layered_headers_and_item_markers()

    def test_capture_patterns_match_whole_utf8_sequences_in_byte_mode(self) -> None:
        run = subprocess.run
        def byte_mode(args, **kwargs):
            kwargs["env"] = {**kwargs.get("env", os.environ), "LC_ALL": "C"}
            return run(args, **kwargs)
        with mock.patch("subprocess.run", side_effect=byte_mode):
            self.test_capture_waits_match_layered_headers_and_item_markers()

    def test_navigator_boundary_matches_complete_divider_not_its_first_byte(self) -> None:
        text = SHOTS.read_text(encoding="utf-8")
        line = next(line for line in text.splitlines() if "changes pane detail not visible" in line)
        pattern = re.search(r'wait_for ui "([^"]+)"', line).group(1).replace("$P2", "w1:p2")
        for suffix, code in [("", 0), (" ", 0), ("│", 0), ("●", 1), ("┃", 1), ("x", 1)]:
            with self.subTest(suffix=suffix):
                self.assertEqual(self.grep_row(pattern, " / changes / w1:p2" + suffix).returncode, code)

    def test_real_capture_helpers_set_the_byte_locale(self) -> None:
        text = SHOTS.read_text(encoding="utf-8")
        for name in ("wait_for", "select_tree_row"):
            with self.subTest(helper=name):
                helper = re.search(rf"(?ms)^{name}\(\) \{{\n.*?^\}}", text).group()
                script = '''date() { echo 0; }
seq() { echo 1; }
cap() { echo fixture; }
grep() { [ "$LC_ALL" = C ]; }
sleep() { exit 88; }
tm() { exit 89; }
''' + helper + f'\n{name} fixture fixture 0\n'
                result = subprocess.run([BASH, "-c", script], capture_output=True, encoding="utf-8", timeout=5,
                                        env={**os.environ, "LC_ALL": "C.UTF-8"})
                self.assertEqual(result.returncode, 0, f"{name} must set LC_ALL=C on grep")

    def test_workspace_selection_walks_past_terminal_rows_with_a_bound(self) -> None:
        text = SHOTS.read_text(encoding="utf-8")
        helper = re.search(r"(?ms)^select_tree_row\(\) \{\n.*?^\}", text)
        self.assertIsNotNone(helper, "capture navigation needs a bounded rendered-target walk")
        script = r'''
SESSION=shots
row=0
cap() {
    case $row in
        0) echo ' >  builder' ;;
        1|2) echo ' >  terminal' ;;
        3) echo '>folder release-review' ;;
        *) echo '> unknown' ;;
    esac
}
tm() { row=$((row + 1)); }
wait_for() { cap "$1" | grep -Eq "$2"; }
'''+ helper.group() + r'''
select_tree_row ui 'release-review' || exit 10
[ "$row" = 3 ] || exit 11
row=0
select_tree_row ui 'MISSING-WORKSPACE' && exit 12
[ "$row" -le 40 ] || exit 13
exit 0
'''
        # Git Bash starts a new process for every grep in the missing-row walk.
        # The shell assertions above bound the number of steps, not the wall time.
        result = subprocess.run([BASH, "-c", script], capture_output=True, encoding="utf-8",
                                timeout=60 if os.name == "nt" else 5)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(text.count("select_tree_row ui '│>(|) release-review"), 2)

    def test_script_never_names_the_real_apollo_config(self) -> None:
        offenders = [
            f"{number}: {line.strip()}"
            for number, line in code_lines(SHOTS)
            if REAL_CONFIG.search(line)
        ]
        self.assertEqual(offenders, [])


class CaptureStyleTest(unittest.TestCase):
    """Run the real embedded checker on ANSI cells, without starting a capture."""

    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory(prefix="apollo-shots-style-test-")
        self.addCleanup(self.temp.cleanup)
        self.out = Path(self.temp.name)
        for scene, marker, name, status in [
            ("focus-single", "", "test", "idle"),
            ("ledger-overview", "", "builder", "working"),
            ("focus-preview", ">", "reviewer", "blocked"),
            ("focus-blocked", "", "reviewer", "blocked"),
            ("ledger-long-names", "", "integration-…", "working"),
            ("workspace-tree", ">", "builder", "working"),
        ]:
            workspace = "release-review" if name == "reviewer" else "apollo-demo"
            if scene == "ledger-long-names":
                workspace = "Command line tooling / relea…"
            icon = "󰏿" if name == "reviewer" else ""
            rows = [self.header(workspace), *self.item(marker, name, status, icon)]
            if scene == "workspace-tree":
                # The focused pinned card is deliberately still an ungrouped note.
                rows[:0] = [
                    "│  Focused pane",
                    self.ink("   builder                 ● working", 111, "1"),
                    "│    Checking CLI help",
                    "│    apollo-demo",
                    "│  workspaces",
                ]
                rows.extend(self.item(" ", "sh", "idle", ">_"))
            (self.out / (scene + ".ansi")).write_text(
                "\n".join(" " * 120 + row for row in rows) + "\n", encoding="utf-8"
            )

    TEXT = 250

    STRIP, CARD, PICKED, ACCENT, PILL = 237, 235, 239, 214, 176

    @staticmethod
    def ink(text: str, color: int, modifiers: str = "", bg: int = 235) -> str:
        return f"\x1b[0;48;5;{bg};38;5;{color}{';' + modifiers if modifiers else ''}m{text}\x1b[0m"

    def header(self, name: str) -> str:
        return (
            "│" + self.ink("", self.PILL, bg=self.STRIP)
            + self.ink("  " + name + " ", 16, "1", bg=self.PILL)
            + self.ink("", self.PILL, bg=self.STRIP)
            + self.ink(" main", self.TEXT, bg=self.STRIP)
        )

    def item(self, marker: str, name: str, status: str, icon: str) -> list[str]:
        """Two rows: a slanted solid block for the active item, else one card."""
        glyph = {"idle": "○", "working": "●", "blocked": "!", "unknown": "·"}[status]
        state = glyph + " " + status
        indent = " " * (len(icon) + 1)
        detail = "Checking CLI help        1s"
        # The sidebar is 39 cells wide after its divider.
        gap = " " * (32 - len(icon) - len(name) - len(state))
        after = " " * (33 - len(indent) - len(detail))
        if marker == "":
            left, right = (self.ink(cap, self.ACCENT) for cap in "")
            solid = lambda text, modifiers="": self.ink(text, 16, modifiers, bg=self.ACCENT)
            return [
                "│" + self.ink(" ", self.TEXT) + left + solid("  " + icon + " ") + solid(name, "1")
                + solid(gap) + solid(state, "1") + solid(" ") + right,
                "│" + left + solid("   " + indent) + solid(detail, "3") + solid(after) + right
                + self.ink(" ", self.TEXT),
            ]
        bg = self.PICKED if marker == ">" else self.CARD
        plain = lambda text, modifiers="": self.ink(text, self.TEXT, modifiers, bg=bg)
        return [
            "│" + plain(" " + marker + "  " + icon + " ") + plain(name, "1")
            + plain(gap) + self.ink(state, 220, "1", bg=bg) + plain("  "),
            "│" + plain("    " + indent) + plain(detail, "2;3") + plain(after + "  "),
        ]

    def check_styles(self, legacy_encoding: bool = False) -> subprocess.CompletedProcess:
        script = SHOTS.read_text(encoding="utf-8").split("\n", 1)[1]
        checker = script.split("<<'PYCOLORS'", 1)[1].split("\n", 1)[1].split("\nPYCOLORS", 1)[0]
        if legacy_encoding:
            checker = '''import pathlib
_original_read_text = pathlib.Path.read_text
def _legacy_read_text(self, encoding=None, errors=None):
    return _original_read_text(self, encoding=encoding or "cp1252", errors=errors)
pathlib.Path.read_text = _legacy_read_text
''' + checker
        return subprocess.run(
            [sys.executable, "-I", "-c", checker, str(self.out), str(PROJECT_ROOT / "scripts" / "apollo-ansi-to-svg.py")],
            capture_output=True, encoding="utf-8",
        )

    def test_capture_files_use_utf8_even_with_legacy_windows_default(self) -> None:
        result = self.check_styles(legacy_encoding=True)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_grouped_two_line_notes_find_header_above_and_ignore_pinned_details(self) -> None:
        result = self.check_styles()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        for scene, label in [("focus-single", "test"), ("focus-preview", "reviewer"), ("workspace-tree", "builder")]:
            self.assertIn(f"{scene}: {label} ", result.stdout)

    def assert_rejected(self, scene: str, original: str, changed: str, message: str) -> None:
        path = self.out / (scene + ".ansi")
        text = path.read_text(encoding="utf-8")
        self.assertIn(original, text)
        path.write_text(text.replace(original, changed, 1), encoding="utf-8")
        try:
            result = self.check_styles()
            self.assertNotEqual(result.returncode, 0, result.stdout)
            self.assertIn(message, result.stderr)
        finally:
            path.write_text(text, encoding="utf-8")

    def test_grouped_items_reject_a_blank_sibling_gap(self) -> None:
        terminal = " " * 120 + self.item(" ", "sh", "idle", ">_")[0]
        self.assert_rejected("workspace-tree", terminal, " " * 120 + "│\n" + terminal, "sibling gap")

    def test_terminals_heading_requires_exactly_one_plain_separator(self) -> None:
        path = self.out / "ledger-overview.ansi"
        heading = " " * 120 + "│  Terminals"
        text = path.read_text(encoding="utf-8") + " " * 120 + "│\n" + heading + "\n"
        path.write_text(text, encoding="utf-8")
        self.assertEqual(self.check_styles().returncode, 0)
        self.assert_rejected("ledger-overview", " " * 120 + "│\n" + heading, heading, "Terminals separator")
        self.assert_rejected("ledger-overview", heading, " " * 120 + "│\n" + heading, "Terminals separator")

    def test_terminals_rejects_highlighted_separator_and_blank_below(self) -> None:
        path = self.out / "ledger-overview.ansi"
        heading = " " * 120 + "│  Terminals"
        blank = " " * 120 + "│"
        text = path.read_text(encoding="utf-8") + blank + "\n" + heading + "\n" + " " * 120 + self.header("apollo-demo") + "\n"
        path.write_text(text, encoding="utf-8")
        self.assertEqual(self.check_styles().returncode, 0)
        self.assert_rejected("ledger-overview", blank + "\n" + heading,
                             blank + self.ink(" " * 39, 176) + "\n" + heading, "separator background")
        self.assert_rejected("ledger-overview", heading + "\n", heading + "\n" + blank + "\n", "blank below Terminals")

    def test_grouped_notes_reject_repeated_workspace_third_line(self) -> None:
        for scene in ["focus-single", "workspace-tree"]:
            with self.subTest(scene=scene):
                path = self.out / (scene + ".ansi")
                last = path.read_text(encoding="utf-8").splitlines()[-1]
                self.assert_rejected(scene, last, last + "\n" + " " * 120 + "│      apollo-demo", "two lines")

    def test_the_active_item_is_one_solid_slanted_block(self) -> None:
        row, task = self.item("", "test", "idle", "")
        for original, changed in [
            (row, row.replace("", " ")),
            (task, task.replace("", " ")),
            (task, task.replace("\x1b[0m" + self.ink(" ", self.TEXT), " \x1b[0m" + self.ink("", self.ACCENT))),
            (row, row.replace("48;5;214;38;5;16m  ", "48;5;235;38;5;16m  ", 1)),
            (task, task.replace(";3mChecking", ";3m\x1b[48;5;235mChecking")),
        ]:
            with self.subTest(changed=changed):
                self.assertNotEqual(original, changed)
                self.assert_rejected("focus-single", original, changed, "")
        self.assert_rejected("focus-single", task, task.replace(";3mC", ";2;3mC"), "dim off the solid block")

    def test_a_card_has_one_background_and_no_colored_lines(self) -> None:
        row, task = self.item(" ", "sh", "idle", ">_")
        self.assert_rejected("workspace-tree", task, task.replace("48;5;235", "48;5;236"), "one background")
        self.assert_rejected("workspace-tree", row, row.replace("m    >_", "m┃   >_"), "colored lines")
        self.assert_rejected("workspace-tree", row, row.replace("m    >_", "m  │ >_"), "colored lines")

    def test_a_workspace_name_is_a_pill_on_its_header_row(self) -> None:
        header = self.header("apollo-demo")
        for changed in [
            header.replace("48;5;176", "48;5;237"),
            header.replace(self.ink("", self.PILL, bg=self.STRIP), self.ink("", 111, bg=self.STRIP)),
        ]:
            with self.subTest(changed=changed):
                self.assert_rejected("focus-single", header, changed, "must be a pill")

    def test_every_identity_and_status_cell_is_bold(self) -> None:
        for word in ["test", "idle"]:
            with self.subTest(word=word):
                self.assert_rejected("focus-single", word, word[0] + "\x1b[22m" + word[1:], "name or status styling")

    def test_status_gap_need_not_be_bold_when_glyph_and_word_are(self) -> None:
        path = self.out / "ledger-overview.ansi"
        path.write_text(
            path.read_text(encoding="utf-8").replace("● working", "●\x1b[22m \x1b[1mworking"),
            encoding="utf-8",
        )
        result = self.check_styles()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_workspace_header_keeps_branch_metadata(self) -> None:
        for scene in ["focus-single", "ledger-overview"]:
            with self.subTest(scene=scene):
                self.assert_rejected(scene, " main", "", "branch")

    def test_truncated_long_workspace_header_may_drop_branch_but_not_identity(self) -> None:
        path = self.out / "ledger-long-names.ansi"
        path.write_text(path.read_text(encoding="utf-8").replace(" main", ""), encoding="utf-8")
        result = self.check_styles()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assert_rejected("ledger-long-names", "Command", "ANOTHER", "workspace header identity")
        self.assert_rejected("ledger-long-names", "tooling", "TOOLING", "workspace header identity")

    def test_focused_workspace_header_and_colour_operands_are_not_hover_underline(self) -> None:
        path = self.out / "workspace-tree.ansi"
        text = path.read_text(encoding="utf-8")
        # The pane can underline text. RGB/256-colour operands are not SGR codes.
        text = "\x1b[4mnormal pane\x1b[24m\n" + text.replace(
            "38;5;250", "38;2;4;21;4"
        )
        path.write_text(text, encoding="utf-8")
        result = self.check_styles()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_unavailable_terminal_status_is_still_validated(self) -> None:
        path = self.out / "workspace-tree.ansi"
        idle, unknown = (self.item(" ", "sh", state, ">_")[0] for state in ("idle", "unknown"))
        path.write_text(path.read_text(encoding="utf-8").replace(idle, unknown), encoding="utf-8")
        self.assertEqual(self.check_styles().returncode, 0)
        self.assert_rejected("workspace-tree", "unknown", "u\x1b[22mnknown", "name or status styling")

    def test_all_grouped_terminal_notes_are_checked(self) -> None:
        row, task = self.item(" ", "sh", "idle", ">_")
        mutations = [
            (row, row.replace(";250;1m", ";220;1m"), "name or status styling"),
            (task, task.replace("m       \x1b", "m        \x1b"), "task does not align"),
            (task, task.replace("2;3m", "3m"), "must be italic, and dim"),
            (task, task.replace("2;3m", "2m"), "must be italic, and dim"),
        ]
        for original, changed, message in mutations:
            with self.subTest(message=message):
                self.assertNotEqual(original, changed)
                self.assert_rejected("workspace-tree", original, changed, message)

    def test_workspace_scene_requires_a_grouped_terminal(self) -> None:
        rows = self.item(" ", "sh", "idle", ">_")
        note = "\n".join(" " * 120 + row for row in rows) + "\n"
        self.assert_rejected("workspace-tree", note, "", "grouped terminal missing")

    def test_header_identity_and_style_cover_the_whole_workspace_label(self) -> None:
        for original, changed, message in [
            ("apollo-demo", "WRONG-SPACE", "workspace header identity"),
            ("apollo-demo", "a\x1b[22mpollo-demo", "bold in one color"),
            ("apollo-demo", "a\x1b[3mpollo-demo", "bold in one color"),
            ("apollo-demo", "a\x1b[38;5;111mpollo-demo", "bold in one color"),
        ]:
            with self.subTest(message=message, changed=changed):
                self.assert_rejected("focus-single", original, changed, message)
        self.assert_rejected("ledger-long-names", "tooling", "TOOLING", "workspace header identity")

    def test_only_one_item_is_active(self) -> None:
        path = self.out / "focus-single.ansi"
        second = [" " * 120 + row for row in self.item("", "sh", "idle", ">_")]
        path.write_text(path.read_text(encoding="utf-8") + "\n".join(second) + "\n", encoding="utf-8")
        result = self.check_styles()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("only one item can be active", result.stderr)

    def test_sidebar_rejects_hover_underline_without_confusing_color_parameters(self) -> None:
        for sgr in ["4", "4:1", "21"]:
            with self.subTest(sgr=sgr):
                self.assert_rejected("focus-single", "test", f"\x1b[{sgr}mtest\x1b[24m", "underline")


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

    def test_domain_account_blocks_qualified_and_short_windows_names(self) -> None:
        for platform, account in [("cygwin", "LAB+fixture_user"), ("msys", r"LAB\fixture_user")]:
            for name in [account, "fixture_user"]:
                with self.subTest(platform=platform, name=name):
                    (self.dir / "shot.ansi").write_text(f"prompt {name} $\n", encoding="utf-8")
                    result = subprocess.run(
                        [BASH, "-c", 'id() { echo "$ACCOUNT"; }; OSTYPE=$2; source "$0" --privacy-check "$1"',
                         "scripts/apollo-screenshots.sh", str(self.dir), platform],
                        cwd=PROJECT_ROOT, capture_output=True, text=True,
                        env={"PATH": "/usr/bin:/bin:/usr/sbin:/sbin", "HOME": self.FAKE_HOME, "ACCOUNT": account},
                    )
                    self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
                    self.assertIn("real user name", result.stdout + result.stderr)
                    self.assertNotIn("fixture_user", result.stdout + result.stderr)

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
