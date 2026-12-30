"""Host release archives must pass integrity checks; plugins are delegated to the index."""

import hashlib
import importlib.util
import io
import os
from pathlib import Path
import platform
import shutil
import subprocess
import tarfile
import tempfile
import unittest
import zipfile


ROOT = Path(__file__).resolve().parents[2]
WINDOWS = os.name == 'nt'
INSTALLER = ROOT / ('install.ps1' if WINDOWS else 'install.sh')
SPEC = importlib.util.spec_from_file_location('attached', ROOT / 'krabb-scripts/installers.py')
attached = importlib.util.module_from_spec(SPEC)

SPEC.loader.exec_module(attached)


class Installers(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory(prefix='krabb installer ')

        self.addCleanup(self.directory.cleanup)

        self.root = Path(self.directory.name)
        self.release = self.root / 'release'

        self.release.mkdir()

        self.bin = self.root / 'prefix/bin'

        self.bin.mkdir(parents=True)

        self.extension = '.exe' if WINDOWS else ''

        # Windows releases also carry the logon task's windowless launcher.
        self.programs = ['krabb', 'krabb-daemon', *(['krabb-launcher'] if WINDOWS else [])]
        self.names = [name + self.extension for name in self.programs]
        self.installed = {}

        self.calls = self.root / 'delegated'
        delegate = self.root / ('delegate.cmd' if WINDOWS else 'delegate')

        if WINDOWS:
            delegate.write_text('@echo off\r\necho %* > "%KRABB_FIXTURE_CALLS%"\r\nexit /b 0\r\n')
        else:
            delegate.write_text('#!/bin/sh\nprintf "%s\\n" "$@" > "$KRABB_FIXTURE_CALLS"\n')
            delegate.chmod(0o755)

        self.env = dict(os.environ)

        self.env.update(KRABB_VERSION='1.2.3', KRABB_RELEASE_BASE=self.release.as_uri(),
                        KRABB_PREFIX=str(self.root / 'prefix'),
                        LOCALAPPDATA=str(self.root / 'local'),
                        KRABB_HOME=str(self.root / 'config'), KRABB_BIN=str(delegate),
                        KRABB_FIXTURE_CALLS=str(self.calls), KRABB_KEEP_PATH='1',
                        KRABB_UNVERIFIED='1')

    def artifact(self, plugin, checksum, krabb=None, prefix=None):
        arch = 'aarch64' if platform.machine().lower() in ('arm64', 'aarch64') else 'x86_64'

        target = ('pc-windows-msvc' if WINDOWS else
                  'apple-darwin' if platform.system() == 'Darwin' else 'unknown-linux-gnu')

        suffix = 'zip' if WINDOWS else 'tar.gz'
        prefix = prefix or f'krabb-{plugin}'
        archive = self.release / f'{prefix}-v1.2.3-{arch}-{target}.{suffix}'

        payload = {name + self.extension: ('replacement ' + name).encode()
                   for name in self.programs}

        if krabb is not None:
            payload['krabb' + self.extension] = krabb

        if WINDOWS:
            with zipfile.ZipFile(archive, 'w') as output:
                for name, content in payload.items():
                    output.writestr('package/' + name, content)
        else:
            with tarfile.open(archive, 'w:gz') as output:
                for name, content in payload.items():
                    entry = tarfile.TarInfo('package/' + name)
                    entry.size = len(content)
                    entry.mode = 0o755

                    output.addfile(entry, io.BytesIO(content))

        digest = hashlib.sha256(archive.read_bytes()).hexdigest()
        expected = '0' * 64 if checksum == 'mismatch' else digest
        name = 'unrelated.tar.gz' if checksum == 'missing' else archive.name

        (self.release / 'SHA256SUMS').write_text(f'{expected}  {name}\n')
        return archive, digest, payload

    def install_previous(self):
        self.installed = {name: ('previous ' + name).encode() for name in self.names}

        for name, content in self.installed.items():
            (self.bin / name).write_bytes(content)

    def assert_unchanged(self):
        for name in self.names:
            if name in self.installed:
                self.assertEqual((self.bin / name).read_bytes(), self.installed[name], name)
            else:
                self.assertFalse((self.bin / name).exists(), name)

    def run_installer(self, plugin, script=INSTALLER, **env):
        executable = shutil.which('pwsh' if WINDOWS else 'sh')

        if not executable:
            self.skipTest('installer interpreter is unavailable')

        # Each run installs afresh, since the installer refuses an existing Krabb, unless the
        # test set up a previous installation on purpose.
        if not self.installed:
            for name in self.names:
                (self.bin / name).unlink(missing_ok=True)

        args = [executable, '-NoProfile', '-File'] if WINDOWS else [executable]

        return subprocess.run([*args, str(script), plugin], env={**self.env, **env},
                              capture_output=True, text=True, timeout=20)

    def test_rejects_downloads_before_replacement(self):
        for checksum in ['mismatch', 'missing']:
            with self.subTest(checksum=checksum):
                self.artifact('core', checksum)

                result = self.run_installer('core')

                self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)

                message = ('Checksum is missing' if checksum == 'missing' else
                           'Checksum verification failed')

                self.assertIn(message, result.stderr)
                self.assert_unchanged()
                self.assertFalse(self.calls.exists(), 'rejected download was delegated')

    def test_valid_checksum_installs_both_binaries(self):
        _, _, payload = self.artifact('core', 'valid')
        result = self.run_installer('core')

        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

        for name, content in payload.items():
            self.assertEqual((self.bin / name).read_bytes(), content)

        self.assertFalse(self.calls.exists())

    def test_an_existing_installation_is_refused_with_the_update_command(self):
        self.install_previous()
        self.artifact('core', 'valid')

        channels = [{}, {'KRABB_CHANNEL': 'unstable'},
                    {'KRABB_CHANNEL': 'next', 'KRABB_VERSION': ''}]

        for env in channels:
            with self.subTest(env=env):
                result = self.run_installer('core', **env)

                self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertIn(f'Krabb is already installed in {self.bin}.', result.stderr)
                self.assertIn('Update it with `krabb update`.', result.stderr)

                uninstall = 'irm ' if WINDOWS else 'curl -fsSL '

                self.assertIn(f'uninstall it first with `{uninstall}', result.stderr)
                self.assertIn('then run this installer again', result.stderr)
                self.assertNotIn('Downloading', result.stdout)
                self.assert_unchanged()

    def test_unpinned_installs_take_the_latest_release_version(self):
        archive, _, payload = self.artifact('core', 'valid')
        result = self.run_installer('core', KRABB_VERSION='')

        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn(f'Downloading {archive.name}.', result.stdout)

        for name, content in payload.items():
            self.assertEqual((self.bin / name).read_bytes(), content)

        (self.release / 'SHA256SUMS').write_text(f'{"0" * 64}  krabb-core-v1.2.3-plan9.zip\n')

        result = self.run_installer('core', KRABB_VERSION='')

        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn('The latest Krabb release has no build for', result.stderr)

        (self.release / 'SHA256SUMS').unlink()

        result = self.run_installer('core', KRABB_VERSION='')

        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn('Cannot download SHA256SUMS from file:', result.stderr)

    def test_release_copies_install_their_own_release(self):
        archive, digest, payload = self.artifact('core', 'valid')
        newer = archive.name.replace('1.2.3', '9.9.9')

        (self.release / 'SHA256SUMS').write_text(f'{"0" * 64}  {newer}\n{digest}  {archive.name}\n')

        copies = self.root / 'attached'

        attached.write('1.2.3', copies)

        result = self.run_installer('core', script=copies / INSTALLER.name, KRABB_VERSION='',
                                    KRABB_UNVERIFIED='')

        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn(f'Downloading {archive.name}.', result.stdout)

        for name, content in payload.items():
            self.assertEqual((self.bin / name).read_bytes(), content)

        result = self.run_installer('core', script=copies / INSTALLER.name, KRABB_VERSION='v1.2.3')

        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

        result = self.run_installer('core', script=copies / INSTALLER.name, KRABB_VERSION='9.9.9')

        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)

        self.assertIn('This installer came with Krabb 1.2.3 and installs no other version.',
                      result.stderr)

        self.assertIn('9.9.9', result.stderr)
        self.assertIn('krabb.sh/install.', result.stderr)
        self.assertNotIn('Downloading', result.stdout)

    def test_release_copies_are_covered_by_their_checksums(self):
        copies = self.root / 'attached'

        attached.write('4.5.6-rc.7', copies)

        sums = {}

        for line in (copies / 'SHA256SUMS').read_text().splitlines():
            digest, name = line.split('  ')
            sums[name] = digest

        self.assertEqual(sorted(sums), sorted(attached.STAMPS))

        for name, digest in sums.items():
            content = (copies / name).read_bytes()

            self.assertEqual(hashlib.sha256(content).hexdigest(), digest)
            self.assertNotIn(b'\r\n', content)

            source = attached.source(name).read_bytes().replace(b'\r\n', b'\n')

            if attached.STAMPS[name] is None:
                self.assertEqual(content, source)
            else:
                blank, stamped = attached.STAMPS[name]

                self.assertEqual(content, source.replace(blank.encode(),
                                                         stamped.format('4.5.6-rc.7').encode()))

        for version in ['latest', "1.0.0'; rm -rf ~; '", '1.0.0\n']:
            with self.subTest(version=version), self.assertRaises(attached.Failure):
                attached.write(version, self.root / 'rejected')

    def test_the_new_archive_name_is_preferred_over_the_old_one(self):
        self.artifact('core', 'valid', krabb=b'old name')

        sums = (self.release / 'SHA256SUMS').read_text()

        _, _, payload = self.artifact('core', 'valid', prefix='krabb')

        (self.release / 'SHA256SUMS').write_text(sums + (self.release / 'SHA256SUMS').read_text())

        result = self.run_installer('core', KRABB_VERSION='1.2.3')

        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

        self.assertEqual((self.bin / ('krabb' + self.extension)).read_bytes(),
                         payload['krabb' + self.extension])

    def test_release_tags_and_bare_versions_both_install(self):
        _, _, payload = self.artifact('core', 'valid')

        result = self.run_installer('core', KRABB_VERSION='v1.2.3')

        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

        for name, content in payload.items():
            self.assertEqual((self.bin / name).read_bytes(), content)

        result = self.run_installer('core', KRABB_VERSION='latest')

        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn('Use a version such as 0.1.0 or 0.1.0-rc.1.', result.stderr)

    def test_installs_end_with_the_path_and_the_first_command(self):
        self.artifact('core', 'valid')

        result = self.run_installer('core')

        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn('\n\n[INFO] Set up Krabb with `krabb init`.', result.stdout)
        self.assertNotIn('\n\n\n', result.stdout)

        if not WINDOWS:
            self.assertIn(f'export PATH="{self.bin}:$PATH"', result.stdout)
            self.assertIn('.\n\n[INFO] Add ', result.stdout)

            path = f"{self.bin}:{os.environ['PATH']}"
            result = self.run_installer('core', PATH=path)

            self.assertNotIn('export PATH=', result.stdout)

    def test_channels_are_checked_before_anything_changes(self):
        cases = [
            ({'KRABB_CHANNEL': 'nightly'}, "KRABB_CHANNEL 'nightly' is not a channel"),
            ({'KRABB_REF': '1a2b3c4'}, 'set KRABB_CHANNEL to one of them'),
            ({'KRABB_CHANNEL': 'main'}, 'main builds from source'),
            ({'KRABB_CHANNEL': 'mainline'}, 'main builds from source'),
            ({'KRABB_CHANNEL': 'next'}, 'leave KRABB_VERSION unset'),
            ({'KRABB_CHANNEL': 'edge'}, 'The edge channel is now main and next'),
            ({'KRABB_CHANNEL': 'main', 'KRABB_VERSION': '', 'KRABB_REF': 'main'},
             "'main' is not a commit"),
            # The copy in the repository knows no release, and a branch needs none.
            ({'KRABB_CHANNEL': 'main', 'KRABB_VERSION': '', 'KRABB_REF': 'main',
              'KRABB_RELEASE_BASE': ''}, "'main' is not a commit"),
            ({'KRABB_REPOSITORY': 'https://example.com/fork'}, 'set KRABB_CHANNEL to one of'),
            ({'KRABB_CHANNEL': 'next', 'KRABB_VERSION': '', 'KRABB_REPOSITORY': '-u'},
             "KRABB_REPOSITORY '-u' is not a repository address"),
            ({'KRABB_CHANNEL': 'next', 'KRABB_VERSION': '', 'KRABB_REPOSITORY': 'fork'},
             "KRABB_REPOSITORY 'fork' is not a repository address"),
            ({'KRABB_CHANNEL': 'next', 'KRABB_VERSION': '',
              'KRABB_REPOSITORY': 'http://example.com/fork'},
             'is not a repository address'),
            ({'KRABB_CHANNEL': 'next', 'KRABB_VERSION': '',
              'KRABB_REPOSITORY': 'https://me:token@example.com/fork'},
             'must not hold credentials'),
            ({'KRABB_CHANNEL': 'next', 'KRABB_VERSION': '',
              'KRABB_REPOSITORY': 'https://ghp_token@example.com/fork'},
             'must not hold credentials'),
            ({'KRABB_CHANNEL': 'next', 'KRABB_VERSION': '', 'KRABB_REPOSITORY': 'git:pw@host:x'},
             'is not a repository address'),
        ]

        for env, message in cases:
            with self.subTest(env=env):
                result = self.run_installer('core', **env)

                self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertIn(message, result.stderr)
                self.assert_unchanged()

    def filled(self, *releases):
        """The installer as krabb.sh serves it, with the RELEASES that the site checked."""

        blank, filled = (('$checked = ""', '$checked = "{}"') if WINDOWS else
                         ("checked=''", "checked='{}'"))

        lines = INSTALLER.read_text(encoding='utf-8').split('\n')
        lines[lines.index(blank)] = filled.format('\n'.join(releases))
        path = self.root / 'served' / INSTALLER.name

        path.parent.mkdir(exist_ok=True)
        path.write_text('\n'.join(lines), encoding='utf-8')

        return path

    def test_only_checked_releases_install(self):
        _, _, payload = self.artifact('core', 'valid')
        sums = self.release / 'SHA256SUMS'
        digest = hashlib.sha256(sums.read_bytes()).hexdigest()
        script = self.filled('1.3.0 ' + 'b' * 64, f'1.2.3 {digest}')

        for version in ['1.2.3', '']:
            result = self.run_installer('core', script=script, KRABB_VERSION=version,
                                        KRABB_UNVERIFIED='')

            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

            for name, content in payload.items():
                self.assertEqual((self.bin / name).read_bytes(), content)

        # Somebody replaced the files and their checksums together.
        sums.write_text(sums.read_text() + f'{"0" * 64}  more\n')

        result = self.run_installer('core', script=script, KRABB_UNVERIFIED='')

        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn('is not the one that was checked', result.stderr)
        self.assertNotIn('Downloading', result.stdout)
        self.assert_unchanged()

        for name, unlisted in [('none', INSTALLER), ('others', self.filled('1.3.0 ' + 'b' * 64))]:
            with self.subTest(listed=name):
                result = self.run_installer('core', script=unlisted, KRABB_UNVERIFIED='')

                self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertIn('is not among the releases this installer has checked', result.stderr)
                self.assertIn('KRABB_VERSION', result.stderr)
                self.assert_unchanged()

    def test_an_installer_takes_the_newest_checked_release_of_its_channel(self):
        script = self.filled(*[f'{version} {"b" * 64}' for version in
                               ['1.4.0-rc.1', '1.3.0', '1.2.3']])

        # Nothing answers there, so each run ends when it says what it cannot reach.
        offline = {'KRABB_VERSION': '', 'KRABB_RELEASE_BASE': '', 'KRABB_UNVERIFIED': '',
                   'HTTPS_PROXY': 'http://127.0.0.1:9', 'https_proxy': 'http://127.0.0.1:9'}

        for channel, version in [('', '1.3.0'), ('stable', '1.3.0'), ('unstable', '1.4.0-rc.1')]:
            with self.subTest(channel=channel):
                result = self.run_installer('core', script=script, KRABB_CHANNEL=channel, **offline)

                self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertIn(f'Cannot reach Krabb {version};', result.stderr)

        result = self.run_installer('core', script=self.filled(f'1.4.0-rc.1 {"b" * 64}'), **offline)

        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn('knows no checked stable release', result.stderr)
        self.assertIn('krabb.sh/install.', result.stderr)

    def test_plugins_are_delegated_to_the_plugin_index(self):
        result = self.run_installer('tools', KRABB_VERSION='', KRABB_RELEASE_BASE='')

        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

        call = self.calls.read_text().split()

        self.assertEqual(call, ['plugin', 'install', 'tools', '--yes'])
        self.assert_unchanged()

    def test_plugin_versions_are_passed_to_the_plugin_index(self):
        result = self.run_installer('tools@0.1.0', KRABB_VERSION='', KRABB_RELEASE_BASE='')

        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

        self.assertEqual(self.calls.read_text().split(),
                         ['plugin', 'install', 'tools@0.1.0', '--yes'])

    def test_core_versions_point_to_the_version_variable(self):
        result = self.run_installer('core@1.2.3')

        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn('Set KRABB_VERSION', result.stderr)
        self.assertFalse(self.calls.exists())

    def test_invalid_plugin_ids_are_rejected(self):
        for plugin in ['../tools', 'tools@', 'tools@1@2', 'Tools', 'tools\nok']:
            with self.subTest(plugin=plugin):
                result = self.run_installer(plugin, KRABB_VERSION='')

                self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertIn('is not valid', result.stderr)
                self.assertFalse(self.calls.exists())

    def test_plugin_installs_refuse_core_variables(self):
        for env, message in [({}, 'install a plugin version with tools@VERSION'),
                             ({'KRABB_VERSION': ''}, 'plugins come from the plugin index')]:
            with self.subTest(message=message):
                result = self.run_installer('tools', **env)

                self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertIn(message, result.stderr)
                self.assertFalse(self.calls.exists())


if __name__ == '__main__':
    unittest.main(verbosity=2)
