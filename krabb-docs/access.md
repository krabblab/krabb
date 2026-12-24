# Access

Krabb decides who may do what with roles and presets. This guide is the one place that
explains them. The [configuration reference](configuration.md#roles-and-presets) lists the
keys.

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

| Role | Who | Default Preset |
| --- | --- | --- |
| `owner` | The local TUI and CLI, and the sender whose ID is a channel's `owner`. | `standard` |
| `admin` | Senders listed in a channel's `admin`. | `standard` |
| `member` | Senders listed in `member`, and ACP, AG-UI, and A2A callers. | `hardened` |
| `guest` | Everyone in a channel with `allow` but no owner, admin, or member. | `restricted` |

- `owner` is one sender ID. `admin` and `member` list sender IDs or platform role IDs, such
  as a Discord role's ID.
- A sender takes the highest role that names them.
- A channel accepts no messages at all until its section says who may write, as
  [Who Can Talk](configuration.md#who-can-talk) explains.
- A channel that names anyone admits only the people it names, so guests exist only where a
  channel has `allow` and names nobody. `krabb doctor` warns about such a channel.
- Group chats are admitted only when their ID is in the channel's `allow` list. The list opens
  no direct messages: with nobody named, only `allow = []` does, and then to everybody.
- Scheduled tasks and background work keep the role of whoever created them, so a member
  cannot schedule work that later runs as the owner.

> [!NOTE]
> Without any `preset` or `roles` key, Krabb keeps its behavior from before presets: the
> channel policy, `tools`, `shell`, and `approval` decide what runs, data is shared as
> before, and the shell is not confined. Setting one preset or role turns on everything in
> this guide.

### Personality Changes

Once presets or roles are configured, only admins and the owner may ask Krabb in a chat to
change its personality. Other roles are not offered the `personality_change` tool and are
refused if they call it.

- `personality.role` sets the lowest role that may, such as
  `krabb config set personality.role=member`.
- The role's preset still decides whether the change asks first, and a role answers the
  requests of its own and lower roles.
- Without presets or roles, only the owner may, whatever `personality.role` says.

## Presets

A preset decides, for each kind of tool call, whether it runs, asks first, or is denied.

| Tool Call | `restricted` | `hardened` | `standard` | `loose` | `unrestricted` |
| --- | --- | --- | --- | --- | --- |
| Read files, search memory | Deny | Run | Run | Run | Run |
| Fetch web pages | Deny | Run | Run | Run | Run |
| Write files | Deny | Ask | Run | Run | Run |
| Read-only shell commands | Deny | Ask | Run | Run | Run |
| Other shell commands, deletions | Deny | Ask | Ask | Run | Run |
| Send messages, schedule work | Deny | Ask | Ask | Run | Run |
| Install packages, admin commands, change settings | Deny | Ask | Ask | Ask | Run |

`restricted` offers no tools at all.

- A shell command counts as read-only only when Krabb's classifier recognizes it as one.
  Any command it cannot read, every `git` command, every patch, and tools Krabb does not
  know count as other shell commands.
- File tools write only in the conversation's folder or the workspace, so a write elsewhere
  is refused, not asked.
- Actions that run without asking are logged.

> [!WARNING]
> `unrestricted` asks for nothing and reaches the whole machine. Its files level is `system`
> and its admin level `full`, so commands run without the OS sandbox and may do anything as
> root, secrets included. Choose it only for a machine Krabb may change entirely, at your
> own risk.

### Older Names

- Until 0.1.0-rc.11, `restricted` was named `chat`, and the owner's default was `standard`.
- Krabb still reads `chat` through 0.1.0-rc.12, and updating renames it in `config.toml`.
- An update also saves `preset = "standard"` in a home that set presets or roles but never
  the owner's preset, so that home keeps what it allowed before.

## The Five Levers

A role is a preset plus four levers that refine it. Each lever has a default from the role
or preset, and a role setting changes it.

| Lever | Values | Default |
| --- | --- | --- |
| `preset` | `restricted`, `hardened`, `standard`, `loose`, `unrestricted` | From the role, as above. |
| `visibility` | `chat`, `integration`, `all` | `chat` for every role. |
| `files` | `folder`, `workspace`, `home`, `system` | `hardened`: `folder`. `standard`: `workspace`. `loose`: `home`. `unrestricted`: `system`. |
| `elevation` | `none`, `packages`, `services`, `full` | `none`. `packages` under `loose`, `full` under `unrestricted`. |
| rules | Always allow rules | None. |

### Visibility

`visibility` decides where a turn's context, memory, records, file catalog, and schedules
come from.

| Value | Sources |
| --- | --- |
| `chat` | The current conversation only. |
| `integration` | Also the other conversations of the same channel or client, and the sources whose [visibility grants](sharing.md) reach it. |
| `all` | Every source that is not in its own worktree. |

### Files

`files` decides where the shell, Git, and patches run.

| Level | Reach |
| --- | --- |
| `folder` | A folder of the conversation's own: its worktree, or `.krabb/folders/<session>` in the workspace. |
| `workspace` | The shared workspace. |
| `home` | The workspace, and reading the user's home folder. |
| `system` | The workspace, and reading the whole filesystem. |

- Commands write only in the conversation's folder or the workspace, and their `HOME` is a
  private temporary folder.
- File tools stay in the conversation's folder or the workspace at every level.
- The OS sandbox grants whole folders, so under `home` and `system` commands cannot list a
  folder that leads to a hidden path, such as `~` or `~/.config`, though they read the
  entries beside it.
- In a container, every level stays inside the container.

### Elevation

`elevation` caps admin commands.

| Level | Allows |
| --- | --- |
| `none` | No admin commands. |
| `packages` | System package changes, such as `sudo apt install`. |
| `services` | Also `sudo systemctl start`, `stop`, and `restart`. |
| `full` | Any admin command. |

- A command above the level does not run. Krabb replies with the exact command for the owner
  to run instead.
- Package scripts run as root, so a package command with configuration options or a local
  package file needs `full`. So does any command that runs another part beside the admin
  one, other than a plain package query.
- When Krabb itself runs as root, package and service commands need their level without
  `sudo` too.

#### Linux And macOS

- An approved admin command runs through `sudo` only when a sudoers rule lets Krabb's user
  run it without a password. `krabb init preset` offers that rule for the owner's level.
- On macOS, the rule names only root's copy of Krabb in `/Library/PrivilegedHelperTools`.
  It runs a command only for the tools plugin that the daemon or CLI in Krabb's own folder
  started, and only within the level saved beside it: `packages` covers `softwareupdate`,
  and `services` also `launchctl kickstart`, `start`, and `stop`. Homebrew runs without
  `sudo`.
- Granting access also records the SHA-256 of `krabb`, `krabb-daemon`, and the tools plugin,
  and the helper runs a command only when each of those processes runs a recorded program.
- Admin access is granted to your account. Krabb's checks keep confined plugins and changed
  programs from using it; any other program you run as that account is as trusted as you
  are, as with the Linux sudo rule.
- After an update of Krabb or the tools plugin, admin commands are refused until you run
  `krabb init preset` again, which also refreshes root's copy. Access granted before Krabb
  recorded these hashes checks the folders alone until then.
- On macOS, any other shell command cannot start `sudo`, a launchd job, or an app, since
  macOS has no lock like Linux's no-new-privileges. A tool that applies its own macOS
  sandbox, such as `swift build`, then needs its option to skip it, such as
  `--disable-sandbox`.

#### Windows

- `krabb init preset`, run in an administrator terminal from the owner's own account,
  registers a task that runs approved admin commands as SYSTEM, up to the owner's admin
  level. Only the owner's account may start it, and it runs only what the tools plugin that
  Krabb's own daemon or CLI started asks for. Windows itself names the process that asks.
- Registering the task also records the SHA-256 of `krabb`, `krabb-daemon`, and the tools
  plugin, and the task runs a command only when each of those processes runs a recorded
  program.
- Admin access is granted to your account. Krabb's checks keep confined plugins and changed
  programs from using it; any other program you run as that account is as trusted as you
  are, as with the Linux sudo rule.
- Commands ask for admin rights as elsewhere: `packages` covers Chocolatey, such as
  `sudo choco install git`, and `services` also `sudo sc start` and `stop`.
- They run in the Windows system folder, so they name files by full path. A package source,
  a package file, or `msiexec` needs `full`.
- After an update of Krabb or the tools plugin, admin commands are refused until
  `krabb init preset` registers the task again in an administrator terminal, which also
  refreshes its copy of Krabb, kept where only administrators can write. A task registered
  before Krabb recorded these hashes checks the folders alone until then.
- The OS sandbox keeps shell commands from the task, except an unconfined command at
  `system` files with `full` admin rights, which may do anything anyway.

#### Other Plugins

Other plugins cannot use admin rights themselves:

- On Linux, no-new-privileges stops them.
- On macOS and Windows, root's helper and the admin task accept only the tools plugin's own
  request, whose process the daemon started.
- On Windows, the daemon and the tools plugin also keep other processes of the account from
  writing into them.

> [!WARNING]
> On every system, a plugin runs as the owner's account, so one that runs unconfined is as
> trusted as that account. Install only plugins you trust.

### Rules

Rules come from **Always allow** on an approval prompt, or `krabb approval allow`.

| A Rule Covers | Scope |
| --- | --- |
| `shell_run` | The exact command. |
| `file_write` | The exact file path, or every file below a folder for a path ending in `/**`. |

- A rule applies in the chat or client where it was saved.
- A rule never answers for a higher role than the one that saved it.
- A rule for an admin command stops counting when the role loses that admin level.

## Precedence

When settings meet, the first of these that applies decides:

1. **Bypass.** `files = "system"` with `elevation = "full"` runs commands unconfined. Krabb
   says so in the model's permission summary and in `krabb access list`.
2. **Secrets.** At every other level, Krabb's home apart from the workspace, its credentials
   and their key, Codex's sign-in, and `~/.ssh` and `~/.gnupg` stay out of reach.
3. **Admin commands ask.** Within the role's `elevation`, an admin command asks unless an
   exact Always allow rule covers it or the role is `unrestricted`. Above it, the command
   never runs.
4. **The most specific setting.** See below.
5. **Visibility.** What the turn may read follows the role's `visibility`.

### The Most Specific Setting

For each role, the first of these that is set wins:

1. The role's setting in a channel or client.
2. That place's `preset`.
3. The role in the global `[roles]`.
4. The top-level `preset`.
5. The role's default.

- A `preset` outside `[roles]` is the owner's preset, and a cap for the other roles, which
  take the lower of it and their `[roles]` preset or default. So `preset = "unrestricted"`
  changes only the owner, and `preset = "restricted"` limits every role without a setting
  of its own.
- A role set explicitly, in `[roles]` or in a channel or client, is never capped, and its
  own `files` or `elevation` wins over its preset's.
- `tools = false`, `shell = false`, and `approval = "off"` in a channel or client still
  narrow it.

## Enforced And Advisory

`krabb access list` ends each role's Files line with how its limit holds:

| Mark | Meaning |
| --- | --- |
| enforced by a sandbox | A container or the OS sandbox (Landlock on Linux, the macOS sandbox) holds the shell to the limit. |
| advisory, no sandbox | No container or OS sandbox is available, so commands can open any file Krabb's user can. |
| unconfined | The role has `system` files and `full` admin rights, so the shell runs without limits. |

In `krabb access list --json`, each role's `limit` field holds `enforced`, `advisory`, or `unconfined`.

Krabb itself always enforces visibility. File limits are enforced by the OS sandbox on
Linux, macOS, and Windows, or by a configured container.

## Risky Settings

| Setting | Risk |
| --- | --- |
| The host shell | With no container or OS sandbox, any shell command can read and change any file Krabb's user can, whatever the files level says. |
| `files = "workspace"` | Shares the whole workspace with the role, other conversations' files and attachments included, whatever its `visibility`. |
| `files = "home"` | Commands read everything in the user's home except the hidden paths above, such as documents, browser profiles, and other apps' settings. |
| `files = "system"` | Commands read the whole filesystem except the hidden paths. |
| Any `elevation` above `none` | An approved admin command runs outside the OS sandbox, so within its level it reaches the hidden paths too. |
| `elevation = "packages"` | Close to full admin rights, because package scripts run as root. |
| `elevation = "full"` | An approved command can do anything as root. With `files = "system"`, every limit goes, secrets included. |
| `preset = "unrestricted"` | Combines both, and asks for nothing. |
| `visibility = "all"` | Shows the role every conversation's memory and context not in its own worktree, the owner's private chats included. |
| A lenient guest | Anyone a channel admits is a guest, so widening the guest role widens it for strangers too. |

> [!IMPORTANT]
> Giving a role more than its default with `krabb access set` or `/access` states the risk in
> one line and asks once. Choosing a preset in `krabb init`, `krabb config set`, or
> `config.toml` does not ask again, so read the preset's column in [Presets](#presets) first.

## Examples

### A Private Krabb

Only you use it, from the TUI and a Telegram chat with yourself.

```toml
preset = "standard"

[channels.telegram]
owner = "123456789"
```

You are the owner everywhere. Reads, writes in the workspace, and read-only commands run,
and anything else asks.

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
`hardened`: each conversation's shell runs in its own folder, every change asks, and they see
only their own conversation.

### A Public Discord Server

A channel where anyone can chat with Krabb, while the owner works from the TUI.

```toml
preset = "standard"

[channels.discord]
allow = ["987654321098765432"]
```

The channel names nobody, so everyone there is a guest and only chats, direct messages are
ignored, and `krabb doctor` says so. Naming an `admin` or `member` instead admits only the
people named.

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
asking first. Admin commands also need a sudoers rule for Krabb's user, which
`krabb init preset` does not offer for a guest.

> [!WARNING]
> Krabb's own home and credentials are within reach too. Use this only on a machine you are
> ready to rebuild.

## Commands

| Command | Does |
| --- | --- |
| `krabb access list` | Shows each role's preset, admin level, visibility, whether the provider's own web search may run, and files level, marked enforced, advisory, or unconfined, globally and per channel and client. |
| `krabb access set <place> <role> <preset>` | Saves a role, with `--elevation` for an admin level. Restart the service to apply it. |
| `/access <role> <preset>` | In a chat, the owner sets a role for that channel or client. Add an admin level as a third word. `/access` alone shows each role's preset and admin level there. |
| `krabb init preset` | Chooses a preset and offers the sudoers rule for the owner's admin level, or on Windows, in an administrator terminal, registers the admin task. |
| `krabb approval list`, `approve`, `deny`, `allow`, `rules`, `forget` | Answer approvals and manage Always allow rules without a chat. |
| `krabb doctor` | Reports the shell placement, whether the sudoers rule or the Windows admin task is there, and each channel that names no owner, admin, or member, where every sender is a guest. |
