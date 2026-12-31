"""`just lint` stops for code that nothing uses, also where clippy says nothing."""

from pathlib import Path
import tempfile
import unittest

from scripts import dead_code

ROOT = Path(__file__).resolve().parent.parent


class Marks(unittest.TestCase):
    def test_an_allow_of_unused_code_is_told_with_its_line(self):
        for mark in (
            "#[allow(dead_code)]",
            "#![allow(dead_code)] // Reserved.",
            '#[allow(dead_code, reason = "later")]',
            "#[allow(non_camel_case_types, dead_code)]",
            "#[allow(\n    clippy::all,\n    dead_code,\n)]",
            "#[cfg_attr(windows, allow(dead_code))]",
            "#[allow(unused)]",
            "#![allow(warnings)]",
        ):
            with self.subTest(mark=mark):
                found = dead_code.marks("crates/a/src/lib.rs", f"use a;\n\n{mark}\nfn f() {{}}\n")
                self.assertEqual(len(found), 1, found)
                self.assertTrue(found[0].startswith("crates/a/src/lib.rs:3: allow("), found)

    def test_an_expect_needs_a_reason(self):
        good = '#[cfg_attr(\n    not(windows),\n    expect(dead_code, reason = "only Windows has it")\n)]'
        self.assertEqual(dead_code.marks("crates/a/src/lib.rs", good), [])
        for bad in ("#[expect(dead_code)]", '#[expect(dead_code, reason = "")]'):
            self.assertEqual(
                dead_code.marks("crates/a/src/lib.rs", bad),
                ["crates/a/src/lib.rs:1: expect(dead_code) needs a reason"],
            )

    def test_other_lints_and_the_helpers_of_tests_are_left_alone(self):
        other = "#[allow(unused_mut)]\n#[allow(clippy::too_many_arguments)]\n"
        self.assertEqual(dead_code.marks("crates/a/src/lib.rs", other), [])
        name = "crates/apollo-app/tests/support/world.rs"
        self.assertEqual(dead_code.marks(name, "#![allow(dead_code)]\n"), [])


class OneProgram(unittest.TestCase):
    def test_the_library_is_a_module_of_the_program(self):
        with tempfile.TemporaryDirectory() as folder:
            app = Path(folder) / "work/crates/apollo-app"
            dead_code.one_program(ROOT, Path(folder) / "work")
            library = app / "src/ghostty_vt"
            self.assertIn("\nmod ghostty_vt;\n", (app / "src/main.rs").read_text(encoding="utf-8"))
            self.assertNotIn("ghostty-vt.workspace", (app / "Cargo.toml").read_text(encoding="utf-8"))
            text = "".join(path.read_text(encoding="utf-8") for path in library.glob("*.rs"))
            self.assertEqual(text.count("#[expect(dead_code)]\n"), len(dead_code.FOR_TESTS))
            self.assertNotIn("allow(dead_code)", (library / "mod.rs").read_text(encoding="utf-8"))

    def test_a_name_that_is_gone_is_told(self):
        names = dead_code.FOR_TESTS
        self.addCleanup(setattr, dead_code, "FOR_TESTS", names)
        dead_code.FOR_TESTS = (*names, "Terminal::gone")
        with tempfile.TemporaryDirectory() as folder, self.assertRaisesRegex(SystemExit, "Terminal::gone"):
            dead_code.one_program(ROOT, Path(folder) / "work")


if __name__ == "__main__":
    unittest.main()
