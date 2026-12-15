#!/usr/bin/env python3
"""Renders the package manager files for a stable Krabb release from its SHA256SUMS.

    channels.py VERSION SHA256SUMS SOURCE_SHA256

SOURCE_SHA256 is the digest of GitHub's source archive for the tag, which the AUR source
package builds from. The Homebrew formula, the Scoop manifest, the winget manifests, and both
AUR packages are written in place; the Nix flake builds from the repository and needs none.
"""

import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
REPOSITORY = 'https://github.com/krabblab/krabb'
HOMEPAGE = 'https://krabb.sh'
SUMMARY = 'A small, self-hosted agent that answers in your terminal and your chat apps.'

# Homebrew's audit wants a short description without a leading article or a final period.
FORMULA_SUMMARY = 'Small, self-hosted agent for your terminal and chat apps'
VERSION = re.compile(r'[0-9]+\.[0-9]+\.[0-9]+')
DIGEST = re.compile(r'[0-9a-f]{64}')

TARGETS = {
    'macos-arm64': ('aarch64-apple-darwin', 'tar.gz'),
    'macos-x86_64': ('x86_64-apple-darwin', 'tar.gz'),
    'linux-arm64': ('aarch64-unknown-linux-gnu', 'tar.gz'),
    'linux-x86_64': ('x86_64-unknown-linux-gnu', 'tar.gz'),
    'windows-arm64': ('aarch64-pc-windows-msvc', 'zip'),
    'windows-x86_64': ('x86_64-pc-windows-msvc', 'zip'),
}


class Failure(Exception):
    pass


def marker(by, update):
    """The krabb.managed marker that sends `krabb update` to the package manager."""

    return json.dumps({'by': by, 'update': update})


def assets(version, sums):
    """Each target's archive in a release: its file name, folder, address and digest."""

    listed = {}

    for line in sums.splitlines():
        parts = line.split()

        if len(parts) == 2 and DIGEST.fullmatch(parts[0]):
            listed[parts[1].lstrip('*')] = parts[0]

    found = {}

    for key, (target, extension) in TARGETS.items():
        folder = f'krabb-v{version}-{target}'
        name = f'{folder}.{extension}'

        if name not in listed:
            raise Failure(f'Release {version} has no Krabb archive for {target}.')

        url = f'{REPOSITORY}/releases/download/v{version}/{name}'
        found[key] = {'name': name, 'folder': folder, 'url': url, 'sha256': listed[name]}

    return found


def formula(version, found):
    def target(key):
        asset = found[key]

        return f'      url "{asset["url"]}"\n      sha256 "{asset["sha256"]}"\n'

    managed = marker('Homebrew', 'brew upgrade krabb').replace('"', '\\"')

    return f'''# Rendered by krabb-scripts/channels.py after each stable release.
class Krabb < Formula
  desc "{FORMULA_SUMMARY}"
  homepage "{HOMEPAGE}"
  version "{version}"
  license "Apache-2.0"

  on_macos do
    on_arm do
{target('macos-arm64')}    end

    on_intel do
{target('macos-x86_64')}    end
  end

  on_linux do
    on_arm do
{target('linux-arm64')}    end

    on_intel do
{target('linux-x86_64')}    end
  end

  def install
    bin.install "bin/krabb", "bin/krabb-daemon"
    (lib/"krabb/krabb.managed").write "{managed}\\n"
  end

  test do
    assert_match version.to_s, shell_output("#{{bin}}/krabb --version")
  end
end
'''


def scoop(version, found):
    def architecture(key):
        asset = found[key]

        return {'url': asset['url'], 'hash': asset['sha256'], 'extract_dir': asset['folder']}

    managed = marker('Scoop', 'scoop update krabb')

    manifest = {
        'version': version,
        'description': SUMMARY,
        'homepage': HOMEPAGE,
        'license': 'Apache-2.0',
        'architecture': {
            '64bit': architecture('windows-x86_64'),
            'arm64': architecture('windows-arm64'),
        },
        'bin': 'bin\\krabb.exe',
        'post_install': [
            'New-Item -ItemType Directory -Force "$dir\\lib\\krabb" | Out-Null',
            f"Set-Content -Encoding ascii \"$dir\\lib\\krabb\\krabb.managed\" '{managed}'",
        ],
    }

    return json.dumps(manifest, indent=4) + '\n'


def winget(version, found):
    """The three manifests winget-pkgs takes for a version, by file name."""

    identifier = 'Krabblab.Krabb'
    header = '# Rendered by krabb-scripts/channels.py after each stable release.\n'

    def installer(key, architecture):
        asset = found[key]

        return (f'  - Architecture: {architecture}\n'
                f'    InstallerUrl: {asset["url"]}\n'
                f'    InstallerSha256: {asset["sha256"].upper()}\n'
                f'    NestedInstallerFiles:\n'
                f'      - RelativeFilePath: {asset["folder"]}\\bin\\krabb.exe\n'
                f'        PortableCommandAlias: krabb\n'
                f'      - RelativeFilePath: {asset["folder"]}\\bin\\krabb-daemon.exe\n'
                f'        PortableCommandAlias: krabb-daemon\n')

    common = f'PackageIdentifier: {identifier}\nPackageVersion: {version}\n'

    return {
        f'{identifier}.yaml': header + common +
        'DefaultLocale: en-US\nManifestType: version\nManifestVersion: 1.9.0\n',

        f'{identifier}.installer.yaml': header + common +
        'InstallerType: zip\nNestedInstallerType: portable\nInstallers:\n' +
        installer('windows-x86_64', 'x64') + installer('windows-arm64', 'arm64') +
        'ManifestType: installer\nManifestVersion: 1.9.0\n',

        f'{identifier}.locale.en-US.yaml': header + common +
        'PackageLocale: en-US\nPublisher: Krabblab\nPackageName: Krabb\n'
        f'License: Apache-2.0\nShortDescription: {SUMMARY}\nPackageUrl: {HOMEPAGE}\n'
        f'PublisherUrl: {REPOSITORY}\nLicenseUrl: {REPOSITORY}/blob/main/LICENSE\n'
        'ManifestType: defaultLocale\nManifestVersion: 1.9.0\n',
    }


def pkgbuild(name, version, sources, package, makedepends=(), build=''):
    """A PKGBUILD and its .SRCINFO for NAME; SOURCES maps an architecture, or '' for all of
    them, to its (source, sha256) pair."""

    managed = marker('The AUR package', '')

    lines = [
        '# Rendered by krabb-scripts/channels.py after each stable release.',
        f'pkgname={name}',
        f'pkgver={version}',
        'pkgrel=1',
        f"pkgdesc='{SUMMARY}'",
        "arch=('x86_64' 'aarch64')",
        f"url='{HOMEPAGE}'",
        "license=('Apache-2.0')",
        "depends=('gcc-libs' 'glibc')",
    ]

    if makedepends:
        lines.append(f"makedepends=({' '.join(repr(item) for item in makedepends)})")

    if name != 'krabb':
        lines += ["provides=('krabb')", "conflicts=('krabb')"]

    for architecture, (source, digest) in sources.items():
        suffix = f'_{architecture}' if architecture else ''

        lines += [f'source{suffix}=("{source}")', f"sha256sums{suffix}=('{digest}')"]

    text = '\n'.join(lines) + '\n' + build + f'''
package() {{
{package}
    install -Dm644 /dev/stdin "$pkgdir/usr/lib/krabb/krabb.managed" <<'MARKER'
{managed}
MARKER
}}
'''

    info = [f'pkgbase = {name}', f'\tpkgdesc = {SUMMARY}', f'\tpkgver = {version}',
            '\tpkgrel = 1', f'\turl = {HOMEPAGE}', '\tarch = x86_64', '\tarch = aarch64',
            '\tlicense = Apache-2.0']

    info += [f'\tmakedepends = {item}' for item in makedepends]
    info += ['\tdepends = gcc-libs', '\tdepends = glibc']

    if name != 'krabb':
        info += ['\tprovides = krabb', '\tconflicts = krabb']

    for architecture, (source, digest) in sources.items():
        suffix = f'_{architecture}' if architecture else ''

        # The AUR shows .SRCINFO as written, without expanding the PKGBUILD's variables.
        source = source.replace('$pkgver', version)

        info += [f'\tsource{suffix} = {source}', f'\tsha256sums{suffix} = {digest}']

    info += ['', f'pkgname = {name}', '']

    return text, '\n'.join(info)


def aur(version, found, source_sha256):
    """Both AUR packages: krabb-bin from the release archives, krabb from source."""

    binary_sources = {
        architecture: (found[key]['url'], found[key]['sha256'])
        for architecture, key in [('x86_64', 'linux-x86_64'), ('aarch64', 'linux-arm64')]
    }

    folder = found['linux-x86_64']['folder'].replace('x86_64', '$CARCH', 1)

    install = '''    install -Dm755 bin/krabb bin/krabb-daemon -t "$pkgdir/usr/bin/"
    install -Dm644 LICENSE NOTICE -t "$pkgdir/usr/share/licenses/$pkgname/"'''

    binary = pkgbuild('krabb-bin', version, binary_sources, f'    cd "{folder}"\n{install}')

    tarball = f'krabb-$pkgver.tar.gz::{REPOSITORY}/archive/refs/tags/v$pkgver.tar.gz'

    build = '''
prepare() {
    cd "krabb-$pkgver"
    cargo fetch --locked --target "$(rustc --print host-tuple)"
}

build() {
    cd "krabb-$pkgver"
    CARGO_TARGET_DIR=target cargo build --frozen --release -p krabb -p krabb-daemon
}
'''

    source_install = '''    cd "krabb-$pkgver"
    install -Dm755 target/release/krabb target/release/krabb-daemon -t "$pkgdir/usr/bin/"
    install -Dm644 LICENSE NOTICE -t "$pkgdir/usr/share/licenses/$pkgname/"'''

    source = pkgbuild('krabb', version, {'': (tarball, source_sha256)}, source_install,
                      makedepends=('cargo',), build=build)

    return {'krabb-bin': binary, 'krabb': source}


def render(version, sums, source_sha256, root=ROOT):
    if not VERSION.fullmatch(version):
        raise Failure(f'{version} is not a stable release version.')

    # Older releases ignore krabb.managed and would replace binaries the manager owns.
    if tuple(int(part) for part in version.split('.')) < (0, 2, 0):
        raise Failure(f'Krabb {version} cannot be packaged; package managers start at 0.2.0.')

    if not DIGEST.fullmatch(source_sha256):
        raise Failure('The source archive digest is not a SHA-256 digest.')

    found = assets(version, sums)
    distribution = root / 'krabb-distribution'

    files = {
        root / 'Formula' / 'krabb.rb': formula(version, found),
        root / 'bucket' / 'krabb.json': scoop(version, found),
    }

    for name, text in winget(version, found).items():
        files[distribution / 'winget' / name] = text

    for package, (text, info) in aur(version, found, source_sha256).items():
        files[distribution / 'aur' / package / 'PKGBUILD'] = text
        files[distribution / 'aur' / package / '.SRCINFO'] = info

    for path, text in files.items():
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)

    return sorted(files)


def main(arguments):
    if len(arguments) != 3:
        print(__doc__.strip(), file=sys.stderr)
        return 2

    version, sums, source_sha256 = arguments

    try:
        for path in render(version, Path(sums).read_text(), source_sha256):
            print(f'Rendered {path.relative_to(ROOT)}.')
    except (Failure, OSError) as error:
        print(error, file=sys.stderr)
        return 1

    return 0


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
