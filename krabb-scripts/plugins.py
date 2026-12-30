#!/usr/bin/env python3
"""Publish official plugin versions to their OCI registry and keep its index in sync.

The registry is the only record of what is published. Each version is one tag,
`<id>-<version>`, holding one archive per target and its manifest's declarations as
annotations. The `index` tag holds a summary rebuilt from those tags, so Krabb reads one
small document to choose a version.

plan REGISTRY
    Print the IDs of plugins whose manifest version has no tag in REGISTRY yet.

publish DIST REGISTRY SOURCE
    Push each of those versions from DIST, and confirm that anonymous clients can pull them.
    Published versions are never changed.

ids REGISTRY|file://INDEX
    Print the IDs of the plugins in the published index of REGISTRY, or in a local index
    file, as a JSON array.

local DIST TARGET OUT REGISTRY
    Write OUT/index.json and its OUT/blobs for TARGET: the plugin versions DIST holds
    archives for, plus the published versions of REGISTRY a host can choose instead, so
    KRABB_PLUGIN_INDEX can install this build's plugins before they are published. Prints
    the KRABB_PLUGIN_INDEX location.

index REGISTRY OUT
    Write the index the tags in REGISTRY make to OUT, for the Index workflow to sign. Fails when
    a version is neither in the last signed index nor signed by Publish, or when a signed version
    changed or is gone. Needs `gh`, signed in.

seal REGISTRY INDEX PROOF
    Push the signed INDEX with its PROOF.

reachable REGISTRY
    Confirm that anonymous clients can pull the index of REGISTRY and its proof.

stale REGISTRY
    Print true when the index of REGISTRY differs from the one its tags make or has no valid
    proof, else false. Needs `gh`, signed in.

withdraw REGISTRY ID VERSION REASON
    Mark a published version as withdrawn. The Index workflow then publishes that.

protocol REGISTRY COMMIT MAJOR.MINOR
    Record MAJOR.MINOR as the protocol of every published version built from COMMIT or a
    commit after it. Run it from a checkout that has COMMIT.

KRABB_REGISTRY_USER and KRABB_REGISTRY_TOKEN authenticate registry reads; pushes use the
credentials from `oras login`.
"""

import base64
from concurrent.futures import ThreadPoolExecutor
import datetime
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib
import urllib.error
import urllib.parse
import urllib.request
import zipfile
import zlib


ROOT = Path(__file__).resolve().parents[1]
SCHEMA = 1
ARTIFACT_TYPE = 'application/vnd.krabb.plugin.v1'
INDEX_TYPE = 'application/vnd.krabb.plugin-index.v1'
INDEX_MEDIA = 'application/vnd.krabb.plugin-index.v1+json'
PROOF_MEDIA = 'application/vnd.dev.sigstore.bundle.v0.3+json'
INDEX_TAG = 'index'

# The workflows whose signature counts, from this branch. Krabb itself accepts the same.
PUBLISH_WORKFLOW = 'publish.yml'
INDEX_WORKFLOW = 'index.yml'
BRANCH = 'refs/heads/main'

# The versions from before there were proofs, each with one checksum of its entry. Once Publish
# signs, a new one would be a way around the proofs. The first signed index has them all, so the
# file goes after that, and from then on every index needs the one before.
UNSIGNED = ROOT / 'krabb-scripts/unsigned.json'
OCI_MANIFEST = 'application/vnd.oci.image.manifest.v1+json'
ARCHIVE_LIMIT = 64 * 1024 * 1024
DOCUMENT_LIMIT = 4 * 1024 * 1024

TITLE = 'org.opencontainers.image.title'
VERSION_KEY = 'org.opencontainers.image.version'
CREATED = 'org.opencontainers.image.created'
SOURCE_KEY = 'org.opencontainers.image.source'
REVISION = 'org.opencontainers.image.revision'
PROTOCOL = 'io.github.krabblab.plugin.protocol'
PERMISSIONS = 'io.github.krabblab.plugin.permissions'
SECRETS = 'io.github.krabblab.plugin.secrets'
WITHDRAWN = 'io.github.krabblab.plugin.withdrawn'
KRABB = 'io.github.krabblab.plugin.krabb'

COMMIT = re.compile(r'[0-9a-f]{7,40}')

TARGETS = {item['target']: item['archive']
           for item in json.loads((ROOT / 'krabb-scripts/targets.json').read_text())}

MEDIA = {'tar.gz': 'application/gzip', 'zip': 'application/zip'}
ID = re.compile(r'^[a-z0-9-]+$')
REDIRECTS = (301, 302, 303, 307, 308)
VERSION = re.compile(r'^[0-9]+\.[0-9]+\.[0-9]+([.-][0-9A-Za-z.-]+)?$')
REGISTRY = re.compile(r'^[a-z0-9.:-]+(/[a-z0-9._-]+)+$')
NEXT = re.compile(r'<([^>]+)>;\s*rel="next"')


class Failure(Exception):
    pass


class Redirects(urllib.request.HTTPRedirectHandler):
    """Stops at a blob redirect so the bearer token never reaches the storage host."""

    def redirect_request(self, *_):
        return None


class Registry:
    """Reads tags and manifests from one OCI repository."""

    def __init__(self, reference):
        if not REGISTRY.match(reference):
            raise Failure(f'Registry {reference} is not a valid OCI repository.')

        self.reference = reference
        self.host, self.repository = reference.split('/', 1)
        self.bearer = None

    def authorize(self):
        query = urllib.parse.urlencode(
            {'scope': f'repository:{self.repository}:pull', 'service': self.host},
        )

        request = urllib.request.Request(f'https://{self.host}/token?{query}')
        secret = os.environ.get('KRABB_REGISTRY_TOKEN')

        if secret:
            user = os.environ.get('KRABB_REGISTRY_USER') or 'token'
            credentials = base64.b64encode(f'{user}:{secret}'.encode()).decode()

            request.add_header('Authorization', f'Basic {credentials}')

        try:
            with urllib.request.urlopen(request, timeout=30) as response:
                value = json.loads(response.read(64 * 1024))
        except (OSError, ValueError) as error:
            raise Failure(f'The registry {self.reference} refused a token: {error}.') from error

        token = value.get('token') or value.get('access_token')

        if not token:
            raise Failure(f'The registry {self.reference} returned no token.')

        return token

    def get(self, path, accept=None, limit=None):
        """The JSON document at `path`, or its bytes up to `limit`, with its headers; None
        when it does not exist."""

        if self.bearer is None:
            self.bearer = self.authorize()

        try:
            return self.request(path, accept, limit)
        except urllib.error.HTTPError as error:
            if error.code != 401:
                raise Failure(f'The registry {self.reference} answered {error.code} for {path}.')

        self.bearer = self.authorize()

        try:
            return self.request(path, accept, limit)
        except urllib.error.HTTPError as error:
            raise Failure(f'The registry {self.reference} answered {error.code} for {path}.')

    def request(self, path, accept, limit=None):
        """One request with the current token; a missing document is (None, None)."""

        headers = {'Authorization': f'Bearer {self.bearer}'}

        if accept:
            headers['Accept'] = accept

        url = path if path.startswith('https://') else f'https://{self.host}{path}'
        request = urllib.request.Request(url, headers=headers)
        opener = urllib.request.build_opener(Redirects)

        try:
            with opener.open(request, timeout=30) as response:
                return body(response, limit), response.headers
        except urllib.error.HTTPError as error:
            if error.code == 404:
                return None, None

            location = error.headers.get('Location') if error.headers else None

            if error.code not in REDIRECTS or not location:
                raise
        except (OSError, ValueError) as error:
            raise Failure(f'The registry {self.reference} is unreachable: {error}.') from error

        return self.stored(urllib.parse.urljoin(url, location), limit)

    def stored(self, url, limit=None):
        """A blob from the storage host a registry redirected to, fetched without the token."""

        try:
            with urllib.request.urlopen(url, timeout=30) as response:
                return body(response, limit), response.headers
        except (OSError, ValueError) as error:
            raise Failure(f'The registry {self.reference} is unreachable: {error}.') from error

    def tags(self):
        found = []
        path = f'/v2/{self.repository}/tags/list?n=1000'

        while path:
            value, headers = self.get(path)

            if value is None:
                break

            found.extend(value.get('tags') or [])

            link = NEXT.search(headers.get('Link', '')) if headers else None
            path = link.group(1) if link else None

        return found

    def manifest(self, tag):
        return self.get(f'/v2/{self.repository}/manifests/{tag}', OCI_MANIFEST)[0]

    def blob(self, digest):
        """The JSON blob with DIGEST, or None when the digest is malformed or missing."""

        if not re.fullmatch(r'sha256:[0-9a-f]{64}', digest):
            return None

        return self.get(f'/v2/{self.repository}/blobs/{digest}')[0]

    def archive(self, digest, size, path):
        """Saves the archive blob with DIGEST to PATH after checking its size and digest."""

        content = self.get(f'/v2/{self.repository}/blobs/sha256:{digest}', limit=size + 1)[0]

        if content is None or len(content) != size or \
                hashlib.sha256(content).hexdigest() != digest:
            raise Failure(f'The registry {self.reference} served a damaged blob {digest}.')

        path.write_bytes(content)


def body(response, limit):
    """A response's JSON document, or its raw bytes up to LIMIT when one is given."""

    if limit is None:
        return json.loads(response.read(DOCUMENT_LIMIT))

    return response.read(limit)


def spoken(root=ROOT):
    """The plugin protocol the code at ROOT speaks, as `major.minor`, or None outside it."""

    path = root / 'krabb-core' / 'src' / 'types.rs'

    if not path.is_file():
        return None

    match = re.search(r'CURRENT: Self = Self \{ major: (\d+), minor: (\d+) \}', path.read_text())

    # A check that silently stopped reading the protocol would let manifests drift again.
    if not match:
        raise Failure(f'Cannot read Protocol::CURRENT from {path}; update spoken() to match.')

    return f'{match[1]}.{match[2]}'


def manifests(root=ROOT):
    """Every official plugin manifest by ID."""

    found = {}
    current = spoken(root)

    for path in sorted((root / 'krabb-plugins').rglob('krabb-plugin.toml')):
        if 'target' in path.relative_to(root).parts:
            continue

        manifest = tomllib.loads(path.read_text())
        plugin = manifest['id']

        if not ID.fullmatch(plugin):
            raise Failure(f'Plugin ID {plugin} is not valid.')

        if plugin in found:
            raise Failure(f'Plugin {plugin} has more than one manifest.')

        if not VERSION.fullmatch(manifest['version']):
            raise Failure(f"Plugin {plugin} has an invalid version: {manifest['version']}.")

        # The index tells older hosts which versions they can load, so it must not drift from
        # the protocol the plugin's own code reports.
        protocol = manifest.get('protocol') or {}
        declared = f"{protocol.get('major')}.{protocol.get('minor')}"

        if current and declared != current:
            raise Failure(
                f'Plugin {plugin} declares protocol {declared}, but its code speaks {current}; '
                'set [protocol] in its manifest to match.'
            )

        if 'krabb' in manifest and not VERSION.fullmatch(str(manifest['krabb'])):
            raise Failure(f"Plugin {plugin} names an invalid Krabb version: {manifest['krabb']}.")

        crate = tomllib.loads((path.parent / 'Cargo.toml').read_text()).get('package', {})
        crate = crate.get('version') if isinstance(crate, dict) else None

        if not isinstance(crate, str):
            raise Failure(f'Plugin {plugin} needs its own version in Cargo.toml.')

        if crate != manifest['version']:
            raise Failure(
                f"Plugin {plugin} is version {manifest['version']} in its manifest but {crate} "
                'in Cargo.toml; set both to the same version.'
            )

        found[plugin] = manifest

    return found


def unpublished(registry, found):
    published = set(registry.tags())

    return [plugin for plugin, manifest in found.items()
            if f"{plugin}-{manifest['version']}" not in published]


def archive_name(plugin, version, target, extension):
    """The file name of PLUGIN's archive at VERSION for TARGET, named after its crate."""

    return f'krabb-plugin-{plugin}-v{version}-{target}.{extension}'


def archives(dist, plugin, version):
    files = {}

    for target, extension in TARGETS.items():
        path = dist / archive_name(plugin, version, target, extension)

        if not path.is_file():
            raise Failure(f'Plugin {plugin} {version} is missing its {target} archive.')

        if path.stat().st_size > ARCHIVE_LIMIT:
            raise Failure(f'Plugin {plugin} {version} has a {target} archive over 64 MiB.')

        files[target] = path

    return files


def oras(command, cwd, failure):
    result = subprocess.run(['oras', *command], cwd=cwd, capture_output=True, text=True,
                            check=False)

    if result.returncode != 0:
        raise Failure(f'{failure}: {result.stderr.strip()}')


def commit():
    """The commit the checkout is at, which releases record, or None outside a Git checkout."""

    result = subprocess.run(['git', 'rev-parse', 'HEAD'], capture_output=True, text=True,
                            cwd=Path(__file__).resolve().parent, check=False)

    value = result.stdout.strip()

    return value if result.returncode == 0 and COMMIT.fullmatch(value) else None


def push(registry, source, manifest, files, dist, created):
    plugin = manifest['id']
    version = manifest['version']
    protocol = manifest['protocol']
    layers = [f'{path.name}:{MEDIA[TARGETS[target]]}' for target, path in files.items()]

    annotations = {
        SOURCE_KEY: source,
        TITLE: plugin,
        VERSION_KEY: version,
        CREATED: created,
        PROTOCOL: f"{protocol['major']}.{protocol['minor']}",
        PERMISSIONS: json.dumps(manifest.get('permissions', [])),
        SECRETS: json.dumps(manifest.get('secrets', [])),
    }

    if 'krabb' in manifest:
        annotations[KRABB] = manifest['krabb']

    if revision := commit():
        annotations[REVISION] = revision

    command = ['push', f'{registry}:{plugin}-{version}', '--artifact-type', ARTIFACT_TYPE]

    for key, value in annotations.items():
        command += ['--annotation', f'{key}={value}']

    oras([*command, *layers], dist, f'Pushing {plugin} {version} failed')


def release(tag, manifest):
    """One index entry from a version's manifest, or None when it is not a plugin version."""

    annotations = (manifest or {}).get('annotations') or {}
    plugin = annotations.get(TITLE)
    version = annotations.get(VERSION_KEY)
    protocol = annotations.get(PROTOCOL, '')

    if not (plugin and version and re.fullmatch(r'[0-9]+\.[0-9]+', protocol)) or \
            tag != f'{plugin}-{version}' or not ID.fullmatch(plugin) or \
            not VERSION.fullmatch(version):
        return None

    artifacts = {}

    for layer in manifest.get('layers') or []:
        name = (layer.get('annotations') or {}).get(TITLE)

        digest = layer.get('digest')
        size = layer.get('size')

        if not isinstance(digest, str) or not isinstance(size, int):
            return None

        # Versions published before 0.2 titled their layers krabb-<id>-v….
        for target, extension in TARGETS.items():
            if name in (archive_name(plugin, version, target, extension),
                        f'krabb-{plugin}-v{version}-{target}.{extension}'):
                artifacts[target] = {'sha256': digest.removeprefix('sha256:'), 'size': size}

    major, minor = protocol.split('.')

    try:
        permissions = json.loads(annotations.get(PERMISSIONS, '[]'))
        secrets = json.loads(annotations.get(SECRETS, '[]'))
    except ValueError:
        return None

    if not all(isinstance(value, list) and all(isinstance(item, str) for item in value)
               for value in [permissions, secrets]):
        return None

    entry = {
        'version': version,
        'protocol': {'major': int(major), 'minor': int(minor)},
        'released': annotations.get(CREATED, '')[:10],
        'permissions': permissions,
        'secrets': secrets,
        'artifacts': artifacts,
    }

    if annotations.get(WITHDRAWN):
        entry['yanked'] = annotations[WITHDRAWN]

    if KRABB in annotations:
        if not isinstance(annotations[KRABB], str) or not VERSION.fullmatch(annotations[KRABB]):
            return None

        entry['krabb'] = annotations[KRABB]

    # Versions pushed before releases recorded their commit simply have none.
    if isinstance(annotations.get(REVISION), str) and COMMIT.fullmatch(annotations[REVISION]):
        entry['commit'] = annotations[REVISION]

    return plugin, entry


def collected(registry):
    """The index that every version tag makes, and the tags it leaves out."""

    tags = sorted(tag for tag in registry.tags() if tag != INDEX_TAG)

    with ThreadPoolExecutor(max_workers=8) as pool:
        found = list(pool.map(registry.manifest, tags))

    plugins = {}
    foreign = []

    for tag, manifest in zip(tags, found):
        entry = release(tag, manifest)

        if entry is None:
            foreign.append(tag)
            continue

        plugins.setdefault(entry[0], []).append(entry[1])

    return {'schema': SCHEMA, 'registry': registry.reference, 'plugins': plugins}, foreign


def home(registry):
    """The repository on GitHub whose workflows publish to REGISTRY."""

    return registry.repository.removesuffix('/plugins')


def attested(repository, path, workflow, bundle=None):
    """The names under which WORKFLOW signed the file at PATH, empty when it did not.

    `gh` looks for the checksum alone, so whoever asks has to look at the names, too."""

    signer = f'https://github.com/{repository}/.github/workflows/{workflow}@{BRANCH}'

    command = ['gh', 'attestation', 'verify', str(path), '--repo', repository,
               '--cert-identity', signer, '--source-ref', BRANCH, '--deny-self-hosted-runners',
               '--format', 'json']

    if bundle:
        command += ['--bundle', str(bundle)]

    result = subprocess.run(command, capture_output=True, text=True, check=False)

    if result.returncode != 0:
        print(f'[WARN] {path.name}: {result.stderr.strip()}', file=sys.stderr)

        return []

    sha256 = digest(path)

    try:
        return [subject['name']
                for found in json.loads(result.stdout)
                for subject in found['verificationResult']['statement']['subject']
                if subject['digest']['sha256'] == sha256]
    except (KeyError, TypeError, ValueError) as error:
        raise Failure(f'gh answered something else about {path.name}: {error!r}.') from error


def last(registry):
    """The published index, or None when there is none with a proof. Fails when the proof is not
    from the Index workflow, or when nobody can tell."""

    layers = (registry.manifest(INDEX_TAG) or {}).get('layers') or []

    if len(layers) < 2 or layers[1].get('mediaType') != PROOF_MEDIA:
        return None

    with tempfile.TemporaryDirectory(prefix='krabb-index-') as directory:
        path, proof = Path(directory, 'index.json'), Path(directory, 'index.sigstore.json')

        for item, file in zip(layers, [path, proof]):
            if item['size'] > DOCUMENT_LIMIT:
                raise Failure(f'The plugin index of {registry.reference} is too large.')

            registry.archive(item['digest'].removeprefix('sha256:'), item['size'], file)

        if path.name not in attested(home(registry), path, INDEX_WORKFLOW, proof):
            raise Failure(
                f'The proof of the plugin index of {registry.reference} does not hold. When '
                'GitHub works, somebody else pushed that index, so find out who, and push the '
                'last good one again.'
            )

        return json.loads(path.read_bytes())


def summary(entry):
    """One checksum of all that an entry says, except whether it is withdrawn."""

    lasting = {key: value for key, value in entry.items() if key != 'yanked'}

    return hashlib.sha256(json.dumps(lasting, sort_keys=True).encode()).hexdigest()


def declared(path):
    """What the manifest inside the plugin archive at PATH says for the index."""

    name = 'krabb-plugin.toml'

    try:
        if path.suffix == '.zip':
            with zipfile.ZipFile(path) as archive:
                found = [item for item in archive.infolist() if Path(item.filename).name == name]
                text = archive.open(found[0]).read(DOCUMENT_LIMIT)
        else:
            with tarfile.open(path) as archive:
                found = [item for item in archive if item.isfile() and Path(item.name).name == name]
                text = archive.extractfile(found[0]).read(DOCUMENT_LIMIT)

        manifest = tomllib.loads(text.decode())
        protocol = manifest['protocol']

        entry = {
            'version': manifest['version'],
            'protocol': {'major': int(protocol['major']), 'minor': int(protocol['minor'])},
            'permissions': list(manifest.get('permissions', [])),
            'secrets': list(manifest.get('secrets', [])),
        }
    except (EOFError, IndexError, KeyError, OSError, TypeError, ValueError, tarfile.TarError,
            zipfile.BadZipFile, zlib.error) as error:
        raise Failure(f'{path.name} has no readable manifest: {error!r}.') from error

    if 'krabb' in manifest:
        entry['krabb'] = str(manifest['krabb'])

    return entry


def changed(before, after):
    """What is different about a signed version that has to stay as it was, or None.

    Withdrawing a version and correcting its protocol upwards is all that happens to one."""

    for key in sorted(before.keys() | after.keys()):
        if before.get(key) == after.get(key) or (key == 'yanked' and key in after):
            continue

        if key == 'protocol':
            pairs = [(entry[key]['major'], entry[key]['minor']) for entry in [before, after]]

            if pairs[1] > pairs[0]:
                continue

        return key

    return None


def prove(registry, plugin, entry):
    """Fails unless Publish signed every archive of a new version, under its own name."""

    version = entry['version']

    if not entry['artifacts']:
        raise Failure(f'Plugin {plugin} {version} has no archives.')

    for target, artifact in sorted(entry['artifacts'].items()):
        name = archive_name(plugin, version, target, TARGETS[target])

        if artifact['size'] > ARCHIVE_LIMIT:
            raise Failure(f'Plugin {plugin} {version} has a {target} archive over 64 MiB.')

        with tempfile.TemporaryDirectory(prefix='krabb-archive-') as directory:
            path = Path(directory, name)

            registry.archive(artifact['sha256'], artifact['size'], path)

            if name not in attested(home(registry), path, PUBLISH_WORKFLOW):
                raise Failure(
                    f'Nobody can say who built {name} in {registry.reference}, so there is no '
                    'new index. Look at who pushed it, and delete its version when it is not ours.'
                )

            # Whoever can write to the registry can change what it says beside the archive.
            said = declared(path)
            listed = {key: entry[key] for key in [*said, 'krabb'] if key in entry}

            if key := changed(said, listed):
                raise Failure(
                    f'The registry has another `{key}` for {name} than its manifest, so there is '
                    'no new index.'
                )


def check(registry, value, signed, unsigned):
    """Fails unless each version in the index VALUE is one that SIGNED, the last index, has, one
    of UNSIGNED, or one that Publish signed."""

    if signed is None and unsigned is None:
        raise Failure('There is no signed index before this one, so push the last one again.')

    known, found = [{(plugin, entry['version']): entry
                     for plugin, entries in index['plugins'].items() for entry in entries}
                    for index in [signed or {'plugins': {}}, value]]

    # It could come back later as a new one, and no longer withdrawn.
    if gone := sorted(known.keys() - found.keys()):
        raise Failure(
            f'The registry no longer has {len(gone)} signed version(s), such as '
            f'{" ".join(gone[0])}, so there is no new index. Published versions never go away.'
        )

    for plugin, entries in value['plugins'].items():
        for entry in entries:
            version = entry['version']

            if before := known.get((plugin, version)):
                if key := changed(before, entry):
                    raise Failure(
                        f'Plugin {plugin} {version} has another `{key}` than the signed index '
                        'says, so there is no new index. Published versions never change.'
                    )
            elif summary(entry) != (unsigned or {}).get(f'{plugin}-{version}'):
                prove(registry, plugin, entry)


def published(registry):
    """The published index document of REGISTRY."""

    manifest = registry.manifest(INDEX_TAG)
    layers = (manifest or {}).get('layers') or [{}]
    value = registry.blob(layers[0].get('digest', ''))

    if not isinstance(value, dict) or not isinstance(value.get('plugins'), dict):
        raise Failure(f'The registry {registry.reference} has no readable plugin index.')

    return value


def ids(registry):
    """The IDs of the plugins the published index lists, sorted."""

    return sorted(published(registry)['plugins'])


def stable(version):
    return '-' not in version


def order(version):
    """A sort key that puts a pre-release before its release, as Krabb compares them."""

    core, _, suffix = version.partition('-')
    parts = [int(part) for part in re.split(r'[.+]', core)[:3]]

    tail = [(0, int(part), '') if part.isdigit() else (1, 0, part)
            for part in suffix.split('.')] if suffix else []

    return parts, not suffix, tail


def choices(entries, target):
    """The versions a host may choose for TARGET: the newest one and the newest stable one,
    each with and without a minimum Krabb version."""

    usable = [entry for entry in entries
              if not entry.get('yanked') and target in entry.get('artifacts', {})]

    chosen = []

    for pool in [usable, [entry for entry in usable if 'krabb' not in entry]]:
        for candidates in [pool, [entry for entry in pool if stable(entry['version'])]]:
            if candidates:
                newest = max(candidates, key=lambda entry: order(entry['version']))

                if newest not in chosen:
                    chosen.append(newest)

    return sorted(chosen, key=lambda entry: order(entry['version']))


def built(dist, manifest, target, blobs, released):
    """The index entry for the archive DIST holds for MANIFEST and TARGET, stored in BLOBS,
    or None when DIST has none."""

    plugin = manifest['id']
    version = manifest['version']
    path = dist / archive_name(plugin, version, target, TARGETS[target])

    if not path.is_file():
        return None

    if path.stat().st_size > ARCHIVE_LIMIT:
        raise Failure(f'Plugin {plugin} {version} has a {target} archive over 64 MiB.')

    sha256 = digest(path)
    protocol = manifest['protocol']

    shutil.copyfile(path, blobs / sha256)

    entry = {
        'version': version,
        'protocol': {'major': int(protocol['major']), 'minor': int(protocol['minor'])},
        'released': released,
        'permissions': list(manifest.get('permissions', [])),
        'secrets': list(manifest.get('secrets', [])),
        'artifacts': {target: {'sha256': sha256, 'size': path.stat().st_size}},
    }

    if 'krabb' in manifest:
        entry['krabb'] = str(manifest['krabb'])

    if revision := commit():
        entry['commit'] = revision

    return entry


def local(dist, target, out, registry, root=ROOT, now=None):
    """Writes a local index for TARGET with DIST's plugin versions and the published ones
    a host may choose instead, and returns its KRABB_PLUGIN_INDEX location."""

    if target not in TARGETS:
        raise Failure(f'Target {target} is not a published target.')

    out = out.resolve()
    blobs = out / 'blobs' / 'sha256'
    released = (now or datetime.datetime.now(datetime.timezone.utc)).strftime('%Y-%m-%d')
    plugins = published(registry)['plugins']
    found = {}
    fetched = []

    blobs.mkdir(parents=True, exist_ok=True)

    for plugin, manifest in manifests(root).items():
        entry = built(dist, manifest, target, blobs, released)

        if entry is None:
            continue

        found[plugin] = [entry]

        print(f"[INFO] Indexed {plugin} {entry['version']} from {dist}.", file=sys.stderr)

    for plugin, entries in plugins.items():
        own = found.setdefault(plugin, [])
        newest = order(own[0]['version']) if own else None

        # Older published versions stay choosable for hosts the new build does not fit.
        for entry in choices(entries, target):
            if newest is not None and order(entry['version']) >= newest:
                continue

            artifact = entry['artifacts'][target]

            own.append({**entry, 'artifacts': {target: artifact}})
            fetched.append(artifact)

    def save(artifact):
        path = blobs / artifact['sha256']

        if not (path.is_file() and digest(path) == artifact['sha256']):
            registry.archive(artifact['sha256'], artifact['size'], path)

    with ThreadPoolExecutor(max_workers=8) as pool:
        list(pool.map(save, fetched))

    value = {'schema': SCHEMA, 'registry': f'file://{out.as_posix()}',
             'plugins': {plugin: found[plugin] for plugin in sorted(found)}}

    (out / 'index.json').write_text(json.dumps(value, indent=2) + '\n')

    return f"file://{(out / 'index.json').as_posix()}"


def listed(location):
    """The IDs of the plugins a local index file lists, sorted."""

    try:
        value = json.loads(Path(location.removeprefix('file://')).read_text())
    except (OSError, ValueError) as error:
        raise Failure(f'The plugin index {location} is unreadable: {error}.') from error

    if not isinstance(value, dict) or not isinstance(value.get('plugins'), dict):
        raise Failure(f'The plugin index {location} lists no plugins.')

    return sorted(value['plugins'])


def versions(count):
    return f"{count} plugin version{'' if count == 1 else 's'}"


def leftover(tags):
    for tag in tags:
        print(f'[WARN] Tag {tag} has no Krabb plugin metadata, so the index leaves it out.',
              file=sys.stderr)


def stale(registry):
    """Whether the pushed index differs from the one the version tags make, or has no valid
    proof."""

    signed = last(registry) or {}

    return {key: signed.get(key) for key in ['schema', 'registry', 'plugins']} != \
        collected(registry)[0]


def index(registry, out, now=None):
    """Writes the index built from every version tag to OUT, for the workflow to sign."""

    value, foreign = collected(registry)

    leftover(foreign)

    check(registry, value, last(registry),
          json.loads(UNSIGNED.read_text()) if UNSIGNED.is_file() else None)

    # Krabb goes only forward by it, so nobody can offer an old index as the newest one. A time
    # rises by itself, whatever somebody left in the registry.
    value['signed'] = int((now or datetime.datetime.now(datetime.timezone.utc)).timestamp())

    out.write_text(json.dumps(value, indent=2) + '\n')

    count = sum(len(entries) for entries in value['plugins'].values())

    print(f'[INFO] Wrote the plugin index with {versions(count)}.')


def seal(registry, path, proof):
    """Pushes the signed index at PATH together with its PROOF, as one tag, so neither is ever
    there without the other.

    The versions can have changed since it was written, but only one Index run goes at a time, so
    it is never older than the index that it replaces."""

    with tempfile.TemporaryDirectory(prefix='krabb-index-') as directory:
        Path(directory, 'index.json').write_bytes(path.read_bytes())
        Path(directory, 'index.sigstore.json').write_bytes(proof.read_bytes())

        # Krabb 0.1 reads the first layer and ignores the rest.
        oras(['push', f'{registry.reference}:{INDEX_TAG}', '--artifact-type', INDEX_TYPE,
              f'index.json:{INDEX_MEDIA}', f'index.sigstore.json:{PROOF_MEDIA}'], directory,
             'Pushing the plugin index failed')

    print('[INFO] Published the signed plugin index.')


def reachable(registry):
    """Refuses when anonymous clients cannot download the index and its proof."""

    layers = (registry.manifest(INDEX_TAG) or {}).get('layers') or []

    if not layers:
        raise Failure(f'{registry.reference} has no plugin index.')

    public(registry.reference, [layer['digest'].removeprefix('sha256:') for layer in layers])


def public(reference, digests):
    """Refuses when anonymous clients cannot download every one of DIGESTS."""

    if not pullable(reference, digests):
        raise Failure(
            f'Anonymous clients cannot pull from {reference}. Make the package public in its '
            'GitHub settings, then run the Release workflow again.'
        )


def publish(dist, reference, source, root=ROOT, now=None):
    registry = Registry(reference)
    found = manifests(root)
    created = (now or datetime.datetime.now(datetime.timezone.utc)).strftime('%Y-%m-%dT%H:%M:%SZ')
    digests = []

    for plugin in unpublished(registry, found):
        manifest = found[plugin]
        files = archives(dist, plugin, manifest['version'])

        push(reference, source, manifest, files, dist, created)
        digests.extend(digest(path) for path in files.values())
        print(f"[INFO] Published {plugin} {manifest['version']}.")

    public(reference, digests)


def withdraw(reference, plugin, version, reason):
    if not ID.fullmatch(plugin) or not VERSION.fullmatch(version):
        raise Failure(f'Plugin {plugin} {version} is not a valid plugin version.')

    if not reason.strip():
        raise Failure('Give a reason for withdrawing the version.')

    registry = Registry(reference)
    tag = f'{plugin}-{version}'
    manifest = registry.manifest(tag)

    if release(tag, manifest) is None:
        raise Failure(f'Plugin {plugin} {version} is not published in {reference}.')

    manifest.setdefault('annotations', {})[WITHDRAWN] = reason.strip()

    with tempfile.TemporaryDirectory(prefix='krabb-withdraw-') as directory:
        Path(directory, 'manifest.json').write_text(json.dumps(manifest))

        oras(['manifest', 'push', '--media-type', OCI_MANIFEST, f'{reference}:{tag}',
              'manifest.json'], directory, f'Withdrawing {plugin} {version} failed')

    print(f'[INFO] Withdrew {plugin} {version}.')


def known(commit, root=ROOT):
    """Whether the checkout at ROOT has COMMIT."""

    result = subprocess.run(['git', 'cat-file', '-e', f'{commit}^{{commit}}'],
                            capture_output=True, cwd=root, check=False)

    return result.returncode == 0


def descends(commit, ancestor, root=ROOT):
    """Whether COMMIT is ANCESTOR or comes after it in the checkout at ROOT."""

    result = subprocess.run(['git', 'merge-base', '--is-ancestor', ancestor, commit],
                            capture_output=True, cwd=root, check=False)

    if result.returncode > 1:
        raise Failure(f'Git cannot compare {commit} with {ancestor}; fetch the full history.')

    return result.returncode == 0


def number(value):
    """A `major.minor` protocol as a pair that orders like the protocol does."""

    major, minor = value.split('.')

    return int(major), int(minor)


def protocol(reference, ancestor, value, root=ROOT):
    """Records VALUE as the protocol of every published version built from ANCESTOR or later.

    Versions record the commit they were built from, so only those whose code speaks the
    newer protocol change; one without a commit predates it. A protocol is only ever raised,
    and every version is decided before any is pushed, so a run never stops halfway."""

    if not re.fullmatch(r'[0-9]+\.[0-9]+', value) or not re.fullmatch(r'[0-9a-f]{40}', ancestor):
        raise Failure('Give a full 40-character commit and a protocol such as 0.3.')

    if not known(ancestor, root):
        raise Failure(f'The checkout has no commit {ancestor}; fetch the full history.')

    registry = Registry(reference)
    pending = []

    for tag in sorted(tag for tag in registry.tags() if tag != INDEX_TAG):
        manifest = registry.manifest(tag)
        entry = release(tag, manifest)

        if entry is None or 'commit' not in entry[1]:
            continue

        recorded = manifest['annotations'].get(PROTOCOL, '0.0')
        commit = entry[1]['commit']

        if number(recorded) >= number(value):
            continue

        if not known(commit, root):
            print(f'[WARN] Skipped {tag}: the checkout has no commit {commit}.')
            continue

        if descends(commit, ancestor, root):
            pending.append((tag, manifest))

    for tag, manifest in pending:
        manifest['annotations'][PROTOCOL] = value

        with tempfile.TemporaryDirectory(prefix='krabb-protocol-') as directory:
            Path(directory, 'manifest.json').write_text(json.dumps(manifest))

            oras(['manifest', 'push', '--media-type', OCI_MANIFEST, f'{reference}:{tag}',
                  'manifest.json'], directory, f'Correcting {tag} failed')

    print(f'[INFO] Recorded protocol {value} for {len(pending)} version(s).')

    return [tag for tag, _ in pending]


def pullable(registry, digests):
    """Confirms that an anonymous client can download every blob, as Krabb does."""

    host, repository = registry.split('/', 1)

    query = urllib.parse.urlencode(
        {'scope': f'repository:{repository}:pull', 'service': host},
    )

    try:
        with urllib.request.urlopen(f'https://{host}/token?{query}', timeout=30) as response:
            token = json.loads(response.read(64 * 1024)).get('token', '')

        opener = urllib.request.build_opener(Redirects)

        for digest in digests:
            request = urllib.request.Request(
                f'https://{host}/v2/{repository}/blobs/sha256:{digest}',
                method='HEAD', headers={'Authorization': f'Bearer {token}'},
            )

            try:
                with opener.open(request, timeout=30):
                    pass
            except urllib.error.HTTPError as error:
                if error.code not in REDIRECTS:
                    return False
    except (OSError, ValueError):
        return False

    return True


def digest(path):
    with path.open('rb') as file:
        return hashlib.file_digest(file, 'sha256').hexdigest()


def main(arguments):
    try:
        match arguments:
            case ['plan', registry]:
                print(' '.join(unpublished(Registry(registry), manifests())))
            case ['publish', dist, registry, source]:
                publish(Path(dist), registry, source)
            case ['ids', location] if location.startswith('file://'):
                print(json.dumps(listed(location), separators=(',', ':')))
            case ['ids', registry]:
                print(json.dumps(ids(Registry(registry)), separators=(',', ':')))
            case ['local', dist, target, out, registry]:
                print(local(Path(dist), target, Path(out), Registry(registry)))
            case ['index', registry, out]:
                index(Registry(registry), Path(out))
            case ['seal', registry, path, proof]:
                seal(Registry(registry), Path(path), Path(proof))
            case ['reachable', registry]:
                reachable(Registry(registry))
            case ['stale', registry]:
                print(str(stale(Registry(registry))).lower())
            case ['withdraw', registry, plugin, version, reason]:
                withdraw(registry, plugin, version, reason)
            case ['protocol', registry, ancestor, value]:
                protocol(registry, ancestor, value)
            case _:
                print(__doc__.strip(), file=sys.stderr)
                return 2
    except Failure as error:
        print(f'[ERROR] {error}', file=sys.stderr)
        return 1

    return 0


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
