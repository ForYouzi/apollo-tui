import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import types
import unittest
import zipfile


ROOT = Path(__file__).resolve().parents[1]
VERSION = re.search(r'^version = "([0-9.]+)"$', (ROOT / 'Cargo.toml').read_text(), re.M)[1]

# install.sh refuses releases before 0.5.7 on a Linux older than their build machine.
runs_old_releases = unittest.skipIf(
    platform.libc_ver()[0] == 'glibc' and tuple(map(int, platform.libc_ver()[1].split('.')[:2])) < (2, 39),
    'releases before 0.5.7 need glibc 2.39')


@unittest.skipIf(os.name == 'nt', 'Unix release archives')
class UnixInstaller(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.home = Path(self.tmp.name).resolve()
        self.dest = self.home / 'installed here'
        system = {'Darwin': 'macos', 'Linux': 'linux'}[platform.system()]
        arch = {'arm64': 'aarch64', 'aarch64': 'aarch64', 'x86_64': 'x86_64', 'amd64': 'x86_64'}[platform.machine().lower()]
        self.archive = self.home / f'apollo-{VERSION}-{system}-{arch}.zip'
        self.payload = {'apollo': self.program('apollo', VERSION), 'LICENSE': b'license', 'NOTICE': b'notice', 'THIRD-PARTY-NOTICES': b'others'}

    def program(self, role, version):
        return f'#!/bin/sh\n[ "$1" = --version ] || exit 2\necho "{role} {version} (1234567)"\n'.encode()

    def old_payload(self, version):
        """Releases before 1.0.0 had a server of their own."""
        return {role: self.program(role, version) for role in ('apollo', 'apollo-server')}

    def pack(self, items=None, kind=stat.S_IFREG):
        with zipfile.ZipFile(self.archive, 'w') as z:
            for name, data in (self.payload.items() if items is None else items):
                info = zipfile.ZipInfo(name)
                info.create_system = 3
                info.external_attr = (kind | (0o755 if name.startswith('apollo') else 0o644)) << 16
                z.writestr(info, data)
        self.sums = self.home / 'SHA256SUMS'
        self.sums.write_text(hashlib.sha256(self.archive.read_bytes()).hexdigest() + '  ' + self.archive.name + '\n')

    def install(self, *args):
        return subprocess.run(['sh', str(ROOT / 'install.sh'), '--version', VERSION, '--from-dir', str(self.home), '--install-root', str(self.dest), *args], cwd=self.home, env={**os.environ, 'HOME': str(self.home)}, capture_output=True, text=True)

    def test_installs_and_repeats_without_overwrite(self):
        self.pack()
        first = self.install()
        self.assertEqual(first.returncode, 0, first.stderr)
        target = self.dest / f'apollo-{VERSION}-1234567'
        self.assertEqual({p.name: p.read_bytes() for p in target.iterdir()}, self.payload)
        metadata = (target / 'apollo').stat()
        self.assertTrue(os.access(target / 'apollo', os.X_OK))
        self.assertEqual(self.install().returncode, 0)
        self.assertEqual((target / 'apollo').stat().st_ino, metadata.st_ino)
        (target / 'apollo').write_text('user file')
        self.assertNotEqual(self.install().returncode, 0)
        self.assertEqual((target / 'apollo').read_text(), 'user file')
        self.assertFalse((self.home / '.config').exists())

    def test_links_the_program_and_upgrades_its_own_link(self):
        self.pack()
        first = self.install()
        self.assertEqual(first.returncode, 0, first.stderr)
        links = self.home / '.local/bin'
        old = self.dest / f'apollo-{VERSION}-1234567'
        self.assertEqual([link.name for link in links.iterdir()], ['apollo'])
        self.assertTrue((links / 'apollo').is_symlink())
        self.assertEqual((links / 'apollo').resolve(), old / 'apollo')
        self.payload = {role: data.replace(b'1234567', b'7654321') for role, data in self.payload.items()}
        self.pack()
        updated = self.install()
        self.assertEqual(updated.returncode, 0, updated.stderr)
        self.assertEqual((links / 'apollo').resolve(), self.dest / f'apollo-{VERSION}-7654321/apollo')
        self.assertTrue((old / 'apollo').is_file())

    def test_says_how_to_get_core_when_it_is_missing(self):
        self.pack()
        path = [d for d in os.environ['PATH'].split(os.pathsep) if not (Path(d) / 'apollo-core').exists()]
        def said(*args):
            result = subprocess.run(
                ['sh', str(ROOT / 'install.sh'), '--from-dir', str(self.home), '--install-root', str(self.dest), *args],
                cwd=self.home, env={**os.environ, 'HOME': str(self.home), 'PATH': os.pathsep.join(path)}, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            return result.stdout
        command = 'curl -fsSL https://github.com/apollo-dev-tools/apollo-core/releases/latest/download/install.sh | sh'
        self.assertTrue(said('--version', VERSION).endswith(f'Install it with:\n  {command}\n'))
        core = self.home / '.local/bin/apollo-core'
        core.write_bytes(self.program('apollo-core', '1.0.0'))
        core.chmod(0o755)
        self.assertNotIn('apollo-core', said('--version', VERSION))
        core.unlink()
        self.archive = self.archive.with_name(self.archive.name.replace(VERSION, '0.5.8'))
        self.payload = self.old_payload('0.5.8')
        self.pack()
        self.assertNotIn('apollo-core', said('--version', '0.5.8'))

    def test_leaves_what_is_there_under_its_name(self):
        self.pack()
        links = self.home / '.local/bin'
        links.mkdir(parents=True)
        other = self.home / 'unrelated'
        other.write_text('mine')
        for conflict in ('file', 'symlink', 'broken'):
            with self.subTest(conflict=conflict):
                there = links / 'apollo'
                if conflict == 'file':
                    there.write_text('mine')
                else:
                    there.symlink_to(other if conflict == 'symlink' else self.home / 'absent')
                result = self.install()
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn(str(there), result.stderr)
                if conflict == 'file':
                    self.assertFalse(there.is_symlink())
                    self.assertEqual(there.read_text(), 'mine')
                else:
                    self.assertEqual(Path(os.readlink(there)), other if conflict == 'symlink' else self.home / 'absent')
                there.unlink()

    @runs_old_releases
    def test_piped_script_installs_an_old_release_updates_and_goes_back(self):
        old_version = '0.2.0'
        archive = self.archive
        current = self.payload
        self.archive = archive.with_name(archive.name.replace(VERSION, old_version))
        self.payload = self.old_payload(old_version)
        self.pack()
        cmd = ['sh', '-s', '--', '--version', old_version, '--from-dir', str(self.home), '--install-root', str(self.dest)]
        def install_old():
            with (ROOT / 'install.sh').open() as script:
                result = subprocess.run(cmd, stdin=script, cwd=self.home, env={**os.environ, 'HOME': str(self.home)}, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)
        def linked(role):
            return subprocess.check_output([self.home / '.local/bin' / role, '--version'], text=True).strip()
        install_old()
        old_archive, self.archive, self.payload = self.archive, archive, current
        self.assertEqual(linked('apollo-server'), f'apollo-server {old_version} (1234567)')
        self.pack()
        result = self.install()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(linked('apollo'), f'apollo {VERSION} (1234567)')
        self.assertTrue((self.dest / f'apollo-{old_version}-1234567/apollo').is_file())
        self.archive, self.payload = old_archive, self.old_payload(old_version)
        self.pack()
        install_old()
        self.assertEqual(linked('apollo'), f'apollo {old_version} (1234567)')

    def test_no_link_keeps_bin_directory_absent(self):
        self.pack()
        result = self.install('--no-link')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse((self.home / '.local/bin').exists())
        self.assertIn(str(self.dest), result.stdout)

    @runs_old_releases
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
        for version in ('0.2.0', '0.10.0'):
            tag = f'v{version}'
            for args in ([], ['--version', version]):
                with self.subTest(tag=tag, args=args):
                    env = dict(os.environ, HOME=str(self.home), PATH=f'{self.home}:{os.environ["PATH"]}',
                               METADATA=json.dumps(dict(tag_name=tag, draft=False, prerelease=False)), REQUEST=str(request))
                    result = subprocess.run(['sh', ROOT / 'install.sh', *args], env=env, capture_output=True)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertEqual(request.read_text(), f'https://github.com/apollo-dev-tools/apollo-tui/releases/download/{tag}/SHA256SUMS')
                    request.unlink()
        for version in ('0.1.1', '0.1.2', '0.1.3'):
            result = subprocess.run(['sh', ROOT / 'install.sh', '--version', version], env=env, capture_output=True, text=True)
            self.assertEqual(result.returncode, 2)
            self.assertIn('0.1.x is no longer supported; choose 0.2.0 or newer', result.stderr)
            self.assertFalse(request.exists(), version)
        for tag in ('apollo-v0.1.3', 'v00.2.0', 'v0.2.0-preview.1', 'v0.2.0+build'):
            env['METADATA'] = json.dumps(dict(tag_name=tag, draft=False, prerelease=False))
            result = subprocess.run(['sh', ROOT / 'install.sh'], env=env, capture_output=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse(request.exists(), tag)

    def test_bad_checksum_bad_members_and_another_version(self):
        for fault in ['checksum', 'missing entry', 'duplicate digest', 'extra', 'missing member', 'symlink', 'mismatch']:
            with self.subTest(fault=fault):
                items = list(self.payload.items())
                if fault == 'extra': items.append(('../escaped', b'bad'))
                if fault == 'missing member': items.pop()
                if fault == 'mismatch': items[0] = (items[0][0], items[0][1].replace(VERSION.encode(), b'99.0.0'))
                self.pack(items, stat.S_IFLNK if fault == 'symlink' else stat.S_IFREG)
                if fault == 'checksum': self.archive.write_bytes(self.archive.read_bytes() + b'changed')
                if fault == 'missing entry': self.sums.write_text('')
                if fault == 'duplicate digest': self.sums.write_text(self.sums.read_text() * 2)
                self.assertNotEqual(self.install().returncode, 0)
                self.assertFalse((self.home / 'escaped').exists())
                self.assertFalse(self.dest.exists() and list(self.dest.iterdir()))

    def test_an_old_or_other_c_library_stops_before_the_download(self):
        script = (ROOT / 'install.sh').read_text()
        source = script[script.index('def require_glibc('):script.index('def install():')]
        workflow = (ROOT / '.github/workflows/apollo-release.yml').read_text()
        floor = re.search(r'LINUX_GLIBC: "([0-9.]+)"', workflow)[1]

        def attempt(version, found):
            def confstr(name):
                self.assertEqual(name, 'CS_GNU_LIBC_VERSION')
                if isinstance(found, Exception):
                    raise found
                return found
            fake = types.SimpleNamespace(confstr=confstr)
            scope = {'os': fake, 're': re, 'sys': sys}
            exec(source, scope)
            try:
                scope['require_glibc'](version)
            except SystemExit as stop:
                return stop.code
            return None

        for version, found in [(VERSION, f'glibc {floor}'), (VERSION, 'glibc 2.35'), (VERSION, 'glibc 3.0'),
                               ('0.5.7', 'glibc 2.31'), ('0.10.0', 'glibc 2.31'), ('0.5.6', 'glibc 2.39')]:
            with self.subTest(version=version, found=found):
                self.assertIsNone(attempt(version, found))
        self.assertEqual(attempt('0.5.7', 'glibc 2.27'),
                         f'Apollo 0.5.7 needs Linux with glibc {floor} or newer; this computer has glibc 2.27.')
        self.assertIn('2.39 or newer; this computer has glibc 2.35', attempt('0.5.6', 'glibc 2.35'))
        for found in (None, '', ValueError('unrecognized configuration name'), OSError()):
            self.assertIn('another C library', attempt('0.5.7', found))
        body = script[script.index('def install():'):]
        self.assertLess(body.index('require_glibc(version)'), body.index("'SHA256SUMS', archive"))

    def install_on_mac(self, machine, kernel, *args):
        """Runs the script as on a Mac that Python and the kernel describe this way."""
        tools = self.home / 'tools'
        tools.mkdir(exist_ok=True)
        (tools / 'python3').write_text(f"""#!/bin/sh
shift 2
exec '{sys.executable}' -I -c "import platform, sys
platform.system, platform.machine, platform.version = lambda: 'Darwin', lambda: '{machine}', lambda: '{kernel}'
exec(sys.stdin.read())" "$@"
""")
        (tools / 'curl').write_text('#!/bin/sh\necho "$@" >> "$HOME/requests"\nexit 22\n')
        for tool in tools.iterdir():
            tool.chmod(0o755)
        return subprocess.run(['sh', str(ROOT / 'install.sh'), '--install-root', str(self.dest), *args], cwd=self.home,
                              env={**os.environ, 'HOME': str(self.home), 'PATH': f'{tools}:{os.environ["PATH"]}'},
                              capture_output=True, text=True)

    def test_an_intel_mac_hears_that_0_5_8_is_the_last_version_and_nothing_changes(self):
        intel = ('x86_64', 'Darwin Kernel Version 24.6.0; root:xnu-11417/RELEASE_X86_64')
        for args in [(), ('--version', '1.0.0'), ('--version', '0.10.0'), ('--version', '1.0.0', '--from-dir', str(self.home))]:
            with self.subTest(args=args):
                result = self.install_on_mac(*intel, *args)
                self.assertEqual(result.returncode, 1, result.stderr)
                self.assertIn('Apollo 0.5.8 is the last version for Intel Macs; there is no newer build for them. Nothing was changed.', result.stderr)
                self.assertTrue(result.stderr.rstrip().endswith('install.sh | sh -s -- --version 0.5.8'), result.stderr)
                self.assertFalse((self.home / 'requests').exists())
                self.assertFalse(self.dest.exists())
                self.assertFalse((self.home / '.local').exists())

    def test_the_last_version_for_intel_macs_still_installs_there(self):
        self.archive = self.home / 'apollo-0.5.8-macos-x86_64.zip'
        self.payload = self.old_payload('0.5.8')
        self.pack()
        result = self.install_on_mac('x86_64', 'RELEASE_X86_64', '--version', '0.5.8', '--from-dir', str(self.home))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue((self.dest / 'apollo-0.5.8-1234567/apollo').is_file())

    def test_a_translated_python_on_apple_silicon_gets_the_apple_silicon_files(self):
        self.archive = self.home / f'apollo-{VERSION}-macos-aarch64.zip'
        self.pack()
        result = self.install_on_mac('x86_64', 'RELEASE_ARM64_T6030', '--version', VERSION, '--from-dir', str(self.home))
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_a_binary_that_cannot_start_gives_one_readable_reason(self):
        self.payload['apollo'] = b'#!/bin/sh\necho "$0: missing library" >&2\nexit 1\n'
        self.pack()
        result = self.install()
        self.assertEqual(result.returncode, 1)
        self.assertEqual(result.stderr.strip(), f'apollo {VERSION} does not start on this computer: apollo: missing library')
        self.assertFalse(list(self.dest.iterdir()))

    @unittest.skipUnless(os.environ.get('APOLLO_TEST_BIN_DIR'), 'requires a built Apollo')
    def test_real_release_layout(self):
        binaries = Path(os.environ['APOLLO_TEST_BIN_DIR']).resolve()
        self.payload['apollo'] = (binaries / 'apollo').read_bytes()
        self.pack()
        result = self.install()
        self.assertEqual(result.returncode, 0, result.stderr)
        installed, = self.dest.iterdir()
        link = self.home / '.local/bin/apollo'
        self.assertEqual(link.resolve(), installed / 'apollo')
        self.assertEqual(subprocess.check_output([link, '--version']), subprocess.check_output([binaries / 'apollo', '--version']))


@unittest.skipUnless(os.name == 'nt' and os.environ.get('APOLLO_TEST_BIN_DIR'), 'requires native Windows and a built Apollo')
class WindowsInstaller(unittest.TestCase):
    def test_stage_locks_do_not_publish_partial_installs_or_hide_a_bad_program(self):
        source = Path(os.environ['APOLLO_TEST_BIN_DIR']).resolve()
        # Hold a real reader after the version probe, which sets `line` for a bad
        # program too. Release it on the first backoff, not on a timer that can
        # race a slow Windows runner.
        probe = r'''
$ErrorActionPreference = 'Stop'
$global:reader = $null
$bp = Set-PSBreakpoint -Script $env:INSTALLER -Variable line -Mode Write -Action {
    $stage = Get-ChildItem -LiteralPath $env:DEST -Directory -Filter '.apollo-install-*'
    $global:reader = [IO.File]::OpenRead((Join-Path $stage.FullName 'apollo.exe'))
}
function Start-Sleep {
    param([int]$Milliseconds)
    if ($env:LOCK_MODE -eq 'transient') { $global:reader.Dispose() }
    Microsoft.PowerShell.Utility\Start-Sleep -Milliseconds $Milliseconds
}
try {
    & $env:INSTALLER -InstallRoot $env:DEST -BinaryDir $env:SOURCE
} finally {
    Remove-PSBreakpoint $bp
    if (!$global:reader) { throw 'stage lock not acquired' }
    $global:reader.Dispose()
}
'''
        with tempfile.TemporaryDirectory() as tmp:
            # It answers, and is no Apollo.
            bad = Path(tmp) / 'mismatch'
            bad.mkdir()
            shutil.copyfile(Path(os.environ['SystemRoot']) / 'System32/whoami.exe', bad / 'apollo.exe')
            for given, mode in ((source, 'transient'), (bad, 'transient'), (bad, 'persistent'), (source, 'persistent')):
                with self.subTest(given=given.name, mode=mode), tempfile.TemporaryDirectory(dir=tmp) as dest:
                    rerun = given == source and mode == 'persistent'
                    if rerun:
                        subprocess.run(['powershell.exe', '-NoProfile', '-NonInteractive', '-File',
                                        str(ROOT / 'install.ps1'), '-InstallRoot', dest, '-BinaryDir', str(given)],
                                       capture_output=True, check=True, timeout=30)
                        installed, = Path(dest).iterdir()
                    result = subprocess.run(
                        ['powershell.exe', '-NoProfile', '-NonInteractive', '-Command', probe],
                        env=dict(os.environ, INSTALLER=str(ROOT / 'install.ps1'), DEST=dest,
                                 SOURCE=str(given), LOCK_MODE=mode),
                        capture_output=True, text=True, timeout=30,
                    )
                    entries = list(Path(dest).iterdir())
                    if rerun:
                        self.assertNotEqual(result.returncode, 0)
                        self.assertNotIn('Run: &', result.stdout)
                        entries.remove(installed)
                        stage, = entries
                        self.assertIn(stage.name, ''.join((result.stdout + result.stderr).split()))
                    elif given == source:
                        self.assertEqual(result.returncode, 0, result.stderr)
                        installed, = entries
                        self.assertTrue(installed.name.startswith('apollo-'))
                        self.assertEqual([p.name for p in installed.iterdir()], ['apollo.exe'])
                    else:
                        self.assertNotEqual(result.returncode, 0)
                        self.assertIn('Cannot verify', result.stderr)
                        if mode == 'transient':
                            self.assertEqual(entries, [])
                        else:
                            stage, = entries
                            self.assertTrue(stage.name.startswith('.apollo-install-'))
                            self.assertIn(stage.name, ''.join((result.stdout + result.stderr).split()))

    def test_install_rerun_and_refuse_conflict(self):
        source = Path(os.environ['APOLLO_TEST_BIN_DIR']).resolve()
        with tempfile.TemporaryDirectory() as tmp:
            dest = Path(tmp) / 'installed here'
            cmd = ['powershell.exe', '-NoProfile', '-NonInteractive', '-File', str(ROOT / 'install.ps1'), '-InstallRoot', str(dest), '-BinaryDir', str(source)]
            def run(): return subprocess.run(cmd, capture_output=True, text=True)
            first = run()
            self.assertEqual(first.returncode, 0, first.stderr)
            target, = dest.iterdir()
            self.assertEqual([p.name for p in target.iterdir()], ['apollo.exe'])
            self.assertEqual(run().returncode, 0)
            (target / 'apollo.exe').write_bytes(b'preserve me')
            self.assertNotEqual(run().returncode, 0)
            self.assertEqual((target / 'apollo.exe').read_bytes(), b'preserve me')
            incomplete = Path(tmp) / 'incomplete'
            incomplete.mkdir()
            cmd[-1] = str(incomplete)
            self.assertNotEqual(run().returncode, 0)
            self.assertEqual(list(dest.iterdir()), [target])
            shutil.copyfile(Path(os.environ['SystemRoot']) / 'System32/whoami.exe', incomplete / 'apollo.exe')
            other = run()
            self.assertNotEqual(other.returncode, 0)
            self.assertIn('Cannot verify', other.stderr)
            self.assertEqual((target / 'apollo.exe').read_bytes(), b'preserve me')

    def test_release_zip_is_verified_before_install(self):
        source = Path(os.environ['APOLLO_TEST_BIN_DIR']).resolve()
        files = {'apollo.exe': (source / 'apollo.exe').read_bytes(), 'LICENSE': b'license', 'NOTICE': b'notice', 'THIRD-PARTY-NOTICES': b'others'}
        # The scriptblock form has no $PSScriptRoot, like `irm ... | iex`.
        piped = '& ([scriptblock]::Create((Get-Content -Raw -LiteralPath $env:INSTALLER))) -Version $env:VERSION -FromDir $env:FROM -InstallRoot $env:DEST'
        for fault in (None, 'checksum', 'missing entry', 'duplicate digest', 'extra', 'nested', 'version'):
            with self.subTest(fault=fault), tempfile.TemporaryDirectory() as tmp:
                version = '99.0.0' if fault == 'version' else VERSION
                root, dest, temp = Path(tmp) / 'from', Path(tmp) / 'installed here', Path(tmp) / 'temp'
                root.mkdir(), temp.mkdir()
                archive = root / f'apollo-{version}-windows-x86_64.zip'
                with zipfile.ZipFile(archive, 'w', zipfile.ZIP_DEFLATED) as z:
                    for name, data in files.items():
                        z.writestr(('sub/' if fault == 'nested' else '') + name, data)
                    if fault == 'extra':
                        z.writestr('../escaped', b'bad')
                line = hashlib.sha256(archive.read_bytes()).hexdigest() + '  ' + archive.name + '\n'
                if fault == 'checksum':
                    line = '0' * 64 + line[64:]
                (root / 'SHA256SUMS').write_text({'missing entry': '', 'duplicate digest': line * 2}.get(fault, line))
                for _ in range(2):  # Installing the same release again changes nothing.
                    result = subprocess.run(
                        ['powershell.exe', '-NoProfile', '-NonInteractive', '-Command', piped],
                        env=dict(os.environ, INSTALLER=str(ROOT / 'install.ps1'), VERSION=version, FROM=str(root),
                                 DEST=str(dest), TEMP=str(temp), TMP=str(temp)),
                        capture_output=True, text=True, timeout=120,
                    )
                    self.assertEqual(list(temp.iterdir()), [], 'the download directory is removed')
                    if fault:
                        self.assertNotEqual(result.returncode, 0)
                        self.assertFalse(dest.exists() and list(dest.iterdir()))
                    else:
                        self.assertEqual(result.returncode, 0, result.stderr)
                        target, = dest.iterdir()
                        self.assertEqual({p.name: p.read_bytes() for p in target.iterdir()}, files)
                self.assertFalse((Path(tmp) / 'escaped').exists())

    def test_an_old_release_installs_with_its_server(self):
        # Programs that only say who they are.
        make = r'''
$ErrorActionPreference = 'Stop'
foreach ($role in 'apollo', 'apollo-server') {
    $code = 'public class P { public static void Main() { System.Console.WriteLine("' + $role + ' 0.5.8 (1234567)"); } }'
    Add-Type -TypeDefinition ($code.Replace('class P', "class P$($role.Length)")) -OutputType ConsoleApplication -OutputAssembly (Join-Path $env:FROM "$role.exe")
}
'''
        piped = '& ([scriptblock]::Create((Get-Content -Raw -LiteralPath $env:INSTALLER))) -InstallRoot $env:DEST '
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / 'from'
            root.mkdir()
            env = dict(os.environ, INSTALLER=str(ROOT / 'install.ps1'), FROM=str(root))
            def run(command, dest):
                return subprocess.run(['powershell.exe', '-NoProfile', '-NonInteractive', '-Command', command],
                                      env=dict(env, DEST=str(dest)), capture_output=True, text=True, timeout=120)
            made = run(make, tmp)
            self.assertEqual(made.returncode, 0, made.stderr)
            pair = {name: (root / name).read_bytes() for name in ('apollo.exe', 'apollo-server.exe')}
            archive = root / 'apollo-0.5.8-windows-x86_64.zip'
            for complete in (True, False):
                with zipfile.ZipFile(archive, 'w', zipfile.ZIP_DEFLATED) as z:
                    for name in list(pair)[:2 if complete else 1]:
                        z.writestr(name, pair[name])
                (root / 'SHA256SUMS').write_text(hashlib.sha256(archive.read_bytes()).hexdigest() + '  ' + archive.name + '\n')
                if not complete:
                    (root / 'apollo-server.exe').unlink()
                for way in ('-Version 0.5.8 -FromDir $env:FROM', '-BinaryDir $env:FROM'):
                    with self.subTest(way=way, complete=complete), tempfile.TemporaryDirectory(dir=tmp) as dest:
                        result = run(piped + way, dest)
                        if complete:
                            self.assertEqual(result.returncode, 0, result.stderr)
                            target, = Path(dest).iterdir()
                            self.assertEqual(target.name, 'apollo-0.5.8-1234567')
                            self.assertEqual({p.name: p.read_bytes() for p in target.iterdir()}, pair)
                            self.assertNotIn('apollo-core', result.stdout)
                        else:
                            self.assertNotEqual(result.returncode, 0)
                            self.assertEqual(os.listdir(dest), [])

    def test_latest_release_is_checked_and_downloads_never_stay(self):
        source = Path(os.environ['APOLLO_TEST_BIN_DIR']).resolve()
        # Stand-ins for the network: the latest tag, and the files of that release.
        piped = r'''
$ErrorActionPreference = 'Stop'
function Invoke-RestMethod { param([switch]$UseBasicParsing, $TimeoutSec, $Uri)
    if ($Uri -ne 'https://api.github.com/repos/apollo-dev-tools/apollo-tui/releases/latest') { throw "unexpected $Uri" }
    [pscustomobject]@{ draft = $false; prerelease = $false; tag_name = $env:TAG }
}
function Invoke-WebRequest { param([switch]$UseBasicParsing, $TimeoutSec, $Uri, $OutFile)
    $base = "https://github.com/apollo-dev-tools/apollo-tui/releases/download/$env:TAG/"
    if (-not $Uri.StartsWith($base)) { throw "unexpected $Uri" }
    Copy-Item -LiteralPath (Join-Path $env:FROM $Uri.Substring($base.Length)) -Destination $OutFile
}
& ([scriptblock]::Create((Get-Content -Raw -LiteralPath $env:INSTALLER))) -InstallRoot $env:DEST
'''
        for case, tag in (('good', f'v{VERSION}'), ('other version', 'v99.0.0'), ('bad tag', 'v1.2'), ('blocked root', f'v{VERSION}')):
            with self.subTest(case=case), tempfile.TemporaryDirectory() as tmp:
                root, dest, temp = Path(tmp) / 'from', Path(tmp) / 'installed', Path(tmp) / 'temp'
                root.mkdir(), temp.mkdir()
                if case == 'blocked root':
                    dest.write_text('a file, not a directory')
                archive = root / f'apollo-{tag[1:]}-windows-x86_64.zip'
                with zipfile.ZipFile(archive, 'w', zipfile.ZIP_DEFLATED) as z:
                    z.write(source / 'apollo.exe', 'apollo.exe')
                    for name in ('LICENSE', 'NOTICE', 'THIRD-PARTY-NOTICES'):
                        z.write(ROOT / name, name)
                (root / 'SHA256SUMS').write_text(hashlib.sha256(archive.read_bytes()).hexdigest() + '  ' + archive.name + '\n')
                result = subprocess.run(
                    ['powershell.exe', '-NoProfile', '-NonInteractive', '-Command', piped],
                    env=dict(os.environ, INSTALLER=str(ROOT / 'install.ps1'), TAG=tag, FROM=str(root),
                             DEST=str(dest), TEMP=str(temp), TMP=str(temp)),
                    capture_output=True, text=True, timeout=120,
                )
                self.assertEqual(list(temp.iterdir()), [], 'the download directory is removed')
                if case == 'good':
                    self.assertEqual(result.returncode, 0, result.stderr)
                    installed, = dest.iterdir()
                    self.assertTrue(installed.name.startswith(f'apollo-{VERSION}-'))
                else:
                    self.assertNotEqual(result.returncode, 0)
                    self.assertNotIn('unexpected', result.stderr)
                    self.assertFalse(dest.is_dir() and list(dest.iterdir()))
                if case == 'other version':
                    self.assertIn('not99.0.0', ''.join(result.stderr.split()))

    def test_piped_script_parses_and_rejects_bad_options(self):
        def run(command, **env):
            return subprocess.run(['powershell.exe', '-NoProfile', '-NonInteractive', '-Command', command],
                                  env=dict(os.environ, INSTALLER=str(ROOT / 'install.ps1'), **env),
                                  capture_output=True, text=True, timeout=60)
        # `iex` must accept the param block; stop at the first check, before any download.
        piped = run('Get-Content -Raw -LiteralPath $env:INSTALLER | iex', OS='other')
        self.assertNotEqual(piped.returncode, 0)
        self.assertIn('Use install.sh', piped.stderr)
        for options in ('-Version 1.2', '-Version v1.0.0', '-FromDir .', '-BinaryDir . -Version 1.0.0'):
            with self.subTest(options=options), tempfile.TemporaryDirectory() as dest:
                self.assertNotEqual(run(f'& $env:INSTALLER {options} -InstallRoot $env:DEST', DEST=dest).returncode, 0)
                self.assertEqual(os.listdir(dest), [])

    def test_default_build_from_checkout(self):
        with tempfile.TemporaryDirectory() as tmp:
            dest = Path(tmp) / 'local build'
            cmd = ['powershell.exe', '-NoProfile', '-NonInteractive', '-File', str(ROOT / 'install.ps1'), '-InstallRoot', str(dest)]
            result = subprocess.run(cmd, cwd=tmp, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            target, = dest.iterdir()
            client = subprocess.check_output([target / 'apollo.exe', '--version'], text=True).strip()
            self.assertTrue(client.startswith(f'apollo {VERSION} ('), client)
