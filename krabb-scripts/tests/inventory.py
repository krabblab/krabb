"""The inventory lists what the released binaries are built from, and nothing else."""

import importlib.util
import json
from pathlib import Path
import unittest


ROOT = Path(__file__).resolve().parents[2]

SPEC = importlib.util.spec_from_file_location('krabb_inventory', ROOT / 'krabb-scripts/inventory.py')
inventory = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(inventory)


def package(name, source=inventory.REGISTRY, licence='MIT/Apache-2.0', kind='lib'):
    return {'id': name, 'name': name, 'version': '1.0.0', 'source': source,
            'license': licence, 'targets': [{'kind': [kind]}]}


def node(name, **kinds):
    """NAME's place in the graph, each dependency with its kind."""

    return {
        'id': name,
        'deps': [
            {'pkg': other, 'dep_kinds': [{'kind': None if kind == 'normal' else kind}]}
            for other, kind in kinds.items()
        ],
    }


def workspace():
    metadata = {
        'packages': [
            package('krabb', None), package('krabb-daemon', None), package('krabb-plugin-x', None),
            package('used'), package('builder'), package('tester'), package('other'),
            package('macro', kind='proc-macro'), package('parser'),
        ],
        'workspace_members': ['krabb', 'krabb-daemon', 'krabb-plugin-x'],
        'resolve': {'nodes': [
            node('krabb', used='normal', tester='dev', macro='normal'),
            node('krabb-daemon', builder='build'),
            node('krabb-plugin-x', other='normal'),
            node('used'), node('builder'), node('tester'), node('other'),
            node('macro', parser='normal'), node('parser'),
        ]},
    }

    lock = {'package': [
        {'name': name, 'version': '1.0.0', 'checksum': name * 2}
        for name in ('used', 'builder', 'tester', 'other', 'macro', 'parser')
    ]}

    return [metadata], lock


class InventoryTest(unittest.TestCase):
    def test_lists_shipped_and_build_crates_but_not_tests_or_plugins(self):
        document = inventory.inventory(*workspace(), '2.0.0')
        scopes = {entry['name']: entry['scope'] for entry in document['components']}

        self.assertEqual(scopes, {
            'builder': 'excluded', 'krabb': 'required', 'krabb-daemon': 'required',
            'used': 'required', 'macro': 'excluded', 'parser': 'excluded',
        })

        krabb = next(entry for entry in document['dependencies'] if '/krabb@1' in entry['ref'])

        self.assertEqual(krabb['dependsOn'], ['pkg:cargo/macro@1.0.0', 'pkg:cargo/used@1.0.0'])

    def test_each_crate_carries_its_locked_checksum_and_license(self):
        document = inventory.inventory(*workspace(), '2.0.0')
        used = next(entry for entry in document['components'] if entry['name'] == 'used')

        self.assertEqual(used['hashes'], [{'alg': 'SHA-256', 'content': 'usedused'}])
        self.assertEqual(used['licenses'], [{'expression': 'MIT OR Apache-2.0'}])
        self.assertEqual(document['metadata']['component']['version'], '2.0.0')

    def test_a_crate_only_one_platform_needs_is_listed(self):
        platforms, lock = workspace()
        windows, _ = workspace()

        windows[0]['resolve']['nodes'][1] = node('krabb-daemon', other='normal')

        document = inventory.inventory([*platforms, *windows], lock, '2.0.0')
        names = [entry['name'] for entry in document['components']]

        self.assertIn('other', names)
        self.assertIn('builder', names)

    def test_the_serial_number_belongs_to_the_version(self):
        serial = inventory.inventory(*workspace(), '2.0.0')['serialNumber']

        self.assertRegex(serial, r'^urn:uuid:[0-9a-f-]{36}$')
        self.assertNotEqual(serial, inventory.inventory(*workspace(), '2.0.1')['serialNumber'])

    def test_refuses_a_crate_it_cannot_identify(self):
        platforms, lock = workspace()

        platforms[0]['packages'][3]['source'] = 'git+https://example.com/used'

        with self.assertRaisesRegex(inventory.Failure, 'not from crates.io'):
            inventory.inventory(platforms, lock, '2.0.0')

        platforms, lock = workspace()

        lock['package'] = []

        with self.assertRaisesRegex(inventory.Failure, 'no checksum'):
            inventory.inventory(platforms, lock, '2.0.0')

    def test_the_same_input_gives_the_same_bytes(self):
        platforms, lock = workspace()
        first = json.dumps(inventory.inventory(platforms, lock, '2.0.0'))

        metadata = platforms[0]

        for part in (metadata['packages'], metadata['workspace_members'],
                     metadata['resolve']['nodes']):
            part.reverse()

        self.assertEqual(json.dumps(inventory.inventory(platforms, lock, '2.0.0')), first)


if __name__ == '__main__':
    unittest.main()
