"""Finds code that nothing in `apollo` uses. `just lint` runs it after clippy, whose build it takes.

    python3 scripts/dead_code.py [--target <triple>]

clippy already stops for unused code of the program. This looks where clippy is blind:
- An `allow` of unused code. `expect(dead_code, reason = "...")` says why the code is there, and
  the compiler stops when it is used after all.
- ghostty-vt. What is public in a library counts as used. So this copies both crates into
  target/dead-code as one program, and the compiler looks at that.
"""

import os
from pathlib import Path
import re
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parent.parent
# Each file of tests takes a part of the helpers.
HELPERS = "crates/apollo-app/tests/support/"
# What ghostty-vt has only for the tests of the program, which see it as any other crate does.
FOR_TESTS = (
    "FileStore::source_directory",
    "RenderState::cols",
    "RowIter::dirty",
    "Terminal::kitty_image_placements",
    "Terminal::read_text_viewport",
    "Terminal::screen_cell",
    "Terminal::screen_text_rows",
)
MARK = re.compile(r"\ballow\s*\(\s*(?:[\w:]+\s*,\s*)*(dead_code|unused|warnings)\b")
EXPECT = re.compile(r"\bexpect\s*\(\s*dead_code\b(?!\s*,\s*reason\s*=\s*\"[^\"]+\"\s*,?\s*\))")


def marks(name: str, text: str) -> list[str]:
    """What hides unused code in a file, with its line."""
    if name.startswith(HELPERS):
        return []
    found = [(mark.start(), f"allow({mark[1]}): take the code out, or say why it stays with "
              'expect(dead_code, reason = "...")') for mark in MARK.finditer(text)]
    found += [(mark.start(), "expect(dead_code) needs a reason") for mark in EXPECT.finditer(text)]
    return [f"{name}:{text.count(chr(10), 0, at) + 1}: {told}" for at, told in sorted(found)]


def replaced(text: str, old: str, new: str) -> str:
    if old not in text:
        raise SystemExit(f"dead_code.py: {old!r} is gone; the copy needs another way")
    return text.replace(old, new)


def edit(path: Path, *changes: tuple[str, str]) -> None:
    text = path.read_text(encoding="utf-8")
    for old, new in changes:
        text = replaced(text, old, new)
    path.write_text(text, encoding="utf-8")


def one_program(root: Path, work: Path) -> None:
    """Both crates as one, without tests."""
    app = work / "crates/apollo-app"
    shutil.rmtree(work, ignore_errors=True)
    shutil.copytree(root / "crates/apollo-app", app, ignore=shutil.ignore_patterns("tests"))
    for folder in ("assets", "schema", "skills"):
        shutil.copytree(root / folder, work / folder)
    library = app / "src/ghostty_vt"
    shutil.copytree(root / "crates/ghostty-vt/src", library)
    (library / "lib.rs").rename(library / "mod.rs")
    left = set(FOR_TESTS)
    for path in library.glob("*.rs"):
        text = path.read_text(encoding="utf-8")
        text = text.replace("crate::", "crate::ghostty_vt::")
        text = text.replace('"../../../vendor/', f'"{root.as_posix()}/vendor/')
        for name in FOR_TESTS:
            kind, method = name.split("::")
            header = rf"^(impl(?:<[^>\n]*>)? {kind}\b.*?^)(    pub fn {method}\()"
            text, count = re.subn(header, r"\1#[expect(dead_code)]\n\2", text, count=1, flags=re.MULTILINE | re.DOTALL)
            left -= {name} if count else set()
        path.write_text(text, encoding="utf-8")
    if left:
        raise SystemExit(f"dead_code.py: ghostty-vt has no {', '.join(sorted(left))}: take it out of FOR_TESTS")
    # bindgen writes all that the headers have.
    bindings = library / "bindings.rs"
    bindings.write_text("#![allow(dead_code)]\n" + bindings.read_text(encoding="utf-8"), encoding="utf-8")
    edit(app / "src/main.rs", ("use ghostty_vt as ghostty;", "mod ghostty_vt;\nuse ghostty_vt as ghostty;"))
    edit(
        app / "Cargo.toml",
        ("ghostty-vt.workspace = true\n", ""),
        # The features that the tests need too: clippy built the crates with them.
        ("[dev-dependencies]", "[target.'cfg(all())'.dependencies]"),
        ("'cfg(target_os = \"linux\")'.dev-dependencies", "'cfg(all(target_os = \"linux\"))'.dependencies"),
    )
    shutil.copy(root / "Cargo.lock", work)
    shutil.copy(root / "Cargo.toml", work)
    edit(
        work / "Cargo.toml",
        (', "crates/ghostty-vt"]', "]"),
        ('ghostty-vt = { path = "crates/ghostty-vt" }\n', ""),
    )


def main() -> int:
    files = subprocess.run(
        ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard", "crates/*.rs"],
        cwd=ROOT, stdout=subprocess.PIPE, check=True,
    ).stdout.decode().split("\0")
    paths = [(name, ROOT / name) for name in files if name]
    found = [line for name, path in paths if path.is_file()
             for line in marks(name, path.read_text(encoding="utf-8"))]
    print("\n".join(found), end="\n" if found else "", file=sys.stderr, flush=True)
    target = ROOT / os.environ.get("CARGO_TARGET_DIR", "target")
    work = ROOT / "target/dead-code"
    one_program(ROOT, work)
    env = {**os.environ, "CARGO_TARGET_DIR": str(target), "LIBGHOSTTY_VT_COMMIT": "0" * 40}
    command = ["cargo", "clippy", "--offline", "--bin", "apollo", *sys.argv[1:],
               "--", "-D", "dead_code", "-D", "unfulfilled_lint_expectations", "-A", "clippy::all"]
    code = subprocess.run(command, cwd=work, env=env).returncode
    return code or int(bool(found))


if __name__ == "__main__":
    sys.exit(main())
