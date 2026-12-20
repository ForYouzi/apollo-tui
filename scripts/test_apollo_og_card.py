import base64
import importlib.util
import unittest
import xml.etree.ElementTree as ET
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent / "apollo-og-card.py"
SVG_NS = "{http://www.w3.org/2000/svg}"


def load_script():
    spec = importlib.util.spec_from_file_location("apollo_og_card", SCRIPT)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class OgCardSvgTests(unittest.TestCase):
    def setUp(self):
        self.og = load_script()
        self.icon = b'<svg xmlns="http://www.w3.org/2000/svg"/>'
        self.svg = self.og.build_svg(self.icon)
        self.root = ET.fromstring(self.svg)

    def test_canvas_is_1200_by_630_on_dark_background(self):
        self.assertEqual(self.root.get("width"), "1200")
        self.assertEqual(self.root.get("height"), "630")
        background = self.root.find(f"{SVG_NS}rect")
        self.assertEqual(background.get("fill"), "#141617")

    def test_icon_is_inlined_as_base64(self):
        image = self.root.find(f"{SVG_NS}image")
        href = image.get("href")
        prefix = "data:image/svg+xml;base64,"
        self.assertTrue(href.startswith(prefix))
        self.assertEqual(base64.b64decode(href[len(prefix):]), self.icon)

    def test_title_and_tagline_use_theme_colors_and_generic_fonts(self):
        texts = {t.text: t for t in self.root.iter(f"{SVG_NS}text")}
        self.assertEqual(texts["Apollo TUI"].get("fill"), "#fabd2f")
        tagline = texts["A tmux-style terminal workspace for coding agents"]
        self.assertEqual(tagline.get("fill"), "#d5c4a1")
        for text in texts.values():
            self.assertEqual(
                text.get("font-family"),
                "-apple-system, Helvetica, Arial, sans-serif",
            )


if __name__ == "__main__":
    unittest.main()
