# Command Reference

Every built-in `krabb` command, its arguments, and its options, generated from the CLI's own help.
Installed plugins can add commands of their own, which `krabb help` lists. Some commands, such as
`krabb session` and `krabb schedule`, appear only once the plugin they use is installed.
[Commands](commands.md) explains how each command behaves.

## Table Of Contents

- [Global Options](#global-options)
- [`krabb init`](#krabb-init)
- [`krabb hatch`](#krabb-hatch)
- [`krabb doctor`](#krabb-doctor)
- [`krabb config`](#krabb-config)
- [`krabb access`](#krabb-access)
- [`krabb approval`](#krabb-approval)
- [`krabb client`](#krabb-client)
- [`krabb worktree`](#krabb-worktree)
- [`krabb workspace`](#krabb-workspace)
- [`krabb status`](#krabb-status)
- [`krabb version`](#krabb-version)
- [`krabb completion`](#krabb-completion)
- [`krabb plugin`](#krabb-plugin)
- [`krabb ask`](#krabb-ask)
- [`krabb service`](#krabb-service)
- [`krabb update`](#krabb-update)
- [`krabb migrate`](#krabb-migrate)
- [`krabb backup`](#krabb-backup)
- [`krabb export`](#krabb-export)
- [`krabb validate`](#krabb-validate)
- [`krabb import`](#krabb-import)
- [`krabb session`](#krabb-session)
- [`krabb delivery`](#krabb-delivery)
- [`krabb schedule`](#krabb-schedule)
- [`krabb memory`](#krabb-memory)
- [`krabb tui`](#krabb-tui)
- [`krabb data`](#krabb-data)

## Global Options

Every command accepts these options.

| Argument | Description |
| --- | --- |
| `--json` | Print the result as JSON. |
| `--debug` | Show error details. |
| `--verbose` | Show progress and timing. |
| `-h, -H, --help` | Print help. |

`krabb` alone also takes these options.

| Argument | Description |
| --- | --- |
| `-v, -V, --version` | Print version. |

## `krabb init`

Set up Krabb step by step, or run single steps.

```text
krabb init [OPTIONS] [STEP]...
```

| Argument | Description |
| --- | --- |
| `<STEP>` | Steps to run, always in the order shown. Without any, all of them. One of `home`, `provider`, `preset`, `hatch`, `channel`, `service`. |
| `--provider <ID>` | Intelligence provider to install and select. |
| `--preset <PRESET>` | Security preset to save: restricted, hardened, standard, loose, or unrestricted. |
| `--channel <ID>` | Channel or client to talk through, or none. |
| `--force` | Reset all Krabb home data and recreate its defaults. |
| `-y, --yes` | Skip the confirmation prompt. |

## `krabb hatch`

Give your Krabb a name, a personality, and a way of writing.

```text
krabb hatch [OPTIONS] [WISHES]...
```

| Argument | Description |
| --- | --- |
| `<WISHES>` | The change you want, in your own words. |
| `--name <NAME>` | Name your Krabb uses for itself. |
| `--call <CALL>` | What your Krabb should call you. |
| `--personality <PERSONALITY>` | Its personality, in your own words. |
| `--voice <VOICE>` | Its tone of voice. |
| `--writing <WRITING>` | How it writes replies. |
| `--work <WORK>` | How it gets things done. |
| `--language <LANGUAGE>` | Which language it uses. |
| `--notes <NOTES>` | Anything else it should know about itself or you. |
| `--undo` | Restore the previous personality. |
| `-y, --yes` | Save without the preview and confirmation. |

## `krabb doctor`

Check configuration, plugins, credentials, and local state.

```text
krabb doctor [OPTIONS]
```

| Argument | Description |
| --- | --- |
| `--fix` | Create missing safe local state without overwriting configuration. |
| `--bundle <FILE>` | Write a redacted diagnostic bundle to FILE for troubleshooting. |

## `krabb config`

Read or update Krabb configuration.

```text
krabb config [OPTIONS] <COMMAND>
```

### `krabb config get`

Show all settings or one setting.

```text
krabb config get [OPTIONS] [KEY]
```

| Argument | Description |
| --- | --- |
| `<KEY>` | Dotted setting name, such as clients.tui.tools. |

### `krabb config set`

Set one setting using KEY=VALUE.

```text
krabb config set [OPTIONS] <KEY=VALUE>
```

| Argument | Description |
| --- | --- |
| `<KEY=VALUE>` | Dotted key and TOML value to set. |
| `--force` | Restart the running daemon to apply restart-required settings. |

## `krabb access`

Show or change what each role may do, globally or in one place.

```text
krabb access [OPTIONS] <COMMAND>
```

### `krabb access list`

Show what each role may do, globally and per place.

```text
krabb access list [OPTIONS]
```

### `krabb access set`

Give a role a preset, and optionally an admin level, globally or in one place.

```text
krabb access set [OPTIONS] <PLACE> <ROLE> <PRESET>
```

| Argument | Description |
| --- | --- |
| `<PLACE>` | `global`, or a channel or client ID such as telegram or tui. |
| `<ROLE>` | owner, admin, member, or guest. |
| `<PRESET>` | restricted, hardened, standard, loose, or unrestricted. |
| `--elevation <ELEVATION>` | none, packages, services, or full. |
| `-y, --yes` | Skip the confirmation for access above the role's default. |

## `krabb approval`

List or forget the actions Krabb may always run without asking.

```text
krabb approval [OPTIONS] <COMMAND>
```

### `krabb approval list`

List the approvals waiting for an answer.

```text
krabb approval list [OPTIONS]
```

### `krabb approval approve`

Approve a waiting request by its ID.

```text
krabb approval approve [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | Request ID, as `krabb approval list` shows it. |
| `--always` | Also save a rule, as Always allow does. |

### `krabb approval deny`

Deny a waiting request by its ID.

```text
krabb approval deny [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | Request ID, as `krabb approval list` shows it. |

### `krabb approval allow`

Save a rule ahead of time for an exact command or path.

```text
krabb approval allow [OPTIONS] <PLACE> <TOOL>
```

| Argument | Description |
| --- | --- |
| `<PLACE>` | The conversation, such as tui or telegram:42. |
| `<TOOL>` | shell_run or file_write. |
| `--command <COMMAND>` | The exact command to allow. |
| `--path <PATH>` | A path, or a folder followed by /** for everything below it. |

### `krabb approval rules`

List the saved rules.

```text
krabb approval rules [OPTIONS]
```

### `krabb approval forget`

Remove a saved rule by its ID.

```text
krabb approval forget [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | Rule ID, as `krabb approval rules` shows it. |

## `krabb client`

Give a remote client, such as an A2A caller, a new bearer token.

```text
krabb client [OPTIONS] <COMMAND>
```

### `krabb client token`

Create or replace a remote client's bearer token and print it once.

```text
krabb client token [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The client ID, as in `[clients.<id>]`. |

## `krabb worktree`

Set up optional Git worktrees for channel conversations.

```text
krabb worktree [OPTIONS] <COMMAND>
```

### `krabb worktree setup`

Check the workspace, initialize Git after confirmation, and enable isolation.

```text
krabb worktree setup [OPTIONS] <CHANNEL>
```

| Argument | Description |
| --- | --- |
| `<CHANNEL>` | Channel ID, such as discord or telegram. |
| `--force` | Restart the running daemon to apply the change. |
| `--client` | Treat CHANNEL as a client ID, such as tui. |
| `-y, --yes` | Enable worktrees, and Git if needed, without asking. |

### `krabb worktree disable`

Use the shared workspace for a channel without deleting existing worktrees.

```text
krabb worktree disable [OPTIONS] <CHANNEL>
```

| Argument | Description |
| --- | --- |
| `<CHANNEL>` | Channel ID, such as discord or telegram. |
| `--force` | Restart the running daemon to apply the change. |
| `--client` | Treat CHANNEL as a client ID, such as tui. |

## `krabb workspace`

Assign an existing workspace file to global or a channel/client.

```text
krabb workspace [OPTIONS] --owner <OWNER> <PATH>
```

| Argument | Description |
| --- | --- |
| `<PATH>` | Workspace file to assign. |
| `--owner <OWNER>` | `global`, or a channel or client ID such as telegram or tui. |

## `krabb status`

Show installation and daemon health.

```text
krabb status [OPTIONS]
```

| Argument | Description |
| --- | --- |
| `--json` | Print the result as JSON. |

## `krabb version`

Print the Krabb version.

```text
krabb version [OPTIONS]
```

| Argument | Description |
| --- | --- |
| `--json` | Print the result as JSON. |

## `krabb completion`

Generate shell completion scripts.

```text
krabb completion [OPTIONS] <SHELL>
```

| Argument | Description |
| --- | --- |
| `<SHELL>` | Shell to generate completions for. One of `bash`, `fish`, `powershell`, `zsh`. |

## `krabb plugin`

Manage installed plugins.

```text
krabb plugin [OPTIONS] <COMMAND>
```

### `krabb plugin setup`

Securely configure an installed plugin's secrets and settings.

```text
krabb plugin setup [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | Installed plugin to set up. |
| `--no-activate` | Save without restarting the plugin in the running daemon. |
| `--from-env` | Read each value from its environment variable instead of asking. |

### `krabb plugin check`

Test an installed plugin's connection, or its conformance with --for.

```text
krabb plugin check [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | Plugin ID, such as codex or telegram. |
| `--for <CAPABILITY>` | Run the conformance suite for a capability. |

### `krabb plugin use`

Select the primary plugin for a capability, or add one with --also.

```text
krabb plugin use [OPTIONS] --for <CAPABILITY> <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | Plugin ID, such as codex or telegram. |
| `--for <CAPABILITY>` | Capability the plugin serves. |
| `--also` | Add the plugin next to the primary instead of replacing it. |

### `krabb plugin list`

List installed plugins.

```text
krabb plugin list [OPTIONS] [PAGE]
```

| Argument | Description |
| --- | --- |
| `<PAGE>` | Page number to display. |
| `--json` | Print every page as JSON. |

### `krabb plugin install`

Install and activate one or more plugins.

Also runs as `krabb plugin add`.

```text
krabb plugin install [OPTIONS] <ID[@VERSION]>...
```

| Argument | Description |
| --- | --- |
| `<ID[@VERSION]>` | Official plugin IDs, optionally pinned to a published version or @latest. |
| `--source <SOURCE>` | Use a local path, Git URL, or verified archive (one plugin only). |
| `--revision <REVISION>` | Pin the selected Git source revision. |
| `--link` | Link a local build instead of copying its executable. |
| `--unstable` | Install and pin the newest version, pre-releases included. |
| `-y, --yes` | Skip replacement confirmation. |

### `krabb plugin update`

Review available plugin updates, or apply them with -y.

```text
krabb plugin update [OPTIONS]
```

| Argument | Description |
| --- | --- |
| `-y, --yes` | Apply the updates listed by the preview. |
| `--json` | Print the preview or result as JSON. |

### `krabb plugin versions`

List the published versions of an official plugin.

```text
krabb plugin versions [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | Plugin ID, such as codex or telegram. |

### `krabb plugin detach`

Detach a plugin from the runtime without uninstalling it.

Also runs as `krabb plugin stop`.

```text
krabb plugin detach [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | Plugin ID, such as codex or telegram. |

### `krabb plugin attach`

Attach an installed plugin to the running daemon.

Also runs as `krabb plugin start`.

```text
krabb plugin attach [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | Plugin ID, such as codex or telegram. |

### `krabb plugin uninstall`

Uninstall one or more plugins.

Also runs as `krabb plugin remove`.

```text
krabb plugin uninstall [OPTIONS] <ID>...
```

| Argument | Description |
| --- | --- |
| `<ID>` | Plugin IDs to uninstall. |
| `-y, --yes` | Skip the confirmation prompt. |
| `--force` | Purge session/delivery state when removing the last provider or channel plugin. |

## `krabb ask`

Send one prompt through an intelligence provider.

```text
krabb ask [OPTIONS] <PROMPT>...
```

| Argument | Description |
| --- | --- |
| `--provider <PROVIDER>` | Provider to use instead of the configured one. |
| `--model <MODEL>` | Model to use instead of the configured one. |
| `--quote <QUOTE>` | A message to quote as context for the prompt. |
| `<PROMPT>` | The prompt to send. |

## `krabb service`

Install, uninstall, and control the native service.

```text
krabb service [OPTIONS] <COMMAND>
```

### `krabb service install`

Install the native service definition.

```text
krabb service install [OPTIONS]
```

| Argument | Description |
| --- | --- |
| `--force` | Replace an existing service definition. |
| `--system` | Install a system service run by its own account, as an administrator. |

### `krabb service uninstall`

Uninstall the native service.

```text
krabb service uninstall [OPTIONS]
```

| Argument | Description |
| --- | --- |
| `-y, --yes` | Skip the confirmation prompt. |

### `krabb service status`

Show native service status.

```text
krabb service status [OPTIONS]
```

### `krabb service start`

Start the native service.

```text
krabb service start [OPTIONS]
```

### `krabb service stop`

Stop the native service.

```text
krabb service stop [OPTIONS]
```

### `krabb service restart`

Restart the native service.

```text
krabb service restart [OPTIONS]
```

## `krabb update`

Update Krabb and the plugins it needs, or roll back the last update.

```text
krabb update [OPTIONS] [VERSION]
```

| Argument | Description |
| --- | --- |
| `<VERSION>` | Release to install, by default the newest on your channel. |
| `--rollback` | Restore the retained recovery point. |
| `--stable` | Follow stable releases from now on, moving when one is newer. |
| `--unstable` | Follow the newest release, release candidate or stable, from now on. |
| `--lockfile <FILE>` | Install exactly the Krabb and official plugin versions a lockfile names. |
| `--write-lockfile <FILE>` | Write the installed Krabb and official plugin versions to a lockfile. |
| `-y, --yes` | Apply without a confirmation prompt. |
| `--check` | Look for a newer release without installing it. |
| `--pause` | Pause scheduled updates until --resume. |
| `--resume` | Resume scheduled updates, also after a failed or held one. |
| `--snooze <DURATION>` | Skip scheduled updates for a while, such as 3d. |

## `krabb migrate`

Move a home kept in one folder into the folders your OS expects.

```text
krabb migrate [OPTIONS]
```

| Argument | Description |
| --- | --- |
| `--finish` | Delete the old folder once the moved home works. |
| `-y, --yes` | Delete the old folder without asking. |

## `krabb backup`

Back up, verify, restore, list, and remove copies of the configuration and data.

```text
krabb backup [OPTIONS] <COMMAND>
```

### `krabb backup create`

Back up the configuration and data into a folder.

```text
krabb backup create [OPTIONS]
```

| Argument | Description |
| --- | --- |
| `--to <FOLDER>` | Where to write the backup folder. |
| `--offline` | Copy plugin programs too, so restoring needs no download. |
| `--include-secrets` | Seal credentials into the backup under a passphrase you type. |
| `--exclude <PART>` | Leave out large parts: workspace, media. |

### `krabb backup verify`

Check that a backup is complete and unchanged.

```text
krabb backup verify [OPTIONS] <BACKUP>
```

| Argument | Description |
| --- | --- |
| `<BACKUP>` | The backup's name in the backups folder, or its path. |

### `krabb backup restore`

Replace this home with a backup.

```text
krabb backup restore [OPTIONS] <BACKUP>
```

| Argument | Description |
| --- | --- |
| `<BACKUP>` | The backup's name in the backups folder, or its path. |
| `-y, --yes` | Replace the home without asking. |

### `krabb backup list`

List the backups in the backups folder, newest first.

```text
krabb backup list [OPTIONS] [PAGE]
```

| Argument | Description |
| --- | --- |
| `<PAGE>` | The page to show. |
| `--page-size <N>` | How many backups a page shows. |

### `krabb backup show`

Show what a backup holds, without restoring it.

```text
krabb backup show [OPTIONS] <BACKUP>
```

| Argument | Description |
| --- | --- |
| `<BACKUP>` | The backup's name in the backups folder, or its path. |

### `krabb backup remove`

Delete one backup from the backups folder.

```text
krabb backup remove [OPTIONS] <BACKUP>
```

| Argument | Description |
| --- | --- |
| `<BACKUP>` | The backup's name in the backups folder, or its path. |
| `-y, --yes` | Delete without asking. |

### `krabb backup prune`

Delete all but the newest backups in the backups folder.

```text
krabb backup prune [OPTIONS]
```

| Argument | Description |
| --- | --- |
| `--keep <N>` | How many of the newest backups to keep; 0 keeps all. |
| `-y, --yes` | Delete without asking. |

## `krabb export`

Export the local configuration and plugin lock.

```text
krabb export [OPTIONS] [PATH]
```

| Argument | Description |
| --- | --- |
| `<PATH>` | File or folder to write the Krabbfile to. |
| `--path <PATH>` | Same as PATH, as an option. |
| `--force` | Overwrite an existing Krabbfile. |

## `krabb validate`

Validate a Krabbfile without changing local state.

```text
krabb validate [OPTIONS]
```

| Argument | Description |
| --- | --- |
| `--path <PATH>` | Read the Krabbfile from PATH. |

## `krabb import`

Import a configuration and plugin lock.

```text
krabb import [OPTIONS]
```

| Argument | Description |
| --- | --- |
| `--path <PATH>` | Read the Krabbfile from PATH. |
| `-y, --yes` | Skip the confirmation prompt. |
| `--force` | Allow changing an existing configuration and replacing plugins. |

## `krabb session`

Manage durable agent sessions.

```text
krabb session [OPTIONS] <COMMAND>
```

### `krabb session new`

Create a durable session.

```text
krabb session new [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | Session identifier. |
| `--model <MODEL>` | Model identifier. |

### `krabb session list`

List durable sessions.

```text
krabb session list [OPTIONS] [PAGE]
```

| Argument | Description |
| --- | --- |
| `<PAGE>` | Page number to display. |
| `--json` | Print every page as JSON. |

### `krabb session search`

Find past messages by the words in them.

```text
krabb session search [OPTIONS] <WORDS>...
```

| Argument | Description |
| --- | --- |
| `<WORDS>` | Words the message must contain. |

### `krabb session show`

Show a session transcript and metadata.

```text
krabb session show [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | Session ID, as `krabb session list` shows it. |
| `--message <MESSAGE>` | Show only this message and the few around it, as `krabb session search` finds it. |

### `krabb session fork`

Fork a session into a new session.

```text
krabb session fork [OPTIONS] <SOURCE> <TARGET>
```

| Argument | Description |
| --- | --- |
| `<SOURCE>` | Source session identifier. |
| `<TARGET>` | Target session identifier. |

### `krabb session model`

Change the model used by a session.

```text
krabb session model [OPTIONS] <ID> <MODEL>
```

| Argument | Description |
| --- | --- |
| `<ID>` | Session identifier. |
| `<MODEL>` | Model name, or inherit to follow a channel's configured model. |

### `krabb session cancel`

Cancel an active session turn.

```text
krabb session cancel [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | Session ID, as `krabb session list` shows it. |

### `krabb session delete`

Delete a session and reclaim its worktree.

```text
krabb session delete [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | Session identifier. |
| `-y, --yes` | Skip the confirmation prompt. |

## `krabb delivery`

Manage pending channel deliveries.

```text
krabb delivery [OPTIONS] <COMMAND>
```

### `krabb delivery list`

List pending and uncertain deliveries.

```text
krabb delivery list [OPTIONS] [PAGE]
```

| Argument | Description |
| --- | --- |
| `<PAGE>` | Page number to display. |
| `--json` | Print every page as JSON. |

### `krabb delivery retry`

Retry a delivery explicitly.

```text
krabb delivery retry [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | Delivery ID, as `krabb delivery list` shows it. |
| `-y, --yes` | Skip the confirmation prompt. |

### `krabb delivery drop`

Drop one delivery or all matching deliveries without retrying them.

```text
krabb delivery drop [OPTIONS] [ID]
```

| Argument | Description |
| --- | --- |
| `<ID>` | Delivery identifier. |
| `--all` | Drop every matching pending or uncertain delivery. |
| `--channel <CHANNEL>` | Limit --all to this channel plugin. |
| `-y, --yes` | Skip the confirmation prompt. |

## `krabb schedule`

Schedule and manage autonomous agent tasks.

```text
krabb schedule [OPTIONS] [COMMAND]
```

### `krabb schedule add`

Propose a one-time or recurring task.

```text
krabb schedule add [OPTIONS] [VALUES]...
```

| Argument | Description |
| --- | --- |
| `<VALUES>` | The task and its options. Run `krabb schedule help` to list them. |

### `krabb schedule list`

List scheduled tasks.

```text
krabb schedule list [OPTIONS] [VALUES]...
```

| Argument | Description |
| --- | --- |
| `<VALUES>` | The task and its options. Run `krabb schedule help` to list them. |

### `krabb schedule approve`

Approve and activate a task.

```text
krabb schedule approve [OPTIONS] [VALUES]...
```

| Argument | Description |
| --- | --- |
| `<VALUES>` | The task and its options. Run `krabb schedule help` to list them. |

### `krabb schedule run`

Run an active task now.

```text
krabb schedule run [OPTIONS] [VALUES]...
```

| Argument | Description |
| --- | --- |
| `<VALUES>` | The task and its options. Run `krabb schedule help` to list them. |

### `krabb schedule retry`

Retry a task paused after failure or skipped while offline.

```text
krabb schedule retry [OPTIONS] [VALUES]...
```

| Argument | Description |
| --- | --- |
| `<VALUES>` | The task and its options. Run `krabb schedule help` to list them. |

### `krabb schedule pause`

Pause an active task.

```text
krabb schedule pause [OPTIONS] [VALUES]...
```

| Argument | Description |
| --- | --- |
| `<VALUES>` | The task and its options. Run `krabb schedule help` to list them. |

### `krabb schedule resume`

Resume a paused task.

```text
krabb schedule resume [OPTIONS] [VALUES]...
```

| Argument | Description |
| --- | --- |
| `<VALUES>` | The task and its options. Run `krabb schedule help` to list them. |

### `krabb schedule cancel`

Cancel a task.

```text
krabb schedule cancel [OPTIONS] [VALUES]...
```

| Argument | Description |
| --- | --- |
| `<VALUES>` | The task and its options. Run `krabb schedule help` to list them. |

### `krabb schedule history`

Show task execution history.

```text
krabb schedule history [OPTIONS] [VALUES]...
```

| Argument | Description |
| --- | --- |
| `<VALUES>` | The task and its options. Run `krabb schedule help` to list them. |

## `krabb memory`

Search and manage scoped agent memories.

```text
krabb memory [OPTIONS] [ARGS]...
```

| Argument | Description |
| --- | --- |
| `<ARGS>` | The plugin's command and its arguments. Run it with `help` to list them. |

## `krabb tui`

Open the Krabb terminal interface.

```text
krabb tui [OPTIONS] [ARGS]...
```

| Argument | Description |
| --- | --- |
| `<ARGS>` | The plugin's command and its arguments. Run it with `help` to list them. |

## `krabb data`

Explore and manage structured SQLite data.

```text
krabb data [OPTIONS] [ARGS]...
```

| Argument | Description |
| --- | --- |
| `<ARGS>` | The plugin's command and its arguments. Run it with `help` to list them. |
