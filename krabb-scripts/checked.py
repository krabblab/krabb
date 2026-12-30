#!/usr/bin/env python3
"""List the published Krabb releases that our release workflow built, for the installers.

Usage: checked.py

Prints one line for each release, the newest first: its version and the checksum of its
SHA256SUMS, which covers every file. The site writes them into the installers at krabb.sh, and
those install nothing else. Fails when a release has no valid proof, because somebody has to look
at that. Needs `gh`, signed in.
"""

import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import tempfile


ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location('plugins', ROOT / 'krabb-scripts/plugins.py')
plugins = importlib.util.module_from_spec(SPEC)

SPEC.loader.exec_module(plugins)

Failure = plugins.Failure
REPOSITORY = 'krabblab/krabb'
SUMS = 'SHA256SUMS'

# The releases from before there were proofs. `krabb update` has the same list, in
# krabb-runtime/src/releases/origin.rs.
FIRST = {
    '0.1.0': '65b06fd566b5e69adf0c1e47fdb8f9a97be39458ad33854e79ae9314a59847ec',
    '0.1.1': '7638ca1b1fb5d9bbfeaa0b30dcfeacf4cf84fcca5ef9b7477cc7efcf3efc136b',
    '0.1.2': 'ee62ebb9cc8f09ac5173e5b185953d34beb1b5650c6df6fbc88b56a38d18e327',
    '0.1.3': 'ddb1f5350e9bca579d6c5efdd1db226313d653f788ac10f38bb6e3c8e27698d2',
    '0.1.4': '8f3f0fd092edeee4863e12a2a422793677bdf468a1fb1aa7e898b7afa63d6e29',
    '0.1.5': '545e44d65403d8c28545f2529c4bebee8386a91034d7db0e7c0aba9dcaf9b3bf',
    '0.1.6': '65d9667edea3cbc01484bef4b3de2909ef777a67ca666ca7ef051b83700f73d5',
}

# The release candidates of 0.1 are as old, and whoever names one still gets it. `krabb update`
# never moves to them, so it does not list them.
CANDIDATES = {
    '0.1.0-rc.1': '7e387bf76a6cd2c4de853291110c750d1622d41d1778ce9fcf072a1ffe20cccf',
    '0.1.0-rc.2': 'd7b36cdfb34d789ef582405bf91c73f1730f7bf3ca00f73a0e1082cb9e31d7db',
    '0.1.0-rc.3': '71fbf086f0211a2b5a11ba27fe1833a4c353ddd146ebc5d8ba6ed3642fc47b0a',
    '0.1.0-rc.4': 'c2a5a79c7c64e2013eab66c208cf007b9b090b47b95fc8c8a6d457585e3fd937',
    '0.1.0-rc.5': '4f8843b930474cb2b5a6f512b7c8f7572c17c6da9495101fca600b7ba4185f19',
    '0.1.0-rc.6': '49b852dab63e8f98662566cca75164e7a1f4e9cf661b2f29d747b66208685892',
    '0.1.0-rc.7': '9f3679e163cecd27079b2c09068aced4da543dcb5b183afe3849742344016dc3',
    '0.1.0-rc.8': '5ebb2e220e8100fe28eb8aaaf6cb98796d8fabc3d4c877bbe711145d33b71350',
    '0.1.0-rc.9': '3b93ed18fffca1bc8baf67a4587c0d60d62ada8272ee1e90202214e312f0a890',
    '0.1.0-rc.10': 'afeb43ad7bc37b0d1140c0d630cd4b25bfff50c9977c4ba7b0d0191603a9edd5',
    '0.1.0-rc.11': '307fa3e82a0b7db521abb4958bd62b1666373c378e0888a90654b3d65cb0c4f4',
    '0.1.0-rc.12': 'b3ee4539652f960fba5c6fb4956e2c2f3406345215937e06e50d56d39f2a3635',
    '0.1.0-rc.13': '50828198432b52c78a79240c6c1ad6be7e792040264225239041cf73c888672e',
    '0.1.0-rc.14': '732a67433334f9115b7153ea17e4619ba44986308abcc304bbff20c97a56a63a',
}

# The checksum of every release that is known by it, because it has no proof.
KNOWN = CANDIDATES | FIRST


def gh(*arguments):
    result = subprocess.run(['gh', *arguments], capture_output=True, text=True, check=False)

    if result.returncode != 0:
        raise Failure(f'gh {arguments[0]} {arguments[1]} failed: {result.stderr.strip()}')

    return result.stdout


def published():
    """The version of every published release, the newest first."""

    found = json.loads(gh('release', 'list', '--repo', REPOSITORY, '--exclude-drafts', '--limit',
                          '1000', '--json', 'tagName'))

    versions = [release['tagName'].removeprefix('v') for release in found
                if release['tagName'].startswith('v')]

    wanted = [version for version in versions if plugins.VERSION.fullmatch(version)]

    return sorted(wanted, key=plugins.order, reverse=True)


def checksum(version):
    """The checksum of the list of files of a release, once its proof holds."""

    proof = f'krabb-v{version}.sigstore.json'
    patterns = ['--pattern', SUMS] + ([] if version in KNOWN else ['--pattern', proof])

    with tempfile.TemporaryDirectory(prefix='krabb-release-') as directory:
        gh('release', 'download', f'v{version}', '--repo', REPOSITORY, '--dir', directory,
           *patterns)

        sums = Path(directory, SUMS)
        found = plugins.digest(sums)

        if version in KNOWN:
            is_ours = found == KNOWN[version]
        else:
            names = plugins.attested(REPOSITORY, sums, plugins.PUBLISH_WORKFLOW,
                                     Path(directory, proof))

            # The proof does not say the version, but the names of the files in the list do.
            text = sums.read_text()
            is_its_own = any(f'  krabb-v{version}-{target}.' in text for target in plugins.TARGETS)

            is_ours = SUMS in names and is_its_own

    if not is_ours:
        raise Failure(
            f'Krabb {version} was not built by our release workflow, or GitHub cannot tell. '
            'Look at the release before the installers offer it.'
        )

    return found


def main(arguments):
    if arguments:
        print(__doc__.strip(), file=sys.stderr)
        return 2

    try:
        lines = [f'{version} {checksum(version)}' for version in published()]

        if not lines:
            raise Failure(f'{REPOSITORY} has no release to install.')
    except Failure as error:
        print(f'[ERROR] {error}', file=sys.stderr)
        return 1

    print('\n'.join(lines))

    return 0


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
