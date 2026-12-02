#!/usr/bin/env python3
"""Print the newest released version older than a candidate.

previous.py CANDIDATE < TAGS
    Read release tags such as `v0.1.0-rc.8`, one per line, and print the newest version
    older than CANDIDATE, a pre-release sorting before its release. Print nothing when no
    release is older.
"""

import re
import sys


VERSION = re.compile(r'^v?(\d+)\.(\d+)\.(\d+)(?:-rc\.(\d+))?$')


def order(version):
    """The sort key of VERSION, or None when it is not a release version."""

    match = VERSION.match(version.strip())

    if not match:
        return None

    major, minor, patch, candidate = match.groups()

    # A pre-release comes before the release it leads to.
    stage = int(candidate) if candidate is not None else float('inf')

    return int(major), int(minor), int(patch), stage


def previous(candidate, tags):
    ceiling = order(candidate)

    if ceiling is None:
        raise ValueError(f'{candidate} is not a release version.')

    older = [tag.strip().removeprefix('v') for tag in tags if (key := order(tag)) and key < ceiling]

    return max(older, key=order, default=None)


def main(arguments):
    if arguments[:1] in (['-h'], ['--help']):
        print(__doc__.strip())
        return 0

    if len(arguments) != 1:
        print(__doc__.strip(), file=sys.stderr)
        return 2

    found = previous(arguments[0], sys.stdin.read().splitlines())

    if found:
        print(found)

    return 0


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
