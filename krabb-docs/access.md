# Access

Krabb decides who may do what with roles and presets. This guide is the one place that
explains them; the [configuration reference](configuration.md#roles-and-presets) lists
the keys.

## Table Of Contents

- [Roles](#roles)
- [Presets](#presets)
- [The Five Levers](#the-five-levers)
- [Precedence](#precedence)
- [Enforced And Advisory](#enforced-and-advisory)
- [Risky Settings](#risky-settings)
- [Examples](#examples)
- [Commands](#commands)

## Roles

Every turn runs with the role of the person who started it.

| Role | Who | Default preset |
| --- | --- | --- |
| `owner` | The local TUI and CLI, and the sender named by a channel's `owner` | `standard` |
| `admin` | Senders listed in a channel's `admin` | `standard` |
| `member` | Senders listed in `member`, and ACP, AG-UI, and A2A callers | `hardened` |
| `guest` | Everyone else a channel admits | `chat` |

A sender takes the highest role that names them, directly or through one of their
platform roles. Scheduled tasks and background work keep the role of whoever created
them, so a member cannot schedule work that later runs as the owner.

Without any `preset` or `roles` key, Krabb keeps its behavior from before presets: the
channel policy, `tools`, `shell`, and `approval` decide what runs, data is shared as
before, and the shell is not confined. Setting one preset or role turns everything in this
guide on.

## Presets

A preset decides, for each kind of tool call, whether it runs, asks first, or is denied.
`chat` offers no tools at all.

### `chat`

| Tool call | Verdict |
| --- | --- |
| Every tool | Deny |

### `hardened`

| Tool call | Verdict |
| --- | --- |
| Read files, search memory | Run |
| Fetch web pages | Run |
| Write files within the files level | Ask |
| Write files outside the files level | Ask |
| Read-only shell commands | Ask |
| Other shell commands, deletions | Ask |
| Send messages, schedule work | Ask |
| Install packages, admin commands, change settings | Ask |

### `standard`

| Tool call | Verdict |
| --- | --- |
| Read files, search memory | Run |
| Fetch web pages | Run |
| Write files within the files level | Run |
| Write files outside the files level | Ask |
| Read-only shell commands | Run |
| Other shell commands, deletions | Ask |
| Send messages, schedule work | Ask |
| Install packages, admin commands, change settings | Ask |

### `loose`

| Tool call | Verdict |
| --- | --- |
| Read files, search memory | Run |
| Fetch web pages | Run |
| Write files, inside or outside the files level | Run |
| Every shell command, deletions | Run |
| Send messages, schedule work | Run |
| Install packages, admin commands, change settings | Ask |

A shell command counts as read-only only when Krabb's classifier recognizes it as one.
Any command it cannot read, every `git` command, and tools Krabb does not know count as
other shell commands. Installing packages, admin commands, and settings always ask, under
every preset. Actions that run without asking are logged, and `/approvals` shows them.

## The Five Levers

A role is a preset plus four levers that refine it. Each lever has a default from the
role or preset, and a role setting changes it.

| Lever | Values | Default |
| --- | --- | --- |
| `preset` | `chat`, `hardened`, `standard`, `loose` | From the role, as above |
| `visibility` | `chat`, `integration`, `all` | `chat` for every role |
| `files` | `folder`, `workspace`, `home`, `system` | `hardened`: `folder`; `standard`: `workspace`; `loose`: `home` |
| `elevation` | `none`, `packages`, `services`, `full` | `none`, or `packages` under `loose` |
| rules | Always allow rules | None |

**`visibility`** decides where a turn's context, memory, records, file catalog, and
schedules come from. `chat` keeps them to the current conversation. `integration` adds
the other conversations of the same channel or client and the sources whose
[visibility grants](sharing.md) reach it. `all` adds every source that is not in its own
worktree.

**`files`** decides where the shell, Git, and patches run:

| Level | Reach |
| --- | --- |
| `folder` | A folder of the conversation's own: its worktree, or `.krabb/folders/<session>` in the workspace |
| `workspace` | The shared workspace |
| `home` | The workspace, and reading the user's home folder |
| `system` | The workspace, and reading the whole filesystem |

Commands write only in the conversation's folder or the workspace, and their `HOME` is a
private temporary folder. File tools stay in the conversation's folder or the workspace at
every level.

**`elevation`** caps admin commands: `packages` allows system package changes such as
`sudo apt install`, `services` also allows `sudo systemctl start`, `stop`, and `restart`,
and `full` allows any admin command. A command above the level does not run, and Krabb
replies with the exact command for the owner to run instead.

**Rules** come from **Always allow** on an approval prompt, or `krabb approval allow`. A
rule covers one tool and the exact command, or the exact file path (or every file below a
folder for a path ending in `/**`), in the conversation where it was saved. A rule never
answers for a higher role than the one that saved it, and a rule for an admin command
stops counting when the role loses that admin level.

## Precedence

When settings meet, the first of these that applies decides:

1. **Bypass.** `files = "system"` with `elevation = "full"` runs commands unconfined, and
   Krabb says so in the model's permission summary and in `krabb access list`.
2. **Secrets.** At every other level, Krabb's home apart from the workspace, its
   credentials and their key, Codex's sign-in, and `~/.ssh` and `~/.gnupg` stay out of
   reach.
3. **Admin commands always ask.** Within the role's `elevation`, an admin command asks
   unless an exact Always allow rule covers it, and above it the command never runs.
4. **The most specific setting.** A role setting in a channel or client wins over the
   global `[roles]`, which wins over the preset's defaults; `tools = false`,
   `shell = false`, and `approval = "off"` in a channel or client still narrow it.
5. **Visibility.** What the turn may read follows the role's `visibility`.

## Enforced And Advisory

`krabb access list` marks each role's file limit:

| Mark | Meaning |
| --- | --- |
| `enforced` | A container or the OS sandbox (Landlock on Linux, the macOS sandbox) holds the shell to the limit |
| `advisory` | No container or OS sandbox is available, so commands can open any file Krabb's user can |
| `unconfined` | The role has `system` files and `full` admin rights, so the shell runs without limits |

Visibility is always enforced by Krabb itself. Windows has no OS sandbox, so file limits
there are advisory unless a container is configured.

## Risky Settings

- **The host shell.** With no container or OS sandbox, any shell command can read and
  change any file Krabb's user can, whatever the files level says.
- **`files = "workspace"`** shares the whole workspace with the role, including other
  conversations' files and attachments, whatever its `visibility`.
- **`files = "home"`** lets commands read everything in the user's home except the hidden
  paths above, such as documents, browser profiles, and other apps' settings.
- **`files = "system"`** lets commands read the whole filesystem except the hidden paths.
- **`elevation = "packages"`** is close to full admin rights, because package scripts run
  as root.
- **`elevation = "full"`** lets an approved command do anything as root, and together
  with `files = "system"` it removes every limit, secrets included.
- **`visibility = "all"`** shows the role every conversation's memory and context that is
  not in its own worktree, the owner's private chats included.
- **A lenient guest.** Anyone a channel admits is a guest, so widening the guest role
  widens it for strangers too.

Giving a role more than its default with `krabb access set` or `/access` states the risk
in one line and asks once.

## Examples

### A Private Krabb

Only you use it, from the TUI and a Telegram chat with yourself.

```toml
preset = "standard"

[channels.telegram]
owner = "123456789"
```

You are the owner everywhere. Reads, writes in the workspace, and read-only commands run;
anything else asks.

### A Family Group

A Telegram group where relatives ask questions and some may use tools.

```toml
preset = "standard"

[channels.telegram]
owner = "123456789"
member = ["223344556", "334455667"]
```

Members get `hardened`: each conversation's shell runs in its own folder, every change
asks, and they see only their own conversation. Anyone else in the group is a guest and
only chats.

### A Public Discord Server

A server where anyone can talk to Krabb and a few moderators help.

```toml
preset = "standard"

[channels.discord]
owner = "111"
admin = ["moderators"]

[channels.discord.roles]
admin = "hardened"
```

Guests only chat. Moderators, through their platform role, use tools with every change
asking, and nobody but the owner reaches the workspace beyond their own folder.

### A Dedicated Machine With A Superuser Guest

A throwaway machine whose only purpose is to let anyone run anything.

```toml
preset = "loose"

[roles]
guest = { preset = "loose", files = "system", elevation = "full" }
```

Every guest can run any command as root, unconfined, after approval for admin commands.
Krabb's own home and credentials are within reach too. Use this only on a machine you are
ready to rebuild.

## Commands

- `krabb access list` shows each role's preset, admin level, visibility, and files level,
  marked enforced, advisory, or unconfined, globally and per channel and client.
- `krabb access set <place> <role> <preset>` saves a role, with `--elevation` for an admin
  level; restart the service to apply it. The owner can do the same from a chat with
  `/access <role> <preset>`.
- `krabb init preset` chooses a preset and offers the sudoers rule for the owner's admin
  level.
- `krabb approval list`, `approve`, `deny`, `allow`, `rules`, and `forget` answer approvals
  and manage Always allow rules without a chat.
- `krabb doctor` reports the shell placement, whether the sudoers rule is there, and a
  channel without an owner under a preset.
