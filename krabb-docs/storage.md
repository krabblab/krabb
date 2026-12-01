# Storage

Krabb keeps five kinds of files, each in the folder your OS expects for it, so backups,
dotfile syncs, and cleanups treat each kind the right way.

## Folders

| Kind | Holds | Linux | macOS | Windows |
| --- | --- | --- | --- | --- |
| config | `config.toml`, `plugins.lock` | `$XDG_CONFIG_HOME/krabb`, or `~/.config/krabb` | `~/Library/Application Support/Krabb` | `%APPDATA%\Krabb` |
| data | Sessions, memory, credentials, plugins, the workspace | `$XDG_DATA_HOME/krabb`, or `~/.local/share/krabb` | `~/Library/Application Support/Krabb` | `%LOCALAPPDATA%\Krabb` |
| state | `logs/` | `$XDG_STATE_HOME/krabb`, or `~/.local/state/krabb` | `~/Library/Logs/Krabb` | `%LOCALAPPDATA%\Krabb` |
| cache | Files Krabb can download again | `$XDG_CACHE_HOME/krabb`, or `~/.cache/krabb` | `~/Library/Caches/Krabb` | `%LOCALAPPDATA%\Krabb\cache` |
| runtime | The daemon's lock, address, and token | `run/` in state | `~/Library/Application Support/Krabb/run` | `%LOCALAPPDATA%\Krabb\run` |

The first of these that is set decides each folder:

1. `KRABB_CONFIG_DIR`, `KRABB_DATA_DIR`, `KRABB_STATE_DIR`, `KRABB_CACHE_DIR`, or
   `KRABB_RUNTIME_DIR` moves that one kind.
2. `KRABB_HOME` keeps every kind in one folder, laid out as below, for containers, tests,
   and portable installs.
3. A home from before this layout, in `~/.config/krabb`, stays in use as one folder until
   you move it with `krabb migrate`.
4. The OS standard folder in the table. `XDG_*` variables count only when they are
   absolute paths. The runtime folder ignores `XDG_RUNTIME_DIR` and `TMPDIR`, which a
   service and a shell often see differently, so every command finds the same daemon.

`krabb doctor` and `krabb status` print each folder and what set it. Credentials stay in
data, never beside `config.toml`, and their encryption key is kept in the OS keyring when
one is available. The service gets the same folders, since `krabb service install` writes
them into its definition. On Windows that definition is kept in `%APPDATA%\Krabb`, not in
the profile folder.

## System Install

`sudo krabb service install --system` installs Krabb for a whole machine: a service run by
its own account, `krabb` (`_krabb` on macOS), with the system folders:

| Kind | Linux | macOS | Windows |
| --- | --- | --- | --- |
| config | `/etc/krabb` | `/Library/Application Support/Krabb` | `%ProgramData%\Krabb` |
| data | `/var/lib/krabb` | `/Library/Application Support/Krabb` | `%ProgramData%\Krabb` |
| state | `/var/log/krabb` | `/Library/Logs/Krabb` | `%ProgramData%\Krabb` |
| cache | `/var/cache/krabb` | `/Library/Caches/Krabb` | `%ProgramData%\Krabb\cache` |
| runtime | `/run/krabb` | `/Library/Application Support/Krabb/run` | `%ProgramData%\Krabb\run` |

Install Krabb for everyone first, such as with `KRABB_PREFIX=/usr/local` for the
installer, since the service account cannot enter a person's home. The install creates the
account when it is missing and gives it the folders, which only it can open. On Linux the
unit lives in `/etc/systemd/system`, runs with `ProtectSystem=strict`, and logs to the
journal; on macOS it is a LaunchDaemon in `/Library/LaunchDaemons`. The service keeps its
credential key in a file only the account can read, since a system keyring needs a person
to unlock it; save secrets with `sudo krabb <id> setup`, which runs as the account, rather
than in the environment of the install.

An administrator's `sudo krabb` commands use the system home whenever one is installed, and
run as the service account, so every file they write stays the service's; installing the
service and updating Krabb keep the administrator's rights. When they start the service,
they first give the folders they created in the system folders to the account, and on Linux,
which stops users from linking in files they do not own, their new files too where the file
system records when files were made; links and anything older keep their owner, and Krabb
says how many files it left as they are. `KRABB_<KIND>_DIR` and `KRABB_HOME` still move each
folder, and `krabb doctor` reports `Mode: system service`. Updates keep their staged
release, recovery point, and intent in a folder only root can change,
`/var/lib/krabb-updates` on Linux and `/Library/Application Support/Krabb Updates` on macOS,
so root never runs or restores a file the service account could have swapped; the first
update a release from before 0.1.0-rc.9 started still uses the data folder, and the
protection starts with the next one. Run `sudo krabb status` to see that folder's recovery
point. After installing a release from before 0.1.0-rc.9 by hand, remove that folder.
`krabb service uninstall` removes the service and keeps every folder.

On Windows, run `krabb service install --system` in an administrator terminal, after
installing Krabb for everyone with `$env:KRABB_PREFIX = "C:\Program Files\Krabb"` for
`install.ps1`, since a person could change a program in their profile. The service runs as
`NT SERVICE\Krabb`, and its folders give only SYSTEM, Administrators, and that account any
access; the install refuses a folder another account made. Commands from an administrator
terminal use the system home whenever one is installed. They run with the administrator's
rights, and what they write takes the folders' permissions, so the service reads it; an
update also gives back the files it moved in. Its update state stays in
`%ProgramData%\krabb-updates`, which only administrators can change.

## Moving An Older Home

Homes from before 0.1.0-rc.7 kept every kind in `~/.config/krabb`. Moving one into the
folders above is a required step of the update to this layout: `krabb update` moves it
while the daemon is stopped, and if the move fails the update fails and the previous
version comes back with its home. A Krabb installed over an older home without `krabb
update` moves it at its first command other than `krabb service` and `krabb version`, and
that command stops if the move fails; `krabb migrate` does the same by hand.

1. It copies everything except locks and caches into a staging folder beside the new data
   folder, and checks the copy byte for byte. Paths that Krabb saved inside the home, such
   as each session's worktree, are rewritten, and Git is pointed at the moved worktrees.
2. One rename makes the copy the home, and a `moved.json` marker in the old folder names
   where it went, so a `KRABB_HOME` that still names the old folder finds the new ones.
3. The service is installed again for the new folders and started.

An interrupted move leaves the old home in use, and the next try starts over. The old
folder stays until `krabb migrate --finish` deletes it; on Linux its `config.toml` and
`plugins.lock` stay, since that folder is the config folder. `krabb update --rollback`
to a version from before the move asks, then moves the home back first and keeps changes
made since the move in a `<data>.undone` folder. A different `config.toml` already in
the config folder is kept as `config.toml.replaced`. On Windows a link inside the home
stops the move, since it cannot be copied as a link there. An update moves a home in the
old default folder even when `KRABB_HOME` names it, as every service from before
0.1.0-rc.7 does; a home anywhere else stays in its one folder.

## Inside The Home

With `KRABB_HOME`, or in a home from before this layout, every kind sits in one folder:

```text
KRABB_HOME/
  config.toml
  schema.json                     # home schema version, separate from the app version
  plugins.lock
  credentials.json
  credentials.key                 # fallback when no OS keyring is available
  plugins/<plugin>/               # installed code and manifests
  data/
    inference.json                # bounded advisory timing cache, no prompts
    sessions/index.json           # atomic catalog, cursors, deliveries, run receipts
    sessions/records/             # immutable conversation snapshots
    sessions/state/deliveries/    # immutable delivery records
    tasks/<task-id>/records/      # private task context and public drafts
    schedules/schedules.json     # scheduler-owned task state
    schedules/runs/<job>/<run>/result.json
    memories/                    # default memory index and records
    plugins/<plugin>/            # cursors, inboxes, SQLite, local TUI state
    media/                       # downloaded media, including pending input
    system/                      # host-loaded KRAB.md and KLAW.md, plus hatch backups
    workspaces/
      files.json                 # plain workspace file provenance
      repository/                # managed Git baseline and metadata
      conversations/<session>/   # private history, memory, structured records
  run/                           # daemon.lock, ipc.token, ipc.port
  cache/                         # disposable files only
  logs/                          # daily diagnostics, debug/, schedules/
  workspace/                     # ordinary user/agent content and attachments/
  worktrees/<session>/           # private content, attachments/, Git .git pointer
```

`data/inference.json` stores up to 64 opaque profile identities with 32 timing
observations each, capped at 1 MiB. Atomic private writes preserve an earlier valid
cache on failure. Missing or invalid timing history falls back to conservative
priors; deleting it does not reset task state or grant resource authority.
Cache format 2 adds attempt outcomes; format 1 success observations migrate on
load, with format 2 written on the next observation. Incomplete attempts retain
unknown usage and capped elapsed time. Writes are coalesced; a crash may lose
recent timing observations. This cache does not provide durable spending receipts.

Workspace directories contain content; persistent agent state belongs under data.
Worktree-private state is host-managed and inaccessible to conversation file tools.
The central session catalog retains routing and private-record references. No unused
agent directories or shared/global content directories are created.

Since catalog version 8, each saved task has a constant-size execution account:
its captured ceiling, confirmed use, unresolved exposure, sequence, and pending
reservation. Up to 32 scoped administrative grant receipts are retained per task.
Pending reservations protect their task from retention even after a terminal state.
Reservation persistence precedes generation dispatch. Settlement is
saved before accepting a completed inference result. Restart retains unresolved
reservations without billing offline wall time as observed work. Old catalogs
migrate with earlier usage marked unknown; missing accounts in current catalogs
fail closed, including version 8 records read by a newer daemon. Older daemons
reject newer catalog versions rather than silently discarding balances.
Keep the catalog and private task journals together when backing up task state.
The disposable timing cache cannot replace or reset these records.

Sessions and deliveries stay in the same atomic catalog so a crash cannot publish
a reply without its transcript or cursor. Unchanged immutable records are reused
only after verification. Full schedule results are limited to 256 KiB; each result
has a frozen destination plan and a separate receipt per target. A result is saved
before its deliveries are published together in the catalog. Delivery failure does
not cause another model execution.

Catalog version 16 stores foreground and background tasks, checkpoints, captured endpoint identities
and permissions, recovery phases, and pending notifications. It also keeps each saved task's pending
approval: the exact proposed tool call, its bounded description, and the recorded decision. It also
retains operation admission intent, opaque handles, receipts, and monitoring backoff. Minimal and
extended background execution share this catalog and its private journals; runner does not introduce
another task database. Typed retry reasons and earliest retry times survive controls and restart.
Upgrading a legacy pending retry without a known reason blocks for review, preserving its input,
checkpoint, and prior use. Versions 1 through 15 remain readable; new tasks are saved as
`task-<digits>`, and older writers reject version 16 rather than discard task state. Foreground task
admission saves the task and its private context together. A foreground journal keeps only its own
turn messages and prompts plus a reference to the last conversation message it covers; it reads the
conversation up to that point instead of copying it. Loading an older catalog converts saved copies
whose messages are still in their conversation. The catalog references immutable task journals under
`data/tasks/`. When backing up a stopped runtime, include that directory and `data/sessions/`
together, along with any referenced workspace and attachment data. A checkpoint and its tool receipt
commit together. Client messages and channel outbox entries commit with their notification receipt,
so delivery recovery does not re-execute the goal. At most 64 task records are retained; capacity
reclaims terminal records whose notifications are published and protects active, paused, and blocked
work. Commands carry expected revisions and durable receipts; bounded receipt retention still
rejects stale commands after old receipts expire. Manual pauses remain paused after restart. Legacy
paused blockers migrate to the explicit blocked state. Worker generations fence checkpoint, tool,
draft, and compaction writes after a stop or a later execution. Control receipts appear in the
conversation transcript and are omitted from the model's working context. Operation handles are
inspected after restart without starting the external work again. A lost start receipt blocks the
task for review. Cancelled tasks with outstanding operations and tasks with uncertain effects remain
protected from eviction.

Accepted foreground and queued client requests retain the source user-message ID. `task.receipt`
reads the matching task and verified result without another model call or a journal rewrite. Full
receipts last as long as the task record remains. When retention removes a finished task, the
catalog keeps its request identity, task ID, and final state in a ledger of the most recent 256
retired requests, so lookups report an expired receipt and the same request cannot be admitted
again. Protected task work, pending notifications, uncertain effects, and unresolved inference
accounts also prevent deletion of their conversation. Temporary one-shot cleanup keeps such
conversations available for later delivery and control.

Newly accepted foreground and queued requests retain a fingerprint of their normalized sender and
content, plus the original user message in the private task journal. Trimming conversation history
does not remove that input or reclaim its referenced attachments. Background continuation receives
the original requirements alongside its checkpoint and operation receipts; a clipped goal preview is
not the complete request. When its text exceeds 16 KiB, each step receives the first 8 KiB and a
note of the remaining length, plus a read-only `task_read` tool that returns exact 16 KiB pages of the
saved original, so a large request is not re-sent whole. The fingerprint describes normalized input
metadata, not a separate verification of attachment file bytes.

Reusing a retained request ID with different content is rejected even after the
ordinary history is trimmed. Missing or changed pinned input blocks continuation;
an exact fingerprint-matching replay can repair an existing private journal but
does not resume the task or grant more inference allowance. A lost journal is not
recreated from a replay because its effect history may be missing too. Older
catalogs retain unknown fingerprints rather than inventing evidence of accepted
content. Conflicting legacy tasks remain saved and fenced for review; existing
external operations can still be reconciled. Receipt expiry and explicit conflict
resolution remain limitations of the bounded task catalog.

One-off deferred resume stores an absolute instant, interpreted timezone, and up
to 32 durable receipts per task in the same catalog. It uses no scheduler record.
Restart preserves the saved pause and releases due work once; offline time does
not replenish its captured inference allowance. Manual pause/resume or cancellation
clears the active timer, and uncertain effects clear it for review. Older catalogs
have no deferred timer. Keep these records with task journals when backing up.

## Retention

Completed, acknowledged schedule runs expire after 30 days when new runs are
published, with at most 1,000 tracked runs. Unfinished or unacknowledged deliveries
are protected; full storage applies backpressure rather than deleting them.
Diagnostic schedule history contains excerpts and rotates per file at 256 KiB.
At daemon startup and hourly thereafter, each diagnostics directory is limited to 64 MiB, 1,000 files,
and 30 days; disposable cache files are limited to 256 MiB, 1,000 files, and 30 days.
Cleanup preserves subdirectories, links, and transaction files.

Pending input is durable data, so `data/media` is not the disposable `cache/`.
Conversation media has its own [bounded retention](sharing.md#files-and-attachments).
Krabb does not automatically delete user workspace files, credentials, or plugins.

## Custom Paths

`KRABB_ROOT`, `KRABB_DB`, `KRABB_MEMORY`, and `KRABB_MEDIA` remain explicit path
overrides. Run migration as the daemon's OS user with the same environment. A service's
configured environment is independent of the interactive shell. If an override
must keep a legacy path, exclude that category from migration. Existing common
workspace files have no reliable conversation owner and remain untouched. Assign
visibility explicitly with `krabb workspace <path> --owner <integration-or-global>`.

See [Home Migrations](../krabb-handbook/migrations.md) for schema versions, the migration
journal, and recovery.
