# Storage

Krabb keeps five kinds of files, each in the folder your OS expects for it, so backups,
dotfile syncs, and cleanups treat each kind the right way.

## Table Of Contents

- [Folders](#folders)
- [System Install](#system-install)
- [Moving An Older Home](#moving-an-older-home)
- [Inside The Home](#inside-the-home)
- [Task And Session Records](#task-and-session-records)
- [Retention](#retention)
- [Custom Paths](#custom-paths)

## Folders

| Kind | Holds | Linux | MacOS | Windows |
| --- | --- | --- | --- | --- |
| config | `config.toml`, `plugins.lock` | `$XDG_CONFIG_HOME/krabb`, or `~/.config/krabb` | `~/Library/Application Support/Krabb` | `%APPDATA%\Krabb` |
| data | Sessions, memory, credentials, plugins, the workspace | `$XDG_DATA_HOME/krabb`, or `~/.local/share/krabb` | `~/Library/Application Support/Krabb` | `%LOCALAPPDATA%\Krabb` |
| state | `logs/` | `$XDG_STATE_HOME/krabb`, or `~/.local/state/krabb` | `~/Library/Logs/Krabb` | `%LOCALAPPDATA%\Krabb` |
| cache | Files Krabb can download again | `$XDG_CACHE_HOME/krabb`, or `~/.cache/krabb` | `~/Library/Caches/Krabb` | `%LOCALAPPDATA%\Krabb\cache` |
| runtime | The daemon's lock, address, and token | `run/` in state | `~/Library/Application Support/Krabb/run` | `%LOCALAPPDATA%\Krabb\run` |

### Which Folder Is Used

The first of these that is set decides each folder:

1. `KRABB_CONFIG_DIR`, `KRABB_DATA_DIR`, `KRABB_STATE_DIR`, `KRABB_CACHE_DIR`, or
   `KRABB_RUNTIME_DIR` moves that one kind.
2. `KRABB_HOME` keeps every kind in one folder, laid out as in
   [Inside The Home](#inside-the-home), for containers, tests, and portable installs.
3. A home from before this layout, in `~/.config/krabb`, stays in use as one folder until
   you move it with `krabb migrate`.
4. The OS standard folder in the table.

- `XDG_*` variables count only when they are absolute paths.
- The runtime folder ignores `XDG_RUNTIME_DIR` and `TMPDIR`, which a service and a shell
  often see differently, so every command finds the same daemon.
- `krabb doctor` and `krabb status` print each folder and what set it.
- Credentials stay in data, never beside `config.toml`, and their encryption key is kept in
  the OS keyring when one is available.
- The service gets the same folders, since `krabb service install` writes them into its
  definition. On Windows, that definition is kept in `%APPDATA%\Krabb`, not in the profile
  folder.

## System Install

`sudo krabb service install --system` installs Krabb for a whole machine: a service run by
its own account, `krabb` (`_krabb` on macOS), with the system folders.

| Kind | Linux | MacOS | Windows |
| --- | --- | --- | --- |
| config | `/etc/krabb` | `/Library/Application Support/Krabb` | `%ProgramData%\Krabb` |
| data | `/var/lib/krabb` | `/Library/Application Support/Krabb` | `%ProgramData%\Krabb` |
| state | `/var/log/krabb` | `/Library/Logs/Krabb` | `%ProgramData%\Krabb` |
| cache | `/var/cache/krabb` | `/Library/Caches/Krabb` | `%ProgramData%\Krabb\cache` |
| runtime | `/run/krabb` | `/Library/Application Support/Krabb/run` | `%ProgramData%\Krabb\run` |

### Linux And macOS

1. Install Krabb for everyone first, such as with `KRABB_PREFIX=/usr/local` for the
   installer, since the service account cannot enter a person's home.
2. Run `sudo krabb service install --system`. It creates the account when it is missing and
   gives it the folders, which only it can open.
3. Save secrets with `sudo krabb <id> setup`, which runs as the account, not in the
   environment of the install.

| Platform | Service |
| --- | --- |
| Linux | A unit in `/etc/systemd/system`, run with `ProtectSystem=strict`, logging to the journal. |
| macOS | A LaunchDaemon in `/Library/LaunchDaemons`. What the daemon prints before its logs start, such as an early crash, goes to `/Library/Logs/Krabb Service/daemon.log`, which only root can change. |

The service keeps its credential key in a file only the account can read, since a system
keyring needs a person to unlock it.

#### Administrator Commands

- An administrator's `sudo krabb` commands use the system home whenever one is installed,
  and run as the service account, so every file they write stays the service's.
- Installing the service and updating Krabb keep the administrator's rights.
- When they start the service, they first give the folders they created in the system
  folders to the account.
- On Linux, which stops users from linking in files they do not own, they also give the
  account their new files, where the file system records when files were made. Links and
  anything older keep their owner, and Krabb says how many files it left as they are.
- `KRABB_<KIND>_DIR` and `KRABB_HOME` still move each folder, and `krabb doctor` reports
  `Mode: system service`.
- `krabb service uninstall` removes the service and keeps every folder.

#### Updates

Updates keep their staged release, recovery point, and intent in a folder only root can
change, so root never runs or restores a file the service account could have swapped:

| Platform | Update Folder |
| --- | --- |
| Linux | `/var/lib/krabb-updates` |
| macOS | `/Library/Application Support/Krabb Updates` |

- Until the first update moves it there, the data folder may hold a recovery point from an
  older release. Root does not restore that one; reinstall the version you want instead.
- Run `sudo krabb status` to see that folder's recovery point.
- After installing a release from before 0.1.0-rc.9 by hand, remove that folder.

### Windows

1. Install Krabb for everyone, with `$env:KRABB_PREFIX = "C:\Program Files\Krabb"` for
   `install.ps1`, since a person could change a program in their profile.
2. Run `krabb service install --system` in an administrator terminal.

- The service runs as `NT SERVICE\Krabb`, and its folders give only SYSTEM,
  Administrators, and that account any access. The install refuses a folder another account
  made.
- Commands from an administrator terminal use the system home whenever one is installed.
  They run with the administrator's rights, and what they write takes the folders'
  permissions, so the service reads it.
- They never start a plugin, since the service account can change it. An update or install
  leaves each plugin's start check to the service, and a command that would start one, such
  as `krabb tui`, stops with a note.
- An update also gives back the files it moved in.
- Update state stays in `%ProgramData%\krabb-updates`, which only administrators can change.

## Moving An Older Home

Homes from before 0.1.0-rc.7 kept every kind in `~/.config/krabb`. Moving one into the
folders above is a required step of the update to this layout.

| How It Moves | If the Move Fails |
| --- | --- |
| `krabb update` moves it while the daemon is stopped. | The update fails, and the previous version comes back with its home. |
| A Krabb installed over an older home without `krabb update` moves it at its first command other than `krabb service` and `krabb version`. | That command stops. |
| `krabb migrate` moves it by hand. | The same. |

### The Steps

1. Krabb copies everything except locks and caches into a staging folder beside the new data
   folder, and checks the copy byte for byte. Paths Krabb saved inside the home, such as
   each session's worktree, are rewritten, and Git is pointed at the moved worktrees.
2. One rename makes the copy the home. A `moved.json` marker in the old folder names where it
   went, so a `KRABB_HOME` that still names the old folder finds the new ones.
3. The service is installed again for the new folders, and started.

### After The Move

- An interrupted move leaves the old home in use, and the next try starts over.
- The old folder stays until `krabb migrate --finish` deletes it. On Linux, its
  `config.toml` and `plugins.lock` stay, since that folder is the config folder.
- `krabb update --rollback` to a version from before the move asks first, then moves the home
  back, and keeps changes made since the move in a `<data>.undone` folder.
- A different `config.toml` already in the config folder is kept as `config.toml.replaced`.
- On Windows, a link inside the home stops the move, since it cannot be copied as a link
  there.
- An update moves a home in the old default folder even when `KRABB_HOME` names it, as every
  service from before 0.1.0-rc.7 does. A home anywhere else stays in its one folder.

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
  logs/                          # daily diagnostics, debug/, schedules/, crashes/
  workspace/                     # ordinary user/agent content and attachments/
  worktrees/<session>/           # private content, attachments/, Git .git pointer
```

- Workspace folders hold content. Persistent agent state belongs under `data`.
- Worktree-private state is host-managed, and conversation file tools cannot reach it.
- The central session catalog keeps routing and private-record references.
- Krabb creates no unused agent folders and no shared or global content folders.

### The Timing Cache

`data/inference.json` is a bounded, advisory timing cache.

| Limit | Value |
| --- | --- |
| Profiles | Up to 64 opaque profile identities. |
| Observations | 32 per profile. |
| Size | At most 1 MiB. |

- Atomic private writes keep an earlier valid cache when a write fails.
- Missing or invalid timing history falls back to conservative priors. Deleting it does not
  reset task state or grant resource authority.
- Cache format 2 adds attempt outcomes. Format 1 success observations migrate on load, and
  format 2 is written on the next observation.
- Incomplete attempts keep unknown usage and a capped elapsed time.
- Writes are coalesced, so a crash may lose recent observations.

> [!NOTE]
> This cache is not a durable spending record, and it can neither replace nor reset the
> task records below.

## Task And Session Records

### Sessions And Deliveries

- Sessions and deliveries share one atomic catalog, so a crash cannot publish a reply
  without its transcript or cursor.
- Unchanged immutable records are reused only after verification.
- Full schedule results are limited to 256 KiB. Each has a frozen destination plan and a
  separate receipt per target.
- A result is saved before its deliveries are published together in the catalog, and a
  delivery failure never causes another model run.

### Task Execution Accounts

Since catalog version 8, each saved task has a constant-size execution account: its
captured ceiling, confirmed use, unresolved exposure, sequence, and pending reservation.

- Up to 32 scoped administrative grant receipts are kept per task.
- A pending reservation protects its task from retention, even after a terminal state.
- The reservation is saved before generation starts, and the settlement is saved before a
  completed inference result is accepted.
- A restart keeps unresolved reservations, without billing offline wall time as observed
  work.
- Old catalogs migrate with earlier usage marked unknown. Missing accounts in current
  catalogs fail closed, version 8 records read by a newer daemon included.
- Older daemons reject newer catalog versions rather than silently discarding balances.

### The Task Catalog

Catalog version 16 stores foreground and background tasks with:

- Checkpoints, captured endpoint identities and permissions, recovery phases, and pending
  notifications.
- Each saved task's pending approval: the exact proposed tool call, its bounded description,
  and the recorded decision.
- Operation admission intent, opaque handles, receipts, and monitoring backoff.
- Typed retry reasons and earliest retry times, which survive controls and restarts.

Minimal and extended background execution share this catalog and its private journals. The
runner adds no other task database.

#### Versions

- Versions 1 through 15 stay readable. New tasks are saved as `task-<digits>`.
- Older writers reject version 16 rather than discard task state.
- Upgrading a legacy pending retry without a known reason blocks it for review, keeping its
  input, checkpoint, and prior use.

#### Journals

- Foreground task admission saves the task and its private context together.
- A foreground journal keeps only its own turn messages and prompts, plus a reference to the
  last conversation message it covers. It reads the conversation up to that point instead
  of copying it.
- Loading an older catalog converts saved copies whose messages are still in their
  conversation.
- The catalog references immutable task journals under `data/tasks/`.

#### Commits And Recovery

- A checkpoint and its tool receipt commit together.
- Client messages and channel outbox entries commit with their notification receipt, so
  delivery recovery does not re-run the goal.
- Commands carry expected revisions and durable receipts. Bounded receipt retention still
  rejects stale commands after old receipts expire.
- Worker generations fence checkpoint, tool, draft, and compaction writes after a stop or a
  later run.
- Operation handles are inspected after a restart, without starting the external work again.
  A lost start receipt blocks the task for review.

#### Pauses And Controls

- Manual pauses stay paused after a restart.
- Legacy paused blockers migrate to the explicit blocked state.
- Control receipts appear in the conversation transcript and are left out of the model's
  working context.

#### Capacity

- At most 64 task records are kept.
- Capacity reclaims terminal records whose notifications are published, and protects active
  and paused work.
- When no such record is left, a new task takes the place of the oldest blocked reply that
  nothing waits on, from the conversation holding the most of them, so a provider outage never
  keeps other conversations from starting. That reply can no longer be resumed, and its
  receipt says cancelled. Blocked background tasks, and replies waiting on an approval, are
  kept.
- Cancelled tasks with outstanding operations, and tasks with uncertain effects, stay
  protected from eviction.

> [!IMPORTANT]
> When you back up a stopped runtime, include `data/tasks/` and `data/sessions/` together,
> with any referenced workspace and attachment data. Keep the catalog and the private task
> journals together.

### Request Receipts

Accepted foreground and queued client requests keep the source user-message ID.

- `task.receipt` reads the matching task and its verified result, without another model call
  or a journal rewrite.
- A full receipt lasts as long as its task record.
- When retention removes a finished task, the catalog keeps its request identity, task ID,
  and final state in a ledger of the most recent 256 retired requests. Lookups then report
  an expired receipt, and the same request cannot be admitted again.
- Protected task work, pending notifications, uncertain effects, and unresolved inference
  accounts also prevent their conversation from being deleted.
- Temporary one-shot cleanup keeps such conversations available for later delivery and
  control.

### Pinned Input

Newly accepted foreground and queued requests keep a fingerprint of their normalized sender
and content, plus the original user message in the private task journal.

- Trimming conversation history does not remove that input or reclaim its referenced
  attachments.
- Background continuation gets the original requirements alongside its checkpoint and
  operation receipts. A clipped goal preview is not the complete request.
- When the text exceeds 16 KiB, each step gets the first 8 KiB and a note of the remaining
  length, plus a read-only `task_read` tool that returns exact 16 KiB pages of the saved
  original, so a large request is not re-sent whole.
- The fingerprint describes normalized input metadata. It does not separately verify
  attachment file bytes.

#### Replays And Conflicts

- Reusing a kept request ID with different content is rejected, even after ordinary history
  is trimmed.
- Missing or changed pinned input blocks continuation.
- An exact fingerprint-matching replay can repair an existing private journal, but does not
  resume the task or grant more inference allowance.
- A lost journal is not recreated from a replay, because its effect history may be missing
  too.
- Older catalogs keep unknown fingerprints rather than inventing evidence of accepted content.
- Conflicting legacy tasks stay saved and fenced for review, and existing external
  operations can still be reconciled.

> [!NOTE]
> Receipt expiry and explicit conflict resolution remain limitations of the bounded task
> catalog.

### Deferred Resume

A one-off deferred resume stores, in the same catalog and with no scheduler record, an
absolute instant, its interpreted timezone, and up to 32 durable receipts per task.

- A restart keeps the saved pause and releases due work once.
- Offline time does not refill the task's captured inference allowance.
- A manual pause or resume, or a cancellation, clears the active timer, and uncertain
  effects clear it for review.
- Older catalogs have no deferred timer.

Keep these records with the task journals when you back up.

## Retention

| What | Limit |
| --- | --- |
| Completed, acknowledged schedule runs | Expire after 30 days when new runs are published, with at most 1,000 tracked runs. |
| Diagnostic schedule history | Holds excerpts, rotates per file at 256 KiB, and follows the diagnostics folder limits, so a schedule's file goes after 30 days without a run. |
| Each diagnostics folder | 64 MiB, 1,000 files, and 30 days. `limits.log_mebibytes` and `limits.log_days` change them. |
| Disposable cache files | 256 MiB, 1,000 files, and 30 days. |

- Diagnostics and cache limits apply at daemon startup and every hour after.
- Cleanup keeps subfolders, links, and transaction files.
- Unfinished or unacknowledged deliveries are protected. When storage is full, Krabb applies
  backpressure rather than deleting them.
- At most 100 conversations are kept. After that, messages of new chats wait until you delete
  a conversation with `krabb session delete`, and known chats keep getting answers. Up to 100
  messages wait for each channel, and later ones from new chats are dropped with a warning in
  the log.
- Pending input is durable data, so `data/media` is not the disposable `cache/`.
  Conversation media has its own [bounded retention](sharing.md#files-and-attachments).

Krabb never automatically deletes user workspace files, credentials, or plugins.

## Custom Paths

`KRABB_ROOT`, `KRABB_DB`, `KRABB_MEMORY`, and `KRABB_MEDIA` remain explicit path overrides.

- Run migration as the daemon's OS user, with the same environment. A service's configured
  environment is independent of the interactive shell.
- If an override must keep a legacy path, exclude that category from migration.
- Existing common workspace files have no reliable conversation owner, and stay untouched.
  Assign visibility yourself with `krabb workspace <path> --owner <integration-or-global>`.

[Home Migrations](../krabb-handbook/migrations.md) covers schema versions, the migration
journal, and recovery.
