"""Package manager files render from a release, and Linux packages build from its archives."""

import importlib.util
import io
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]

SPEC = importlib.util.spec_from_file_location('channels', ROOT / 'krabb-scripts' / 'channels.py')
channels = importlib.util.module_from_spec(SPEC)

SPEC.loader.exec_module(channels)


def sums(version):
    lines = []

    for index, (target, extension) in enumerate(channels.TARGETS.values()):
        lines.append(f'{str(index) * 64}  krabb-v{version}-{target}.{extension}')

    return '\n'.join(lines + [f'{"f" * 64}  install.sh']) + '\n'


class Rendering(unittest.TestCase):
    def render(self, text, version='0.2.0'):
        directory = tempfile.TemporaryDirectory()

        self.addCleanup(directory.cleanup)

        root = Path(directory.name)

        channels.render(version, text, 'a' * 64, root)

        return root

    def test_every_channel_names_the_release_archives(self):
        root = self.render(sums('0.2.0'))

        formula = (root / 'Formula' / 'krabb.rb').read_text()

        self.assertIn('version "0.2.0"', formula)
        self.assertIn('/v0.2.0/krabb-v0.2.0-aarch64-apple-darwin.tar.gz"', formula)
        self.assertIn(f'sha256 "{"0" * 64}"', formula)

        scoop = json.loads((root / 'bucket' / 'krabb.json').read_text())

        self.assertEqual(scoop['architecture']['64bit']['extract_dir'],
                         'krabb-v0.2.0-x86_64-pc-windows-msvc')

        self.assertEqual(scoop['architecture']['arm64']['hash'], '4' * 64)

        installer = root / 'krabb-distribution/winget/Krabblab.Krabb.installer.yaml'

        self.assertIn('RelativeFilePath: krabb-v0.2.0-x86_64-pc-windows-msvc\\bin\\krabb.exe',
                      installer.read_text())

        self.assertIn(f'InstallerSha256: {"5" * 64}', installer.read_text())

        # A service runs the daemon through the link winget keeps across upgrades.
        self.assertIn('PortableCommandAlias: krabb-daemon', installer.read_text())

        binary = (root / 'krabb-distribution/aur/krabb-bin/PKGBUILD').read_text()

        self.assertIn('cd "krabb-v0.2.0-$CARCH-unknown-linux-gnu"', binary)
        self.assertIn(f"sha256sums_aarch64=('{'2' * 64}')", binary)

        source = (root / 'krabb-distribution/aur/krabb/.SRCINFO').read_text()

        self.assertIn('\tsource = krabb-0.2.0.tar.gz::', source)
        self.assertNotIn('$pkgver', source)
        self.assertIn(f'\tsha256sums = {"a" * 64}', source)
        self.assertIn('\tmakedepends = cargo', source)

    def test_releases_before_the_managed_marker_are_refused(self):
        with self.assertRaisesRegex(channels.Failure, 'start at 0.2.0'):
            self.render(sums('0.1.1'), version='0.1.1')

    def test_every_package_marks_its_binaries_as_managed(self):
        root = self.render(sums('0.2.0'))

        self.assertIn('brew upgrade krabb', (root / 'Formula' / 'krabb.rb').read_text())
        self.assertIn('scoop update krabb', (root / 'bucket' / 'krabb.json').read_text())

        for package in ['krabb', 'krabb-bin']:
            text = (root / 'krabb-distribution/aur' / package / 'PKGBUILD').read_text()

            self.assertIn('/usr/lib/krabb/krabb.managed', text)

    def test_incomplete_releases_and_bad_versions_are_refused(self):
        partial = '\n'.join(sums('0.2.0').splitlines()[1:])

        for version, text in [('0.2.0', partial), ('0.2.0-rc.1', sums('0.2.0-rc.1'))]:
            with self.assertRaises(channels.Failure):
                self.render(text, version=version)

    # The files arrive with the first release that can be packaged, 0.2.0.
    @unittest.skipUnless((ROOT / 'Formula' / 'krabb.rb').exists(), 'no release rendered yet')
    def test_the_committed_files_match_the_script(self):
        formula = (ROOT / 'Formula' / 'krabb.rb').read_text()
        scoop = json.loads((ROOT / 'bucket' / 'krabb.json').read_text())
        info = (ROOT / 'krabb-distribution/aur/krabb/.SRCINFO').read_text()

        version = re.search(r'version "([^"]+)"', formula)[1]
        source_sha256 = re.search(r'\tsha256sums = ([0-9a-f]{64})', info)[1]
        pairs = re.findall(r'url "[^"]+/([^/"]+)"\n\s+sha256 "([0-9a-f]{64})"', formula)

        pairs += [(asset['url'].rsplit('/', 1)[1], asset['hash'])
                  for asset in scoop['architecture'].values()]

        directory = tempfile.TemporaryDirectory()

        self.addCleanup(directory.cleanup)

        root = Path(directory.name)
        text = ''.join(f'{digest}  {name}\n' for name, digest in pairs)

        for path in channels.render(version, text, source_sha256, root):
            committed = ROOT / path.relative_to(root)

            self.assertEqual(path.read_text(), committed.read_text(), committed)


def archive(directory, name):
    """A Linux release archive NAME in DIRECTORY, holding fake binaries."""

    path = Path(directory) / f'{name}.tar.gz'

    with tarfile.open(path, 'w:gz') as output:
        for member in ['bin/krabb', 'bin/krabb-daemon', 'LICENSE', 'NOTICE']:
            content = member.encode()
            entry = tarfile.TarInfo(f'{name}/{member}')
            entry.size = len(content)
            entry.mode = 0o755

            output.addfile(entry, io.BytesIO(content))

    return path


@unittest.skipUnless(os.name != 'nt' and shutil.which('bash'), 'requires Unix shell tools')
class LinuxPackages(unittest.TestCase):
    def build(self, kind, name):
        directory = tempfile.TemporaryDirectory()

        self.addCleanup(directory.cleanup)

        out = Path(directory.name) / 'out'

        result = subprocess.run(
            ['bash', str(ROOT / 'krabb-distribution' / kind / 'build.sh'),
             str(archive(directory.name, name)), str(out)],
            text=True, capture_output=True, check=False,
        )

        return result, out

    def test_foreign_archives_are_refused(self):
        for name in ['krabb-v0.2.0-beta-x86_64-unknown-linux-gnu',
                     'krabb-core-v0.2.0-x86_64-unknown-linux-gnu',
                     'krabb-v0.2.0-x86_64-apple-darwin']:
            result, _ = self.build('deb', name)

            self.assertEqual(result.returncode, 2, result.stderr)

    @unittest.skipUnless(shutil.which('dpkg-deb'), 'requires dpkg-deb')
    def test_the_deb_installs_the_binaries_and_marks_them(self):
        result, out = self.build('deb', 'krabb-v0.2.0-aarch64-unknown-linux-gnu')

        self.assertEqual(result.returncode, 0, result.stderr)

        package = out / 'krabb_0.2.0_arm64.deb'

        listing = subprocess.run(['dpkg-deb', '-c', str(package)], text=True,
                                 capture_output=True, check=True).stdout

        for path in ['./usr/bin/krabb', './usr/bin/krabb-daemon',
                     './usr/lib/krabb/krabb.managed']:
            self.assertIn(path, listing)

        control = subprocess.run(['dpkg-deb', '-f', str(package), 'Depends'], text=True,
                                 capture_output=True, check=True).stdout

        self.assertIn('libc6 (>= 2.28)', control)

    @unittest.skipUnless(shutil.which('dpkg-deb'), 'requires dpkg-deb')
    def test_a_release_candidate_sorts_before_its_release(self):
        result, out = self.build('deb', 'krabb-v0.2.0-rc.1-x86_64-unknown-linux-gnu')

        self.assertEqual(result.returncode, 0, result.stderr)

        version = subprocess.run(['dpkg-deb', '-f', str(out / 'krabb_0.2.0~rc.1_amd64.deb'),
                                  'Version'], text=True, capture_output=True, check=True).stdout

        self.assertEqual(version.strip(), '0.2.0~rc.1')

        older = subprocess.run(['dpkg', '--compare-versions', '0.2.0~rc.1', 'lt', '0.2.0'],
                               check=False)

        self.assertEqual(older.returncode, 0)

    @unittest.skipUnless(shutil.which('rpmbuild'), 'requires rpmbuild')
    def test_the_rpm_takes_a_release_candidate(self):
        result, out = self.build('rpm', 'krabb-v0.2.0-rc.1-aarch64-unknown-linux-gnu')

        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue((out / 'krabb-0.2.0~rc.1-1.aarch64.rpm').is_file())

    @unittest.skipUnless(shutil.which('rpmbuild'), 'requires rpmbuild')
    def test_the_rpm_installs_the_binaries_and_marks_them(self):
        result, out = self.build('rpm', 'krabb-v0.2.0-x86_64-unknown-linux-gnu')

        self.assertEqual(result.returncode, 0, result.stderr)

        listing = subprocess.run(['rpm', '-qpl', str(out / 'krabb-0.2.0-1.x86_64.rpm')],
                                 text=True, capture_output=True, check=True).stdout

        for path in ['/usr/bin/krabb', '/usr/bin/krabb-daemon', '/usr/lib/krabb/krabb.managed']:
            self.assertIn(path, listing)


if __name__ == '__main__':
    unittest.main()
