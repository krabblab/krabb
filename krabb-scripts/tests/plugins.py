"""Plugin publication pushes new versions, and the index comes from the registry alone."""

import importlib.util
import hashlib
import io
import json
from pathlib import Path
import tarfile
import tempfile
import unittest
from unittest import mock
import zipfile


ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location('plugins', ROOT / 'krabb-scripts/plugins.py')
plugins = importlib.util.module_from_spec(SPEC)

SPEC.loader.exec_module(plugins)

REGISTRY = 'ghcr.io/krabblab/krabb/plugins'
SOURCE = 'https://github.com/krabblab/krabb'

MANIFEST = '''id = "{id}"
version = "{version}"
capabilities = ["tool"]
permissions = ["network"]
secrets = ["KRABB_ECHO_KEY"]

[protocol]
major = 0
minor = 1
'''


def layer(name, digest='a' * 64, size=10, media='application/gzip'):
    return {'digest': f'sha256:{digest}', 'size': size, 'mediaType': media,
            'annotations': {plugins.TITLE: name}}


def version_manifest(plugin, version, withdrawn=None, protocol='0.1'):
    annotations = {
        plugins.TITLE: plugin,
        plugins.VERSION_KEY: version,
        plugins.CREATED: '2026-11-20T10:00:00Z',
        plugins.PROTOCOL: protocol,
        plugins.PERMISSIONS: '["network"]',
        plugins.SECRETS: '[]',
    }

    if withdrawn:
        annotations[plugins.WITHDRAWN] = withdrawn

    layers = [layer(f'krabb-{plugin}-v{version}-{target}.{extension}')
              for target, extension in plugins.TARGETS.items()]

    return {'annotations': annotations, 'layers': layers}


def packed(name, plugin, version):
    """A plugin archive with nothing but its manifest."""

    text = (f'id = "{plugin}"\nversion = "{version}"\npermissions = ["network"]\n'
            f'# {name}\n[protocol]\nmajor = 0\nminor = 1\n').encode()

    output = io.BytesIO()

    if name.endswith('.zip'):
        with zipfile.ZipFile(output, 'w') as archive:
            archive.writestr('package/krabb-plugin.toml', text)
    else:
        with tarfile.open(fileobj=output, mode='w:gz') as archive:
            entry = tarfile.TarInfo('package/krabb-plugin.toml')
            entry.size = len(text)

            archive.addfile(entry, io.BytesIO(text))

    return output.getvalue()


class Fake(plugins.Registry):
    """An in-memory registry that records what `oras` pushes to it."""

    def __init__(self, manifests=None):
        super().__init__(REGISTRY)

        self.manifests = dict(manifests or {})
        self.blobs = {}
        # Who signed which name with which content, as GitHub knows it.
        self.signed = set()

    def tags(self):
        return list(self.manifests)

    def manifest(self, tag):
        return self.manifests.get(tag)

    def blob(self, digest):
        return self.blobs.get(digest)

    def archive(self, digest, size, path):
        path.write_bytes(self.blobs[digest])

    def attested(self, _, path, workflow, bundle=None):
        sha256 = plugins.digest(path)

        return [name for signer, name, content in self.signed
                if (signer, content) == (workflow, sha256)]

    def add(self, plugin, version, signer=plugins.PUBLISH_WORKFLOW, **options):
        """Publishes a version with archives of its own, which SIGNER signed."""

        manifest = version_manifest(plugin, version, **options)

        for item in manifest['layers']:
            name = item['annotations'][plugins.TITLE].replace('krabb-', 'krabb-plugin-', 1)
            content = packed(name, plugin, version)
            sha256 = hashlib.sha256(content).hexdigest()

            item.update(digest=f'sha256:{sha256}', size=len(content))

            item['annotations'][plugins.TITLE] = name
            self.blobs[sha256] = content

            if signer:
                self.signed.add((signer, name, sha256))

        self.manifests[f'{plugin}-{version}'] = manifest

    def oras(self, command, cwd, failure):
        if command[0] == 'manifest':
            tag = command[-2].split(':')[-1]
            self.manifests[tag] = json.loads(Path(cwd, command[-1]).read_text())

            return

        tag = command[1].split(':')[-1]
        annotations = {}
        layers = []
        rest = iter(command[4:])

        for item in rest:
            if item == '--annotation':
                key, value = next(rest).split('=', 1)
                annotations[key] = value
            else:
                name, media = item.split(':')
                content = Path(cwd, name).read_bytes()

                sha256 = hashlib.sha256(content).hexdigest()

                self.blobs[sha256] = content

                layers.append(layer(name, sha256, len(content), media))

        self.manifests[tag] = {'annotations': annotations, 'layers': layers}


class Publication(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory(prefix='krabb plugins ')

        self.addCleanup(directory.cleanup)

        self.root = Path(directory.name)
        self.dist = self.root / 'dist'

        self.dist.mkdir()

        for plugin, version in [('echo', '0.2.0'), ('tools', '0.1.0')]:
            self.manifest(plugin, version)

    def manifest(self, plugin, version, group='channels', crate=None):
        path = self.root / 'krabb-plugins' / group / plugin / 'krabb-plugin.toml'

        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(MANIFEST.format(id=plugin, version=version))
        (path.parent / 'Cargo.toml').write_text(f'[package]\nversion = "{crate or version}"\n')

    def archives(self, plugin, version):
        for target, extension in plugins.TARGETS.items():
            name = f'krabb-plugin-{plugin}-v{version}-{target}.{extension}'

            (self.dist / name).write_text(name)

    def publish(self, registry, pullable=True):
        with mock.patch.object(plugins, 'Registry', return_value=registry), \
                mock.patch.object(plugins, 'oras', registry.oras), \
                mock.patch.object(plugins, 'pullable', return_value=pullable) as checked, \
                mock.patch('builtins.print'):
            plugins.publish(self.dist, REGISTRY, SOURCE, root=self.root,
                            now=plugins.datetime.datetime(2026, 11, 21, 9, 30))

        return checked

    def test_unpublished_versions_are_pushed_and_indexed(self):
        registry = Fake({'tools-0.1.0': version_manifest('tools', '0.1.0'),
                         'echo-0.1.0': version_manifest('echo', '0.1.0', 'crashes on start')})

        self.assertEqual(plugins.unpublished(registry, plugins.manifests(self.root)), ['echo'])

        self.archives('echo', '0.2.0')

        pushed = mock.Mock(wraps=registry.oras)
        registry.oras = pushed
        checked = self.publish(registry)
        command = pushed.call_args_list[0].args[0]

        self.assertEqual(command[:2], ['push', f'{REGISTRY}:echo-0.2.0'])
        self.assertIn(f'{plugins.SOURCE_KEY}={SOURCE}', command)
        self.assertIn(f'{plugins.PROTOCOL}=0.1', command)
        self.assertIn(f'{plugins.CREATED}=2026-11-21T09:30:00Z', command)
        self.assertEqual(pushed.call_args_list[0].args[1], self.dist)
        self.assertEqual(len([item for item in command if item.startswith('krabb-plugin-echo')]), 6)
        self.assertEqual(pushed.call_count, 1, 'the Index workflow publishes the index')
        self.assertEqual(len(checked.call_args.args[1]), 6)

        entries = {}

        for tag in ['echo-0.1.0', 'echo-0.2.0', 'tools-0.1.0']:
            plugin, entry = plugins.release(tag, registry.manifests[tag])

            entries.setdefault(plugin, []).append(entry)

        release = entries['echo'][1]

        self.assertEqual(entries['echo'][0]['yanked'], 'crashes on start')
        self.assertEqual(release['version'], '0.2.0')
        self.assertEqual(release['protocol'], {'major': 0, 'minor': 1})
        self.assertEqual(release['released'], '2026-11-21')
        self.assertEqual(release['permissions'], ['network'])
        self.assertEqual(release['secrets'], ['KRABB_ECHO_KEY'])
        self.assertNotIn('yanked', release)

        linux = release['artifacts']['x86_64-unknown-linux-gnu']
        archive = self.dist / f'krabb-plugin-echo-v0.2.0-x86_64-unknown-linux-gnu.tar.gz'

        self.assertEqual(linux['sha256'], plugins.digest(archive))
        self.assertEqual(linux['size'], archive.stat().st_size)

        pushed.reset_mock()
        self.publish(registry)

        self.assertFalse(pushed.called)

    def test_the_oldest_krabb_a_version_needs_reaches_the_index(self):
        path = self.root / 'krabb-plugins/channels/echo/krabb-plugin.toml'
        text = path.read_text()

        path.write_text('krabb = "0.1.0-rc.3"\n' + text)
        self.archives('echo', '0.2.0')

        registry = Fake({'tools-0.1.0': version_manifest('tools', '0.1.0')})

        self.publish(registry)

        plugin, entry = plugins.release('echo-0.2.0', registry.manifests['echo-0.2.0'])

        self.assertEqual((plugin, entry['krabb']), ('echo', '0.1.0-rc.3'))

        tools = plugins.release('tools-0.1.0', registry.manifests['tools-0.1.0'])[1]

        self.assertNotIn('krabb', tools)

        broken = version_manifest('echo', '0.3.0')
        broken['annotations'][plugins.KRABB] = 'soon'

        self.assertIsNone(plugins.release('echo-0.3.0', broken))

        for value in ['0.1.0\n', 7]:
            broken['annotations'][plugins.KRABB] = value

            self.assertIsNone(plugins.release('echo-0.3.0', broken))

        path.write_text('krabb = "soon"\n' + text)

        with self.assertRaisesRegex(plugins.Failure, 'invalid Krabb version: soon'):
            plugins.manifests(self.root)

    def stale(self, registry):
        with mock.patch.object(plugins, 'attested', registry.attested):
            return plugins.stale(registry)

    def seal(self, registry, oras=None, before=None, unlisted=(), now=None):
        """Writes, signs, and pushes the index, as the Index workflow does. Without UNLISTED, as
        long after the versions from before there were proofs."""

        path, proof = self.root / 'index.json', self.root / 'proof.json'

        proof.write_text('{"proof": true}')

        # Most tests are about something else than the versions from before there were proofs.
        listed = {tag: plugins.summary(entry[1]) for tag, manifest in registry.manifests.items()
                  if tag not in (unlisted or ()) and (entry := plugins.release(tag, manifest))}

        (self.root / 'unsigned.json').write_text(json.dumps(listed))

        if unlisted is None:
            (self.root / 'unsigned.json').unlink()

        with mock.patch.object(plugins, 'oras', oras or registry.oras), \
                mock.patch.object(plugins, 'UNSIGNED', self.root / 'unsigned.json'), \
                mock.patch.object(plugins, 'attested', registry.attested), \
                mock.patch('builtins.print') as output:
            plugins.index(registry, path, now)

            registry.signed.add((plugins.INDEX_WORKFLOW, 'index.json', plugins.digest(path)))

            if before:
                before()

            plugins.seal(registry, path, proof)

        return output

    def test_the_index_comes_from_the_tags_and_skips_foreign_ones(self):
        registry = Fake({'tools-0.1.0': version_manifest('tools', '0.1.0'),
                         'a2a-0.1.0': {'annotations': {plugins.TITLE: 'a2a'}, 'layers': []},
                         'echo-9.9.9': version_manifest('echo', '0.1.0')})

        self.assertTrue(self.stale(registry))

        output = self.seal(registry)

        self.assertFalse(self.stale(registry))

        layers = registry.manifests['index']['layers']

        # Krabb 0.1 takes the first layer as the index.
        self.assertEqual([item['mediaType'] for item in layers],
                         [plugins.INDEX_MEDIA, plugins.PROOF_MEDIA])

        self.assertEqual(layers[0]['digest'],
                         f"sha256:{plugins.digest(self.root / 'index.json')}")

        with mock.patch.object(plugins, 'Registry', return_value=registry), \
                mock.patch.object(plugins, 'attested', registry.attested), \
                mock.patch('builtins.print') as stale:
            self.assertEqual(plugins.main(['stale', REGISTRY]), 0)

        stale.assert_called_once_with('false')

        warnings = [call.args[0] for call in output.call_args_list
                    if call.kwargs.get('file') is plugins.sys.stderr]

        self.assertEqual(len(warnings), 2)
        self.assertIn('Tag a2a-0.1.0 has no Krabb plugin metadata', warnings[0])
        output.assert_any_call('[INFO] Wrote the plugin index with 1 plugin version.')

        # An index from before it was signed is signed by the next run.
        layers.pop()

        self.assertTrue(self.stale(registry))

        # Something else beside the index is no proof.
        layers.append(layer('notes', media='text/plain'))

        self.assertTrue(self.stale(registry))

    def test_everybody_has_to_reach_the_index_and_its_proof(self):
        registry = Fake({'tools-0.1.0': version_manifest('tools', '0.1.0')})

        with self.assertRaisesRegex(plugins.Failure, 'has no plugin index'):
            plugins.reachable(registry)

        self.seal(registry)

        with mock.patch.object(plugins, 'pullable', return_value=True) as checked:
            plugins.reachable(registry)

        self.assertEqual(checked.call_args.args[1], [
            plugins.digest(self.root / 'index.json'), plugins.digest(self.root / 'proof.json')])

        with mock.patch.object(plugins, 'pullable', return_value=False), \
                self.assertRaisesRegex(plugins.Failure, 'Make the package public'):
            plugins.reachable(registry)

    def test_a_withdrawal_arrives_although_something_changes_while_it_is_signed(self):
        registry = Fake({'tools-0.1.0': version_manifest('tools', '0.1.0', 'Broken.')})

        def published():
            registry.manifests['echo-0.1.0'] = version_manifest('echo', '0.1.0')

        self.seal(registry, before=published)

        self.assertIn(b'Broken.', (self.root / 'index.json').read_bytes())
        self.assertIn('index', registry.manifests)
        self.assertTrue(self.stale(registry))

    def test_a_new_version_needs_a_proof_of_its_own(self):
        registry = Fake()

        registry.add('tools', '0.1.0', signer=None)
        self.seal(registry)

        # From now on, the signed index vouches for it, and nobody has to.
        registry.add('echo', '0.1.0')
        self.seal(registry, unlisted=['tools-0.1.0', 'echo-0.1.0'])

        index = json.loads((self.root / 'index.json').read_text())

        self.assertEqual(sorted(index['plugins']), ['echo', 'tools'])

        # Neither the proof of another workflow counts, nor none at all.
        for signer in [None, plugins.INDEX_WORKFLOW, 'package.yml']:
            registry.add('evil', '0.1.0', signer=signer)

            with self.subTest(signer=signer), \
                    self.assertRaisesRegex(plugins.Failure, 'who built krabb-plugin-evil-v0.1.0-'):
                self.seal(registry, unlisted=['evil-0.1.0'])

        # Neither does the proof of another plugin, or of an older version.
        evil = registry.manifests.pop('evil-0.1.0')
        own = registry.manifests['echo-0.1.0']['layers']

        for item, other in zip(evil['layers'], own):
            item.update(digest=other['digest'], size=other['size'])

        registry.manifests['evil-0.1.0'] = evil

        with self.assertRaisesRegex(plugins.Failure, 'who built krabb-plugin-evil-v0.1.0-'):
            self.seal(registry, unlisted=['evil-0.1.0'])

    def test_a_signed_version_only_gets_withdrawn_or_a_newer_protocol(self):
        registry = Fake()

        registry.add('echo', '0.1.0')
        self.seal(registry)

        annotations = registry.manifests['echo-0.1.0']['annotations']
        before = dict(annotations)

        for key, value, name in [(plugins.PERMISSIONS, '[]', 'permissions'),
                                 (plugins.KRABB, '9.0.0', 'krabb'),
                                 (plugins.PROTOCOL, '0.0', 'protocol'),
                                 (plugins.CREATED, '2020-01-01T00:00:00Z', 'released')]:
            annotations[key] = value

            with self.subTest(name=name), \
                    self.assertRaisesRegex(plugins.Failure, f'has another `{name}`'):
                self.seal(registry)

            annotations.clear()
            annotations.update(before)

        annotations.update({plugins.PROTOCOL: '0.2', plugins.WITHDRAWN: 'Broken.'})
        self.seal(registry)

        # What is withdrawn does not come back.
        del annotations[plugins.WITHDRAWN]

        with self.assertRaisesRegex(plugins.Failure, 'has another `yanked`'):
            self.seal(registry)

        annotations[plugins.WITHDRAWN] = 'Broken.'
        layers = registry.manifests['echo-0.1.0']['layers']

        layers[0]['digest'] = layers[1]['digest']

        with self.assertRaisesRegex(plugins.Failure, 'has another `artifacts`'):
            self.seal(registry)

    def test_an_index_that_we_did_not_sign_vouches_for_nothing(self):
        registry = Fake()

        registry.add('echo', '0.1.0', signer=None)
        self.seal(registry)

        self.assertFalse(self.stale(registry))

        # Somebody writes an index of their own with a proof beside it, or GitHub is down.
        registry.signed.clear()

        with self.assertRaisesRegex(plugins.Failure, 'proof of the plugin index .* does not hold'):
            self.stale(registry)

        with self.assertRaisesRegex(plugins.Failure, 'proof of the plugin index .* does not hold'):
            self.seal(registry)

        # Without any, only the list from before there were proofs is left, and later nothing.
        del registry.manifests['index']

        with self.assertRaisesRegex(plugins.Failure, 'Nobody can say who built'):
            self.seal(registry, unlisted=['echo-0.1.0'])

        with self.assertRaisesRegex(plugins.Failure, 'no signed index before this one'):
            self.seal(registry, unlisted=None)

    def test_a_signed_version_cannot_go_and_come_back(self):
        registry = Fake()

        registry.add('echo', '0.1.0')
        registry.add('tools', '0.1.0', withdrawn='Broken.')
        self.seal(registry)
        self.seal(registry, unlisted=None)

        tools = registry.manifests.pop('tools-0.1.0')

        with self.assertRaisesRegex(plugins.Failure, 'no longer has 1 .* such as tools 0.1.0'):
            self.seal(registry, unlisted=None)

        # Broken words make it somebody else's tag, which is the same.
        tools['annotations'][plugins.PROTOCOL] = 'one'
        registry.manifests['tools-0.1.0'] = tools

        with self.assertRaisesRegex(plugins.Failure, 'no longer has 1 .* such as tools 0.1.0'):
            self.seal(registry, unlisted=None)

    def test_a_new_version_is_described_by_its_own_manifest(self):
        for key, value in [(plugins.PERMISSIONS, '[]'), (plugins.SECRETS, '["KEY"]'),
                           (plugins.PROTOCOL, '0.0'), (plugins.KRABB, '9.0.0')]:
            registry = Fake()

            registry.add('echo', '0.1.0')

            registry.manifests['echo-0.1.0']['annotations'][key] = value

            with self.subTest(key=key), \
                    self.assertRaisesRegex(plugins.Failure, 'another .* than its manifest'):
                self.seal(registry, unlisted=['echo-0.1.0'])

        # Protocol can have corrected it before the index had it.
        registry = Fake()

        registry.add('echo', '0.1.0', protocol='0.2')
        self.seal(registry, unlisted=['echo-0.1.0'])

        path = self.root / 'broken.tar.gz'
        whole = packed(path.name, 'echo', '0.1.0')

        for content in [b'no archive', whole[:40], whole.replace(whole[20:30], b'x' * 10)]:
            path.write_bytes(content)

            with self.assertRaisesRegex(plugins.Failure, 'broken.tar.gz has no readable manifest'):
                plugins.declared(path)

    def test_each_index_is_newer_than_the_one_before(self):
        registry = Fake({'tools-0.1.0': version_manifest('tools', '0.1.0')})
        signed = []

        for day in [1, 2]:
            now = plugins.datetime.datetime(2027, 1, day, tzinfo=plugins.datetime.timezone.utc)

            self.seal(registry, now=now)
            signed.append(json.loads((self.root / 'index.json').read_text())['signed'])

        self.assertEqual(signed[1] - signed[0], 24 * 60 * 60)

    def test_only_the_name_that_was_signed_counts(self):
        path = self.root / 'archive.tar.gz'
        registry = Fake()

        path.write_bytes(b'content')

        def answer(subjects, status=0):
            found = [{'verificationResult': {'statement': {'subject': subjects}}}]

            return mock.Mock(returncode=status, stdout=json.dumps(found), stderr='no')

        ours = {'name': 'ours.tar.gz', 'digest': {'sha256': plugins.digest(path)}}
        other = {'name': 'other.tar.gz', 'digest': {'sha256': '0' * 64}}

        with mock.patch.object(plugins.subprocess, 'run', return_value=answer([other, ours])) \
                as run:
            names = plugins.attested('krabblab/krabb', path, plugins.PUBLISH_WORKFLOW)

        self.assertEqual(names, ['ours.tar.gz'])

        command = run.call_args.args[0]

        self.assertIn('--deny-self-hosted-runners', command)
        self.assertEqual(command[command.index('--source-ref') + 1], 'refs/heads/main')
        self.assertEqual(command[command.index('--repo') + 1], 'krabblab/krabb')

        self.assertEqual(
            command[command.index('--cert-identity') + 1],
            'https://github.com/krabblab/krabb/.github/workflows/publish.yml@refs/heads/main')

        with mock.patch.object(plugins.subprocess, 'run', return_value=answer([ours], 1)), \
                mock.patch('builtins.print'):
            self.assertEqual(plugins.attested('krabblab/krabb', path, plugins.PUBLISH_WORKFLOW), [])

        with mock.patch.object(plugins.subprocess, 'run', return_value=answer([{}])), \
                self.assertRaisesRegex(plugins.Failure, 'gh answered something else'):
            plugins.attested('krabblab/krabb', path, plugins.PUBLISH_WORKFLOW)

    def test_the_versions_from_before_proofs_are_listed(self):
        listed = json.loads(plugins.UNSIGNED.read_text())

        self.assertTrue(listed)

        for tag, checksum in listed.items():
            self.assertRegex(tag, r'^[a-z0-9-]+-0\.[0-9]+\.[0-9]+')
            self.assertRegex(checksum, r'^[0-9a-f]{64}$')

    def test_publication_stops_on_unusable_versions(self):
        registry = Fake()

        self.archives('echo', '0.2.0')

        with self.assertRaisesRegex(plugins.Failure, 'tools 0.1.0 is missing its .* archive'):
            self.publish(registry)

        self.archives('tools', '0.1.0')

        oversized = self.dist / 'krabb-plugin-tools-v0.1.0-x86_64-unknown-linux-gnu.tar.gz'

        with mock.patch.object(plugins, 'ARCHIVE_LIMIT', oversized.stat().st_size - 1), \
                self.assertRaisesRegex(plugins.Failure, 'archive over 64 MiB'):
            self.publish(registry)

        with self.assertRaisesRegex(plugins.Failure, 'Make the package public'):
            self.publish(registry, pullable=False)

        failed = mock.Mock(return_value=mock.Mock(returncode=1, stderr='denied'))

        with mock.patch.object(plugins.subprocess, 'run', failed), \
                self.assertRaisesRegex(plugins.Failure, 'Pushing tools 0.1.0 failed: denied'):
            plugins.push(REGISTRY, SOURCE, plugins.manifests(self.root)['tools'],
                         plugins.archives(self.dist, 'tools', '0.1.0'), self.dist, 'now')

    def test_manifests_must_declare_the_protocol_their_code_speaks(self):
        types = self.root / 'krabb-core' / 'src' / 'types.rs'

        types.parent.mkdir(parents=True)
        types.write_text('pub const CURRENT: Self = Self { major: 0, minor: 1 };\n')

        self.assertEqual(plugins.spoken(self.root), '0.1')
        self.assertEqual(sorted(plugins.manifests(self.root)), ['echo', 'tools'])

        types.write_text('pub const CURRENT: Self = Self { major: 0, minor: 3 };\n')

        with self.assertRaisesRegex(plugins.Failure,
                                    'echo declares protocol 0.1, but its code speaks 0.3'):
            plugins.manifests(self.root)

    def test_the_repository_manifests_match_the_protocol_the_code_speaks(self):
        current = plugins.spoken()

        self.assertIsNotNone(current)
        self.assertTrue(plugins.manifests())

    def test_protocol_correction_touches_only_versions_built_after_the_change(self):
        def built(plugin, version, commit=None):
            manifest = version_manifest(plugin, version, protocol='0.2')

            if commit:
                manifest['annotations'][plugins.REVISION] = commit

            return manifest

        after, before = 'b' * 40, 'c' * 40

        registry = Fake({
            'echo-0.1.0': built('echo', '0.1.0'),
            'echo-0.2.0': built('echo', '0.2.0', before),
            'echo-0.3.0': built('echo', '0.3.0', after),
        })

        def descends(commit, ancestor, root=None):
            return commit == after

        registry.manifests['echo-0.4.0'] = built('echo', '0.4.0', after)
        registry.manifests['echo-0.4.0']['annotations'][plugins.PROTOCOL] = '0.4'

        with mock.patch.object(plugins, 'Registry', return_value=registry), \
                mock.patch.object(plugins, 'oras', registry.oras), \
                mock.patch.object(plugins, 'descends', descends), \
                mock.patch.object(plugins, 'known', return_value=True), \
                mock.patch('builtins.print'):
            corrected = plugins.protocol(REGISTRY, 'a' * 40, '0.3')

            self.assertEqual(plugins.protocol(REGISTRY, 'a' * 40, '0.3'), [])

        protocols = {tag: registry.manifests[tag]['annotations'][plugins.PROTOCOL]
                     for tag in ['echo-0.1.0', 'echo-0.2.0', 'echo-0.3.0']}

        self.assertEqual(corrected, ['echo-0.3.0'])
        self.assertEqual(protocols, {'echo-0.1.0': '0.2', 'echo-0.2.0': '0.2', 'echo-0.3.0': '0.3'})

        # A newer protocol is never lowered.
        self.assertEqual(registry.manifests['echo-0.4.0']['annotations'][plugins.PROTOCOL], '0.4')

        with self.assertRaisesRegex(plugins.Failure, 'Give a full 40-character commit'):
            plugins.protocol(REGISTRY, 'a' * 12, '0.3')

    def test_a_protocol_the_check_cannot_read_stops_publishing(self):
        types = self.root / 'krabb-core' / 'src' / 'types.rs'

        types.parent.mkdir(parents=True)
        types.write_text('pub const CURRENT: Protocol = Protocol::new(0, 3);\n')

        with self.assertRaisesRegex(plugins.Failure, 'Cannot read Protocol::CURRENT'):
            plugins.manifests(self.root)

    def test_withdrawal_annotates_the_version(self):
        registry = Fake({'echo-0.1.0': version_manifest('echo', '0.1.0')})

        def withdraw(*arguments):
            with mock.patch.object(plugins, 'Registry', return_value=registry), \
                    mock.patch.object(plugins, 'oras', registry.oras), \
                    mock.patch('builtins.print'):
                plugins.withdraw(REGISTRY, *arguments)

        withdraw('echo', '0.1.0', ' Crashes on start. ')

        annotations = registry.manifests['echo-0.1.0']['annotations']

        self.assertEqual(annotations[plugins.WITHDRAWN], 'Crashes on start.')
        self.assertTrue(self.stale(registry))

        with self.assertRaisesRegex(plugins.Failure, 'echo 0.2.0 is not published'):
            withdraw('echo', '0.2.0', 'Broken.')

        with self.assertRaisesRegex(plugins.Failure, 'Give a reason'):
            withdraw('echo', '0.1.0', ' ')

    def test_registry_reads_authenticate_page_and_treat_missing_as_empty(self):
        page = '</v2/krabblab/krabb/plugins/tags/list?n=1&last=e>; rel="next"'
        responses = [({'tags': ['echo-0.1.0']}, {'Link': page}), ({'tags': ['tools-0.1.0']}, {})]

        registry = plugins.Registry(REGISTRY)
        registry.bearer = 'token'

        with mock.patch.object(registry, 'get', side_effect=responses) as get:
            self.assertEqual(registry.tags(), ['echo-0.1.0', 'tools-0.1.0'])

        self.assertTrue(get.call_args_list[1].args[0].endswith('last=e'))

        with mock.patch.object(registry, 'get', return_value=(None, None)):
            self.assertEqual(registry.tags(), [])

        token = mock.MagicMock()
        token.__enter__.return_value.read.return_value = b'{"token": "pull"}'

        with mock.patch.dict(plugins.os.environ, {'KRABB_REGISTRY_TOKEN': 'secret',
                                                  'KRABB_REGISTRY_USER': 'bot'}), \
                mock.patch.object(plugins.urllib.request, 'urlopen', return_value=token) as open:
            self.assertEqual(plugins.Registry(REGISTRY).authorize(), 'pull')

        self.assertTrue(open.call_args.args[0].get_header('Authorization').startswith('Basic '))

        document = mock.MagicMock()
        document.__enter__.return_value.read.return_value = b'{"layers": []}'
        missing = plugins.urllib.error.HTTPError('url', 404, 'missing', {}, None)
        denied = plugins.urllib.error.HTTPError('url', 401, 'denied', {}, None)
        opener = mock.Mock(open=mock.Mock(side_effect=[document, missing, denied, denied]))

        with mock.patch.object(plugins.urllib.request, 'build_opener', return_value=opener), \
                mock.patch.object(registry, 'authorize', return_value='token'):
            self.assertEqual(registry.manifest('index'), {'layers': []})
            self.assertIsNone(registry.manifest('echo-0.2.0'))

            with self.assertRaisesRegex(plugins.Failure, 'answered 401'):
                registry.manifest('echo-0.3.0')

        request = opener.open.call_args_list[0].args[0]

        self.assertEqual(request.get_header('Authorization'), 'Bearer token')
        self.assertEqual(request.get_header('Accept'), plugins.OCI_MANIFEST)

        expired = plugins.urllib.error.HTTPError('url', 401, 'expired', {}, None)
        opener = mock.Mock(open=mock.Mock(side_effect=[expired, document]))

        with mock.patch.object(plugins.urllib.request, 'build_opener', return_value=opener), \
                mock.patch.object(registry, 'authorize', return_value='fresh') as authorize:
            self.assertEqual(registry.manifest('index'), {'layers': []})

        authorize.assert_called_once()
        self.assertEqual(opener.open.call_args.args[0].get_header('Authorization'), 'Bearer fresh')

    def test_malformed_versions_are_left_out_of_the_index(self):
        valid = version_manifest('echo', '0.1.0')

        self.assertIsNotNone(plugins.release('echo-0.1.0', valid))

        for change in [
            lambda manifest: manifest['annotations'].update({plugins.PERMISSIONS: '{bad'}),
            lambda manifest: manifest['annotations'].update({plugins.SECRETS: '[1]'}),
            lambda manifest: manifest['layers'][0].pop('size'),
            lambda manifest: manifest['annotations'].update({plugins.PROTOCOL: 'one'}),
        ]:
            manifest = version_manifest('echo', '0.1.0')

            change(manifest)

            self.assertIsNone(plugins.release('echo-0.1.0', manifest))

        self.assertIsNone(plugins.release('echo-0.1.0', None))

    def test_registries_and_manifests_are_validated(self):
        with self.assertRaisesRegex(plugins.Failure, 'not a valid OCI repository'):
            plugins.publish(self.dist, 'GHCR.io', SOURCE, root=self.root)

        self.manifest('echo', '0.2.0', group='clients')

        with self.assertRaisesRegex(plugins.Failure, 'more than one manifest'):
            plugins.manifests(self.root)

        self.manifest('My_Plugin', '0.1.0', group='clients')

        with self.assertRaisesRegex(plugins.Failure, 'Plugin ID My_Plugin is not valid'):
            plugins.manifests(self.root)

        (self.root / 'krabb-plugins/clients/My_Plugin/krabb-plugin.toml').unlink()
        self.manifest('echo', 'main', group='channels')
        (self.root / 'krabb-plugins/clients/echo/krabb-plugin.toml').unlink()

        with self.assertRaisesRegex(plugins.Failure, 'invalid version: main'):
            plugins.manifests(self.root)

        self.manifest('echo', '0.2.0-rc.1', crate='0.1.0')

        with self.assertRaisesRegex(plugins.Failure, '0.2.0-rc.1 in its manifest but 0.1.0'):
            plugins.manifests(self.root)

        cargo = self.root / 'krabb-plugins/channels/echo/Cargo.toml'

        for content in ['[package]\nversion.workspace = true\n', 'package = 1\n']:
            cargo.write_text(content)

            with self.assertRaisesRegex(plugins.Failure, 'needs its own version in Cargo.toml'):
                plugins.manifests(self.root)

    def test_pull_checks_stop_at_the_storage_redirect(self):
        token = mock.MagicMock()
        token.__enter__.return_value.read.return_value = b'{"token": "anonymous"}'

        def check(code):
            error = plugins.urllib.error.HTTPError('url', code, 'status', {}, None)
            opener = mock.Mock(open=mock.Mock(side_effect=error))

            with mock.patch.object(plugins.urllib.request, 'urlopen', return_value=token), \
                    mock.patch.object(plugins.urllib.request, 'build_opener',
                                      return_value=opener):
                result = plugins.pullable(REGISTRY, ['a' * 64, 'b' * 64])

            request = opener.open.call_args.args[0]

            self.assertEqual(request.get_method(), 'HEAD')
            self.assertEqual(request.get_header('Authorization'), 'Bearer anonymous')

            return result

        self.assertTrue(check(307))
        self.assertFalse(check(401))

    def test_repository_manifests_are_publishable(self):
        found = plugins.manifests()

        self.assertIn('telegram', found)
        self.assertTrue(all(plugins.VERSION.match(item['version']) for item in found.values()))

    def test_repository_manifests_are_publishable(self):
        found = plugins.manifests()

        self.assertIn('telegram', found)
        self.assertTrue(all(plugins.VERSION.match(item['version']) for item in found.values()))

    def test_command_line_reports_usage_and_failures(self):
        with mock.patch('sys.stderr'):
            self.assertEqual(plugins.main([]), 2)
            self.assertEqual(plugins.main(['plan', REGISTRY, 'extra']), 2)
            self.assertEqual(plugins.main(['plan', 'GHCR.io']), 1)

        registry = Fake({'telegram-0.0.1': version_manifest('telegram', '0.0.1')})

        with mock.patch.object(plugins, 'Registry', return_value=registry), \
                mock.patch('builtins.print') as output:
            self.assertEqual(plugins.main(['plan', REGISTRY]), 0)

        self.assertIn('telegram', output.call_args.args[0].split())

    def test_ids_are_read_from_the_published_index(self):
        registry = Fake()
        digest = 'sha256:' + 'c' * 64
        registry.manifests['index'] = {'layers': [{'digest': digest}]}
        registry.blobs = {digest: {'plugins': {'tools': [], 'echo': []}}}

        with mock.patch.object(plugins, 'Registry', return_value=registry), \
                mock.patch('builtins.print') as output:
            self.assertEqual(plugins.main(['ids', REGISTRY]), 0)

        self.assertEqual(output.call_args.args[0], '["echo","tools"]')

        for index in [None, {'layers': []}, {'layers': [{'digest': '../../tags'}]}]:
            registry.manifests['index'] = index

            with self.assertRaisesRegex(plugins.Failure, 'no readable plugin index'):
                plugins.ids(registry)

    def test_redirected_blobs_are_fetched_without_the_token(self):
        registry = plugins.Registry(REGISTRY)
        registry.bearer = 'secret'
        storage = 'https://pkg-containers.githubusercontent.com/blob?signed'

        redirect = plugins.urllib.error.HTTPError('url', 307, 'redirect',
                                                  {'Location': storage}, None)

        opener = mock.Mock(open=mock.Mock(side_effect=redirect))

        stored = mock.MagicMock()
        stored.__enter__.return_value.read.return_value = b'{"plugins": {}}'

        with mock.patch.object(plugins.urllib.request, 'build_opener', return_value=opener), \
                mock.patch.object(plugins.urllib.request, 'urlopen',
                                  return_value=stored) as fetched:
            self.assertEqual(registry.blob('sha256:' + 'd' * 64), {'plugins': {}})

        self.assertEqual(fetched.call_args.args[0], storage)


class Local(unittest.TestCase):
    TARGET = 'x86_64-unknown-linux-gnu'

    def setUp(self):
        directory = tempfile.TemporaryDirectory(prefix='krabb local ')

        self.addCleanup(directory.cleanup)

        self.root = Path(directory.name)
        self.dist = self.root / 'dist'
        self.out = self.root / 'index'

        self.dist.mkdir()

        for plugin, version in [('echo', '0.3.0'), ('tools', '0.2.0')]:
            path = self.root / 'krabb-plugins' / plugin / 'krabb-plugin.toml'
            text = MANIFEST.format(id=plugin, version=version)

            if plugin == 'echo':
                text = text.replace('[protocol]', 'krabb = "0.2.0"\n\n[protocol]')

            path.parent.mkdir(parents=True)
            path.write_text(text)
            (path.parent / 'Cargo.toml').write_text(f'[package]\nversion = "{version}"\n')

    def entry(self, version, content, **extra):
        return {'version': version, 'protocol': {'major': 0, 'minor': 1},
                'released': '2026-11-20', 'permissions': [], 'secrets': [],
                'artifacts': {target: {'sha256': hashlib.sha256(content).hexdigest(),
                                       'size': len(content)} for target in plugins.TARGETS},
                **extra}

    def registry(self, index, blobs):
        registry = Fake()
        digest = 'sha256:' + 'c' * 64
        registry.manifests['index'] = {'layers': [{'digest': digest}]}
        registry.blobs = {digest: index}

        def archive(sha256, size, path):
            content = blobs[sha256]

            self.assertEqual(size, len(content))

            path.write_bytes(content)

        registry.archive = mock.Mock(side_effect=archive)

        return registry

    def test_built_versions_lead_and_published_ones_fill_in(self):
        archive = self.dist / f'krabb-plugin-echo-v0.3.0-{self.TARGET}.tar.gz'

        archive.write_bytes(b'new echo')
        (self.dist / 'krabb-plugin-echo-v0.3.0-aarch64-apple-darwin.tar.gz').write_bytes(b'other')

        contents = {version: f'{plugin} {version}'.encode()
                    for plugin, version in [('echo', '0.2.0'), ('echo', '0.4.0-rc.1'),
                                            ('memory', '0.1.0'), ('memory', '0.2.0-rc.1'),
                                            ('memory', '0.0.9')]}

        index = {'schema': 1, 'registry': REGISTRY, 'plugins': {
            'echo': [self.entry('0.2.0', contents['0.2.0']),
                     self.entry('0.4.0-rc.1', contents['0.4.0-rc.1'])],
            'memory': [self.entry('0.0.9', contents['0.0.9']),
                       self.entry('0.1.0', contents['0.1.0']),
                       self.entry('0.2.0-rc.1', contents['0.2.0-rc.1'], yanked='Broken.')],
        }}

        blobs = {hashlib.sha256(content).hexdigest(): content for content in contents.values()}
        registry = self.registry(index, blobs)

        with mock.patch('sys.stderr'):
            location = plugins.local(self.dist, self.TARGET, self.out, registry, root=self.root,
                                     now=plugins.datetime.datetime(2026, 11, 27))

        value = json.loads((self.out / 'index.json').read_text())
        echo = value['plugins']['echo']
        sha256 = hashlib.sha256(b'new echo').hexdigest()

        self.assertEqual(location, f"file://{(self.out / 'index.json').resolve().as_posix()}")
        self.assertEqual(value['registry'], f'file://{self.out.resolve().as_posix()}')
        self.assertEqual([entry['version'] for entry in echo], ['0.3.0', '0.2.0'])
        self.assertEqual(echo[0]['krabb'], '0.2.0')
        self.assertEqual(echo[0]['released'], '2026-11-27')
        self.assertEqual(echo[0]['artifacts'], {self.TARGET: {'sha256': sha256, 'size': 8}})

        self.assertEqual(echo[1]['artifacts'], {self.TARGET: index['plugins']['echo'][0]
                                                ['artifacts'][self.TARGET]})

        self.assertEqual([entry['version'] for entry in value['plugins']['memory']], ['0.1.0'])
        self.assertNotIn('tools', value['plugins'])

        for entries in value['plugins'].values():
            for entry in entries:
                stored = self.out / 'blobs/sha256' / entry['artifacts'][self.TARGET]['sha256']

                self.assertEqual(hashlib.sha256(stored.read_bytes()).hexdigest(),
                                 entry['artifacts'][self.TARGET]['sha256'])

        self.assertEqual(registry.archive.call_count, 2)

        with mock.patch('builtins.print') as output:
            self.assertEqual(plugins.main(['ids', location]), 0)

        self.assertEqual(output.call_args.args[0], '["echo","memory"]')

    def test_choices_keep_what_each_host_can_pick(self):
        entries = [self.entry('0.1.0', b'a'), self.entry('0.2.0', b'b', krabb='0.3.0'),
                   self.entry('0.3.0-rc.2', b'c', krabb='0.3.0'),
                   self.entry('0.3.0-rc.10', b'd'), self.entry('0.4.0', b'e', yanked='No.')]

        chosen = plugins.choices(entries, self.TARGET)

        self.assertEqual([entry['version'] for entry in chosen],
                         ['0.1.0', '0.2.0', '0.3.0-rc.10'])

        self.assertEqual(plugins.choices(entries, 'riscv64gc-unknown-linux-gnu'), [])

    def test_local_indexes_refuse_bad_inputs(self):
        registry = self.registry({'plugins': {}}, {})

        with self.assertRaisesRegex(plugins.Failure, 'not a published target'):
            plugins.local(self.dist, 'riscv64gc-unknown-linux-gnu', self.out, registry)

        with self.assertRaisesRegex(plugins.Failure, 'unreadable'):
            plugins.listed(f'file://{self.root}/missing.json')

        (self.root / 'empty.json').write_text('[]')

        with self.assertRaisesRegex(plugins.Failure, 'lists no plugins'):
            plugins.listed(f'file://{self.root}/empty.json')

    def test_archives_are_checked_before_they_are_saved(self):
        registry = plugins.Registry(REGISTRY)
        content = b'archive'
        sha256 = hashlib.sha256(content).hexdigest()
        path = self.root / 'blob'

        with mock.patch.object(registry, 'get', return_value=(content, {})) as get:
            registry.archive(sha256, len(content), path)

        self.assertEqual(path.read_bytes(), content)
        self.assertEqual(get.call_args.kwargs['limit'], len(content) + 1)

        for answer in [None, b'archive!', b'damaged']:
            with mock.patch.object(registry, 'get', return_value=(answer, {})), \
                    self.assertRaisesRegex(plugins.Failure, 'damaged blob'):
                registry.archive(sha256, len(content), self.root / 'other')

        response = mock.Mock(read=mock.Mock(return_value=b'raw'))

        self.assertEqual(plugins.body(response, 3), b'raw')
        response.read.assert_called_with(3)


if __name__ == '__main__':
    unittest.main(verbosity=2)
