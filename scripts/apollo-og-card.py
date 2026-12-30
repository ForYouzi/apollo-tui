#!/usr/bin/env python3
"""Render assets/og-card.png (1200x630) from assets/logo.svg.

Stdlib only. Run from anywhere with:

    python3 -I scripts/apollo-og-card.py

Requires Rec Sans Mt.Baker and rsvg-convert (librsvg; `brew install librsvg`). Other renderers give
different pixels, so there is no fallback: the committed PNG must be reproducible.
"""

import base64
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
from xml.sax.saxutils import escape

ROOT = Path(__file__).resolve().parent.parent
ICON = ROOT / "assets" / "logo.svg"
OUTPUT = ROOT / "assets" / "og-card.png"

WIDTH = 1200
HEIGHT = 630
BACKGROUND = "#141617"
ACCENT = "#fabd2f"
FOREGROUND = "#d5c4a1"
FAMILY = "Rec Sans Mt.Baker"
# A name with a dot has to stand in quotes.
FONT = f"'{FAMILY}'"
TITLE = "Apollo TUI"
TAGLINE = "A tmux-style terminal workspace for coding agents"

ICON_SIZE = 280
ICON_Y = 70


def build_svg(icon_svg: bytes) -> str:
    icon_b64 = base64.b64encode(icon_svg).decode("ascii")
    icon_x = (WIDTH - ICON_SIZE) // 2
    center = WIDTH // 2
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" '
        f'width="{WIDTH}" height="{HEIGHT}" viewBox="0 0 {WIDTH} {HEIGHT}">\n'
        f'  <rect width="{WIDTH}" height="{HEIGHT}" fill="{BACKGROUND}"/>\n'
        f'  <image x="{icon_x}" y="{ICON_Y}" width="{ICON_SIZE}" height="{ICON_SIZE}" '
        f'href="data:image/svg+xml;base64,{icon_b64}"/>\n'
        f'  <text x="{center}" y="450" text-anchor="middle" font-family="{FONT}" '
        f'font-size="88" font-weight="700" fill="{ACCENT}">{escape(TITLE)}</text>\n'
        f'  <text x="{center}" y="520" text-anchor="middle" font-family="{FONT}" '
        f'font-size="36" fill="{FOREGROUND}">{escape(TAGLINE)}</text>\n'
        f'  <rect x="{center - 60}" y="560" width="120" height="6" rx="3" fill="{ACCENT}"/>\n'
        "</svg>\n"
    )


def find_rsvg_convert():
    preferred = Path("/opt/homebrew/bin/rsvg-convert")
    if preferred.exists():
        return str(preferred)
    return shutil.which("rsvg-convert")


def has_font() -> bool:
    """Whether Fontconfig finds both faces: a renderer takes another font without a word."""
    fc_match = shutil.which("fc-match")
    if not fc_match:
        return False
    return all(
        subprocess.run(
            [fc_match, "-f", "%{family}|%{style}", f"{FAMILY}:style={style}"],
            capture_output=True, encoding="utf-8",
        ).stdout == f"{FAMILY}|{style}"
        for style in ("Regular", "Bold")
    )


def render_with_rsvg(rsvg: str, svg_path: Path, output: Path) -> None:
    subprocess.run(
        [rsvg, "-w", str(WIDTH), "-h", str(HEIGHT), "-o", str(output), str(svg_path)],
        check=True,
        # Pango on macOS asks CoreText by default, which misses the upright faces.
        env={**os.environ, "PANGOCAIRO_BACKEND": "fc"},
    )


def main() -> int:
    svg = build_svg(ICON.read_bytes())
    with tempfile.TemporaryDirectory() as tmp:
        workdir = Path(tmp)
        svg_path = workdir / "og-card.svg"
        svg_path.write_text(svg, encoding="utf-8")
        rsvg = find_rsvg_convert()
        if not rsvg:
            print("error: rsvg-convert not found; install librsvg (brew install librsvg)", file=sys.stderr)
            return 1
        if not has_font():
            print(f"error: install {FAMILY} (Regular and Bold)", file=sys.stderr)
            return 1
        render_with_rsvg(rsvg, svg_path, OUTPUT)
    print(f"wrote {OUTPUT.relative_to(ROOT)} ({WIDTH}x{HEIGHT})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
