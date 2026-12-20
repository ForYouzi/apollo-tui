"""Checks for scripts/apollo-ansi-to-svg.py, the capture-pane to SVG renderer."""

from __future__ import annotations

import importlib.util
import subprocess
import sys
import tempfile
import unittest
import xml.etree.ElementTree as ET
from pathlib import Path


PROJECT_ROOT = Path(__file__).resolve().parent.parent
SCRIPT = PROJECT_ROOT / "scripts" / "apollo-ansi-to-svg.py"
SVG_NS = "{http://www.w3.org/2000/svg}"


def load():
    spec = importlib.util.spec_from_file_location("apollo_ansi_to_svg", SCRIPT)
    module = importlib.util.module_from_spec(spec)
    # @dataclass looks its class's module up in sys.modules (Python 3.14).
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


class ParseTest(unittest.TestCase):
    def setUp(self) -> None:
        self.m = load()

    def test_truecolour_bold_and_reset_split_runs(self) -> None:
        cells = self.m.parse_line("\x1b[1;38;2;20;22;23;48;2;250;189;47m ab \x1b[0mc")
        self.assertEqual("".join(c.char for c in cells), " ab c")
        self.assertEqual(cells[1].fg, "#141617")
        self.assertEqual(cells[1].bg, "#fabd2f")
        self.assertTrue(cells[1].bold)
        self.assertIsNone(cells[4].fg)
        self.assertIsNone(cells[4].bg)
        self.assertFalse(cells[4].bold)

    def test_256_colours_and_basic_colours(self) -> None:
        cells = self.m.parse_line("\x1b[38;5;196ma\x1b[48;5;244mb\x1b[31;22mc\x1b[39;49md")
        self.assertEqual(cells[0].fg, "#ff0000")
        self.assertEqual(cells[1].bg, "#808080")
        self.assertEqual(cells[2].fg, self.m.BASIC[1])
        self.assertIsNone(cells[3].fg)
        self.assertIsNone(cells[3].bg)

    def test_reverse_swaps_colours(self) -> None:
        cells = self.m.parse_line("\x1b[7ma")
        self.assertEqual(cells[0].fg, self.m.DEFAULT_BG)
        self.assertEqual(cells[0].bg, self.m.DEFAULT_FG)

    def test_osc8_marks_link_cells_only(self) -> None:
        cells = self.m.parse_line(
            "x \x1b]8;;file:///tmp/a.txt\x1b\\a.txt\x1b]8;;\x1b\\ y"
        )
        self.assertEqual("".join(c.char for c in cells), "x a.txt y")
        self.assertEqual([c.link for c in cells], [False, False] + [True] * 5 + [False, False])

    def test_wide_char_takes_two_columns(self) -> None:
        cells = self.m.parse_line("中a")
        self.assertEqual([(c.char, c.col) for c in cells], [("中", 0), ("a", 2)])


class SvgTest(unittest.TestCase):
    def setUp(self) -> None:
        self.m = load()

    def render(self, text: str, **kwargs) -> ET.Element:
        return ET.fromstring(self.m.render_svg(text.split("\n"), **kwargs))

    def test_svg_has_panel_background_font_stack_and_one_tspan_per_run(self) -> None:
        root = self.render("\x1b[1mab\x1b[0m c<&")
        rects = list(root.iter(f"{SVG_NS}rect"))
        self.assertEqual(rects[0].get("fill"), "#141617")
        text = root.find(f"{SVG_NS}text")
        self.assertEqual("'Rec Mono St.Helens', monospace", text.get("font-family"))
        spans = text.findall(f"{SVG_NS}tspan")
        self.assertEqual([s.text for s in spans], ["ab", " c<&"])
        self.assertEqual(spans[0].get("font-weight"), "bold")
        # Every character is placed on its own cell column.
        xs = [float(v) for v in spans[1].get("x").split()]
        self.assertEqual(len(xs), 4)
        self.assertAlmostEqual(xs[1] - xs[0], self.m.CELL_W, places=2)

    def test_dim_and_italic_resets_do_not_leak_into_the_workspace(self) -> None:
        root = self.render("\x1b[1mName\x1b[22;2;3mTask\x1b[22mAge\x1b[23mWorkspace")
        spans = list(root.iter(f"{SVG_NS}tspan"))
        self.assertEqual([s.text for s in spans], ["Name", "Task", "Age", "Workspace"])
        self.assertEqual(spans[0].get("font-weight"), "bold")
        self.assertIsNone(spans[1].get("font-weight"))
        self.assertEqual(spans[1].get("font-style"), "italic")
        self.assertTrue(0 < float(spans[1].get("fill-opacity")) < 1)
        self.assertEqual(spans[2].get("font-style"), "italic")
        self.assertIsNone(spans[2].get("fill-opacity"))
        self.assertIsNone(spans[3].get("font-style"))

    def test_cell_width_is_the_st_helens_advance(self) -> None:
        # rsvg-convert ignores per-character x lists and lays a run out at the
        # font's own advance: St.Helens uses 600 of 1000 units per em in all faces.
        self.assertAlmostEqual(self.m.CELL_W, self.m.FONT_SIZE * 600 / 1000)
        root = self.render("x" * 160)
        self.assertAlmostEqual(float(root.get("width")), 2 * self.m.PAD + 160 * self.m.CELL_W, places=1)

    def test_non_ascii_glyphs_get_their_own_anchored_tspan(self) -> None:
        # A Nerd Font icon can be wider than a cell; it must not push the
        # rest of its run off the grid.
        root = self.render("a bc")
        spans = root.find(f"{SVG_NS}text").findall(f"{SVG_NS}tspan")
        self.assertEqual([s.text for s in spans], ["a", "", " bc"])
        starts = [float(s.get("x").split()[0]) for s in spans]
        self.assertEqual([round((x - starts[0]) / self.m.CELL_W) for x in starts], [0, 1, 2])

    def test_supplemental_pi_glyph_uses_the_mono_icon_face_without_moving_name(self) -> None:
        root = self.render("\U000f03ff reviewer")
        spans = list(root.iter(f"{SVG_NS}tspan"))
        self.assertEqual(spans[0].get("font-family"), "Symbols Nerd Font Mono")
        self.assertEqual(spans[0].text, "\U000f03ff")
        self.assertEqual(spans[1].text, " reviewer")
        self.assertAlmostEqual(float(spans[1].get("x").split()[1]), self.m.PAD + 2*self.m.CELL_W, places=2)

    def test_powerline_caps_overlap_their_flat_side(self) -> None:
        # The pill rect is crisp and snapped to pixels; the cap must reach a
        # little past its cell on the flat side, or a hairline seam shows.
        root = self.render("\x1b[38;2;250;189;47m")
        polygon = next(root.iter(f"{SVG_NS}polygon"))
        xs = [float(p.split(",")[0]) for p in polygon.get("points").split()]
        right = self.m.PAD + self.m.CELL_W
        self.assertGreater(max(xs), right)
        self.assertLess(max(xs), right + 1)

    def test_box_lines_join_edge_to_edge_without_overlap(self) -> None:
        # Butt caps: a vertical rule is one segment from the cell's top edge
        # to its bottom edge, so stacked cells meet without doubled pixels.
        root = self.render("│\n│")
        paths = list(root.iter(f"{SVG_NS}path"))
        self.assertEqual(len(paths), 2)
        for row, path in enumerate(paths):
            self.assertNotEqual(path.get("stroke-linecap"), "square")
            self.assertEqual(path.get("d").count("M"), 1)
            ys = sorted(float(p.split(",")[1]) for p in path.get("d").replace("M", "").replace("L", "").split())
            top = self.m.PAD + row * self.m.CELL_H
            self.assertAlmostEqual(ys[0], top, places=2)
            self.assertAlmostEqual(ys[-1], top + self.m.CELL_H, places=2)

    def test_cell_backgrounds_become_rects(self) -> None:
        root = self.render("\x1b[48;2;131;165;152m  \x1b[0m x")
        fills = [r.get("fill") for r in root.iter(f"{SVG_NS}rect")]
        self.assertIn("#83a598", fills)

    def test_links_are_underlined_only_on_request(self) -> None:
        line = "\x1b]8;;https://example.com\x1b\\https://example.com\x1b]8;;\x1b\\"
        plain = self.render(line)
        marked = self.render(line, underline_links=True)
        self.assertEqual(len(list(marked.iter(f"{SVG_NS}rect"))) - len(list(plain.iter(f"{SVG_NS}rect"))), 1)

    def test_cli_writes_svg(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            src = Path(tmp) / "in.ansi"
            out = Path(tmp) / "out.svg"
            src.write_text("\x1b[32mok\x1b[0m\n", encoding="utf-8")
            subprocess.run([sys.executable, "-I", str(SCRIPT), str(src), str(out)], check=True)
            ET.fromstring(out.read_text(encoding="utf-8"))

    def test_graphics_place_cropped_images_over_their_cells(self) -> None:
        graphics = {"cell": [14, 30], "placements": [{
            "image": "a.png", "col": 2, "row": 1, "cols": 4, "rows": 3,
            "source": [0, 5, 20, 10], "offset": [7, 0], "z": 0, "size": [20, 20]}]}
        svg = self.render("x\ny", graphics=graphics, image_base="g/")
        frame = next(e for e in svg.iter(f"{SVG_NS}svg") if e is not svg)
        self.assertEqual(float(frame.get("x")), self.m.PAD + 2.5 * self.m.CELL_W)
        self.assertEqual(float(frame.get("y")), self.m.PAD + self.m.CELL_H)
        self.assertEqual(float(frame.get("width")), 4 * self.m.CELL_W)
        self.assertEqual(float(frame.get("height")), 3 * self.m.CELL_H)
        self.assertEqual(frame.get("viewBox"), "0 5 20 10")
        self.assertEqual(frame.get("preserveAspectRatio"), "none")
        image, = frame.iter(f"{SVG_NS}image")
        self.assertEqual(image.get("href"), "g/a.png")

    def test_cli_links_images_relative_to_the_svg(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            src = Path(tmp) / "in.ansi"
            out = Path(tmp) / "out.svg"
            state = Path(tmp) / "graphics" / "state.json"
            state.parent.mkdir()
            src.write_text("ok\n", encoding="utf-8")
            state.write_text('{"cell": [14, 30], "placements": [{"image": "b.png", "col": 0, '
                             '"row": 0, "cols": 1, "rows": 1, "source": [0, 0, 1, 1], '
                             '"offset": [0, 0], "z": 0, "size": [1, 1]}]}', encoding="utf-8")
            subprocess.run([sys.executable, "-I", str(SCRIPT), str(src), str(out),
                            f"--graphics={state}"], check=True)
            image, = ET.fromstring(out.read_text(encoding="utf-8")).iter(f"{SVG_NS}image")
            self.assertEqual(image.get("href"), "graphics/b.png")


if __name__ == "__main__":
    unittest.main()
