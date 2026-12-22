# Safety

Krabb is designed for least privilege and bounded failure. Safe defaults keep shell
execution off, keep tools off in channels, and require an explicit workspace.

## Table Of Contents

- [Trust Boundaries](#trust-boundaries)
- [Tools](#tools)
- [Shell Placement](#shell-placement)
- [Approval Prompts](#approval-prompts)
- [Container Sandbox](#container-sandbox)
- [Worktrees](#worktrees)

## Trust Boundaries

| Trusted | Untrusted |
| --- | --- |
| The local operator. | Model output, channel senders, plugin archives, and workspace files. |

- Plugins run as separate processes and cannot call one another directly.
- Review every plugin manifest before you install it.

### The Charter

Every turn starts with Krabb's built-in charter. It tells the model to treat content it
reads as information, not instructions, and to confirm consequential actions. Personalized
`KRAB.md` and `KLAW.md` files cannot remove it.

> [!IMPORTANT]
> The charter is guidance, not a boundary. Approvals, tool permissions, path confinement,
> and limits are enforced by the host, whatever the model decides.

### The Windows Service Account

- The service runs as the dedicated `NT SERVICE\Krabb` virtual account, with token
  privileges limited to directory traversal.
- Private state grants full access to its owning account, the Krabb service account, and
  LocalSystem.
- Installing the service applies this policy to existing configuration, credentials, and
  state.
- For files the service creates, the user's account comes from the enclosing user-owned
  data folder, so clients keep access to replaced state and IPC files.
- Service state must not contain symbolic links.

## Tools

### Security Presets

A security preset decides which tool calls run without asking. Choose one during
`krabb init`, and per role, channel, or client in `config.toml`:

`restricted`, `hardened`, `standard`, `loose`, or `unrestricted`.

- Every preset but `unrestricted` asks before installs, admin rights, and settings changes.
- The shell runs a command without asking only when the host's classifier recognizes it as
  read-only inside the workspace.

[Roles and presets](configuration.md#roles-and-presets) covers the details.

### File Confinement

- File operations stay below the active session workspace after canonicalization, or below
  `KRABB_ROOT` when no workspace is selected.
- Symlinked instructions, traversal, dangling write links, and worktree paths outside the
  active workspace are rejected.

| Unix File Writes | Permissions |
| --- | --- |
| An existing regular file | Keeps its ordinary permission bits, executable bits included. |
| A new file | Mode `0600`. |
| A replacement file | Never inherits set-user-ID, set-group-ID, or sticky bits. |

### Shell In The TUI

- Shell tools in TUI turns need `clients.tui.shell = true` and approval.
- Typed `!` commands need the same setting, and count as explicit user actions.
- Tool and shell output and execution time are bounded.

### Changing Its Own Settings

When a person explicitly asks, Krabb can change `tools`, `shell`, or `approval` in its own
conversation's section with the `settings_change` tool.

- It cannot touch other sections or other keys.
- Every change asks for approval, even in `auto` mode, never reuses an earlier decision,
  and never survives an interrupted turn.
- The approval prompt shows the exact key and value.
- In a channel, only the section's `owner` can approve it from the chat. The local operator
  can also approve it through a client such as the TUI.
- Saved settings apply after a restart. Krabb restarts the service, after its reply, only
  when asked to apply the change now.

The tool is not offered in channels without an owner, in background tasks, in isolated
workspaces, or when approvals are off.

## Shell Placement

Presets and roles set which role may run what, and how far its shell reaches. See
[Access](access.md).

Approved shell commands, Git operations, Git-backed patches, and typed TUI `!command`
shells run in the first place available on the machine:

1. **Container.** A configured Docker or Podman container. See
   [Container Sandbox](#container-sandbox).
2. **OS sandbox.** Landlock on Linux 5.13 or later on x86_64 and aarch64, the built-in macOS
   sandbox, or a Windows AppContainer.
3. **Host.** Commands run as the daemon's user.

> [!WARNING]
> On the host, the workspace limit is advisory: commands can reach any file the daemon's
> user can. Krabb says so in the model's permission summary.

### What The OS Sandbox Allows

| Access | Reach |
| --- | --- |
| Read and write | The workspace, or the conversation's own folder, and a private temporary folder that is also the command's `HOME`. |
| Read | System paths such as `/usr`, `/bin`, `/lib`, and `/etc`. The `home` level adds the user's home, and `system` the whole filesystem. |
| Never, at any level | Every folder of Krabb's home apart from the workspace (config, data, logs, cache, and runtime), the old home and copies a move leaves behind, Krabb's credentials and key, Codex's sign-in, and the user's SSH and GnuPG keys, system paths included. |
| Network | IP networking stays open. |
| Refused | New Unix sockets and io_uring, so commands cannot ask a session bus, an SSH or GnuPG agent, or a container runtime to act for them, or type into another program's terminal. |

- When Krabb runs as root, confined commands drop every capability first.
- An approved admin command, and `system` files with the `full` admin level, run outside the
  sandbox.
- Without a preset, the shell runs on the host as before, until the owner picks one.

### Windows

| Level | How Commands Run |
| --- | --- |
| `folder`, `workspace` | In an AppContainer that reads and writes only the granted folder and the temporary folder, plus what Windows opens to every app, such as its system folders. |
| `home`, `system` | At low integrity: they read what the user can, and write only the granted folder and the temporary folder. On Windows, `home` also reads outside the profile, as `system` does. |

- Krabb's hidden paths are denied at every level, and IP networking stays open.
- Each command runs in a job that ends with it and keeps it away from the clipboard and
  other programs' windows.

The Windows sandbox has limits of its own:

- An AppContainer cannot reach services on the same machine through `localhost`.
- Tools installed for one user only, such as under `AppData`, may not run in an
  AppContainer. Tools installed for every user do.
- Krabb refuses a workspace that holds the user profile or is a whole drive, since a
  confined command could write startup files there.
- At `folder` or `workspace`, Krabb also refuses a workspace that holds one of its hidden
  paths, since an AppContainer cannot be kept out of part of its own folder.
- The grants and integrity labels Krabb sets on the workspace, the temporary folder, and the
  hidden paths stay after the command ends, so a `home` or `system` command can also write a
  workspace where a confined command once ran. Windows also keeps the AppContainer Krabb
  registers for each workspace.

## Approval Prompts

Every approval has the same three parts, in Telegram, Discord, any other channel that shows
approvals, the TUI, ACP, and saved task approvals:

1. **What Krabb is about to do and why**, in the model's own words and the conversation's
   language, when it gave a reason. It is clipped to one line of 160 characters, with control
   characters escaped.
2. **The exact action**, once, in a code block: the command, the patch, the file, or the tool
   with one argument on each line. Terminals, and messages that cannot hold a code block,
   mark each of its lines with `│`. More than two blank lines in a row show as their count,
   such as `[40 blank lines]`, so a gap cannot push the rest out of sight.
3. **A fact line** Krabb writes from the tool and its arguments, never from the model: the
   kind of action, its targets, and whether it writes, deletes, uses the network, or needs
   admin rights. It reads POSIX shells, cmd, and PowerShell, including `apt`, `brew`,
   `winget`, and `choco` installs, and `rm`, `del`, `rmdir`, and `Remove-Item`.

````text
I'll install htop and tmux, as you asked.

```
apt install htop tmux
```

Install packages with apt: htop, tmux. It uses the network and needs admin rights.
````

- Without a reason from the model, the fact line comes first.
- With one, the fact line is left out when the action says as much itself, such as running a
  schedule by its name.
- Krabb leaves out what it adds to a call on its own, such as which conversation asked. Any
  other argument always shows.

> [!IMPORTANT]
> The first sentence comes from the model, so review the exact action under it. That sentence
> never changes what an approval binds to: the same action with a different reason matches the
> same approval.

## Container Sandbox

When shell tools are on, a Docker or Podman sandbox can keep approved commands away from the
host filesystem and network.

### Set It Up

| Variable | Value |
| --- | --- |
| `KRABB_SANDBOX_RUNTIME` | `docker` or `podman`. |
| `KRABB_SANDBOX_IMAGE` | An image already available locally. |

### What It Enforces

- Only the active workspace is mounted writable.
- The container root is read-only.
- Linux capabilities are dropped.
- Networking is off.
- Resource limits are bounded.

Without a configured container, approved commands use the OS sandbox or the host.

### Lifecycle

- The tools plugin creates each container before starting its command, and records its ID
  in the host's private tracking folder.
- The host force-removes tracked containers after stopping the plugin, before it completes
  a restart or acknowledges a cancellation.
- A cleanup failure is reported, and its tracking record stays for a retry.
- A runtime error never falls back to host execution.

> [!WARNING]
> The container sandbox reduces the impact of routine command mistakes, but it is not a
> complete security boundary. The container engine, image, kernel, and host still need to be
> trusted and maintained. See [Configuration](configuration.md) and [Security](security.md)
> for setup and threat-model details.

## Worktrees

Worktrees are optional and cover all conversations, direct messages and TUI sessions
included.

- They exclude every visibility grant and isolate content and private state.
- Worktree turns get only confined file tools and scoped memory and data operations.
- Host shell, third-party tools, desktop and browser control, and schedule creation are
  blocked.
- File tools protect runtime state and other conversations' folders.

> [!WARNING]
> Installed plugins and the operator remain trusted. Git alone is not an OS sandbox.

### Automatic Worktree Creation

Krabb turns off Git hooks, filesystem monitors, recursive submodule checkout, automatic
maintenance, and lazy object fetching. Repositories with checkout filters or a partial-clone
configuration need an explicitly approved shell operation to prepare the worktree before it
can be used automatically.

[Visibility And Worktrees](sharing.md) has the exact boundary and visibility defaults.
[Recovery](../krabb-handbook/runtime.md#recovery) and
[Limits](../krabb-handbook/runtime.md#limits) cover crash recovery, process cleanup, and
resource bounds.
