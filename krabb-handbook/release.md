# Release

Releases follow the versions in the code. Krabb's version is the workspace
`version` in `Cargo.toml`, and each plugin's version is the `version` in its
`krabb-plugin.toml` and `Cargo.toml`. A version with an `-rc.N` suffix is a
pre-release. Changing a version is the only way to release, and a person always
approves it: run `make bump`, review the plan, confirm it, and merge the pull
request. When CI passes for the head of `main`, the Release workflow publishes
each version it declares that is not published yet and skips the rest with a
notice. Each release covers every earlier commit, so CI that finishes after
`main` has moved on releases nothing; the newer commit's CI releases it. When CI
fails for the head, rerun it, and the release follows once it passes. When the
head has no CI run, such as after a `[skip ci]` commit, run the Main workflow on
`main` to release it.

For the current `0.1.0` release, add changelog entries only under `Added`.
Include only important, shipped, user-facing additions, each in one very short
sentence. Carefully assess the value to users; routine or minor additions need
no entry. Omit internal work, tests, documentation, and planning. Later notes
go under `## [Unreleased]`, which a stable bump turns into the new version's
section. See the [change rules](../CONTRIBUTING.md#change-rules).

## Table Of Contents

- [Version Bumps](#version-bumps)
- [Release Workflow](#release-workflow)
- [Dry Runs](#dry-runs)
- [Krabb Releases](#krabb-releases)
- [Plugin Releases](#plugin-releases)
- [Release Checklist](#release-checklist)

## Version Bumps

```sh
make bump                              # every changed component, next patch
make bump BUMP_ARGS=--unstable         # every changed component, next -rc.N
make bump BUMP_ARGS=krabb,tools,--version,0.2.0
```

`krabb-scripts/bump.py` selects every component whose sources, or whose locked
dependencies, changed since its current version was set, or the components you
name: `krabb` or plugin IDs. It shows the planned versions and asks for
confirmation before writing; outside a terminal it needs `--yes`, which only a
maintainer's approval justifies. A stable bump promotes a pre-release to its
version, or raises the patch version, and `--version X.Y.Z` picks another;
`--unstable` moves to the next `-rc.N` of that version. A bump updates every
file that holds the version and `Cargo.lock`. A stable Krabb bump also moves the
`Unreleased` notes into the new version's `CHANGELOG.md` section, as does a
stable plugin bump for a plugin with its own `CHANGELOG.md`.

## Release Workflow

```text
Plan ── Package ─┬─ Install ─┬─ Publish (Plugins, then Krabb)
                 └─ Update ──┘
```

- **Plan** confirms that the run covers the head of `main` and that CI passed for it,
  writes the release notes, and decides what to build: Krabb when its version has no
  GitHub Release yet, and every plugin whose manifest version is unpublished. When
  neither is new, the run ends here with a notice. When only plugins are new, Krabb is
  built for the drills but not published.
- **Package** packages Krabb and the plugins to release in one job per target, and
  writes that target's `SHA256SUMS` line. The six targets are listed once, in
  `krabb-scripts/targets.json`, which Plan reads. Package also writes the installers the
  release attaches
  with `krabb-scripts/installers.py`: `install.sh` and `install.ps1` stamped with the
  release version, `uninstall.sh` and `uninstall.ps1`, and their `SHA256SUMS` lines.
- **Install** and **Update** run the drills in `krabb-scripts/drills` on exactly these
  archives. Install uses the installers Package wrote; when the run built plugins, it
  installs them from a local plugin index that `krabb-scripts/plugins.py local` writes
  from the archives, with published versions filling in the other plugins, through
  `KRABB_PLUGIN_INDEX`, and otherwise from the published index. Install also backs up a
  home with configuration, a sealed credential, memory, and a session, wipes the
  installation and its folders, installs again, and restores the backup, which must bring
  all of them back. Update starts from the
  newest published Krabb older than this one, downloaded from GitHub Releases with its
  own installer and the published plugins it can load, which `krabb-scripts/previous.py`
  picks.
- **Publish** runs only when both drills passed, so nothing is published from a run
  whose archives fail on any target: its Plugins job pushes the new plugin versions and
  rebuilds the index, and its Krabb job then publishes the Krabb GitHub Release. Plan
  also finds an index that misses published versions after a failed run, and Publish
  then rebuilds it without building anything.

## Dry Runs

Run the Release workflow from the Actions tab with its publish option cleared to test a
branch before merging it. A dry run runs from any branch, plans the same decisions,
builds, and drills, but skips Publish and its permissions, and never joins the release
queue. A dry run with nothing new still builds Krabb and runs both drills, and one whose
Krabb version is already published builds the commit as the next pre-release, such as
`0.1.0-rc.10` after `0.1.0-rc.9`, or `0.1.1-rc.1` after `0.1.0`, so Update goes from the
published release to that commit. From a stable release, Update moves to a release
candidate with `krabb update --unstable`, as people on the stable channel do. Every
Sunday a dry run tests the latest `main` this way. When every version is already
published, name plugins under rebuild to build and drill them anyway:

```sh
gh workflow run release.yml --ref <branch> -f publish=false -f rebuild="tools memory"
```

## Krabb Releases

When the workspace version has no published GitHub Release, the Release workflow
builds the host archive (`krabb` and `krabb-daemon`) for Linux, macOS, and
Windows on x86_64 and ARM64, attaches the installers and uninstallers it drilled,
emits `SHA256SUMS` for all of them, and publishes the release as `vX.Y.Z`. The
release stays a draft until every file is attached. A stable
release takes its notes from the matching `CHANGELOG.md` section under a
`krabb@vX.Y.Z | YYYY-MM-DD` headline, dated by the heading or else the release
day, and uses a short standard description when the section is missing or empty.
A pre-release gets a short standard description and is published as a GitHub
pre-release. Releases contain no plugins. An installer attached to a release installs
that release, and the one on `main` takes the newest stable release; `KRABB_VERSION`
names another for either. Installers verify checksums before activation. A release's
copy is frozen with the installer it shipped, so fix installer bugs on `main`, which every
documented command uses and which installs any release. Krabb does not publish crates.

Since 0.1.0, the README installs with the installers on `main` and no version, so it
always gets the newest stable release together with every installer fix. When the README
names a version, as it did for release candidates, `make bump` keeps it on the bumped
version, whether it sets `KRABB_VERSION` or fetches `releases/download/vX.Y.Z/install.sh`.

## Plugin Releases

Plugins have no tags or GitHub Releases. The Release workflow builds every
plugin whose manifest version has no tag in `ghcr.io/<owner>/<repo>/plugins`
yet, for the six targets, and pushes each version as the tag `<id>-<version>`
with its declarations as annotations. Publication refuses a plugin whose
manifest and `Cargo.toml` versions differ. It then rebuilds the
[plugin index](plugins.md#official-plugin-index) from the registry's version
tags, pushes it as the `index` tag when it changed, and confirms that anonymous
clients can download it. A failed run leaves nothing half recorded: the next run
publishes what is missing and rebuilds the index again. To release only plugins,
run the Release workflow manually from `main` and clear its Krabb option; clear
the plugin option to release only Krabb. A manual run that publishes releases the head
of `main` and refuses to release until CI has passed for it. Release runs take turns,
and a newer run replaces a waiting one; that loses nothing, because each run
releases the whole head of `main`. A manual run with an option cleared can
therefore replace a waiting full release, so run a full release afterwards if
one was waiting.

The first publication creates the `plugins` package as private. Make it public
once in the package settings and run the Release workflow again.

Before releasing, check plugin compatibility as
[DEPRECATIONS.md](../DEPRECATIONS.md#plugin-compatibility) describes. `make bump`
warns when `krabb-core` changed since the last release but the plugin protocol
did not.

Published versions are never changed or removed. To withdraw a broken version,
run the Withdraw workflow with the plugin ID, the version, and a reason. Krabb
then skips the version when choosing one, installs it only when it is named
explicitly, and shows the reason.

Each plugin manifest's `[protocol]` must match `Protocol::CURRENT` in `krabb-core`,
since the index tells older hosts which versions they can load; publishing refuses a
manifest that does not, and so does the plugin script test. When a protocol change
reaches the code without its manifests, run the Protocol workflow with the commit that
changed the protocol and the new protocol. It records that protocol for every published
version built from that commit or a later one, which the index carries, and rebuilds the
index; the versions themselves stay as they were published.

## Release Checklist

1. Run `make bump` and review the planned versions and changelog notes.
2. Run `make gate` and confirm Linux coverage remains at or above 80% for
   every package. Review the native core coverage checks on macOS and Windows
   x86_64, which require 60% per package and 40% for the runtime host.
3. Inspect archive contents and checksums with `krabb-scripts/check.sh`.
4. Review installer output on each published target before merging.
5. Release builds the archives, then runs the Install workflow on them before
   publishing: it installs them with the release's own `install.sh` or `install.ps1` on
   every target, runs `krabb init`, `krabb doctor`, and `krabb status`, installs every
   official plugin without setting it up, including the plugin versions the run is about
   to publish, installs and removes the service, and uninstalls with the release's own
   uninstaller. If any target fails, nothing is published. A Release dry run from the
   Actions tab tests a branch the same way, and one runs every Sunday against `main`.
6. Release also runs the Update workflow on the same archives before publishing. On
   every target it installs the newest published Krabb older than the candidate with
   that release's own installer, sets up the published plugins it can load and the
   service, and serves the candidate from local `file://` directories, so the update
   runs the way people's own update does. An update whose daemon cannot start must restore the
   previous binaries, state, and service; the real update must keep the service ready
   and a detached plugin detached; and the recovery point's `krabb update --rollback`
   must restore the previous release while the new daemon cannot start. It runs in
   every Release dry run too.
7. Before a stable release, remove every bridge the [ledger](../DEPRECATIONS.md) lists for
   it; the deprecation test fails until they are gone. Add the release's row to the home
   schema floor table, and announce any bridge or floor change planned for the next one.

For a local installer smoke test, set `KRABB_RELEASE_BASE` to a `file://`
directory containing the archives and `SHA256SUMS`, for example
`file:///tmp/krabb-release`. The default remains the versioned HTTPS release
directory, and installers reject other release-base schemes.

The Package workflow checks every archive and installer it builds, writes the
target's `SHA256SUMS` line beside a core archive, and uploads the release's stamped
installers as `<artifact>-installers`. On both Windows targets it also
installs the service in an isolated home, checks its status, and removes it. Run it
from the Actions tab with `core` to check packaging without releasing. Its optional
version input builds Krabb at another workspace version; Release and the Update
workflow use it for the previous build.

Release scripts are intentionally explicit. They do not publish crates,
containers, or services, and they must not receive credentials through command
arguments.

Core archives contain the `krabb` and `krabb-daemon` executables
plus license files, but no plugin binaries. Every plugin version has its own
archive per target with its manifest and executable under `bin/`. Plugins are
registered one at a time in `plugins.lock` under
`KRABB_HOME/plugins/<id>` (or the platform configuration directory). A
running daemon starts a newly installed plugin over authenticated local IPC;
otherwise, it discovers the plugin the next time it starts.
Service activation remains an explicit `krabb service start` action after
installation.
