#!/usr/bin/env python3
"""Writes THIRD-PARTY-NOTICES: the license text of everything built into `apollo`.

With --check it only says whether the file is current. See packaging/notices/README.md.
"""
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT = 'THIRD-PARTY-NOTICES'
TEXTS = 'packaging/notices'
# Those of apollo-release.yml.
TARGETS = (
    'aarch64-apple-darwin',
    'x86_64-unknown-linux-gnu',
    'aarch64-unknown-linux-gnu',
    'x86_64-pc-windows-msvc',
)
# What the texts in packaging/notices belong to.
GHOSTTY = '1e5cdb865807abc990181efb8ebfa9122955cce2'
ZIG = '0.16.0'
ZIGBUILD = '0.24.1'
RUST = '1.101.0'
# Not in Cargo.lock.
PARTS = (
    ("Ghostty's libghostty-vt (MIT)", 'vendor/libghostty-vt/LICENSE'),
    ('simdutf, in libghostty-vt (MIT OR Apache-2.0)', f'{TEXTS}/simdutf.txt'),
    ('Highway, in libghostty-vt (BSD-3-Clause OR Apache-2.0)', f'{TEXTS}/highway.txt'),
    ('Wuffs, in libghostty-vt (MIT OR Apache-2.0)', f'{TEXTS}/wuffs.txt'),
    ('uucode, in libghostty-vt (MIT)', f'{TEXTS}/uucode.txt'),
    ('Unicode data of uucode (Unicode-3.0)', f'{TEXTS}/uucode-unicode.txt'),
    ('UTF-8 decoder of uucode (MIT)', f'{TEXTS}/uucode-utf8.txt'),
    (f'compiler_rt of Zig {ZIG} (MIT)', f'{TEXTS}/zig.txt'),
    ('LLVM libunwind, only on Linux (Apache-2.0 WITH LLVM-exception)', f'{TEXTS}/libunwind.txt'),
    ('Start files of the GNU C Library, only on Linux (LGPL-2.1-or-later with an exception)', f'{TEXTS}/glibc.txt'),
    (f'Standard library of Rust {RUST}', f'{TEXTS}/rust.txt'),
)
HEAD = """\
Apollo is licensed under the Apache License 2.0, see LICENSE and NOTICE. The program `apollo` has the
software below in it. Not all of it is in the program of every system.

This file is written by scripts/third_party_notices.py.
"""
LICENSE = re.compile(r'(un)?licen[cs]e|copying|copyright', re.IGNORECASE)
NOTICE = re.compile(r'notice', re.IGNORECASE)


class Problem(Exception):
    pass


def check_versions(root):
    """The texts are only right for the versions that they were taken from."""
    release = (root / '.github/workflows/apollo-release.yml').read_text(encoding='utf-8')
    toolchain = (root / 'rust-toolchain.toml').read_text(encoding='utf-8')
    ghostty = json.loads((root / 'vendor/libghostty-vt.vendor.json').read_text(encoding='utf-8'))
    zig = re.findall(r'uses: \S*/setup-zig@.*\n\s+with:\n\s+version: (\S+)', release)
    zigbuild = re.findall(r'cargo install cargo-zigbuild .*--version (\S+)', release)
    for name, known, used in (
        ('Ghostty', GHOSTTY, [ghostty['source_commit']]),
        ('Zig', ZIG, zig),
        ('cargo-zigbuild', ZIGBUILD, zigbuild),
        ('Rust', RUST, re.findall(r'^channel = "(.*)"', toolchain, re.MULTILINE)),
    ):
        if set(used) != {known}:
            raise Problem(f'{name} is {", ".join(used) or "not named"} now, but the texts in {TEXTS} are for {known}')


def cargo(root, *args):
    result = subprocess.run(['cargo', *args, '--locked'], cwd=root, stdout=subprocess.PIPE, encoding='utf-8')
    if result.returncode:
        raise Problem(f'cargo {args[0]} failed')
    return result.stdout


def built_in(tree):
    """The names and versions in the answer of `cargo tree`: first the depth, then the package.

    A macro crate writes code into the program. What it needs itself only runs in the build, and is
    that of the computer that builds.
    """
    found, below = set(), None
    for line in tree.splitlines():
        depth, name, version, more = re.fullmatch(r'(\d+)(\S+) v(\S+)(.*)', line).groups()
        if below is not None and int(depth) > below:
            continue
        below = int(depth) if '(proc-macro)' in more else None
        found.add((name, version))
    return found


def crates(root):
    """All packages of others that `apollo` has in it on some target."""
    found = set()
    for target in TARGETS:
        found |= built_in(cargo(
            root, 'tree', '--package', 'apollo', '--features', 'apollo', '--target', target,
            '--edges', 'normal', '--no-dedupe', '--prefix', 'depth', '--format', '{p}'))
    data = json.loads(cargo(root, 'metadata', '--format-version', '1'))
    own = set(data['workspace_members'])
    packages = [package for package in data['packages'] if (package['name'], package['version']) in found]
    if len(packages) != len(found):
        raise Problem('cargo tree and cargo metadata name other packages')
    return [package for package in packages if package['id'] not in own]


def read(path):
    text = path.read_bytes().decode('utf-8', errors='replace').lstrip('\ufeff')
    return '\n'.join(line.rstrip() for line in text.splitlines()).strip('\n')


def texts_of(package, root):
    """The names and texts of the license files of a crate."""
    folder = Path(package['manifest_path']).parent
    files = sorted(path for path in folder.iterdir() if path.is_file())
    notices = [path for path in files if NOTICE.match(path.name)]
    licenses = [path for path in files if LICENSE.match(path.name)]
    named = package.get('license_file')
    if named and (folder / named).is_file() and folder / named not in licenses:
        licenses.append(folder / named)
    if not licenses and (package['source'] or '').startswith('git+'):
        # It is one of several crates in a repository, which has the license for all.
        for above in folder.parents:
            licenses = sorted(path for path in above.iterdir() if path.is_file() and LICENSE.match(path.name))
            if licenses or (above / '.git').exists():
                break
    if licenses:
        return [(path.name, read(path)) for path in licenses + notices]
    given = root / TEXTS / 'crates' / f'{package["name"]}.txt'
    where = f'{package["name"]} {package["version"]}'
    if not given.is_file():
        raise Problem(f'{where} ({package["license"]}) has no license text; write {given.relative_to(root)}')
    first, _, text = read(given).partition('\n')
    if first != f'License: {package["license"]}':
        raise Problem(f'{where} is under {package["license"]} now; look at {given.relative_to(root)}')
    return [('license', text)] + [(path.name, read(path)) for path in notices]


def notices(packages, root):
    """The whole file. A text that was there before is only named again."""
    out, known = [HEAD], {}

    def add(title, texts):
        out.append(f'\n==== {title}\n')
        for name, text in texts:
            if not text:
                raise Problem(f'{title}: {name} is empty')
            before = known.setdefault(text, f'"{title}", {name}')
            is_new = before == f'"{title}", {name}'
            out.append(f'\n--- {name}\n\n{text}\n' if is_new else f'\n--- {name}: the same text as {before}\n')

    for title, path in PARTS:
        add(title, [(Path(path).name, read(root / path))])
    for package in sorted(packages, key=lambda package: (package['name'], package['version'])):
        license = package['license'] or 'see its text'
        add(f'{package["name"]} {package["version"]} ({license})', texts_of(package, root))
    return ''.join(out)


def sections(text):
    return {part.partition('\n')[0]: part for part in text.split('\n==== ')[1:]}


def main(args):
    if args not in ([], ['--check']):
        sys.exit('usage: third_party_notices.py [--check]')
    try:
        check_versions(ROOT)
        packages = crates(ROOT)
        new = notices(packages, ROOT)
    except Problem as problem:
        sys.exit(f'error: {problem}')
    out = ROOT / OUT
    if not args:
        out.write_text(new, encoding='utf-8', newline='\n')
        print(f'wrote {OUT}: {len(packages)} crates, {len(new.encode())} bytes')
        return
    old = out.read_text(encoding='utf-8') if out.is_file() else ''
    if old == new:
        return
    before, now = sections(old), sections(new)
    for title in sorted(before.keys() | now.keys()):
        if before.get(title) != now.get(title):
            what = 'changed' if title in before and title in now else 'is new' if title in now else 'is gone'
            print(f'{title} {what}', file=sys.stderr)
    sys.exit(f'error: {OUT} is not current; run: just notices')


if __name__ == '__main__':
    main(sys.argv[1:])
