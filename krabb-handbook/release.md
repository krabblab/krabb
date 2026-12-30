# Release

Releases follow the versions in the code, and changing a version is the only way to release.

| Component | Version Lives In |
| --- | --- |
| Krabb | The workspace `version` in `Cargo.toml`. |
| A plugin | The `version` in its `krabb-plugin.toml` and `Cargo.toml`. |

A version with an `-rc.N` suffix is a pre-release.

## Table Of Contents

- [How A Release Happens](#how-a-release-happens)
- [Changelog](#changelog)
- [Version Bumps](#version-bumps)
- [Release Workflow](#release-workflow)
- [Dry Runs](#dry-runs)
- [Krabb Releases](#krabb-releases)
- [Provenance](#provenance)
- [Plugin Releases](#plugin-releases)
- [Release Checklist](#release-checklist)
- [Packaging](#packaging)

## How A Release Happens

A person always approves a release:

1. Run `make bump`.
2. Review the plan, and confirm it.
3. Merge the pull request.
4. When CI passes for the head of `main`, the Release workflow publishes each version it
   declares that is not published yet, and skips the rest with a notice.

| Situation | What To Do |
| --- | --- |
| CI finished after `main` moved on | Nothing. Each release covers every earlier commit, so the newer commit's CI releases it. |
| CI failed for the head | Rerun it. The release follows once it passes. |
| The head has no CI run, such as after a `[skip ci]` commit | Run the Main workflow on `main` to release it. |

## Changelog

- For the current `0.1.0` release, add entries only under `Added`.
- Include only important, shipped, user-facing additions, each in one very short sentence.
- Weigh the value to users carefully. Routine or minor additions need no entry.
- Leave out internal work, tests, documentation, and planning.
- Later notes go under `## [Unreleased]`, which a stable bump turns into the new version's
  section.

See the [change rules](../CONTRIBUTING.md#change-rules).

## Version Bumps

```sh
make bump                              # every changed component, next patch
make bump BUMP_ARGS=--unstable         # every changed component, next -rc.N
make bump BUMP_ARGS=krabb,tools,--version,0.2.0
```

`krabb-scripts/bump.py` selects every component whose sources, or whose locked dependencies,
changed since its current version was set, or the components you name: `krabb` or plugin
IDs.

| Bump | Moves To |
| --- | --- |
| Stable | Promotes a pre-release to its version, or raises the patch version. |
| `--version X.Y.Z` | That version. |
| `--unstable` | The next `-rc.N` of the version. |

- It shows the planned versions, and asks before writing. Outside a terminal it needs
  `--yes`, which only a maintainer's approval justifies.
- A bump updates every file that holds the version, and `Cargo.lock`.
- A stable Krabb bump moves the `Unreleased` notes into the new version's `CHANGELOG.md`
  section, and so does a stable plugin bump for a plugin with its own `CHANGELOG.md`.

## Release Workflow

```text
Plan ── Package ─┬─ Install ─┬─ Publish (Plugins, then Krabb)
                 └─ Update ──┘
```

| Job | Does |
| --- | --- |
| Plan | Confirms that the run covers the head of `main` and that CI passed for it, writes the release notes, and decides what to build. |
| Package | Packages Krabb and the plugins to release, one job per target, and writes that target's `SHA256SUMS` line. |
| Install, Update | Run the drills in `krabb-scripts/drills` on exactly these archives. |
| Publish | Runs only when both drills passed. Its Plugins job pushes the new plugin versions, the Index workflow rebuilds and signs the index, and then its Krabb job publishes the Krabb GitHub Release. |

### Plan

- Krabb is built when its version has no GitHub Release yet, and every plugin whose manifest
  version is unpublished.
- When neither is new, the run ends here with a notice.
- When only plugins are new, Krabb is built for the drills but not published.
- Plan also finds an index that misses published versions or its proof after a failed run, and
  Publish then rebuilds and signs it without building anything.

### Package

- The six targets are listed once, in `krabb-scripts/targets.json`, which Plan reads.
- It writes the installers the release attaches, with `krabb-scripts/installers.py`:
  `install.sh` and `install.ps1` stamped with the release version, `uninstall.sh` and
  `uninstall.ps1`, and their `SHA256SUMS` lines.

### Install

- Uses the installers Package wrote.
- When the run built plugins, installs them from a local plugin index that
  `krabb-scripts/plugins.py local` writes from the archives, with published versions filling
  in the other plugins, through `KRABB_PLUGIN_INDEX`. Otherwise it uses the published index.
- Backs up a home with configuration, a sealed credential, memory, and a session, wipes the
  installation and its folders, installs again, and restores the backup, which must bring all
  of them back.

### Update

Starts from the newest published Krabb older than this one, downloaded from GitHub Releases
with its own installer and the published plugins it can load, which
`krabb-scripts/previous.py` picks.

> [!IMPORTANT]
> Nothing is published from a run whose archives fail on any target.

## Dry Runs

Run the Release workflow from the Actions tab with its publish option cleared, to test a
branch before merging it.

- A dry run works from any branch, plans the same decisions, builds, and drills, but skips
  Publish and its permissions, and never joins the release queue.
- With nothing new, it still builds Krabb and runs both drills.
- When its Krabb version is already published, it builds the commit as the next
  pre-release, such as `0.1.0-rc.10` after `0.1.0-rc.9`, or `0.1.1-rc.1` after `0.1.0`, so
  Update goes from the published release to that commit.
- From a stable release, Update moves to a release candidate with `krabb update --unstable`,
  as people on the stable channel do.
- Every Sunday a dry run tests the latest `main` this way.

When every version is already published, name plugins under `rebuild` to build and drill them
anyway:

```sh
gh workflow run release.yml --ref <branch> -f publish=false -f rebuild="tools memory"
```

## Krabb Releases

When the workspace version has no published GitHub Release, the Release workflow:

1. Builds the host archive (`krabb` and `krabb-daemon`) for Linux, macOS, and Windows on
   x86_64 and ARM64.
2. Attaches the installers and uninstallers it drilled.
3. Attaches the dependency inventory, and emits `SHA256SUMS` for all of them.
4. Attests every file, as [Provenance](#provenance) describes, and attaches the proof as
   `krabb-vX.Y.Z.sigstore.json`.
5. Publishes the release as `vX.Y.Z`. It stays a draft until every file is attached.

Releases are immutable, a setting of the repository. Once one is published, nobody can replace
its files or move its tag, so a mistake needs a new version.

### Release Notes

| Release | Notes |
| --- | --- |
| Stable | The matching `CHANGELOG.md` section, under a `krabb@vX.Y.Z \| YYYY-MM-DD` headline dated by the heading or else the release day. A short standard description when the section is missing or empty. |
| Pre-release | A short standard description, published as a GitHub pre-release. |

### Installers

- Releases contain no plugins, and Krabb does not publish crates.
- An installer attached to a release installs that release and no other.
- The ones at krabb.sh carry a list of the releases whose [proof](#provenance) the site checked when
  it was built, and install the newest stable one, or the one `KRABB_VERSION` names. The copies on
  `main` have an empty list and install nothing published.
- `krabb-scripts/checked.py` makes that list. It fails, and the site with it, when a release has no
  valid proof. The releases of 0.1 are older than the proofs, so it knows them by their checksum. Release builds the site again after it publishes, so a new version can be
  installed some minutes later, and until then the installers offer the one before.
- Installers verify checksums before activation.
- A release's installer is frozen with it, so fix installer bugs on `main`, from where krabb.sh
  serves the ones that every documented command uses.
- Since 0.1.0, the README installs from krabb.sh and names no version, so it always gets the
  newest stable release with every installer fix.
- When the README names a version, as it did for release candidates, `make bump` keeps it on
  the bumped version, whether it sets `KRABB_VERSION` or fetches
  `releases/download/vX.Y.Z/install.sh`.

## Provenance

- Publish signs a statement for every attached file and every new plugin archive that names the
  workflow and commit that built it. GitHub keeps these attestations, so there is no signing
  key to protect.
- Each job attests before it publishes, so a file is never published without its statement.
  Plugins go first, so they can be out already when Krabb's own attestation fails.
- `krabb-scripts/inventory.py` writes the dependency inventory from `Cargo.lock`. Package runs
  it, so every dry run tests it. Dry runs attest nothing.
- The inventory counts features as the whole workspace turns them on, since one build can hold
  Krabb and plugins. It may name a crate too many, and never misses one.
- The proof stands beside the files, so checking one needs no account and no other server, and a
  mirror that copies a release copies it too. It is not in `SHA256SUMS`, since it covers that
  file.
- The Index workflow signs every plugin index, and pushes it together with its proof under one
  tag. Publish, Withdraw, and Protocol all end there, one run at a time.
- [Check Where A File Came From](../krabb-docs/workflows.md#check-where-a-file-came-from) has
  the command people use.
- [Reproducible Builds](reproducible-builds.md) is the plan for checking a release without
  trusting GitHub.

### What A Proof Names

A proof names the workflow file that signed and the branch it ran from:

| Signs | Address |
| --- | --- |
| Releases and plugin archives | `https://github.com/krabblab/krabb/.github/workflows/publish.yml@refs/heads/main` |
| The plugin index | `https://github.com/krabblab/krabb/.github/workflows/index.yml@refs/heads/main` |

The address alone proves nothing. Any branch, and any repository, can call a workflow of ours at
`main`, and the proof then names `main` all the same. So each job that signs first refuses a run
that did not start on `main`, and whoever checks a proof also compares the numbers of the
repository and its owner, and the branch the run started from.

### What Goes Into The Index

Whoever can write packages can add a tag to the registry, so a tag alone is not enough. The Index
workflow takes a version only when one of these holds, and otherwise fails and names it:

- The last index that the workflow signed has it. Then only its withdrawal and a newer protocol
  may differ, and a withdrawn version stays withdrawn.
- Publish signed each of its archives, under the name of that plugin, version, and target, and the
  manifest inside says the same as the registry.
- `krabb-scripts/unsigned.json` lists the checksum of its entry. These are the versions from
  before there were proofs, and the first signed index vouches for them from then on. Delete the
  file after it, and never add a version before that. Run Protocol only after it, too.

It also fails when a version from the last index is gone, or when the proof of that index does not
hold. Without `unsigned.json` it always needs an index before the new one, so a fork that starts
its own needs the file with `{}`.

A failure means that GitHub was down, or that somebody pushed or changed what we did not build. Find
out who before deleting a tag, since the registry keeps no other trace. Every Release run that plans
plugins, dry runs included, checks the index and stops the same way.

Whoever can write packages can still withdraw a version of ours, and undo that with an older index
of ours. They cannot get anything to people that we did not build.

> [!WARNING]
> Krabb is to accept only files signed under these addresses. After that, renaming one of the
> workflows, releasing from another branch, or moving the repository locks every older Krabb out
> of its updates. `krabb-scripts/tests/provenance.py` fails on such a change. Release a Krabb
> that accepts both addresses first, and change them only once old versions no longer matter.

## Plugin Releases

Plugins have no tags or GitHub Releases. The Release workflow:

1. Builds every plugin whose manifest version has no tag in
   `ghcr.io/<owner>/<repo>/plugins` yet, for the six targets.
2. Pushes each version as the tag `<id>-<version>`, with its declarations as annotations.
   Publication refuses a plugin whose manifest and `Cargo.toml` versions differ.
3. Confirms that anonymous clients can download them.
4. Rebuilds the [plugin index](plugins.md#official-plugin-index) from the registry's version
   tags, checks [where each came from](#what-goes-into-the-index), signs it, and pushes it with its proof as the `index` tag when it changed.

A failed run leaves nothing half recorded: the next run publishes what is missing and
rebuilds and signs the index again.

### Manual Runs

- To release only plugins, run the Release workflow manually from `main` and clear its Krabb
  option. Clear the plugin option to release only Krabb.
- A manual run that publishes releases the head of `main`, and refuses until CI has passed
  for it.
- Release runs take turns, and a newer run replaces a waiting one. That loses nothing, since
  each run releases the whole head of `main`.

> [!WARNING]
> A manual run with an option cleared can replace a waiting full release. Run a full release
> afterwards if one was waiting.

### First Publication

The first publication creates the `plugins` package as private. Make it public once in the
package settings, and run the Release workflow again.

### Compatibility

- Before releasing, check plugin compatibility as
  [DEPRECATIONS.md](../DEPRECATIONS.md#plugin-compatibility) describes.
- `make bump` warns when `krabb-core` changed since the last release but the plugin protocol
  did not.
- Each plugin manifest's `[protocol]` must match `Protocol::CURRENT` in `krabb-core`, since
  the index tells older hosts which versions they can load. Publishing refuses a manifest
  that does not, and so does the plugin script test.
- When a protocol change reaches the code without its manifests, run the Protocol workflow
  with the commit that changed the protocol and the new protocol. It records that protocol
  for every published version built from that commit or later, which the index carries, and
  rebuilds the index. The versions themselves stay as published.

### Withdrawing A Version

Published versions are never changed or removed. To withdraw a broken version, run the
Withdraw workflow with the plugin ID, the version, and a reason. Krabb then skips the version
when choosing one, installs it only when it is named explicitly, and shows the reason.

## Release Checklist

1. Run `make bump`, and review the planned versions and changelog notes.
2. Run `make gate`, and confirm Linux coverage stays at or above 80% for every package.
   Review the native core coverage checks on macOS and Windows x86_64, which require 60% per
   package and 40% for the runtime host.
3. Inspect archive contents and checksums with `krabb-scripts/check.sh`.
4. Review installer output on each published target before merging.
5. Let the Install drill pass. See [The Install Drill](#the-install-drill).
6. Let the Update drill pass. See [The Update Drill](#the-update-drill).
7. Before a stable release, remove every bridge the [ledger](../DEPRECATIONS.md) lists for
   it, since the deprecation test fails until they are gone. Add the release's row to the
   home schema floor table, and announce any bridge or floor change planned for the next one.

### The Install Drill

Release builds the archives, then runs the Install workflow on them before publishing. On
every target it:

- Installs them with the release's own `install.sh` or `install.ps1`.
- Runs `krabb init`, `krabb doctor`, and `krabb status`.
- Installs every official plugin without setting it up, the plugin versions the run is about
  to publish included.
- Installs and removes the service.
- Uninstalls with the release's own uninstaller.

If any target fails, nothing is published. A Release dry run from the Actions tab tests a
branch the same way, and one runs every Sunday against `main`.

### The Update Drill

Release also runs the Update workflow on the same archives before publishing, and in every
dry run. On every target it installs the newest published Krabb older than the candidate,
with that release's own installer, sets up the published plugins it can load and the
service, and serves the candidate from local `file://` folders, so the update runs the way
people's own updates do. It checks that:

- An update whose daemon cannot start restores the previous binaries, state, and service.
- The real update keeps the service ready, and a detached plugin detached.
- The recovery point's `krabb update --rollback` restores the previous release while the new
  daemon cannot start.

### Local Installer Smoke Test

Set `KRABB_RELEASE_BASE` to a `file://` folder holding the archives and `SHA256SUMS`, such as
`file:///tmp/krabb-release`. The default stays the versioned HTTPS release folder, and
installers reject other release-base schemes.

`krabb update` also wants the proof of origin in that folder, `krabb-vX.Y.Z.sigstore.json`, and an
installer wants the release on its list. Set `KRABB_UNVERIFIED=1` for archives that nobody signed.
It counts for `file://` folders only, and Krabb logs that it checked nothing.

## Packaging

### The Package Workflow

- Checks every archive and installer it builds.
- Writes the target's `SHA256SUMS` line beside a core archive.
- Uploads the release's stamped installers as `<artifact>-installers`.
- On both Windows targets, installs the service in an isolated home, checks its status, and
  removes it.
- Run it from the Actions tab with `core` to check packaging without releasing. Its optional
  version input builds Krabb at another workspace version, which Release and the Update
  workflow use for the previous build.

### Archives

| Archive | Contents |
| --- | --- |
| Core | The `krabb` and `krabb-daemon` executables, plus license files. No plugin binaries. |
| A plugin version | One per target, with its manifest and executable under `bin/`. |

- Plugins are registered one at a time in `plugins.lock`, under `KRABB_HOME/plugins/<id>` or
  the platform configuration folder.
- A running daemon starts a newly installed plugin over authenticated local IPC. Otherwise,
  it discovers the plugin the next time it starts.
- Service activation stays an explicit `krabb service start` after installation.

> [!IMPORTANT]
> Release scripts are deliberately explicit. They publish no crates, containers, or services,
> and must never receive credentials through command arguments.
