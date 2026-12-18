"""Packaging archives the named core or plugins, each at its own version."""

import os
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import tempfile
import tomllib
import unittest


ROOT = Path(__file__).resolve().parents[2]


@unittest.skipUnless(os.name != 'nt' and shutil.which('bash'), 'requires Unix shell tools')
class Packaging(unittest.TestCase):
    def test_current_and_legacy_plugin_layouts_preserve_artifacts(self):
        with tempfile.TemporaryDirectory(prefix='krabb packaging ') as directory:
            root = Path(directory)
            scripts = root / 'krabb-scripts'
            commands = root / 'commands'
            target = 'x86_64-unknown-linux-gnu'
            release = root / 'target' / target / 'release'

            for path in [scripts, commands, release]:
                path.mkdir(parents=True)

            for script in ['package.sh', 'version.sh']:
                shutil.copyfile(ROOT / 'krabb-scripts' / script, scripts / script)

            for name in ['Cargo.toml', 'LICENSE', 'NOTICE']:
                shutil.copyfile(ROOT / name, root / name)

            cargo = commands / 'cargo'

            cargo.write_text('#!/bin/sh\nprintf "%s\\n" "$@" > "$KRABB_FIXTURE_CARGO"\n')
            cargo.chmod(0o755)

            manifests = {}

            for source in (ROOT / 'krabb-plugins').rglob('krabb-plugin.toml'):
                plugin = tomllib.loads(source.read_text())['id']
                destination = root / source.relative_to(ROOT)

                destination.parent.mkdir(parents=True)
                shutil.copyfile(source, destination)

                manifests[plugin] = source.read_bytes()

            for name in ['krabb', 'krabb-daemon', *['krabb-plugin-' + p for p in manifests]]:
                (release / name).write_text(name)

            calls = root / 'cargo-calls'

            env = dict(os.environ, PATH=str(commands) + os.pathsep + os.environ['PATH'],
                       KRABB_FIXTURE_CARGO=str(calls))

            for layout in ['current', 'legacy']:
                with self.subTest(layout=layout):
                    if layout == 'legacy':
                        (root / 'krabb-plugins/channels').rename(root / 'krabb-plugins/messaging')
                        (root / 'krabb-plugins/clients/tui').rename(root / 'krabb-plugins/tui')

                    result = subprocess.run(
                        ['bash', str(scripts / 'package.sh'), target, 'core', *manifests],
                        cwd=root, env=env, text=True, capture_output=True, check=False,
                    )

                    self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                    self.assertEqual(len(list(root.glob('*.tar.gz'))), len(manifests) + 2)

                    for plugin, manifest in manifests.items():
                        version = tomllib.loads(manifest.decode())['version']
                        name = f'krabb-plugin-{plugin}-v{version}-{target}'

                        with tarfile.open(root / (name + '.tar.gz')) as archive:
                            self.assertEqual(
                                archive.extractfile(name + '/krabb-plugin.toml').read(), manifest,
                            )

                            binary = 'krabb-plugin-' + plugin

                            self.assertEqual(
                                archive.extractfile(name + '/bin/' + binary).read(),
                                binary.encode(),
                            )

            for archive in root.glob('*.tar.gz'):
                archive.unlink()

            cargo_toml = root / 'Cargo.toml'

            cargo_toml.write_text(re.sub(r'(?m)^version = ".*"$', 'version = "0.2.0-rc.1"',
                                         cargo_toml.read_text(), count=1))

            result = subprocess.run(
                ['bash', str(scripts / 'package.sh'), target],
                cwd=root, env=env, text=True, capture_output=True, check=False,
            )

            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

            self.assertEqual(sorted(path.name for path in root.glob('*.tar.gz')),
                             [f'krabb-core-v0.2.0-rc.1-{target}.tar.gz',
                              f'krabb-v0.2.0-rc.1-{target}.tar.gz'])

            # The old name is the same file, for Krabb versions that look for it.
            self.assertEqual((root / f'krabb-core-v0.2.0-rc.1-{target}.tar.gz').read_bytes(),
                             (root / f'krabb-v0.2.0-rc.1-{target}.tar.gz').read_bytes())

            for archive in root.glob('*.tar.gz'):
                archive.unlink()

            tools = next((root / 'krabb-plugins').rglob('tools/krabb-plugin.toml'))

            tools.write_text(re.sub(r'(?m)^version = ".*"$', 'version = "0.2.0"',
                                    tools.read_text(), count=1))

            result = subprocess.run(
                ['bash', str(scripts / 'package.sh'), target, 'tools'],
                cwd=root, env=env, text=True, capture_output=True, check=False,
            )

            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

            self.assertEqual([path.name for path in root.glob('*.tar.gz')],
                             [f'krabb-plugin-tools-v0.2.0-{target}.tar.gz'])

            self.assertIn('-p\nkrabb-plugin-tools\n', calls.read_text())
            self.assertNotIn('krabb-daemon', calls.read_text())

            self.assertTrue(
                calls.read_text().startswith('build\n--target\nx86_64-unknown-linux-gnu\n'),
            )

            # Releases link Linux binaries against an older glibc.
            zigbuild = commands / 'cargo-zigbuild'

            zigbuild.write_text('#!/bin/sh\n')
            zigbuild.chmod(0o755)

            result = subprocess.run(
                ['bash', str(scripts / 'package.sh'), target, 'tools'],
                cwd=root, env=dict(env, KRABB_GLIBC='2.28'), text=True, capture_output=True,
                check=False,
            )

            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

            self.assertTrue(
                calls.read_text().startswith('zigbuild\n--target\nx86_64-unknown-linux-gnu.2.28\n'),
            )

            for invalid in [['core', '../x'], ['missing']]:
                result = subprocess.run(
                    ['bash', str(scripts / 'package.sh'), target, *invalid],
                    cwd=root, env=env, text=True, capture_output=True, check=False,
                )

                self.assertEqual(result.returncode, 2, result.stdout + result.stderr)
