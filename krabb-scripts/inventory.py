#!/usr/bin/env python3
"""Write the dependency inventory a release attaches, as CycloneDX JSON.

Usage: inventory.py VERSION FILE

It lists every crate the `krabb` and `krabb-daemon` binaries are built from, on every platform a
release covers, as Cargo.lock pins them. A crate marked `excluded` only helps to build them, such
as a macro or a build script's own dependencies. One build can hold Krabb and plugins, and Cargo
then shares features between them, so features count as the whole workspace turns them on: the
list may name a crate too many, and never misses one. The same commit always gives the same
bytes, so the file holds no date, and its serial number comes from the version.
"""

import json
from pathlib import Path
import subprocess
import sys
import tomllib
import uuid


ROOT = Path(__file__).resolve().parents[1]
BINARIES = ('krabb', 'krabb-daemon')
REGISTRY = 'registry+https://github.com/rust-lang/crates.io-index'


class Failure(Exception):
    pass


def linked(node, kinds):
    """The IDs NODE depends on through one of KINDS, which leaves out what only tests use."""

    return {
        dependency['pkg'] for dependency in node['deps']
        if any(kind['kind'] in kinds for kind in dependency['dep_kinds'])
    }


def reached(nodes, roots, kinds, stops=frozenset()):
    """The IDs reachable from ROOTS through dependencies of one of KINDS, the roots included, and
    neither STOPS nor anything only they need."""

    found = set()
    waiting = list(roots)

    while waiting:
        identity = waiting.pop()

        if identity in found or identity in stops:
            continue

        found.add(identity)
        waiting.extend(linked(nodes[identity], kinds))

    return found


def reference(package):
    """PACKAGE as a package URL, which is also its ID in the inventory."""

    url = f"pkg:cargo/{package['name']}@{package['version']}"

    # Only a crate from crates.io can be fetched by its name alone.
    if package['source'] not in (None, REGISTRY):
        raise Failure(f"{package['name']} comes from {package['source']}, not from crates.io.")

    return url


def component(package, sums, shipped):
    """The inventory entry of PACKAGE, with its checksum from SUMS."""

    own = package['source'] is None

    entry = {
        'type': 'library',
        'bom-ref': reference(package),
        'name': package['name'],
        'version': package['version'],
        'scope': 'required' if shipped else 'excluded',
        'purl': reference(package),
    }

    if package.get('license'):
        # Older crates separate alternatives with a slash, which is not an SPDX expression.
        expression = ' '.join(package['license'].replace('/', ' OR ').split())
        entry['licenses'] = [{'expression': expression}]

    checksum = sums.get((package['name'], package['version']))

    if checksum:
        entry['hashes'] = [{'alg': 'SHA-256', 'content': checksum}]
    elif not own:
        raise Failure(f"Cargo.lock has no checksum for {package['name']} {package['version']}.")

    return entry


def merged(platforms):
    """The packages of every `cargo metadata` answer in PLATFORMS, and each one's dependencies on
    any of them."""

    packages = {}
    nodes = {}

    for metadata in platforms:
        packages.update((package['id'], package) for package in metadata['packages'])

        for node in metadata['resolve']['nodes']:
            nodes.setdefault(node['id'], {'deps': []})['deps'].extend(node['deps'])

    return packages, nodes


def inventory(platforms, lock, version):
    """The CycloneDX document for Krabb VERSION, from one `cargo metadata` answer for each of its
    PLATFORMS and the parsed LOCK."""

    packages, nodes = merged(platforms)
    members = set(platforms[0]['workspace_members'])

    roots = [
        identity for identity in members if packages[identity]['name'] in BINARIES
    ]

    if len(roots) != len(BINARIES):
        raise Failure(f"The workspace must hold {' and '.join(BINARIES)}.")

    macros = {
        identity for identity, package in packages.items()
        if any('proc-macro' in target['kind'] for target in package['targets'])
    }

    # Cargo names a normal dependency with no kind at all. A macro is one too, and runs only
    # while the crate that uses it is compiled.
    shipped = reached(nodes, roots, (None,), macros)
    every = reached(nodes, roots, (None, 'build'))

    sums = {
        (entry['name'], entry['version']): entry['checksum']
        for entry in lock['package'] if 'checksum' in entry
    }

    ordered = sorted(every, key=lambda identity: reference(packages[identity]))

    dependencies = [
        {
            'ref': reference(packages[identity]),
            'dependsOn': sorted(
                reference(packages[dependency])
                for dependency in linked(nodes[identity], (None, 'build'))
            ),
        }
        for identity in ordered
    ]

    product = f'pkg:github/krabblab/krabb@v{version}'

    dependencies.insert(0, {
        'ref': product,
        'dependsOn': sorted(reference(packages[identity]) for identity in roots),
    })

    return {
        'bomFormat': 'CycloneDX',
        'specVersion': '1.6',
        # GitHub refuses to attest an inventory without one.
        'serialNumber': f'urn:uuid:{uuid.uuid5(uuid.NAMESPACE_URL, product)}',
        'version': 1,
        'metadata': {
            'component': {
                'type': 'application',
                'bom-ref': product,
                'name': 'krabb',
                'version': version,
                'purl': product,
                'licenses': [{'expression': 'Apache-2.0'}],
            },
        },
        'components': [
            component(packages[identity], sums, identity in shipped)
            for identity in ordered
        ],
        'dependencies': dependencies,
    }


def metadata(target):
    """What `cargo metadata` answers for TARGET."""

    command = ['cargo', 'metadata', '--locked', '--format-version', '1', '--filter-platform']

    return json.loads(subprocess.run(
        [*command, target], cwd=ROOT, stdout=subprocess.PIPE, check=True,
    ).stdout)


def main(argv=None):
    arguments = sys.argv[1:] if argv is None else argv

    if len(arguments) != 2:
        print(__doc__.strip().split('\n\n')[1], file=sys.stderr)
        return 2

    version, target = arguments

    try:
        targets = json.loads((ROOT / 'krabb-scripts/targets.json').read_text())
        platforms = [metadata(entry['target']) for entry in targets]
        lock = tomllib.loads((ROOT / 'Cargo.lock').read_text())
        document = inventory(platforms, lock, version)
    except (Failure, subprocess.CalledProcessError) as error:
        print(f'[ERROR] {error}', file=sys.stderr)
        return 2

    Path(target).write_text(json.dumps(document, indent=2) + '\n', newline='\n')
    print(f"[INFO] Listed {len(document['components'])} crates in {target}.")

    return 0


if __name__ == '__main__':
    sys.exit(main())
