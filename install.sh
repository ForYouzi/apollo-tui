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

parser = argparse.ArgumentParser(prog='install.sh', description='Install Apollo for this user.')
parser.add_argument('--version', help='stable version, e.g. 0.5.8 (default: latest published stable)')
parser.add_argument('--from-dir', type=Path, help='use a trusted local release zip and SHA256SUMS instead of downloading; requires --version')
parser.add_argument('--install-root', type=Path, default=Path.home() / '.local' / 'opt', help='parent of the versioned installation directory')
parser.add_argument('--no-link', action='store_true', help='install without a link in ~/.local/bin')
args = parser.parse_args()


def download(url, path):
    subprocess.run(['curl', '-q', '--fail', '--silent', '--show-error', '--location', '--proto', '=https', '--proto-redir', '=https', '--connect-timeout', '15', '--max-time', '300', '--output', str(path), url], check=True)


def link_programs(root, dest, roles):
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
                        and re.fullmatch(r'apollo-[0-9]+\.[0-9]+\.[0-9]+-[0-9a-f]{7,12}', old.parent.name)):
                    if old.resolve() != dest / role:
                        replace.append((link, dest / role, True))
                    continue
            print(f'Left {link} unchanged: it is not a link to an installed Apollo.', file=sys.stderr)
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


VERSION = re.compile(r'(?:0|[1-9][0-9]*)(?:\.(?:0|[1-9][0-9]*)){2}')


def refuse_intel_mac(version):
    """Later releases have no files for Intel Macs."""
    last = '0.5.8'
    if version is None or tuple(map(int, version.split('.'))) > tuple(map(int, last.split('.'))):
        sys.exit(f"""Apollo {last} is the last version for Intel Macs; there is no newer build for them. Nothing was changed.
To install {last}: curl -fsSL https://raw.githubusercontent.com/apollo-dev-tools/apollo-tui/master/install.sh | sh -s -- --version {last}""")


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
    version = args.version
    if args.from_dir and version is None:
        parser.error('--from-dir requires --version')
    system = {'Darwin': 'macos', 'Linux': 'linux'}.get(platform.system())
    arch = {'aarch64': 'aarch64', 'arm64': 'aarch64', 'amd64': 'x86_64', 'x86_64': 'x86_64'}.get(platform.machine().lower())
    if not system or not arch:
        sys.exit('Unsupported OS or architecture; on Windows run install.ps1 from the repository.')
    if version is not None:
        if not VERSION.fullmatch(version):
            parser.error('--version must be a stable numeric triplet, e.g. 0.5.8')
        if version.startswith('0.1.'):
            parser.error('0.1.x is no longer supported; choose 0.2.0 or newer')
    if system == 'macos' and arch == 'x86_64':
        # A translated Python on Apple silicon says x86_64 too; the kernel does not.
        if 'ARM64' in platform.version():
            arch = 'aarch64'
        else:
            refuse_intel_mac(version)
    repo = 'apollo-dev-tools/apollo-tui'
    root = args.install_root.expanduser().resolve()
    root.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='.apollo-install-', dir=root) as scratch:
        tmp = Path(scratch)
        if version is None:
            metadata = tmp / 'release.json'
            download(f'https://api.github.com/repos/{repo}/releases/latest', metadata)
            release = json.loads(metadata.read_bytes())
            tag = release['tag_name']
            match = re.fullmatch('v(' + VERSION.pattern + ')', tag)
            if release['draft'] or release['prerelease'] or not match:
                sys.exit('No supported stable Apollo release found.')
            version = match[1]
        if system == 'linux':
            require_glibc(version)
        # Releases before 1.0.0, such as the last one for Intel Macs, had a server of their own.
        old = version.startswith('0.')
        roles = ('apollo', 'apollo-server') if old else ('apollo',)
        members = roles if old else ('LICENSE', 'NOTICE', 'THIRD-PARTY-NOTICES', 'apollo')
        archive = f'apollo-{version}-{system}-{arch}.zip'
        source = args.from_dir or tmp
        if not args.from_dir:
            for name in ('SHA256SUMS', archive):
                download(f'https://github.com/{repo}/releases/download/v{version}/{name}', tmp / name)
        sums = (source / 'SHA256SUMS').read_text(encoding='ascii').splitlines()
        entry = re.compile(r'([0-9A-Fa-f]{64}) [ *]' + re.escape(archive))
        expected = [match[1].lower() for match in map(entry.fullmatch, sums) if match]
        stage = tmp / 'unpacked'
        stage.mkdir()
        with (source / archive).open('rb') as inp:
            digest = hashlib.sha256()
            for block in iter(lambda: inp.read(1024*1024), b''):
                digest.update(block)
            if expected != [digest.hexdigest()]:
                sys.exit(f'Missing, duplicate or incorrect SHA256SUMS entry for {archive}.')
            inp.seek(0)
            with zipfile.ZipFile(inp) as z:
                if sorted(info.orig_filename for info in z.infolist()) != list(members):
                    sys.exit('Archive must contain exactly {}.'.format(', '.join(members)))
                for name in members:
                    member = z.getinfo(name)
                    mode = member.external_attr >> 16
                    executable = name in roles
                    if member.create_system != 3 or not stat.S_ISREG(mode) or executable and not mode & stat.S_IXUSR or member.file_size > 512*1024*1024:
                        sys.exit(f'Invalid file in archive: {name}')
                    with z.open(member) as src, (stage / name).open('xb') as dst:
                        shutil.copyfileobj(src, dst)
                    (stage / name).chmod(0o755 if executable else 0o644)
        def identity(role):
            run = subprocess.run([str(stage / role), '--version'], cwd=stage, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE, universal_newlines=True, timeout=15)
            if run.returncode:
                reason = run.stderr.strip().replace(str(stage) + os.sep, '') or f'exit status {run.returncode}'
                sys.exit(f'{role} {version} does not start on this computer: {reason}')
            return run.stdout.rstrip('\n')
        client = identity('apollo')
        match = re.fullmatch(r'apollo ' + re.escape(version) + r' \(([0-9a-f]{7,12})\)', client)
        if not match or any(identity(role) != client.replace('apollo ', role + ' ', 1) for role in roles):
            sys.exit('The archive does not hold the requested version, or programs of different builds.')
        dest = root / f'apollo-{version}-{match[1]}'
        if os.path.lexists(dest):
            def identical(name):
                there = dest / name
                return (not there.is_symlink() and there.is_file()
                        and (name not in roles or os.access(there, os.X_OK))
                        and filecmp.cmp(stage / name, there, shallow=False))
            if (dest.is_symlink() or not dest.is_dir()
                    or sorted(p.name for p in dest.iterdir()) != list(members)
                    or not all(identical(name) for name in members)):
                sys.exit(f'Refusing to replace an existing installation: {dest}')
        else:
            stage.rename(dest)
        linked_dir = None if args.no_link else link_programs(root, dest, roles)
        command = shlex.quote(str(dest / 'apollo'))
        print(client)
        if linked_dir:
            print('Linked {} in {}.'.format(' and '.join(roles), linked_dir))
            found = shutil.which('apollo')
            if found and Path(found).resolve() == dest / 'apollo':
                command = 'apollo'
            else:
                print(f'For this shell: export PATH={shlex.quote(str(linked_dir))}:"$PATH"')
        print(f'Run: {command}')
        # Where Apollo looks for it too.
        if not old and not shutil.which('apollo-core') and not (Path.home() / '.local/bin/apollo-core').is_file():
            print('Apollo needs apollo-core, which is not installed. Install it with:')
            print('  curl -fsSL https://github.com/apollo-dev-tools/apollo-core/releases/latest/download/install.sh | sh')


try:
    install()
except (OSError, KeyError, ValueError, RuntimeError, zipfile.BadZipFile, subprocess.SubprocessError) as exc:
    sys.exit(f'Apollo installation failed: {exc}')
PY
