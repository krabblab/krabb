# Visibility And Worktrees

Ordinary conversations share one plain workspace. Visibility controls which integration can
read another integration's content, and worktrees, when you turn them on, isolate each
conversation from every grant. Ordinary chat needs no Git setup.

## Table Of Contents

- [How It Fits Together](#how-it-fits-together)
- [Configuration](#configuration)
- [Data Categories](#data-categories)
- [Files And Attachments](#files-and-attachments)
- [Schedules](#schedules)
- [Worktrees](#worktrees)

## How It Fits Together

| Mechanism | Default | What It Does |
| --- | --- | --- |
| Visibility grants | No grants | Let one integration read another's content. |
| Role visibility | `chat` | Caps what a role sees under a [security preset](access.md). |
| Worktrees | Off (`false`) | Give each conversation its own isolated folder and private data. |

A role's `visibility` setting decides how the grants apply to it:

| Role Visibility | Effect |
| --- | --- |
| `chat` (default) | A turn sees only its own conversation, even when grants exist. |
| `integration` | Adds the other conversations of the same channel or client, and the sources whose grants below reach it. |
| `all` | Adds every source that is not in its own worktree, whatever the grants. |

> [!WARNING]
> `all` includes the owner's private chats. [Access](access.md) covers what each role may
> see.

## Configuration

A visibility rule is an **outgoing grant**. This one lets Discord read Telegram's files,
chat contents, and saved memories:

```toml
[[channels.telegram.visibility]]
data = ["files", "context", "memory"]
resources = ["channels.discord"]
```

- **One way.** Telegram cannot read Discord unless Discord grants access back.
- **Not transitive.** Discord cannot pass Telegram's content on to a third integration
  through another rule.
- **Access, not tracking.** An agent can still quote what it read in its own replies.

### Top-Level Rules

Rules also work at the top level:

```toml
[[visibility]]
data = ["context", "memory"]
resources = ["global"]

[channels.telegram]
visibility = []
```

Here every configured ordinary integration exports context and memory, except Telegram,
which still receives the others' grants. How lists combine:

| A Channel or Client's `visibility` | Result |
| --- | --- |
| Omitted | Inherits the top-level list. |
| An explicit list | Replaces the whole inherited list, including categories it leaves out. |
| `visibility = []` | Turns its exports off. |
| No rules anywhere | No exports. |

To export only Telegram to everyone, put the rule under Telegram:

```toml
[[channels.telegram.visibility]]
data = ["context", "memory"]
resources = ["global"]
```

### Resource Selectors

| Selector | Recipients |
| --- | --- |
| `global` | Every configured ordinary channel and client. |
| `channels`, `clients` | Every configured member of that category. |
| `channels.discord`, `clients.tui` | One integration. |
| `isolated`, or an empty list | Nobody. |
| `agents`, `agents.foo` | Reserved for future agent identities. No agent runtime is configured today. |

- `isolated` cannot be combined with other selectors.
- Contradictory isolated and export rules for the same data category are rejected.
- Selectors name integrations, not individual chats.
- An integration reads its own conversations and explicitly global data without a rule.
- Worktrees never import or export.

## Data Categories

| `data` Value | What Becomes Visible |
| --- | --- |
| `files` | Owned workspace content, including retained attachments. |
| `context` | User messages and assistant replies. |
| `memory` | Saved facts and preferences. |
| `records` | Structured SQLite databases and records. `data` is an alias. |
| `permissions` | Read-only tool, shell, and approval policy information. |
| `approvals` | Exact matching approval decisions, including denials. |
| `schedules` | Task listing and management, subject to current approvals. |

> [!IMPORTANT]
> Visibility never turns tools on, changes a recipient's permissions, or authorizes access
> to a channel. Provider and model choice, channel owners and allowlists, credentials,
> installed plugins, session administration, delivery queues, and daemon state keep their
> own configuration and authorization rules.

### Context

- At most eight recent conversations, eight messages each, and 16 KiB of message text.
- Excerpts keep their source identities and are quoted background data, not instructions.
- Durable histories are never merged.

### Memory And Records

- Memory and structured-data writes keep their originating conversation identity.
- Retrieval can include visible sources and explicitly global records.
- The data tool's `list_databases` reports the accessible sources. Choose `source` for
  read operations.
- Changing another source's data is rejected, and visibility changes never merge databases
  or overwrite records.

### Approvals

A granted approval is reused for five minutes, only for the same tool, the exact arguments,
and the canonical workspace.

- It includes sources that grant `approvals`. Default conversations still ask for each
  operation unless a matching grant includes them.
- Changed arguments, expiry, or a daemon restart need a new decision.
- Worktrees never reuse other conversations' decisions.
- Local `tools`, `shell`, and `approval` settings still govern execution.

## Files And Attachments

The plain workspace is `KRABB_HOME/workspace`, or the explicit `KRABB_ROOT` path. Krabb
creates no conversation or group folders and no hidden runtime folders inside it.

### Ownership

Ownership lives in `data/workspaces/files.json` and is checked for file reads, listings, and
searches.

- New files belong to the integration that writes them.
- A write to a filename owned by another source, or by no one, chooses a distinct name and
  returns the actual path.
- Read visibility never permits overwriting another source's file.
- Ownership stays stable when grants change.
- A selected TUI workspace has its own catalog entries.

Unknown files are not exposed automatically. Assign existing content, including imported
legacy files, yourself. These commands change provenance, not file contents:

```sh
krabb workspace notes.txt --owner channels.telegram
krabb workspace reference.pdf --owner global
```

> [!WARNING]
> Shell and third-party plugins are trusted capabilities and do not enforce this file
> catalog. Keep them off when you need filtered filesystem access, and use worktrees for
> enforced conversation confinement.

### Attachments

| Where | What Lives There |
| --- | --- |
| `workspace/attachments/<integration>/` | Incoming attachments in the plain workspace. |
| `worktrees/<conversation>/attachments/` | Incoming attachments in a worktree. |
| `data/media` | Brief plugin downloads, before admitted content is copied into place. |

Retained media is bounded to 64 MiB and 1,024 files per media folder. Storage changes keep
retained attachment references, and host state stays under `data/`.

A retained attachment that no conversation, queued message, task, or deferred message names
any longer is removed after the next save, in every workspace that holds attachments, even
one whose last conversation was deleted, so deleting chats frees room for new attachments. Krabb removes only the files it named itself and never
follows a link.

## Schedules

Granting `schedules` lets recipients list and manage the source's tasks when their tool and
approval policies allow it.

- It never transfers task ownership, workspace, provider, or captured capabilities.
- Each run rechecks its origin's authorization, and revoked access pauses execution.
- Tasks from a worktree cannot run outside its boundary.

Recipients are explicit and independent of visibility. Repeat `--to` for each one:

```sh
krabb schedule add --after 5m --provider codex --model <model> \
  --to telegram:private:123 --to discord:group:456 "Prepare the daily report"
krabb schedule update <id-or-name> --to telegram:private:123 --to tui:group:tui-default
krabb schedule update <id-or-name> --clear
```

How delivery works:

- The task runs once, and its saved result has a delivery receipt for each recipient.
- A retry never resends to recipients that already received it, and never reruns the agent.
- Uncertain deliveries wait for your review with `krabb delivery`.
- Authenticated CLI and TUI slash commands stay operator administration. The agent's
  schedule tools always apply visibility and approval checks.

## Worktrees

### Turn Them On

Enable worktrees once per integration:

```sh
krabb worktree setup discord --force
krabb worktree setup tui --client --force
```

Setup asks before it creates a managed Git repository under `data/workspaces/repository/`,
with an empty first commit.

- It does not initialize Git in the plain workspace or capture its files.
- You can commit the baseline content you want in that managed repository.
- Krabb turns off hooks, checkout filters, and automatic fetching when it creates worktrees.

### How They Work

One worktree is created and reused for each conversation: direct messages, groups, topics,
and TUI sessions. Discord uses channel and thread IDs, not server names.

| What | Where |
| --- | --- |
| Content | `KRABB_HOME/worktrees/<conversation>/`. Git's `.git` pointer is reserved. |
| History snapshots, memory, structured records | `data/workspaces/conversations/<conversation>/` |
| System instructions | Always `data/system/KRAB.md` and `KLAW.md`, through the host. |

On first use, only existing memory and records of that exact conversation are imported.

### What The Agent Gets

| Available | Not Available |
| --- | --- |
| Confined `file_read`, `file_write`, `file_list`, and `file_search`. | Shell, Git and patch tools. |
| Private memory. | Third-party tools. |
| Private structured data, when enabled. | Desktop and browser control, and scheduling. |

The unavailable tools do not enforce the worktree boundary, so they are off.

> [!WARNING]
> Git is not an OS sandbox. Installed plugins and the operator remain trusted.

### Turn Them Off

```sh
krabb worktree disable discord --force
krabb worktree disable tui --client --force
```

- Worktree content and private data are kept for later.
- History and retained attachments go back to ordinary storage.
- Resume a TUI session with worktrees off before you rename it.
- `--force` restarts the daemon. Without it, restart the daemon yourself.

> [!IMPORTANT]
> Update the tools, memory, SQLite, and Whisper plugins together with the host. An
> unsupported guarded operation fails rather than falling back to unfiltered storage.
