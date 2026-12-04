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
| `owner` | The local TUI and CLI, and the sender whose ID is a channel's `owner` | `standard` |
| `admin` | Senders listed in a channel's `admin` | `standard` |
| `member` | Senders listed in `member`, and ACP, AG-UI, and A2A callers | `hardened` |
| `guest` | Everyone in a channel that names no owner, admin, or member | `restricted` |

`admin` and `member` list sender IDs or platform role IDs, such as a Discord role's ID;
`owner` is one sender ID. A sender takes the highest role that names them. A channel that
names anyone admits only the people it names, so guests exist only where a channel names
nobody, and `krabb doctor` warns about such a channel. Group chats are admitted only when
their ID is in the channel's `allow` list. Scheduled tasks and background work keep the
role of whoever created them, so a member cannot schedule work that later runs as the
owner.

Without any `preset` or `roles` key, Krabb keeps its behavior from before presets: the
channel policy, `tools`, `shell`, and `approval` decide what runs, data is shared as
before, and the shell is not confined. Setting one preset or role turns everything in this
guide on.

## Presets

A preset decides, for each kind of tool call, whether it runs, asks first, or is denied.
`restricted` offers no tools at all, and `unrestricted` runs everything.

### `restricted`

| Tool call | Verdict |
| --- | --- |
| Every tool | Deny |

### `hardened`

| Tool call | Verdict |
| --- | --- |
| Read files, search memory | Run |
| Fetch web pages | Run |
| Write files | Ask |
| Read-only shell commands | Ask |
| Other shell commands, deletions | Ask |
| Send messages, schedule work | Ask |
| Install packages, admin commands, change settings | Ask |

### `standard`

| Tool call | Verdict |
| --- | --- |
| Read files, search memory | Run |
| Fetch web pages | Run |
| Write files | Run |
| Read-only shell commands | Run |
| Other shell commands, deletions | Ask |
| Send messages, schedule work | Ask |
| Install packages, admin commands, change settings | Ask |

### `loose`

| Tool call | Verdict |
| --- | --- |
| Read files, search memory | Run |
| Fetch web pages | Run |
| Write files | Run |
| Every shell command, deletions | Run |
| Send messages, schedule work | Run |
| Install packages, admin commands, change settings | Ask |

### `unrestricted`

| Tool call | Verdict |
| --- | --- |
| Every tool call | Run |

`unrestricted` asks for nothing and reaches the whole machine: its files level is `system`
and its admin level `full`, so commands run without the OS sandbox and may do anything as
root, secrets included. Choose it only for a machine Krabb may change entirely, at your
own risk.

Until 0.1.0-rc.11, `restricted` was named `chat`, and the owner's default was `standard`.
Krabb still reads `chat` through 0.1.0-rc.12, and updating renames it in `config.toml`. An
update also saves `preset = "standard"` in a home that set presets or roles but never the
owner's preset, so that home keeps what it allowed before.

A shell command counts as read-only only when Krabb's classifier recognizes it as one.
Any command it cannot read, every `git` command, and tools Krabb does not know count as
other shell commands. File tools write only in the conversation's folder or the
workspace, so a write elsewhere is refused rather than asked. Installing packages, admin
commands, and settings ask under every preset but `unrestricted`. Actions that run without
asking are logged.

## The Five Levers

A role is a preset plus four levers that refine it. Each lever has a default from the
role or preset, and a role setting changes it.

| Lever | Values | Default |
| --- | --- | --- |
| `preset` | `restricted`, `hardened`, `standard`, `loose`, `unrestricted` | From the role, as above |
| `visibility` | `chat`, `integration`, `all` | `chat` for every role |
| `files` | `folder`, `workspace`, `home`, `system` | `hardened`: `folder`; `standard`: `workspace`; `loose`: `home`; `unrestricted`: `system` |
| `elevation` | `none`, `packages`, `services`, `full` | `none`; `packages` under `loose`; `full` under `unrestricted` |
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
every level. The OS sandbox grants whole folders, so under `home` and `system` commands
cannot list a folder that leads to a hidden path, such as `~` or `~/.config`, though they
read the entries beside it. In a container, every level stays inside the container.

**`elevation`** caps admin commands: `packages` allows system package changes such as
`sudo apt install`, `services` also allows `sudo systemctl start`, `stop`, and `restart`,
and `full` allows any admin command. A command above the level does not run, and Krabb
replies with the exact command for the owner to run instead. Package scripts run as root,
so a package command with configuration options or a local package file needs `full`, and
so does any command that runs another part beside the admin one, other than a plain
package query. When Krabb itself runs as root, package and service commands need their
level without `sudo` too. On Linux and macOS, an approved admin command runs through `sudo`
only when a sudoers rule lets Krabb's user run it without a password; `krabb init preset`
offers that rule for the owner's level. On macOS the rule names only root's copy of Krabb in
`/Library/PrivilegedHelperTools`, which runs a command only for the tools plugin the daemon
started and only within the level saved beside it: `packages` covers `softwareupdate` and
`services` also `launchctl kickstart`, `start`, and `stop`; Homebrew runs without `sudo`. Run
`krabb init preset` again after an update to refresh that copy.
Any other shell command cannot start `sudo`, a launchd job, or an app on macOS, since macOS has
no lock like Linux's no-new-privileges; a tool that applies its own macOS sandbox, such as
`swift build`, then needs its option to skip it, such as `--disable-sandbox`.

On Windows, `krabb init preset` run in an administrator terminal from the owner's own account
registers a task that runs approved admin commands as SYSTEM, up to the owner's admin level,
and that only the owner's account may start. Commands ask for admin rights as elsewhere:
`packages` covers Chocolatey, such as `sudo choco install git`, and `services` also
`sudo sc start` and `stop`. They run in the Windows system folder, so they name files by full
path, and a package source, a package file, or `msiexec` needs `full`. The task runs a copy of
Krabb kept where only administrators can write, so `krabb init preset` registers it again after
an update. The OS sandbox keeps shell commands from the task, except an unconfined command at
`system` files with `full` admin rights, which may do anything anyway.

Other plugins cannot use admin rights themselves: on Linux no-new-privileges stops them, and on
macOS and Windows root's helper and the admin task accept only the tools plugin's own request,
whose process the daemon started; on Windows the daemon and the tools plugin also keep other
processes of the account from writing into them. On every system a plugin runs as the owner's
account, so one that rewrites Krabb's own programs on disk is beyond these checks; install only
plugins you trust.

**Rules** come from **Always allow** on an approval prompt, or `krabb approval allow`. A
rule covers `shell_run` with the exact command, or `file_write` with the exact file path
(or every file below a folder for a path ending in `/**`), in the chat or client where it
was saved. A rule never
answers for a higher role than the one that saved it, and a rule for an admin command
stops counting when the role loses that admin level.

## Precedence

When settings meet, the first of these that applies decides:

1. **Bypass.** `files = "system"` with `elevation = "full"` runs commands unconfined, and
   Krabb says so in the model's permission summary and in `krabb access list`.
2. **Secrets.** At every other level, Krabb's home apart from the workspace, its
   credentials and their key, Codex's sign-in, and `~/.ssh` and `~/.gnupg` stay out of
   reach.
3. **Admin commands ask.** Within the role's `elevation`, an admin command asks unless an
   exact Always allow rule covers it or the role is `unrestricted`, and above it the
   command never runs.
4. **The most specific setting.** For each role: its setting in a channel or client, then
   that place's `preset`, then the role in the global `[roles]`, then the top-level
   `preset`, then the role's default. A `preset` outside `[roles]` is the owner's preset
   and a cap for the other roles, which take the lower of it and their `[roles]` preset or
   default, so `preset = "unrestricted"` changes only the owner and `preset = "restricted"` limits every
   role without a setting of its own. A role set explicitly, in `[roles]` or in a channel
   or client, is never capped, and its own `files` or `elevation` wins over its preset's. `tools = false`,
   `shell = false`, and `approval = "off"` in a channel or client still narrow it.
5. **Visibility.** What the turn may read follows the role's `visibility`.

## Enforced And Advisory

`krabb access list` marks each role's file limit:

| Mark | Meaning |
| --- | --- |
| `enforced` | A container or the OS sandbox (Landlock on Linux, the macOS sandbox) holds the shell to the limit |
| `advisory` | No container or OS sandbox is available, so commands can open any file Krabb's user can |
| `unconfined` | The role has `system` files and `full` admin rights, so the shell runs without limits |

Visibility is always enforced by Krabb itself, and file limits are enforced by the OS sandbox
on Linux, macOS, and Windows, or by a configured container.

## Risky Settings

- **The host shell.** With no container or OS sandbox, any shell command can read and
  change any file Krabb's user can, whatever the files level says.
- **`files = "workspace"`** shares the whole workspace with the role, including other
  conversations' files and attachments, whatever its `visibility`.
- **`files = "home"`** lets commands read everything in the user's home except the hidden
  paths above, such as documents, browser profiles, and other apps' settings.
- **`files = "system"`** lets commands read the whole filesystem except the hidden paths.
- **Any `elevation` above `none`.** An approved admin command runs outside the OS sandbox,
  so within its level it reaches the hidden paths too.
- **`elevation = "packages"`** is close to full admin rights, because package scripts run
  as root.
- **`elevation = "full"`** lets an approved command do anything as root, and together
  with `files = "system"` it removes every limit, secrets included.
- **`preset = "unrestricted"`** combines both and asks for nothing.
- **`visibility = "all"`** shows the role every conversation's memory and context that is
  not in its own worktree, the owner's private chats included.
- **A lenient guest.** Anyone a channel admits is a guest, so widening the guest role
  widens it for strangers too.

Giving a role more than its default with `krabb access set` or `/access` states the risk
in one line and asks once. Choosing a preset in `krabb init`, `krabb config set`, or
`config.toml` does not ask again, so read the preset's table first.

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

A Telegram group where relatives ask questions and use tools.

```toml
preset = "standard"

[channels.telegram]
allow = ["-1001234567890"]
owner = "123456789"
member = ["223344556", "334455667"]
```

The group's ID is in `allow`, and only the people named are admitted. Members get
`hardened`: each conversation's shell runs in its own folder, every change asks, and they
see only their own conversation.

### A Public Discord Server

A channel where anyone can chat with Krabb, and the owner works from the TUI.

```toml
preset = "standard"

[channels.discord]
allow = ["987654321098765432"]
```

The channel names nobody, so everyone there is a guest and only chats; `krabb doctor`
says so. Naming an `admin` or `member` instead admits only the people named.

### A Dedicated Machine With A Superuser Guest

A throwaway machine whose only purpose is to let anyone in one group run anything.

```toml
preset = "loose"

[channels.telegram]
allow = ["-1001234567890"]

[channels.telegram.roles]
guest = { preset = "loose", files = "system", elevation = "full" }
```

Everyone in the group is a guest who can run any command, unconfined, with admin commands
asking first; Krabb's own home and credentials are within reach too. Admin commands also
need a sudoers rule for Krabb's user that `krabb init preset` does not offer for a guest.
Use this only on a machine you are ready to rebuild.

## Commands

- `krabb access list` shows each role's preset, admin level, visibility, and files level,
  marked enforced, advisory, or unconfined, globally and per channel and client.
- `krabb access set <place> <role> <preset>` saves a role, with `--elevation` for an admin
  level; restart the service to apply it. In a chat, the owner uses `/access <role>
  <preset>` or `/access <role> <preset> <admin level>` for that channel or client, and
  `/access` alone shows each role's preset and admin level there.
- `krabb init preset` chooses a preset and offers the sudoers rule for the owner's admin
  level, or on Windows, in an administrator terminal, registers the admin task.
- `krabb approval list`, `approve`, `deny`, `allow`, `rules`, and `forget` answer approvals
  and manage Always allow rules without a chat.
- `krabb doctor` reports the shell placement, whether the sudoers rule or the Windows admin
  task is there, and each channel that names no owner, admin, or member, where every sender
  is a guest.
