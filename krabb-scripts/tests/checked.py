"""The installers at krabb.sh install only what this lists, so it lists only our own releases."""

import importlib.util
import json
from pathlib import Path
import re
import unittest
from unittest import mock


ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location('checked', ROOT / 'krabb-scripts/checked.py')
checked = importlib.util.module_from_spec(SPEC)

SPEC.loader.exec_module(checked)


class Checked(unittest.TestCase):
    def run_with(self, tags, names=('SHA256SUMS',), built=None):
        """Prints the list for releases with TAGS, whose proofs name NAMES.

        Their files are those of the version BUILT, or else their own."""

        asked = []

        def gh(command, action, *arguments):
            if action == 'list':
                return json.dumps([{'tagName': tag} for tag in tags])

            folder = Path(arguments[arguments.index('--dir') + 1])

            asked.append(arguments)

            (folder / 'SHA256SUMS').write_text(
                f'{"0" * 64}  krabb-{built or arguments[0]}-x86_64-unknown-linux-gnu.tar.gz\n')

            return ''

        with mock.patch.object(checked, 'gh', gh), \
                mock.patch.object(checked.plugins, 'attested', return_value=names) as proofs, \
                mock.patch('builtins.print') as output:
            code = checked.main([])

        return code, output.call_args.args[0], proofs, asked

    def test_every_proven_release_is_listed_the_newest_first(self):
        code, text, proofs, asked = self.run_with(
            ['v0.2.0-rc.2', 'v0.2.0', 'v0.10.0', 'v0.2.0-rc.10', 'nightly'])

        self.assertEqual(code, 0)

        self.assertEqual([line.split(' ')[0] for line in text.split('\n')],
                         ['0.10.0', '0.2.0', '0.2.0-rc.10', '0.2.0-rc.2'])

        for line in text.split('\n'):
            self.assertRegex(line, r'^\S+ [0-9a-f]{64}$')

        repository, path, workflow, proof = proofs.call_args_list[0].args

        self.assertEqual((repository, path.name, workflow, proof.name),
                         ('krabblab/krabb', 'SHA256SUMS', 'publish.yml',
                          'krabb-v0.10.0.sigstore.json'))

        self.assertIn('krabb-v0.10.0.sigstore.json', asked[0])

    def test_a_release_without_a_valid_proof_stops_it(self):
        for names in [(), ('install.sh',)]:
            code, text, *_ = self.run_with(['v0.2.0'], names)

            self.assertEqual(code, 1)
            self.assertIn('Krabb 0.2.0 was not built by our release workflow', text)

        # Somebody gave the files and the proof of an older release to a new version.
        for built in ['v0.2.0', 'v0.9.0-rc.1']:
            code, text, *_ = self.run_with(['v0.9.0'], built=built)

            self.assertEqual(code, 1)
            self.assertIn('Krabb 0.9.0 was not built', text)

        # An early one is known by its checksum, which these do not have.
        for early in ['0.1.4', '0.1.0-rc.9']:
            code, text, *_ = self.run_with([f'v{early}'])

            self.assertEqual(code, 1)
            self.assertIn(f'Krabb {early} was not built', text)

        code, text, *_ = self.run_with([])

        self.assertEqual(code, 1)
        self.assertIn('no release to install', text)

    def test_an_early_release_needs_no_proof_when_its_checksum_fits(self):
        built = {'0.1.0-rc.9': 'f' * 64}

        with mock.patch.object(checked, 'KNOWN', built), \
                mock.patch.object(checked.plugins, 'digest', return_value='f' * 64):
            code, text, proofs, asked = self.run_with(['v0.1.0-rc.9'])

        self.assertEqual((code, text), (0, f'0.1.0-rc.9 {"f" * 64}'))
        self.assertNotIn('krabb-v0.1.0-rc.9.sigstore.json', asked[0])

        proofs.assert_not_called()

    def test_the_updater_knows_the_same_early_releases(self):
        text = (ROOT / 'krabb-runtime/src/releases/origin.rs').read_text()
        found = dict(re.findall(r'\("([0-9.]+)", "([0-9a-f]{64})"\)', text))

        self.assertEqual(found, checked.FIRST)


if __name__ == '__main__':
    unittest.main()
