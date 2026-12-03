#!/usr/bin/env python3
"""Validate wiki/ as a strict Markdown subset: flat English/-zh-CN pairs of regular files
with equal heading-depth outlines. Links: [text](Page), [text](Page#anchor), [text](#anchor)
or [text](http(s)/mailto URL), each resolving; images: ![alt](https://...) only. Rejected:
link titles, reference-style links and definitions, escaped brackets, blockquotes, indented headings,
multi-backtick code spans, raw HTML outside code (_Sidebar may use details/summary/b; the
GENERATED keybindings and pages markers are allowed). Navigation is generated, not parsed:
_Sidebar.md whole, and each Home between its GENERATED pages markers under ## Pages / ## 页面;
--write regenerates it. Prose-link completeness is best effort.
Usage: python3 scripts/check-wiki.py [--write] [root=the repo]"""
from __future__ import annotations
import os
import re
import sys
from pathlib import Path
from urllib.parse import unquote, urlsplit

ZH, SIDEBAR = "-zh-CN", "_Sidebar"
BEGIN, END = "<!-- BEGIN GENERATED: pages -->", "<!-- END GENERATED: pages -->"
PAGES_HEADING = {"Home": "Pages", "Home" + ZH: "页面"}
STALE = "stale navigation; run python3 scripts/check-wiki.py --write"
HEADING = re.compile(r"^(#{1,6})[ \t]+(.*?)[ \t#]*$")
# shortcut: prose links are best effort (spec trade-off): a tab-indented ``` line still opens a fence and a
# [ref]: definition inside a list item is not rejected, so a link hidden either way goes unchecked; upgrade
# to a CommonMark parser if a broken wiki link ships that way.
FENCE = re.compile(r"^[ \t]{0,3}(`{3,}|~{3,})")
LINK = re.compile(r"(!?)\[([^\[\]]*)\]\(([^()]*)\)")
DEFINITION = re.compile(r"^ {0,3}\[[^\]]+\]:")
SIDEBAR_TAGS = re.compile(r"</?(?:details(?: open)?|summary|b)>")
MARKERS = re.compile(r"<!-- (?:BEGIN|END) GENERATED: (?:keybindings|pages) -->")
RAW_HTML = re.compile(r"<[A-Za-z/!?]")

def prose(lines):
    """(line number, line) outside fenced code blocks. A backtick fence's info string has no backtick;
    a closing fence is a bare run of the opening character, at least as long (CommonMark)."""
    fence = ""
    for number, line in enumerate(lines, 1):
        marker = FENCE.match(line)
        if marker and marker.group(1)[0] == "`" and "`" in line[marker.end():]:
            marker = None
        if marker:
            run, rest = marker.group(1), line[marker.end():]
            if not fence:
                fence = run
            elif run[0] == fence[0] and len(run) >= len(fence) and not rest.strip(" \t"):
                fence = ""
        elif not fence:
            yield number, line

def headings(lines):
    return [(len(m.group(1)), m.group(2)) for _, line in prose(lines) if (m := HEADING.match(line))]

def anchors(lines):
    """GitHub heading ids: lowercase, punctuation dropped, spaces to '-', next free -N suffix."""
    ids = set()
    for _, text in headings(lines):
        base = re.sub(r"[^\w\- ]", "", re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", text).lower()).replace(" ", "-")
        slug, n = base, 0
        while slug in ids:
            n += 1
            slug = f"{base}-{n}"
        ids.add(slug)
    return ids

def load(root: Path):
    """Page texts by stem, and errors for anything that cannot be published."""
    wiki, errors, pages = root / "wiki", [], {}
    for folder, dirs, files in os.walk(wiki):
        for name in sorted(f for f in files + dirs if f.endswith(".md")):
            path = Path(folder) / name
            rel = path.relative_to(root).as_posix()
            if path.parent != wiki:
                errors.append(f"{rel}: nested pages are not published")
            elif name.startswith("."):
                errors.append(f"{rel}: page names must not start with '.'")
            elif path.is_symlink() or not path.is_file():
                errors.append(f"{rel}: pages must be regular files, not symlinks")
            else:
                pages[path.stem] = path.read_text(encoding="utf-8")
    return pages, errors

def misplaced(stem: str, lines: list[str]) -> bool:
    """True unless each pages marker is a whole prose line, once, BEGIN first, directly under the Pages heading."""
    if sum(line.count(BEGIN) for line in lines) != 1 or sum(line.count(END) for line in lines) != 1:
        return True
    section, where = None, {}
    for n, line in prose(lines):
        if m := HEADING.match(line):
            section = (len(m.group(1)), m.group(2))
        elif line in (BEGIN, END):
            where[line] = (n, section)
    want = (2, PAGES_HEADING[stem])
    return not (len(where) == 2 and where[BEGIN][0] < where[END][0] and where[BEGIN][1] == where[END][1] == want)

def navigation(pages: dict[str, str]):
    """The generated navigation pages' expected texts, and the errors that stop --write."""
    lines = {s: text.splitlines() for s, text in pages.items()}
    stems = set(pages) - {SIDEBAR}
    english = {s for s in stems if not s.endswith(ZH)}
    title = lambda s: next((text for depth, text in headings(lines[s]) if depth == 1), s)
    listing = lambda group, home: "".join(f"- [{title(s)}]({s})\n" for s in sorted(group, key=lambda s: (s != home, s)))
    expected = {SIDEBAR: "<details open>\n<summary><b>English</b></summary>\n\n" + listing(english, "Home")
                + "\n</details>\n\n<details>\n<summary><b>简体中文</b></summary>\n\n" + listing(stems - english, "Home" + ZH)
                + "\n</details>\n"}
    errors = []
    for home, group in (("Home", english), ("Home" + ZH, stems - english)):
        if home not in pages:
            errors.append(f"wiki/{home}.md: missing")
        elif misplaced(home, lines[home]):
            errors.append(f"wiki/{home}.md: needs {BEGIN} then {END}, once each, outside code, under ## {PAGES_HEADING[home]}")
        else:
            head, rest = pages[home].split(BEGIN, 1)
            expected[home] = head + BEGIN + "\n" + listing(group - {home}, home) + END + rest.split(END, 1)[1]
    return expected, errors

def check(root: Path) -> list[str]:
    pages, errors = load(root)
    expected, nav_errors = navigation(pages)
    errors += nav_errors
    for stem, text in sorted(expected.items()):
        if stem not in pages:
            errors.append(f"wiki/{stem}.md: missing")
        elif pages[stem] != text:
            errors.append(f"wiki/{stem}.md: {STALE}")
    lines = {s: text.splitlines() for s, text in pages.items()}
    stems = set(pages) - {SIDEBAR}
    for stem in sorted(stems):
        other = stem.removesuffix(ZH) if stem.endswith(ZH) else stem + ZH
        if other not in stems:
            errors.append(f"wiki/{stem}.md: missing pair wiki/{other}.md")
        elif not stem.endswith(ZH):
            mine, theirs = ([d for d, _ in headings(lines[s])] for s in (stem, other))
            if mine != theirs:
                errors.append(f"wiki/{stem}.md: heading outline {mine} differs from wiki/{other}.md {theirs}")
    for stem, page_lines in sorted(lines.items()):
        for n, line in prose(page_lines):
            where = f"wiki/{stem}.md:{n}"
            # On the raw line: a code span must not hide what these rules look for.
            if "\\[" in line or "\\]" in line:
                errors.append(f"{where}: escaped brackets are not allowed")
            if re.match(r"\s{0,3}>", line):
                errors.append(f"{where}: blockquotes are not allowed")
            if re.match(r" {1,3}#", line):
                errors.append(f"{where}: indented headings are not allowed")
            if "``" in line:
                errors.append(f"{where}: multi-backtick code spans are not allowed")
            text = re.sub(r"`[^`]*`", "", line)
            if DEFINITION.match(text):
                errors.append(f"{where}: reference definitions are not allowed")
            if RAW_HTML.search(MARKERS.sub("", SIDEBAR_TAGS.sub("", text) if stem == SIDEBAR else text)):
                errors.append(f"{where}: raw HTML is not allowed outside code")
            rest = LINK.sub("", text)
            if "][" in rest:
                errors.append(f"{where}: reference-style links are not allowed")
            elif "](" in rest:
                errors.append(f"{where}: unsupported link syntax")
            for bang, _, target in LINK.findall(text):
                parts = urlsplit(unquote(target))
                page = parts.path or stem
                if not target or re.search(r"[\s\"'<>]", target):
                    errors.append(f"{where}: link target must be a bare page, #anchor or URL (no title)")
                elif bang:
                    if not target.startswith("https://"):
                        errors.append(f"{where}: images must use an absolute https URL")
                elif parts.scheme in ("http", "https", "mailto"):
                    continue
                elif parts.scheme or parts.netloc or parts.query:
                    errors.append(f"{where}: unsupported link target {target}")
                elif page.endswith(".md"):
                    errors.append(f"{where}: link {target} must omit .md")
                elif page not in stems | {stem}:
                    errors.append(f"{where}: broken link {target}")
                elif parts.fragment and parts.fragment not in anchors(lines[page]):
                    errors.append(f"{where}: no heading #{parts.fragment} in {page}")
    return errors

def write(root: Path) -> list[str]:
    """Regenerate the navigation; nothing is written while a page or a pages block is unusable."""
    pages, errors = load(root)
    expected, nav_errors = navigation(pages)
    if errors or nav_errors:
        return errors + nav_errors
    for stem, text in expected.items():
        if pages.get(stem) != text:
            (root / "wiki" / f"{stem}.md").write_text(text, encoding="utf-8", newline="\n")
    return []

def main() -> int:
    for stream in (sys.stdout, sys.stderr):
        stream.reconfigure(encoding="utf-8")
    args = sys.argv[1:]
    paths = [a for a in args if a != "--write"]
    root = Path(paths[0]) if paths else Path(__file__).resolve().parent.parent
    if not (root / "wiki").is_dir():
        print(f"check-wiki: no wiki/ under {root}", file=sys.stderr)
        return 2
    errors = write(root) if "--write" in args else []
    if not errors:
        errors = check(root)
    for error in errors:
        print(f"check-wiki: {error}", file=sys.stderr)
    if not errors:
        print("check-wiki: ok")
    return 1 if errors else 0

if __name__ == "__main__":
    raise SystemExit(main())
