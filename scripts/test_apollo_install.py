import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import stat
import subprocess
import tempfile
import unittest
import zipfile


ROOT = Path(__file__).resolve().parents[1]
VERSION = re.search(r'^pub const APOLLO_VERSION: &str = "([0-9.]+)";', (ROOT / 'src/brand.rs').read_text(), re.M)[1]


@unittest.skipIf(os.name == 'nt', 'Unix release archives')
class UnixInstaller(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.home = Path(self.tmp.name)
        self.dest = self.home / 'installed pairs'
        system = {'Darwin': 'macos', 'Linux': 'linux'}[platform.system()]
        arch = {'arm64': 'aarch64', 'aarch64': 'aarch64', 'x86_64': 'x86_64', 'amd64': 'x86_64'}[platform.machine().lower()]
        self.archive = self.home / f'apollo-{VERSION}-{system}-{arch}.zip'
        self.payload = {role: f'#!/bin/sh\n[ "$1" = --version ] || exit 2\necho "{role} {VERSION} (herdr 0.9.5 1234567)"\n'.encode() for role in ('apollo', 'apollo-server')}

    def pack(self, items=None, mode=stat.S_IFREG | 0o755):
        with zipfile.ZipFile(self.archive, 'w') as z:
            for name, data in (self.payload.items() if items is None else items):
                info = zipfile.ZipInfo(name)
                info.create_system = 3
                info.external_attr = mode << 16
                z.writestr(info, data)
        self.sums = self.home / 'SHA256SUMS'
        self.sums.write_text(hashlib.sha256(self.archive.read_bytes()).hexdigest() + '  ' + self.archive.name + '\n')

    def install(self, *args):
        return subprocess.run(['sh', str(ROOT / 'install.sh'), '--version', VERSION, '--from-dir', str(self.home), '--install-root', str(self.dest), *args], cwd=self.home, env={**os.environ, 'HOME': str(self.home)}, capture_output=True, text=True)

    def test_installs_matching_pair_and_repeats_without_overwrite(self):
        self.pack()
        first = self.install()
        self.assertEqual(first.returncode, 0, first.stderr)
        target = self.dest / f'apollo-{VERSION}-1234567'
        self.assertEqual(sorted(p.name for p in target.iterdir()), ['apollo', 'apollo-server'])
        metadata = (target / 'apollo').stat()
        self.assertTrue(os.access(target / 'apollo', os.X_OK))
        self.assertEqual(self.install().returncode, 0)
        self.assertEqual((target / 'apollo').stat().st_ino, metadata.st_ino)
        (target / 'apollo').write_text('user file')
        self.assertNotEqual(self.install().returncode, 0)
        self.assertEqual((target / 'apollo').read_text(), 'user file')
        self.assertFalse((self.home / '.config').exists())

    def test_download_tag_selection(self):
        # Stop at the first archive request: test URL selection without network or binaries.
        curl = self.home / 'curl'
        curl.write_text("""#!/bin/sh
while [ "$1" != --output ]; do shift; done
case "$3" in
  */releases/latest) printf '%s' "$METADATA" > "$2" ;;
  *) printf '%s' "$3" > "$REQUEST"; exit 22 ;;
esac
""")
        curl.chmod(0o755)
        request = self.home / 'request'
        for version, tag in [('0.1.1', 'apollo-v0.1.1'), ('0.1.2', 'v0.1.2'),
                             ('0.1.3', 'apollo-v0.1.3'), ('0.2.0', 'v0.2.0')]:
            for args in ([], ['--version', version]):
                with self.subTest(tag=tag, args=args):
                    env = dict(os.environ, HOME=str(self.home), PATH=f'{self.home}:{os.environ["PATH"]}',
                               METADATA=json.dumps(dict(tag_name=tag, draft=False, prerelease=False)), REQUEST=str(request))
                    result = subprocess.run(['sh', ROOT / 'install.sh', *args], env=env, capture_output=True)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertEqual(request.read_text(), f'https://github.com/ForYouzi/apollo-tui/releases/download/{tag}/SHA256SUMS')
                    request.unlink()
        for tag in ('apollo-v0.2.0', 'v00.2.0', 'v0.2.0-preview.1', 'v0.2.0+build'):
            env['METADATA'] = json.dumps(dict(tag_name=tag, draft=False, prerelease=False))
            result = subprocess.run(['sh', ROOT / 'install.sh'], env=env, capture_output=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse(request.exists(), tag)

    def test_bad_checksum_bad_members_and_mismatched_companion(self):
        for fault in ['checksum', 'missing entry', 'duplicate digest', 'extra', 'symlink', 'mismatch']:
            with self.subTest(fault=fault):
                items = list(self.payload.items())
                if fault == 'extra': items.append(('../escaped', b'bad'))
                if fault == 'mismatch': items[1] = (items[1][0], items[1][1].replace(b'1234567', b'7654321'))
                self.pack(items, (stat.S_IFLNK if fault == 'symlink' else stat.S_IFREG) | 0o755)
                if fault == 'checksum': self.archive.write_bytes(self.archive.read_bytes() + b'changed')
                if fault == 'missing entry': self.sums.write_text('')
                if fault == 'duplicate digest': self.sums.write_text(self.sums.read_text() * 2)
                self.assertNotEqual(self.install().returncode, 0)
                self.assertFalse((self.home / 'escaped').exists())
                self.assertFalse(self.dest.exists() and list(self.dest.iterdir()))

    @unittest.skipUnless(os.environ.get('APOLLO_TEST_BIN_DIR'), 'requires a built Apollo pair')
    def test_real_release_layout(self):
        binaries = Path(os.environ['APOLLO_TEST_BIN_DIR']).resolve()
        self.pack([(role, (binaries / role).read_bytes()) for role in self.payload])
        result = self.install()
        self.assertEqual(result.returncode, 0, result.stderr)
        installed, = self.dest.iterdir()
        for role in self.payload:
            self.assertEqual(subprocess.check_output([installed / role, '--version']), subprocess.check_output([binaries / role, '--version']))


@unittest.skipUnless(os.name == 'nt' and os.environ.get('APOLLO_TEST_BIN_DIR'), 'requires native Windows and a built pair')
class WindowsInstaller(unittest.TestCase):
    def test_install_rerun_and_refuse_conflict(self):
        source = Path(os.environ['APOLLO_TEST_BIN_DIR']).resolve()
        with tempfile.TemporaryDirectory() as tmp:
            dest = Path(tmp) / 'installed pairs'
            cmd = ['powershell.exe', '-NoProfile', '-NonInteractive', '-File', str(ROOT / 'install.ps1'), '-InstallRoot', str(dest), '-BinaryDir', str(source)]
            def run(): return subprocess.run(cmd, capture_output=True, text=True)
            first = run()
            self.assertEqual(first.returncode, 0, first.stderr)
            target, = dest.iterdir()
            self.assertEqual(sorted(p.name for p in target.iterdir()), ['apollo-server.exe', 'apollo.exe'])
            self.assertEqual(run().returncode, 0)
            (target / 'apollo.exe').write_bytes(b'preserve me')
            self.assertNotEqual(run().returncode, 0)
            self.assertEqual((target / 'apollo.exe').read_bytes(), b'preserve me')
            incomplete = Path(tmp) / 'incomplete'
            incomplete.mkdir()
            shutil.copyfile(source / 'apollo.exe', incomplete / 'apollo.exe')
            cmd[-1] = str(incomplete)
            self.assertNotEqual(run().returncode, 0)
            self.assertEqual(list(dest.iterdir()), [target])
            shutil.copyfile(source / 'apollo.exe', incomplete / 'apollo-server.exe')
            mismatched = run()
            self.assertNotEqual(mismatched.returncode, 0)
            self.assertIn('do not match', mismatched.stderr)
            self.assertEqual((target / 'apollo.exe').read_bytes(), b'preserve me')

    def test_default_build_from_checkout(self):
        with tempfile.TemporaryDirectory() as tmp:
            dest = Path(tmp) / 'local build'
            cmd = ['powershell.exe', '-NoProfile', '-NonInteractive', '-File', str(ROOT / 'install.ps1'), '-InstallRoot', str(dest)]
            result = subprocess.run(cmd, cwd=tmp, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            target, = dest.iterdir()
            client = subprocess.check_output([target / 'apollo.exe', '--version'], text=True).strip()
            server = subprocess.check_output([target / 'apollo-server.exe', '--version'], text=True).strip()
            self.assertEqual(server, client.replace('apollo ', 'apollo-server ', 1))
