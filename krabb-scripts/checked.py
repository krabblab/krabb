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
}


def gh(*arguments):
    result = subprocess.run(['gh', *arguments], capture_output=True, text=True, check=False)

    if result.returncode != 0:
        raise Failure(f'gh {arguments[0]} {arguments[1]} failed: {result.stderr.strip()}')

    return result.stdout


def published():
    """The version of every published release, the newest first.

    Release candidates of 0.1 are left out, since they are neither in FIRST nor signed."""

    found = json.loads(gh('release', 'list', '--repo', REPOSITORY, '--exclude-drafts', '--limit',
                          '1000', '--json', 'tagName'))

    versions = [release['tagName'].removeprefix('v') for release in found
                if release['tagName'].startswith('v')]

    wanted = [version for version in versions if plugins.VERSION.fullmatch(version)
              and (version in FIRST or plugins.order(version)[0] >= [0, 2, 0])]

    return sorted(wanted, key=plugins.order, reverse=True)


def checksum(version):
    """The checksum of the list of files of a release, once its proof holds."""

    proof = f'krabb-v{version}.sigstore.json'
    patterns = ['--pattern', SUMS] + ([] if version in FIRST else ['--pattern', proof])

    with tempfile.TemporaryDirectory(prefix='krabb-release-') as directory:
        gh('release', 'download', f'v{version}', '--repo', REPOSITORY, '--dir', directory,
           *patterns)

        sums = Path(directory, SUMS)
        found = plugins.digest(sums)

        if version in FIRST:
            is_ours = found == FIRST[version]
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
