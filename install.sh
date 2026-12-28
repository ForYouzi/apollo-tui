#!/bin/sh
set -eu
command -v python3 >/dev/null 2>&1 || { echo 'Apollo installer requires Python 3.' >&2; exit 1; }
exec python3 -I - "$@" <<'PY'
import argparse
import filecmp
import fcntl
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shlex
import shutil
import stat
import subprocess
import sys
import tempfile
import zipfile

parser = argparse.ArgumentParser(prog='install.sh', description='Install the matching Apollo client and server for this user.')
parser.add_argument('--version', help='stable version, e.g. 0.1.3 (default: latest published stable)')
parser.add_argument('--from-dir', type=Path, help='use a trusted local release zip and SHA256SUMS instead of downloading; requires --version')
parser.add_argument('--install-root', type=Path, default=Path.home() / '.local' / 'opt', help='parent of the versioned installation directory')
parser.add_argument('--no-link', action='store_true', help='install the pair without linking it into ~/.local/bin')
args = parser.parse_args()


def download(url, path):
    subprocess.run(['curl', '-q', '--fail', '--silent', '--show-error', '--location', '--proto', '=https', '--proto-redir', '=https', '--connect-timeout', '15', '--max-time', '300', '--output', str(path), url], check=True)


def link_pair(root, dest, roles):
    bindir = Path.home() / '.local' / 'bin'
    bindir.mkdir(parents=True, exist_ok=True)
    # Serialize installers sharing this bin directory, without a persistent lock file.
    lock = os.open(bindir, os.O_RDONLY)
    try:
        fcntl.flock(lock, fcntl.LOCK_EX)
        replace = []
        for role in roles:
            link = bindir / role
            if not os.path.lexists(link):
                replace.append((link, dest / role, False))
                continue
            if link.is_symlink():
                old = (bindir / os.readlink(link)).absolute()
                if (old.name == role and old.is_file() and not old.is_symlink()
                        and not old.parent.is_symlink() and old.parent.parent.resolve() == root
                        and re.fullmatch(r'apollo-[0-9]+\.[0-9]+\.[0-9]+-[0-9a-f]{7,12}', old.parent.name)
                        and all((old.parent / r).is_file() and not (old.parent / r).is_symlink() for r in roles)):
                    if old.resolve() != dest / role:
                        replace.append((link, dest / role, True))
                    continue
            print(f'Left both commands unchanged: {link} is not a link to an installed Apollo pair.', file=sys.stderr)
            return None
        with tempfile.TemporaryDirectory(prefix='.apollo-links-', dir=bindir) as scratch:
            for link, binary, exists in replace:
                if exists:
                    staged = Path(scratch) / link.name
                    staged.symlink_to(binary)
                    os.replace(staged, link)
                else:
                    link.symlink_to(binary)
        return bindir
    finally:
        os.close(lock)


# Only these two stable releases were published with the old prefix.
LEGACY_VERSIONS = {'0.1.1', '0.1.3'}
VERSION = re.compile(r'(?:0|[1-9][0-9]*)(?:\.(?:0|[1-9][0-9]*)){2}')


def require_glibc(version):
    """Releases before 0.5.7 were linked against the glibc of Ubuntu 24.04."""
    need = (2, 28) if tuple(map(int, version.split('.'))) >= (0, 5, 7) else (2, 39)
    try:
        found = os.confstr('CS_GNU_LIBC_VERSION') or ''
    except (OSError, ValueError):  # musl and others do not name it
        found = ''
    match = re.fullmatch(r'glibc ([0-9]+)\.([0-9]+).*', found)
    if not match or tuple(map(int, match.groups())) < need:
        sys.exit('Apollo {} needs Linux with glibc {}.{} or newer; this computer has {}.'.format(
            version, *need, found or 'another C library'))


def install():
    roles = ('apollo', 'apollo-server')
    version = args.version
    if args.from_dir and version is None:
        parser.error('--from-dir requires --version')
    system = {'Darwin': 'macos', 'Linux': 'linux'}.get(platform.system())
    arch = {'aarch64': 'aarch64', 'arm64': 'aarch64', 'amd64': 'x86_64', 'x86_64': 'x86_64'}.get(platform.machine().lower())
    if not system or not arch:
        sys.exit('Unsupported OS or architecture; on Windows run install.ps1 from the repository.')
    repo = 'ForYouzi/apollo-tui'
    root = args.install_root.expanduser().resolve()
    root.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='.apollo-install-', dir=root) as scratch:
        tmp = Path(scratch)
        if version is None:
            metadata = tmp / 'release.json'
            download(f'https://api.github.com/repos/{repo}/releases/latest', metadata)
            release = json.loads(metadata.read_bytes())
            tag = release['tag_name']
            match = re.fullmatch(r'(apollo-v|v)(' + VERSION.pattern + ')', tag)
            if (release['draft'] or release['prerelease'] or not match
                    or (match[1] == 'apollo-v' and match[2] not in LEGACY_VERSIONS)):
                sys.exit('No supported stable Apollo release found.')
            version = match[2]
        else:
            if not VERSION.fullmatch(version):
                parser.error('--version must be a stable numeric triplet, e.g. 0.1.3')
            tag = ('apollo-v' if version in LEGACY_VERSIONS else 'v') + version
        if system == 'linux':
            require_glibc(version)
        archive = f'apollo-{version}-{system}-{arch}.zip'
        source = args.from_dir or tmp
        if not args.from_dir:
            for name in ('SHA256SUMS', archive):
                download(f'https://github.com/{repo}/releases/download/{tag}/{name}', tmp / name)
        sums = (source / 'SHA256SUMS').read_text(encoding='ascii').splitlines()
        entry = re.compile(r'([0-9A-Fa-f]{64}) [ *]' + re.escape(archive))
        expected = [match[1].lower() for match in map(entry.fullmatch, sums) if match]
        stage = tmp / 'pair'
        stage.mkdir()
        with (source / archive).open('rb') as inp:
            digest = hashlib.sha256()
            for block in iter(lambda: inp.read(1024*1024), b''):
                digest.update(block)
            if expected != [digest.hexdigest()]:
                sys.exit(f'Missing, duplicate or incorrect SHA256SUMS entry for {archive}.')
            inp.seek(0)
            with zipfile.ZipFile(inp) as z:
                if sorted(info.orig_filename for info in z.infolist()) != list(roles):
                    sys.exit('Archive must contain exactly apollo and apollo-server.')
                for role in roles:
                    member = z.getinfo(role)
                    mode = member.external_attr >> 16
                    if member.create_system != 3 or not stat.S_ISREG(mode) or not mode & stat.S_IXUSR or member.file_size > 512*1024*1024:
                        sys.exit(f'Invalid executable in archive: {role}')
                    with z.open(member) as src, (stage / role).open('xb') as dst:
                        shutil.copyfileobj(src, dst)
                    (stage / role).chmod(0o755)
        def identity(role):
            run = subprocess.run([str(stage / role), '--version'], cwd=stage, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE, universal_newlines=True, timeout=15)
            if run.returncode:
                reason = run.stderr.strip().replace(str(stage) + os.sep, '') or f'exit status {run.returncode}'
                sys.exit(f'{role} {version} does not start on this computer: {reason}')
            return run.stdout.rstrip('\n')
        client = identity('apollo')
        base = r'herdr 0\.9\.5 ' if version.startswith('0.1.') else ''
        match = re.fullmatch(r'apollo ' + re.escape(version) + r' \(' + base + r'([0-9a-f]{7,12})\)', client)
        if not match or identity('apollo-server') != client.replace('apollo ', 'apollo-server ', 1):
            sys.exit('Client and companion do not match the requested version and build.')
        dest = root / f'apollo-{version}-{match[1]}'
        if os.path.lexists(dest):
            def identical(role):
                old = dest / role
                return (not old.is_symlink() and old.is_file() and os.access(old, os.X_OK)
                        and filecmp.cmp(stage / role, old, shallow=False))
            if (dest.is_symlink() or not dest.is_dir()
                    or sorted(p.name for p in dest.iterdir()) != list(roles)
                    or not all(identical(role) for role in roles)):
                sys.exit(f'Refusing to replace an existing installation: {dest}')
        else:
            stage.rename(dest)
        linked_dir = None if args.no_link else link_pair(root, dest, roles)
        command = shlex.quote(str(dest / 'apollo'))
        print(client)
        if linked_dir:
            print(f'Linked both commands in {linked_dir}.')
            found = shutil.which('apollo')
            if found and Path(found).resolve() == dest / 'apollo':
                command = 'apollo'
            else:
                print(f'For this shell: export PATH={shlex.quote(str(linked_dir))}:"$PATH"')
        print(f'Run: {command}')


try:
    install()
except (OSError, KeyError, ValueError, RuntimeError, zipfile.BadZipFile, subprocess.SubprocessError) as exc:
    sys.exit(f'Apollo installation failed: {exc}')
PY
