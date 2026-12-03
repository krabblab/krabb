# Safety

Krabb is designed for least privilege and bounded failure. Safe defaults keep
shell execution off, keep tools disabled for channels, and require explicit
workspace configuration.

## Table Of Contents

- [Trust Boundaries](#trust-boundaries)
- [Tools](#tools)

## Trust Boundaries

The daemon trusts the local operator and treats model output, channel senders,
plugin archives, and workspace files as untrusted. Plugins run as separate
processes and cannot call one another directly. Review every plugin manifest
before installation.

Every turn starts with Krabb's built-in charter, which tells the model to treat content
it reads as information rather than instructions and to confirm consequential actions.
Personalized `KRAB.md` and `KLAW.md` files cannot remove it. The charter is guidance,
not a boundary: approvals, tool permissions, path confinement, and limits are enforced
by the host whatever the model decides.

On Windows, the service runs as the dedicated `NT SERVICE\Krabb` virtual account,
with its token privileges limited to directory traversal. Private state grants full
access to its owning account, the Krabb service account, and LocalSystem. Service
installation applies this policy to existing configuration, credentials, and state.
For service-created files, the user's account is resolved from the enclosing
user-owned data directory, preserving client access to replaced state and IPC files.
Service state must not contain symbolic links.

## Tools

A security preset decides which tool calls run without asking: `restricted`, `hardened`,
`standard`, `loose`, or `unrestricted`, chosen during `krabb init` and per role, channel, or
client in `config.toml`. Every preset but `unrestricted` asks before installs, admin rights,
and settings changes, and
the shell runs a command unasked only when the host's classifier recognizes it as
read-only inside the workspace. See [Roles and presets](configuration.md#roles-and-presets).

File operations stay below the active session workspace after canonicalization,
or below `KRABB_ROOT` when a session has not selected a workspace. Symlinked
instructions, traversal, dangling write links, and worktree paths outside the
active workspace are rejected. Shell tools in TUI turns require
`clients.tui.shell = true` and approval. Typed `!` commands need the setting and
count as explicit user actions. Output and execution time are bounded.

When a person explicitly asks, Krabb can change `tools`, `shell`, or `approval` in its
own conversation's section with the `settings_change` tool. It cannot touch other sections or
other keys. Every change asks for approval, even in `auto` mode, and never reuses an
earlier decision or survives an interrupted turn. In a channel, only the section's
`owner` can approve it from the chat; the local operator can also approve it through a
client such as the TUI. The tool is not offered in channels without an owner, in
background tasks, in isolated workspaces, or when approvals are off. The approval prompt
shows the exact key and value. Saved settings apply after a restart; Krabb restarts the
service, after its reply, only when asked to apply the change now.

Confined Unix file writes preserve existing regular files’ ordinary permission
bits, including executable bits. New files use mode `0600`; replacement files
do not inherit set-user-ID, set-group-ID, or sticky bits.

### Shell Placement

Which role may run what, and how far its shell reaches, is set by presets and roles; see
[Access](access.md).

Approved shell commands, Git operations, Git-backed patches, and typed TUI `!command`
shells run in the first place available on the machine:

1. **Container.** A configured Docker or Podman container, described below.
2. **OS sandbox.** Landlock on Linux 5.13 or later on x86_64 and aarch64, the built-in macOS
   sandbox, or a Windows AppContainer. Commands read and write the workspace, or the conversation's
   own folder, and a private temporary folder that is also their `HOME`; the `home` and `system`
   levels add read access to the user's home or the whole filesystem. They read system paths such as
   `/usr`, `/bin`, `/lib`, and `/etc`. Every folder of Krabb's home (config, data, logs, cache, and
   runtime) apart from the workspace, the old home and copies a move leaves behind, its credentials
   and key, Codex's sign-in, and the user's SSH and GnuPG keys stay out of reach at every level,
   system paths included. IP networking stays open, but new Unix sockets and io_uring are refused,
   so commands cannot ask a session bus, an SSH or GnuPG agent, or a container runtime to act for
   them, and they cannot type into another program's terminal. When Krabb runs as root, confined
   commands drop every capability first. An approved admin command and `system` files with the
   `full` admin level run outside the sandbox. Without a preset, the shell runs on the host as
   before until the owner picks one.
3. **Host.** Commands run as the daemon's user. The workspace limit is advisory: commands
   can reach any file that user can, and Krabb says so in the model's permission summary.

On Windows, the `folder` and `workspace` levels run commands in an AppContainer, which reads and
writes only the granted folder and the temporary folder, plus what Windows opens to every app,
such as its system folders. The `home` and `system` levels run commands at low integrity, which
reads what the user can and writes only the granted folder and the temporary folder, so on
Windows `home` also reads outside the profile, as `system` does. Krabb's hidden paths are denied to
both, and IP networking stays open. Each command runs in a job that ends with it and keeps it from
the clipboard and other programs' windows.

The Windows sandbox has limits of its own:

- An AppContainer cannot reach services on the same machine through `localhost`.
- Tools installed for one user only, such as those under `AppData`, may not run in an
  AppContainer; tools installed for every user do.
- Krabb refuses a workspace that holds the user profile or is a whole drive, since a
  confined command could write startup files there.
- At `folder` or `workspace`, Krabb also refuses a workspace that holds one of its hidden
  paths, since an AppContainer cannot be kept out of part of its own folder.
- The grants and integrity labels Krabb sets on the workspace, the temporary folder, and the
  hidden paths stay in place after the command ends, so a `home` or `system` command can
  also write a workspace where a confined command once ran. Windows also keeps the
  AppContainer Krabb registers for each workspace.

### Approval Prompts

Every approval, in Telegram, Discord, any other channel that shows approvals, the
TUI, ACP, and saved task approvals, has the same three parts:

1. A fact line Krabb writes from the tool and its arguments, never from the model: the
   kind of action, its targets, and whether it writes, deletes, uses the network, or
   needs admin rights. It reads POSIX shells, cmd, and PowerShell, including `apt`,
   `brew`, `winget`, and `choco` installs and `rm`, `del`, `rmdir`, and `Remove-Item`.
2. The model's reason, labelled `Krabb says:`, when it gave one. It is clipped to one
   line of 160 characters with control characters escaped.
3. The exact command or arguments, once.

```text
Install packages with apt: htop, tmux. It uses the network and needs admin rights.
Krabb says: Install htop and tmux as you asked
Command: apt install htop tmux
```

The fact line is a reading aid; review the exact request below it. The reason never
changes what an approval binds to: the same action with a different reason matches the
same approval.

### Container Sandbox

When shell tools are enabled, a Docker or Podman sandbox can keep approved
commands away from the host filesystem and network. Set
`KRABB_SANDBOX_RUNTIME` to `docker` or `podman` and
`KRABB_SANDBOX_IMAGE` to an image already available locally. Krabb mounts
only the active workspace writable, uses a read-only container root, drops
Linux capabilities, disables networking, and applies bounded resource limits.
Without a configured container, approved commands use the OS sandbox or the host.
The tools plugin creates each container before starting its command and records the
ID in the host's private tracking directory. The host force-removes tracked containers
after stopping the plugin, before completing restart or acknowledging cancellation.
Cleanup failures are reported and retain tracking records for retry.
Runtime errors never fall back to host execution. This reduces the impact of
routine command mistakes; it is not a complete security boundary, so the
container engine, image, kernel, and host still need to be trusted and
maintained. See the [configuration](configuration.md) and
[security](security.md) guides for setup and threat-model details.

Worktrees are optional and cover all conversations, including DMs and TUI sessions.
They exclude all visibility grants and isolate content and private state. The runtime
limits worktree turns to confined file tools and scoped memory/data operations;
host shell, third-party tools, desktop/browser control, and schedule creation are
blocked. Filesystem tools protect runtime state and other conversation directories.
Installed plugins and the operator remain trusted: Git alone is not an OS sandbox.
See [Visibility And Worktrees](sharing.md) for the exact boundary and visibility defaults.

Automatic room worktree creation disables Git hooks, filesystem monitors, recursive
submodule checkout, automatic maintenance, and lazy object fetching. Repositories with
checkout filters or partial-clone configuration require an explicitly approved shell
operation to prepare the worktree before it can be used automatically.

See [Recovery](../krabb-handbook/runtime.md#recovery) and
[Limits](../krabb-handbook/runtime.md#limits) for crash recovery, process cleanup,
and resource bounds.
