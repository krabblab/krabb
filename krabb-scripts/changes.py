#!/usr/bin/env python3
"""Select the workspace packages that a change can affect, so CI tests only those.

changes.py [--local] [BASE]
    Compare BASE with HEAD and print `code`, `packages`, `cargo`, and `distribution` as
    GitHub outputs (to
    $GITHUB_OUTPUT when it is set). `code=false` means only documentation or assets
    changed. `packages` is a JSON array of the changed packages and every package that
    depends on them, or empty when every package must run. `cargo` holds the matching
    Cargo selection: `-p` flags, `--workspace`, or nothing when no code changed.
    `distribution=true` means the package manager files changed, so their builds run. Without
    BASE, every package and every build runs.

    With --local, compare the working tree, including staged, unstaged, and new files,
    with the merge base of BASE and HEAD, for checks before a commit or push.
"""

import json
import os
from pathlib import Path
import subprocess
import sys


ROOT = Path(__file__).resolve().parents[1]

# Paths that no Rust build, test, or main workflow reads; the site has its own workflow.
INERT_DIRECTORIES = (
    'krabb-assets/', 'krabb-blog/', 'krabb-docs/', 'krabb-handbook/', 'krabb-site/',
    '.github/ISSUE_TEMPLATE/',
)

INERT_ROOT = {'LICENSE', 'NOTICE', 'CITATION.cff'}
INERT_NAMES = {'README.md', 'AGENTS.md', 'AGENTS.reference.md', 'CHANGELOG.md'}

# The package manager files, whose builds run only when they change.
DISTRIBUTION = (
    'flake.nix', 'flake.lock', 'Formula/', 'bucket/', 'krabb-distribution/',
    'krabb-scripts/channels.py', '.github/workflows/distribution.yml',
)

# The runtime's tests read every official plugin manifest.
MANIFEST = 'krabb-plugin.toml'
MANIFEST_READER = 'krabb-runtime-zmmzf54v'

# Its own workspace, whose seeds the runtime's tests replay.
FUZZ = 'krabb-fuzz/'
FUZZ_READER = 'krabb-runtime-zmmzf54v'


def inert(path):
    name = path.rsplit('/', 1)[-1]

    if path.startswith(INERT_DIRECTORIES) or name in INERT_NAMES:
        return True

    return '/' not in path and (path in INERT_ROOT or path.endswith('.md'))


def owner(path, members):
    return next(
        (name for name, directory in members.items() if path.startswith(directory + '/')), None)


def select(changed, members, dependencies):
    """Return the packages to test, None when every package must run, or [] for no code.

    MEMBERS maps each package to its directory relative to the root, and DEPENDENCIES maps
    each package to the workspace packages it depends on, including dev-dependencies.
    """

    selected = set()

    for path in changed:
        if inert(path):
            continue

        if path.startswith(FUZZ):
            selected.add(FUZZ_READER)
            continue

        package = owner(path, members)

        if package is None:
            return None

        selected.add(package)

        if path.startswith('krabb-plugins/') and path.endswith('/' + MANIFEST):
            selected.add(MANIFEST_READER)

    dependents = {name: set() for name in members}

    for name, needs in dependencies.items():
        for need in needs:
            dependents[need].add(name)

    pending = list(selected)

    while pending:
        for dependent in dependents[pending.pop()]:
            if dependent not in selected:
                selected.add(dependent)
                pending.append(dependent)

    return sorted(selected)


def workspace():
    output = subprocess.run(
        ['cargo', 'metadata', '--format-version', '1', '--no-deps', '--locked'],
        cwd=ROOT, check=True, capture_output=True, text=True,
    ).stdout

    packages = json.loads(output)['packages']

    members = {
        package['name']: Path(package['manifest_path']).parent.relative_to(ROOT).as_posix()
        for package in packages
    }

    dependencies = {
        package['name']: {
            dependency['name'] for dependency in package['dependencies']
            if dependency['name'] in members
        }
        for package in packages
    }

    return members, dependencies


def git(*arguments):
    output = subprocess.run(
        ['git', *arguments], cwd=ROOT, check=True, capture_output=True, text=True,
    ).stdout

    return [line for line in output.splitlines() if line]


def changes(base, local=False):
    """The paths that differ from BASE: between commits, or, when LOCAL, in the working tree."""

    if not local:
        return git('diff', '--name-only', '--no-renames', base, 'HEAD')

    fork = git('merge-base', base, 'HEAD')[0]

    tracked = git('diff', '--name-only', '--no-renames', fork)
    untracked = git('ls-files', '--others', '--exclude-standard')

    return sorted(set(tracked + untracked))


def cargo(packages):
    """The Cargo package selection for PACKAGES, as `select` returns them."""

    if packages is None:
        return '--workspace'

    return ' '.join(f'-p {package}' for package in packages)


def main(arguments):
    if arguments[:1] in (['-h'], ['--help']):
        print(__doc__.strip())
        return 0

    local = arguments[:1] == ['--local']
    arguments = arguments[1:] if local else arguments

    if len(arguments) > 1 or local and not arguments:
        print(__doc__.strip(), file=sys.stderr)
        return 2

    packages = None
    distribution = True

    if arguments:
        changed = changes(arguments[0], local)
        packages = select(changed, *workspace())
        distribution = any(path.startswith(DISTRIBUTION) for path in changed)

    code = packages != []

    lines = [
        f'code={str(code).lower()}',
        f'packages={json.dumps(packages) if packages else ""}',
        f'cargo={cargo(packages)}',
        f'distribution={str(distribution).lower()}',
    ]

    target = os.environ.get('GITHUB_OUTPUT')

    if target:
        with open(target, 'a', encoding='utf-8') as output:
            output.write('\n'.join(lines) + '\n')

    print('\n'.join(lines))
    return 0


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
