"""Renders a `tmux capture-pane -p -e` capture as an SVG text grid.

    python3 -I scripts/apollo-ansi-to-svg.py <in.ansi> <out.svg> [--underline-links] [--graphics=<state.json>]

Reads SGR (truecolour 38;2/48;2, 256 colours, the 16 basic colours, bold,
dim, italic, reverse, reset) and OSC 8 hyperlinks. Each row becomes background rects plus
one <tspan> per run of equal style, with every character placed on its cell
column, so a missing glyph can never shift the grid. The Powerline triangles
(U+E0B8/E0BA/E0BC/E0BE) and light box-drawing lines are drawn as shapes so
they fill their cells exactly. `--underline-links` draws a line under the
cells inside an OSC 8 link. `--graphics` draws the image placements that
apollo-graphics-host.py recorded, each stretched over its cells and cropped
to its source rectangle; the SVG links each image by a path relative to it.
Stdlib only.
"""

from __future__ import annotations

import json
import os
import sys
import unicodedata
from dataclasses import dataclass, replace
from xml.sax.saxutils import escape, quoteattr

FONT_FAMILY = "'Rec Mono St.Helens', monospace"
FONT_SIZE = 14.0
# rsvg-convert lays a run out at the font's own advance and ignores the
# per-character x list. All four St.Helens faces use 600 of 1000 units per em.
CELL_W = FONT_SIZE * 600 / 1000
CELL_H = 18.0
BASELINE = 13.5
PAD = 18.0
MIN_COLS = 160
CAP_OVERLAP = 0.5
DEFAULT_BG = "#141617"
DEFAULT_FG = "#cfbc97"
LINK_COLOUR = "#83a598"
# The gruvbox dark 16 colours.
BASIC = [
    "#282828", "#cc241d", "#98971a", "#d79921", "#458588", "#b16286", "#689d6a", "#a89984",
    "#928374", "#fb4934", "#b8bb26", "#fabd2f", "#83a598", "#d3869b", "#8ec07c", "#ebdbb2",
]

# Powerline triangles as polygons in unit cell space (x right, y down).
TRIANGLES = {
    "": ((0, 0), (1, 1), (0, 1)),  # lower left
    "": ((1, 0), (1, 1), (0, 1)),  # lower right
    "": ((0, 0), (1, 0), (0, 1)),  # upper left
    "": ((0, 0), (1, 0), (1, 1)),  # upper right
}
# Light box drawing as arms from the cell centre: up, right, down, left.
BOX = {
    "─": "-r-l", "│": "u-d-", "┌": "-rd-", "┐": "--dl", "└": "ur--", "┘": "u--l",
    "├": "urd-", "┤": "u-dl", "┬": "-rdl", "┴": "ur-l", "┼": "urdl",
    "╭": "-rd-", "╮": "--dl", "╰": "ur--", "╯": "u--l",
}
ROUNDED = {"╭", "╮", "╰", "╯"}


@dataclass(frozen=True)
class Style:
    fg: str | None = None
    bg: str | None = None
    bold: bool = False
    dim: bool = False
    italic: bool = False
    reverse: bool = False


@dataclass(frozen=True)
class Cell:
    char: str
    col: int
    fg: str | None
    bg: str | None
    bold: bool
    dim: bool
    italic: bool
    link: bool


def colour_256(n: int) -> str:
    if n < 16:
        return BASIC[n]
    if n < 232:
        n -= 16
        levels = (0, 95, 135, 175, 215, 255)
        r, g, b = levels[n // 36], levels[(n // 6) % 6], levels[n % 6]
    else:
        r = g = b = 8 + 10 * (n - 232)
    return f"#{r:02x}{g:02x}{b:02x}"


def apply_sgr(style: Style, params: str) -> Style:
    # `38:2::r:g:b` style sub-parameters arrive as one item; flatten them.
    items: list[list[str]] = [p.split(":") for p in params.split(";")] if params else [["0"]]
    i = 0
    while i < len(items):
        head = items[i]
        code = int(head[0] or 0)
        if code in (38, 48):
            if len(head) > 1:
                sub = [s for s in head[1:]]
                kind = int(sub[0] or 0)
                if kind == 5 and len(sub) >= 2:
                    value = colour_256(int(sub[1] or 0))
                elif kind == 2 and len(sub) >= 4:
                    r, g, b = (int(v or 0) for v in sub[-3:])
                    value = f"#{r:02x}{g:02x}{b:02x}"
                else:
                    value = None
            else:
                rest = [p[0] for p in items[i + 1:]]
                kind = int(rest[0] or 0) if rest else 0
                if kind == 5 and len(rest) >= 2:
                    value = colour_256(int(rest[1] or 0))
                    i += 2
                elif kind == 2 and len(rest) >= 4:
                    r, g, b = (int(v or 0) for v in rest[1:4])
                    value = f"#{r:02x}{g:02x}{b:02x}"
                    i += 4
                else:
                    value = None
                    i += 1
            style = replace(style, fg=value) if code == 38 else replace(style, bg=value)
        elif code == 0:
            style = Style()
        elif code == 1:
            style = replace(style, bold=True)
        elif code == 2:
            style = replace(style, dim=True)
        elif code == 3:
            style = replace(style, italic=True)
        elif code == 22:
            style = replace(style, bold=False, dim=False)
        elif code == 23:
            style = replace(style, italic=False)
        elif code == 7:
            style = replace(style, reverse=True)
        elif code == 27:
            style = replace(style, reverse=False)
        elif code == 39:
            style = replace(style, fg=None)
        elif code == 49:
            style = replace(style, bg=None)
        elif 30 <= code <= 37:
            style = replace(style, fg=BASIC[code - 30])
        elif 40 <= code <= 47:
            style = replace(style, bg=BASIC[code - 40])
        elif 90 <= code <= 97:
            style = replace(style, fg=BASIC[code - 90 + 8])
        elif 100 <= code <= 107:
            style = replace(style, bg=BASIC[code - 100 + 8])
        i += 1
    return style


def char_width(char: str) -> int:
    if unicodedata.combining(char):
        return 0
    return 2 if unicodedata.east_asian_width(char) in ("W", "F") else 1


def parse_line(text: str) -> list[Cell]:
    cells: list[Cell] = []
    style = Style()
    link = False
    col = 0
    i = 0
    n = len(text)
    while i < n:
        ch = text[i]
        if ch == "\x1b" and i + 1 < n and text[i + 1] == "[":
            j = i + 2
            while j < n and not ("\x40" <= text[j] <= "\x7e"):
                j += 1
            if j < n and text[j] == "m":
                style = apply_sgr(style, text[i + 2:j])
            i = j + 1
            continue
        if ch == "\x1b" and i + 1 < n and text[i + 1] == "]":
            j = i + 2
            while j < n and text[j] != "\x07" and not (text[j] == "\x1b" and j + 1 < n and text[j + 1] == "\\"):
                j += 1
            body = text[i + 2:j]
            if body.startswith("8;"):
                link = bool(body.split(";", 2)[2:] and body.split(";", 2)[2])
            i = j + (1 if j < n and text[j] == "\x07" else 2)
            continue
        if ch == "\x1b":
            i += 2
            continue
        width = char_width(ch)
        if width == 0 or ch < " ":
            i += 1
            continue
        fg, bg = style.fg, style.bg
        if style.reverse:
            fg, bg = bg or DEFAULT_BG, fg or DEFAULT_FG
        cells.append(Cell(ch, col, fg, bg, style.bold, style.dim, style.italic, link))
        col += width
        i += 1
    return cells


def _fmt(v: float) -> str:
    return f"{v:.3f}".rstrip("0").rstrip(".")


def _shape(cell: Cell, x: float, y: float) -> str:
    fill = cell.fg or DEFAULT_FG
    if cell.char in TRIANGLES:
        # Half a unit past the cell on both sides, so the cap meets the
        # crisp pill rect with no seam.
        points = " ".join(
            f"{_fmt(x - CAP_OVERLAP + px * (CELL_W + 2 * CAP_OVERLAP))},{_fmt(y + py * CELL_H)}"
            for px, py in TRIANGLES[cell.char]
        )
        # A hairline stroke closes the seam between triangles on adjacent rows.
        return f'<polygon points="{points}" fill="{fill}" stroke="{fill}" stroke-width="0.6"/>'
    arms = BOX[cell.char]
    cx, cy = x + CELL_W / 2, y + CELL_H / 2
    ends = {"u": (cx, y), "r": (x + CELL_W, cy), "d": (cx, y + CELL_H), "l": (x, cy)}
    stroke = f'stroke="{fill}" stroke-width="1.2" fill="none"'
    if cell.char in ROUNDED:
        a, b = (ends[k] for k in arms if k != "-")
        return (f'<path d="M{_fmt(a[0])},{_fmt(a[1])} Q{_fmt(cx)},{_fmt(cy)} '
                f'{_fmt(b[0])},{_fmt(b[1])}" {stroke}/>')
    # Butt caps, so stacked cells meet edge to edge with no doubled pixels.
    # A straight pair of arms is one segment; a lone arm starts half a stroke
    # past the centre, so corners and tees join without a notch.
    half = 0.6
    parts = []
    for a, b, back in (("u", "d", (0, half)), ("l", "r", (half, 0))):
        if a in arms and b in arms:
            parts.append((ends[a], ends[b]))
        elif a in arms:
            parts.append(((cx + back[0], cy + back[1]), ends[a]))
        elif b in arms:
            parts.append(((cx - back[0], cy - back[1]), ends[b]))
    d = " ".join(
        f"M{_fmt(p[0])},{_fmt(p[1])} L{_fmt(q[0])},{_fmt(q[1])}" for p, q in parts
    )
    return f'<path d="{d}" {stroke}/>'


def _images(graphics: dict, base: str) -> list[str]:
    """SVG for recorded placements; image paths are relative to `base`."""
    cell_w, cell_h = graphics["cell"]
    out = []
    for p in graphics["placements"]:
        sx, sy, sw, sh = p["source"]
        if sw <= 0 or sh <= 0:
            continue
        x = PAD + p["col"] * CELL_W + p["offset"][0] * CELL_W / cell_w
        y = PAD + p["row"] * CELL_H + p["offset"][1] * CELL_H / cell_h
        width, height = p["cols"] * CELL_W, p["rows"] * CELL_H
        href = quoteattr(base + p["image"])
        out.append(
            f'<svg x="{_fmt(x)}" y="{_fmt(y)}" width="{_fmt(width)}" height="{_fmt(height)}" '
            f'viewBox="{sx} {sy} {sw} {sh}" preserveAspectRatio="none">'
            f'<image width="{p["size"][0]}" height="{p["size"][1]}" href={href}/></svg>'
        )
    return out


def render_svg(lines: list[str], underline_links: bool = False,
               graphics: dict | None = None, image_base: str = "") -> str:
    rows = [parse_line(line) for line in lines]
    while rows and not rows[-1]:
        rows.pop()
    cols = max([MIN_COLS] + [c.col + char_width(c.char) for row in rows for c in row])
    width = PAD * 2 + cols * CELL_W
    height = PAD * 2 + max(len(rows), 1) * CELL_H
    backs: list[str] = []
    shapes: list[str] = []
    spans: list[str] = []
    marks: list[str] = []
    for r, row in enumerate(rows):
        top = PAD + r * CELL_H
        # Background runs: adjacent cells with the same non-panel colour.
        k = 0
        while k < len(row):
            bg = row[k].bg
            j = k
            while (j + 1 < len(row) and row[j + 1].bg == bg
                   and row[j + 1].col == row[j].col + char_width(row[j].char)):
                j += 1
            if bg is not None and bg != DEFAULT_BG:
                x0 = PAD + row[k].col * CELL_W
                x1 = PAD + (row[j].col + char_width(row[j].char)) * CELL_W
                backs.append(f'<rect x="{_fmt(x0)}" y="{_fmt(top)}" width="{_fmt(x1 - x0)}" '
                             f'height="{_fmt(CELL_H)}" fill="{bg}"/>')
            k = j + 1
        # Link underlines, one per run of link cells.
        if underline_links:
            k = 0
            while k < len(row):
                if not row[k].link:
                    k += 1
                    continue
                j = k
                while j + 1 < len(row) and row[j + 1].link:
                    j += 1
                x0 = PAD + row[k].col * CELL_W
                x1 = PAD + (row[j].col + char_width(row[j].char)) * CELL_W
                marks.append(f'<rect x="{_fmt(x0)}" y="{_fmt(top + CELL_H - 2.5)}" '
                             f'width="{_fmt(x1 - x0)}" height="1.2" fill="{LINK_COLOUR}"/>')
                k = j + 1
        # Text runs of equal style; drawn glyphs leave the run.
        run: list[Cell] = []

        def flush() -> None:
            if run and any(c.char != " " for c in run):
                xs = " ".join(_fmt(PAD + c.col * CELL_W) for c in run)
                attrs = f'x="{xs}" y="{_fmt(top + BASELINE)}" fill="{run[0].fg or DEFAULT_FG}"'
                if unicodedata.category(run[0].char) == "Co":
                    attrs += ' font-family="Symbols Nerd Font Mono"'
                if run[0].bold:
                    attrs += ' font-weight="bold"'
                if run[0].dim:
                    attrs += ' fill-opacity="0.65"'
                if run[0].italic:
                    attrs += ' font-style="italic"'
                spans.append(f"<tspan {attrs}>{escape(''.join(c.char for c in run))}</tspan>")
            run.clear()

        for cell in row:
            if cell.char in TRIANGLES or cell.char in BOX:
                flush()
                shapes.append(_shape(cell, PAD + cell.col * CELL_W, top))
                continue
            if not cell.char.isascii():
                # Icons and other fallback glyphs may be wider than a cell;
                # alone in a tspan, they cannot shift the rest of the run.
                flush()
                run.append(cell)
                flush()
                continue
            if run and (cell.fg, cell.bold, cell.dim, cell.italic) != (run[0].fg, run[0].bold, run[0].dim, run[0].italic):
                flush()
            run.append(cell)
        flush()
    out = [
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{_fmt(width)}" height="{_fmt(height)}" '
        f'viewBox="0 0 {_fmt(width)} {_fmt(height)}">',
        f'<rect x="0" y="0" width="{_fmt(width)}" height="{_fmt(height)}" fill="{DEFAULT_BG}"/>',
        f'<g shape-rendering="crispEdges">{"".join(backs)}</g>',
        f"<g>{''.join(shapes)}</g>",
        f"<g>{''.join(_images(graphics, image_base) if graphics else [])}</g>",
        f'<text xml:space="preserve" font-family={quoteattr(FONT_FAMILY)} '
        f'font-size="{_fmt(FONT_SIZE)}">{"".join(spans)}</text>',
    ]
    out.extend(marks)
    out.append("</svg>")
    return "\n".join(out) + "\n"


def main(argv: list[str]) -> int:
    args = [a for a in argv if not a.startswith("--")]
    flags = {a for a in argv if a.startswith("--") and not a.startswith("--graphics=")}
    states = [a.split("=", 1)[1] for a in argv if a.startswith("--graphics=")]
    if len(args) != 2 or flags - {"--underline-links"} or len(states) > 1 or "" in states:
        print(__doc__.strip().splitlines()[2].strip(), file=sys.stderr)
        return 2
    with open(args[0], encoding="utf-8", errors="replace") as src:
        lines = src.read().split("\n")
    graphics, base = None, ""
    if states:
        with open(states[0], encoding="utf-8") as src:
            graphics = json.load(src)
        rel = os.path.relpath(os.path.dirname(os.path.abspath(states[0])),
                              os.path.dirname(os.path.abspath(args[1])))
        base = "" if rel == "." else rel.replace(os.sep, "/") + "/"
    svg = render_svg(lines, underline_links="--underline-links" in flags,
                     graphics=graphics, image_base=base)
    with open(args[1], "w", encoding="utf-8") as out:
        out.write(svg)
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
