#!/usr/bin/env python3
"""Print a hash of each crate that is the same in apollo-tui and apollo-app.

apollo-tui is where they change. `shared-crates.py <folder of the other repository>` compares
both copies and names each file that differs.
"""

import hashlib
import sys
from pathlib import Path

CRATES = ("apollo-layout",)


def files(root: Path, crate: str) -> dict[str, str]:
    folder = root / "crates" / crate
    found = {
        path.relative_to(folder).as_posix(): hashlib.sha256(path.read_bytes()).hexdigest()
        for path in sorted(folder.rglob("*"))
        # The manifest belongs to its workspace, the README names the copied commit.
        if path.is_file() and path.name not in ("Cargo.toml", "README.md")
    }
    if not found:
        sys.exit(f"error: {folder} has no files")
    return found


def main() -> None:
    here = Path(__file__).resolve().parent.parent
    wrong = False
    for crate in CRATES:
        mine = files(here, crate)
        text = "".join(f"{name} {digest}\n" for name, digest in mine.items())
        print(crate, hashlib.sha256(text.encode()).hexdigest())
        for other in sys.argv[1:]:
            theirs = files(Path(other), crate)
            for name in sorted(mine.keys() | theirs.keys()):
                if mine.get(name) != theirs.get(name):
                    print(f"differs: {crate}/{name}")
                    wrong = True
    sys.exit(wrong)


if __name__ == "__main__":
    main()
