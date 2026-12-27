# Workflows

Use these workflows once Krabb is installed and set up, as [Installation](installation.md)
shows: run it in the background, update it, back it up, set it up without the guide,
install it another way, or remove it.

## Table Of Contents

- [Background Service](#background-service)
- [Updates](#updates)
- [Backup And Restore](#backup-and-restore)
- [Session Operations](#session-operations)
- [Optional Worktrees](#optional-worktrees)
- [Set Up By Hand](#set-up-by-hand)
- [Install Options](#install-options)
- [Uninstall](#uninstall)

## Background Service

```sh
krabb service install
krabb service start
krabb service status
```

| To | Run |
| --- | --- |
| Replace an existing definition | `krabb service install --force` |
| Stop it before changing binaries or environment values | `krabb service stop` |
| Unregister the definition | `krabb service uninstall -y` |

Pending worktree cleanup is reported for the next daemon start.

## Updates

| To | Run |
| --- | --- |
| Move the CLI, daemon, and service to the newest release on its [channel](#release-channels), with any official plugin the new host can no longer load | `krabb update` |
| Update from a private chat, as the channel's owner | `/update`, then the code it gives |
| Return to the kept recovery point | `krabb update --rollback` |
| Get new plugin versions | `krabb plugin update` |

[Updates](commands.md#updates) covers the preview, the recovery point, and the limits.

### Update Policy

| `update` | Effect |
| --- | --- |
| `"check"` | Observe source changes. |
| `"prompt"` | Require an explicit update command. |
| `"auto"` | Staged updates at startup. |

> [!TIP]
> In production, keep explicit Git revisions pinned, and review permission changes before
> you accept an update.

### Upgrades And Downgrades

The installer refuses to install over an existing Krabb, so every upgrade goes through
`krabb update`, which keeps a recovery point and restarts the service.

To move to a version `krabb update` does not offer, such as an older one,
[uninstall](#uninstall) Krabb, which keeps your home, and install that release.

> [!WARNING]
> That path keeps no recovery point, so back up first.

## Backup And Restore

### Back Up

| To | Run |
| --- | --- |
| Create a backup, even while Krabb runs | `krabb backup create` |
| Check a backup | `krabb backup verify <folder>` |
| Carry credentials to another machine, under a passphrase | Add `--include-secrets` |
| Restore later without downloading plugins | Add `--offline` |

> [!WARNING]
> Treat a backup as private: it holds your conversations and settings.

Without `--include-secrets`, run `krabb <plugin> setup` again after restoring on another
machine. Secrets kept in the OS keyring, and a key file Windows sealed for this machine, do
not travel.

### Restore

1. Stop the service.

   ```sh
   krabb service stop
   ```

2. Restore the backup.

   ```sh
   krabb backup restore <folder>
   ```

3. Start the service again.

A backup from an older release is migrated on first start. One from a newer release is
refused without changes. [Backup And Restore](commands.md#backup-and-restore) covers what a
backup holds.

## Session Operations

```sh
krabb session new telegram-123 --model gpt-4o-mini
krabb session list
krabb session show telegram-123
krabb session model telegram-123 gpt-4o-mini
krabb session cancel telegram-123
```

- Session listings are bounded summaries. Use `session show` for one transcript.
- Delete only idle sessions, after reviewing their worktree state.

## Optional Worktrees

Ordinary chats use the plain workspace with ownership filtering, and need no Git setup.
Outgoing visibility grants are explicit. See [Visibility And Worktrees](sharing.md).

To enforce worktree isolation for every conversation on an integration:

1. Run setup for a channel, or for a client.

   ```sh
   krabb worktree setup discord --force
   # Or, for a client:
   krabb worktree setup tui --client --force
   ```

2. Review the displayed root and confirm.

Setup creates a managed empty Git baseline under `data/workspaces` if needed, keeps the plain
workspace, and restarts the daemon.

- New worktrees start from the committed baseline files.
- Worktrees cover direct messages as well as groups.
- Tools that cannot enforce the filesystem boundary are turned off.

To go back to ordinary conversation storage, run `krabb worktree disable discord --force`.
Old worktree files stay available for manual transfer or later reuse.

## Set Up By Hand

`krabb init` installs and sets up a provider and a channel, then the background service.
To do the same step by step:

1. Install the plugins. `krabb plugin install` downloads the newest compatible version of
   each official plugin from the plugin index, and verifies it.

   ```sh
   krabb plugin install <intelligence> <channel>
   ```

2. Set each one up. `krabb plugin setup` explains each field and checks values before saving
   them.

   ```sh
   krabb plugin setup <id>
   ```

3. Start the daemon.

   ```sh
   krabb-daemon
   ```

4. Keep the daemon in the foreground until replies and acknowledgements work, then move it
   to the [background service](#background-service).

| For | Choose |
| --- | --- |
| Remote inference | A hosted provider: `openai`, `anthropic`, `gemini`, or `openrouter`. |
| A local model | `ollama`, or `local` for vLLM, llama.cpp, LM Studio, and other compatible servers. Local inference needs its own memory and CPU, described in [Resources](resources.md). |

[Providers](providers.md) covers credentials and default models.

### Status

`krabb status` lists each plugin as `needs setup`, `configured`, `missing program`,
`failed to start`, or `ready`, with the step to take next.
[Status And Health](commands.md#status-and-health) explains each state.

Configuration, conversations, credentials, and plugins live in `KRABB_HOME`.
[Storage](storage.md) lists every location.

## Install Options

[Installation](installation.md) uses the krabb.sh installer, which installs the newest stable
release. This section covers what it does, and the other ways to install.

### What The Installer Does

- Verifies the release checksum.
- Places `krabb` and `krabb-daemon` in `~/.local/bin`, or `%LOCALAPPDATA%\Krabb\bin` on
  Windows.
- On Windows, adds its folder to your user `PATH`. Elsewhere, it prints the line to add
  when the folder is missing from `PATH`.

| Installer | Installs |
| --- | --- |
| The one attached to a release | That release. |
| The one at krabb.sh | The newest stable release. |

| Variable | Effect |
| --- | --- |
| `KRABB_VERSION` | Pin another release, with or without the leading `v`. Only for the installer at krabb.sh. |
| `KRABB_PREFIX` | Choose another install location. |

> [!IMPORTANT]
> These variables must reach the installer: put them after the pipe, as in
> `curl … | KRABB_VERSION=0.1.0 sh`, or export them first.

Platforms without a complete row in [Compatibility](../COMPATIBILITY.md) are experimental.

### Pinned Installs

To pin what you install, as in CI, scripts, or a fleet of machines, name the release:

```sh
curl -fsSL https://krabb.sh/install.sh | KRABB_VERSION=0.1.4 sh
```

```powershell
$env:KRABB_VERSION = '0.1.4'; irm https://krabb.sh/install.ps1 | iex
```

> [!NOTE]
> Installers refuse to install over an existing Krabb, so [uninstall](#uninstall) it first,
> which keeps your home.

> [!TIP]
> Each release also has a copy of its installer, which installs that release only. Prefer the one at
> krabb.sh: it carries every fix, and it refuses a release that our release workflow did not build. A
> copy from the same place as its files cannot tell.

### Release Channels

Krabb follows one of four channels. `krabb version` shows it after the version and the
commit it was built from, such as `krabb 0.1.0-rc.9 (1a2b3c4) on unstable`.

| Channel | Follows | Install With |
| --- | --- | --- |
| stable | Stable releases only. | The default. |
| unstable | The newest release, release candidate or stable. | `KRABB_CHANNEL=unstable` |
| main | Builds of `main`, the current release line, on this machine. | `KRABB_CHANNEL=main` |
| next | Builds of `next`, the coming release, on this machine. | `KRABB_CHANNEL=next` |

- Updates only move forward on the channel Krabb follows, and official plugins follow it
  too.
- `krabb update --unstable` and `krabb update --stable` switch between the two published
  channels. The switch holds at once, and Krabb moves when that channel has something newer.
- A pinned release candidate, such as `KRABB_VERSION=0.2.0-rc.1`, installs on unstable.
- To run an older version, uninstall Krabb, which keeps your home, and install that version
  with `KRABB_VERSION`.

#### Main And Next

Main and next are for trying fixes and features before they are published: main
builds `main`, with the fixes for the current release, and next builds `next`, with the
coming release. On a machine without Krabb, set `KRABB_CHANNEL` to one of them:

```sh
curl -fsSL https://krabb.sh/install.sh |
  KRABB_CHANNEL=next sh
```

Set `KRABB_REF` to 7 to 40 hexadecimal digits of a commit to build that commit of the branch
instead of its newest one.

- The installer needs Git and the [Rust toolchain](https://rustup.rs).
- It clones the repository and builds `krabb` and `krabb-daemon` with the commit recorded.
  Krabb keeps the clone in its cache folder.
- Official plugins build from the same clone and commit, so they always match Krabb.
- `krabb update` fetches the branch and installs its newest commit when it builds on the
  installed one. After a rebase or a force push, the branch counts as diverged.
- Main and next never move to another channel, and the published channels never move to
  them. Uninstall Krabb and install it again from the channel you want, keeping your home.
- An installation from the retired edge channel on `main` or `next` becomes main or next.
- Main was called mainline until 0.2. An installation on mainline becomes main by itself, and
  `KRABB_CHANNEL=mainline` still installs main until 0.3.

To build from a fork or a private mirror, also set `KRABB_REPOSITORY` to its address: an
`https://`, `ssh://`, or `file://` URL, `user@host:path`, or a folder. It needs a `main` or
`next` branch, as the channel says:

```sh
curl -fsSL https://krabb.sh/install.sh |
  KRABB_CHANNEL=next KRABB_REPOSITORY=https://github.com/you/krabb sh
```

Updates and official plugins then come from that repository, at the same commit as Krabb,
and `krabb version` and `krabb status` name it after the channel. To go back to the official
repository, uninstall Krabb and install it again without `KRABB_REPOSITORY`, keeping your
home.

> [!WARNING]
> CI does not test main and next installations. They are a testing tool.

### Manual Download

Each release on [GitHub Releases](https://github.com/krabblab/krabb/releases) publishes:

- One archive per platform, named `krabb-v<version>-<target>`
- The same archives under their old name, `krabb-core-v<version>-<target>`, until 0.3
- `install.sh`, `install.ps1`, `uninstall.sh`, and `uninstall.ps1`
- `compose.yaml` and `krabb.container`, to run Krabb in a [container](containers.md)
- `krabb-v<version>-dependencies.cdx.json`, the [dependency inventory](#check-where-a-file-came-from)
- A `SHA256SUMS` file that covers them all

| Platform | Target | Archive |
| --- | --- | --- |
| Linux x86_64 | `x86_64-unknown-linux-gnu` | `.tar.gz` |
| Linux ARM64 | `aarch64-unknown-linux-gnu` | `.tar.gz` |
| macOS Intel | `x86_64-apple-darwin` | `.tar.gz` |
| macOS Apple silicon | `aarch64-apple-darwin` | `.tar.gz` |
| Windows x86_64 | `x86_64-pc-windows-msvc` | `.zip` |
| Windows ARM64 | `aarch64-pc-windows-msvc` | `.zip` |

Download and verify the archive, then put `krabb` and `krabb-daemon` on your `PATH`. Set
`version` and `target` for your platform.

On Linux or macOS:

```sh
version=0.1.0
target=x86_64-unknown-linux-gnu
archive="krabb-v$version-$target.tar.gz"
base="https://github.com/krabblab/krabb/releases/download/v$version"

curl -fsSLO "$base/$archive"
curl -fsSLO "$base/SHA256SUMS"
grep -F "$archive" SHA256SUMS | sha256sum -c -    # on macOS: shasum -a 256 -c -

rm -rf krabb && mkdir -p krabb ~/.local/bin
tar -xzf "$archive" -C krabb
find krabb -type f \( -name krabb -o -name krabb-daemon \) -exec install -m 0755 {} ~/.local/bin/ \;
```

On Windows, in PowerShell:

```powershell
$version = "0.1.0"
$target = "x86_64-pc-windows-msvc"
$archive = "krabb-v$version-$target.zip"
$base = "https://github.com/krabblab/krabb/releases/download/v$version"

Invoke-WebRequest -UseBasicParsing "$base/$archive" -OutFile $archive
Invoke-WebRequest -UseBasicParsing "$base/SHA256SUMS" -OutFile SHA256SUMS

$expected = ((Select-String -Path SHA256SUMS -SimpleMatch $archive).Line -split "\s+")[0]
$actual = (Get-FileHash $archive -Algorithm SHA256).Hash.ToLower()
if ($actual -ne $expected) { throw "Checksum verification failed for $archive." }

Expand-Archive -Force $archive -DestinationPath krabb
$bin = Join-Path $env:LOCALAPPDATA "Krabb\bin"
New-Item -ItemType Directory -Force $bin | Out-Null
Get-ChildItem krabb -Recurse -Include krabb.exe, krabb-daemon.exe, krabb-launcher.exe |
    Copy-Item -Destination $bin

$path = [Environment]::GetEnvironmentVariable("Path", "User")

if (($path -split ";") -notcontains $bin) {
    $entries = @($path, $bin) | Where-Object { $_ }
    [Environment]::SetEnvironmentVariable("Path", ($entries -join ";"), "User")
}
```

Then:

- **Linux and macOS:** if `~/.local/bin` is not on your `PATH`, add
  `export PATH="$HOME/.local/bin:$PATH"` to your shell profile.
- **Windows:** open a new terminal so the `PATH` change applies.

Run `krabb init`. The binaries end up where the install scripts put them, so `krabb update`
works the same way afterwards.

### Check Where A File Came From

A checksum shows that a file arrived whole. Provenance shows that Krabb's own release workflow
built it, and from which commit. Releases after 0.1 carry it for every file, signed by GitHub.

The installers at krabb.sh install only releases for which our site has checked this. The releases
of 0.1 are older than these proofs, so the site compares them with a fixed checksum. From 0.2 on,
`krabb update` checks it by itself, and installs nothing else. Neither needs an account.
When it refuses a release, it says why: there is no proof, the proof is wrong, or your clock is
behind.

Check a downloaded file with the [GitHub CLI](https://cli.github.com):

```sh
gh attestation verify krabb-v<version>-<target>.tar.gz --repo krabblab/krabb \
  --signer-workflow krabblab/krabb/.github/workflows/publish.yml
```

It fails when the file was changed, or was built anywhere else. The archive of an official
plugin published after 0.1 is checked the same way.

**The dependency inventory** lists every crate the `krabb` and `krabb-daemon` binaries are
built from, on every platform, with its version and license, in the
[CycloneDX](https://cyclonedx.org) format. Crates from crates.io carry their checksum. Give it to
a scanner to look for known problems.

- A crate marked `excluded` only helped to build them.
- It covers all platforms at once, so yours may not use every crate.

### Local Development

```sh
cargo build -p krabb-plugin-telegram --locked
cargo install --path krabb --locked
cargo install --path krabb-daemon --locked
krabb plugin install telegram --link
krabb doctor
```

- Build only the plugins you plan to use.
- After changing a linked plugin, rebuild its package and run
  `krabb plugin install <id> --link`. The host health-checks the staged executable and loads
  it into a running daemon, without a restart.
- `krabb plugin update` previews available changes, then asks before applying them in a
  terminal. Use `--yes` to skip the question.
- An update switches active plugins over between their requests, without restarting the
  daemon or pausing other conversations. Inactive plugins stay inactive.

[Development](../krabb-handbook/development.md) covers formatting, coverage, and CI.

## Uninstall

Remove Krabb with the uninstall script for your system.

| Removed by Default | Kept |
| --- | --- |
| The background service, the `krabb` and `krabb-daemon` binaries, downloaded updates, and on Windows the `PATH` entry. | `KRABB_HOME`, with your plugins, settings, credentials, conversations, and recovery points, so installing again picks up where you left off. |

```sh
curl -fsSL https://krabb.sh/uninstall.sh | sh
```

```powershell
irm https://krabb.sh/uninstall.ps1 | iex
```

Each release with attached installers also attaches its uninstallers, so you can run the one
from your release instead, such as
`https://github.com/krabblab/krabb/releases/download/v<version>/uninstall.sh` or
`uninstall.ps1`. The commands above use the scripts at krabb.sh, which carry every installer fix.

To remove a single plugin instead, run `krabb plugin uninstall <id> -y`, which also removes
its saved secrets and its sharing grants.

### Purge

To leave nothing of Krabb on the machine, purge it. It asks for confirmation first. Pass
`--yes`, or `-Yes` in PowerShell, to skip it in scripts.

```sh
curl -fsSL https://krabb.sh/uninstall.sh | sh -s -- --purge
```

```powershell
& ([scriptblock]::Create((irm https://krabb.sh/uninstall.ps1))) -Purge
```

| Purge Also Deletes | Purge Lists but Never Deletes |
| --- | --- |
| Every folder of the Krabb home, in the standard system folders [Storage](storage.md) lists or in `KRABB_HOME`. | Folders Krabb did not create, such as a project used as `KRABB_ROOT`. |
| The key Krabb saved in the OS keyring for its credentials. | A `KRABB_MEDIA` folder, and a Codex profile. |
| The files Krabb created at custom `KRABB_DB`, `KRABB_MEMORY`, `KRABB_CREDENTIALS`, and `KRABB_CREDENTIALS_KEY` paths. | A folder another `KRABB_*_DIR` variable moved the home to. |

### How The Scripts Work

- Both print what they removed and what they kept, and work even when the `krabb` binary no
  longer runs.
- They take the home and store paths from the installed service, so they clean up the
  installation that is really running.
- A service that runs another Krabb, such as a build installed elsewhere, is left alone, and
  so is a `KRABB_HOME` that does not look like a Krabb home.
- The admin rights `krabb init preset` granted, the sudo rule and the macOS admin helper or
  the Windows admin task with its folders, go when the script runs as root or as an
  administrator. Otherwise the script lists them with the exact command an administrator runs.

### What Uninstall Cannot Reach

| Access | What to Do |
| --- | --- |
| **Environment variables** | A secret you set yourself, such as `KRABB_TELEGRAM_TOKEN` in a shell profile, stays set. Remove it there. `krabb service install` also copies such variables into an encrypted `.credentials.json` next to the service definition: uninstalling a plugin removes its values from that copy, and `krabb service uninstall` deletes it. |
| **Keys at the provider** | Deleting a saved key does not disable it. Revoke or rotate it where it was issued, such as the provider's API key settings or Telegram's BotFather. |
| **Backups** | An earlier copy of `KRABB_HOME` still holds the credentials saved then. Delete such copies, or keep them as secret as the keys. Update recovery points under `updates/recovery` do not copy `credentials.json` or `credentials.key`. |
| **Shared names** | A secret that another installed plugin also declares stays saved until that plugin is uninstalled too. |
| **OS keyring** | Deleting `KRABB_HOME` by hand leaves the key that encrypts saved credentials in the OS keyring, and purging removes it. Secrets you stored in the keyring yourself under `it.airscript.krabb` stay: remove them with your keyring manager. |
| **Data outside the home** | Folders such as `KRABB_ROOT`, and logins other tools keep, such as Codex's own sign-in, stay until you delete them. |
