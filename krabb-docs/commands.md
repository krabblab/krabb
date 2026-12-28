# Commands

This guide explains how CLI, daemon, plugin, and terminal commands behave.

The [Command Reference](reference.md) lists every built-in command with its arguments and
options, generated from the CLI. Installed plugins add commands of their own, which
`krabb help` lists:

```text
krabb <id> setup [--no-activate] [--from-env] [--json]
krabb <plugin-command> [arguments...]
```

## Table Of Contents

- [Command Tree And Help](#command-tree-and-help)
- [Shell Completion](#shell-completion)
- [Output And Logging](#output-and-logging)
- [Confirmation And File Operations](#confirmation-and-file-operations)
- [Exit Codes And Scripts](#exit-codes-and-scripts)
- [Status And Health](#status-and-health)
- [Terminal User Interface](#terminal-user-interface)
- [Conversation Commands](#conversation-commands)
- [Updates](#updates)
- [Backup And Restore](#backup-and-restore)
- [Plugin Management](#plugin-management)
- [Worktrees](#worktrees)
- [Memory](#memory)
- [Structured Data](#structured-data)
- [Sessions And Deliveries](#sessions-and-deliveries)
- [Scheduling](#scheduling)
- [Initialization And Service Management](#initialization-and-service-management)
- [Providers And Agent Interoperability](#providers-and-agent-interoperability)
- [Workspace Ownership](#workspace-ownership)
- [Request Recovery](#request-recovery)
- [Deferred Task Resume](#deferred-task-resume)
- [Task Inference Grants](#task-inference-grants)

> [!NOTE]
> An omitted provider or model inherits environment and TOML defaults, following
> [CLI arguments > environment > config.toml](configuration.md#provider-and-model-precedence).
> With no configured model, the selected provider's small default is used. `--model default`
> and `krabb session model <id> default` choose that explicitly, and legacy `unset` sessions
> are also accepted. See [default models](providers.md#default-models).

## Command Tree And Help

`krabb help` and `krabb --help` group commands into three kinds:

| Kind | What It Is | Examples |
| --- | --- | --- |
| Native commands | Part of the Krabb CLI, independent of any plugin. | `init`, `doctor`, `plugin` |
| Capability commands | Native commands for a Krabb-managed capability, listed in help when usable. A plugin may implement the capability underneath. | `delivery` needs a channel, `schedule` the scheduler, and `memory`, `tui`, and `data` their plugins. |
| Plugin commands | Commands a plugin declares, and setup shortcuts. Listed under Plugin Commands when installed. Krabb handles setup, and custom commands run in the plugin. | `codex`, `telegram`, `anthropic` |

- `ask` is a native command that is always listed. It reports an actionable error when no
  model is ready.
- SQLite's `data` command is a first-party conditional command: the runtime exposes it when
  SQLite is installed, and routes its data operations to the plugin. The agent-facing data
  tool uses the same conditional capability.
- `krabb service` prints service help. Use `krabb service status` for its current state.
- `krabb --version` and `krabb version` are equivalent.

### Setup Shortcuts

Installed plugins that declare secrets or settings get the host-owned `setup` subcommand:
`krabb telegram setup`, `krabb anthropic setup`, and `krabb codex setup` all use the same
secure prompt and credential file.

- Existing plugin commands, such as `krabb codex login`, keep their provider-specific
  behavior.
- `krabb plugin setup <id>` also works when the plugin ID cannot be a shortcut.
- Setup needs a terminal, and accepts no token argument or piped secret.
- It asks one numbered question per secret or setting, says what each is for and where to
  get it, and hides secrets as you type.
- Press Enter to keep a saved value, or type `-` to clear an optional one. Settings stay
  required unless they declare a default.

[Plugin Setup](authentication.md#plugin-setup) covers storage and activation.

| Command | Also Asks For |
| --- | --- |
| `krabb whatsapp setup` | The phone number ID, the Graph API base URL, and the listener address. Press Enter to accept the listener's `127.0.0.1:8787` default. Saved settings apply when the plugin starts or reloads. |
| `krabb ollama setup` | The host, by default `https://ollama.com`. For a local server, leave the API key empty and enter `http://127.0.0.1:11434`. A saved host change reloads the plugin without reinstalling the service, once any host environment override is removed. See the [Ollama guide](../krabb-plugins/intelligence/ollama/README.md). |
| `krabb local setup` | The server address. Press Enter to keep `auto`, which finds a server on its usual port, or enter an address such as `http://127.0.0.1:8000/v1`. `krabb local models` lists the models the server offers. See the [local server guide](../krabb-plugins/intelligence/local/README.md). |

### Discovery Errors

- Command discovery waits up to five seconds for concurrent metadata access. If the metadata
  stays locked or cannot be read, the command exits with an error. It never reports success
  without running the requested plugin command.
- An unknown command exits with an error that points to `krabb --help`, which also lists
  commands from installed plugins.

[Architecture And Interfaces](../krabb-handbook/principles.md#architecture-and-interfaces)
covers the boundary between the core library, the runtime, and plugins.

## Shell Completion

`krabb completion <shell>` writes a completion script to standard output, for Bash, Fish,
PowerShell, or Zsh. The script completes the executable that generated it, so
`krabb completion <shell>` completes `krabb`.

Redirect it to the shell's completion folder, or source it as the shell expects:

```sh
krabb completion bash > ~/.local/share/bash-completion/completions/krabb
krabb completion zsh > ~/.zfunc/_krabb
krabb completion fish > ~/.config/fish/completions/krabb.fish
```

```powershell
krabb completion powershell >> $PROFILE
```

## Output And Logging

| Flag | Effect |
| --- | --- |
| `--json` | Writes structured results to stdout. Diagnostics go to stderr, and failures return a JSON error on stderr. |
| `--verbose` | Shows progress and nested error causes. |
| `--debug` | Also prints internal diagnostics. |
| `--help`, `-h`, `-H` | Shows command help. |
| `--version`, `-v`, `-V` | Prints the version. |

- Plugin commands send stream notifications, device login instructions included, to stderr,
  and only the final structured result to stdout. ACP puts its answer in the result's `text`
  field.
- Multiline CLI error details stay flush left, for easy reading and copying.

### Logs

Application logs are stored under `KRABB_HOME/logs/`. They hold Krabb's own messages down to
`debug`, and other libraries' from `info`.

| Variable | Effect |
| --- | --- |
| `KRABB_LOG` or `RUST_LOG` | Filters the logs, such as `KRABB_LOG=trace` for everything. |
| `KRABB_LOG_FORMAT=json` | Writes JSON logs. |
| `KRABB_LOG_STDERR=1` | The daemon also writes its logs from `info` to stderr, as the container image does. |

Lines logged while Krabb works on a background task carry its ID, such as `task-12`, and
lines logged while it answers a channel message or sends a reply carry the delivery ID.
Task IDs come from `/task list`. A delivery ID names its channel and message, such as
`telegram-482`, or begins with the task it reports for, such as `task-12-event-4`, so
searching for a task's ID also finds its replies. To follow one request:

```sh
grep 'task-12' "$KRABB_HOME/logs/2026-12-12.log"
jq 'select(.task == "task-12" or .delivery == "telegram-482")' "$KRABB_HOME/logs/2026-12-12.jsonl"
```

Plugin stderr lines carry the plugin's name. They also carry the task or delivery ID of their
call, unless two calls could own the line.

> [!NOTE]
> WebSocket transport internals are always kept out of files and stderr, even at debug
> level, because they can contain credentials and message payloads.

[Configuration](configuration.md) covers log paths and settings.

## Confirmation And File Operations

Destructive or duplicate-prone commands ask first in an interactive terminal.

| Flag | Effect |
| --- | --- |
| `--yes`, `-y` | Skips the question. With `--json` or non-terminal input, it is required for operations that need confirmation. |
| `--force` | Allows replacing existing configuration, Krabbfiles, or service definitions. |

### Import

- Import reports a missing Krabbfile with its expected path.
- It validates TOML before changing local state, and a malformed Krabbfile reports the line
  and column of the parse error.
- `--path <PATH>` imports a different file.
- It lists what it would change before it asks, and `--force` allows changing an existing
  configuration.
- The Krabbfile replaces the settings: what it leaves out is removed. Client tokens and saved
  approvals stay while what they were given for does, as
  [What Stays](krabbfile.md#what-stays) explains.
- A running Krabb restarts to use the new configuration. If anything fails, everything goes
  back to how it was.
- Importing what is already there changes nothing, so it needs neither `--force` nor an answer.
- With `--json`, `status` is `imported`, or `unchanged` when there was nothing to do, and:

| Field | Holds |
| --- | --- |
| `changes` | Each setting's `key`, its `change` (`added`, `changed`, or `removed`), and its values `before` and `after` when it changed. |
| `plugin_changes` | The plugins `added` and `replaced`, with what each one `was`, and the `unnamed` ones that stay. Sources come without user, password, and query. |
| `approvals` | Each approval `added`, `forgotten`, or `kept`, with its conversation and what it allows, the `ignored` ones of the Krabbfile that an earlier import forgot or somebody removed, and the `unplaced` ones for a conversation that is not set up here as in the file. |
| `clients` | The clients whose token was `kept` or `removed`, and whose access `changed`. |
| `channels` | The channels that are `closed`, answer in groups only, or are `open` to anybody. |
| `missing_plugins` | Each `capability` whose chosen `plugin` is not installed. |
| `recovered` | What became of an earlier import that was [cut off](krabbfile.md#validation-and-import): `undone` with what was `left` as it is and what was `dropped` but is still in the file `saved`, `kept`, or `set_aside` with where it was `saved`. None is `null`. |
| `restarted` | Whether Krabb restarted, which it also does with `unchanged` after an import that was cut off. |

### Export

`krabb export` writes `./Krabbfile` by default.

- Choose another location with a positional folder, such as `krabb export .`, or with
  `--path <PATH>`. An existing folder receives a `Krabbfile`, and a new path is the exact
  output filename.
- With no local config or plugin lock, export uses the default config and an empty plugin
  list.
- If the output Krabbfile already exists, export stops without changing it. Pass `--force` to
  overwrite it.

## Exit Codes And Scripts

| Code | Meaning |
| --- | --- |
| `0` | The command succeeded, or you declined a confirmation prompt, and the output says the action was cancelled. |
| `1` | The command failed, including a prompt that could not be shown because input is not a terminal or `--json` was passed. |
| `2` | The arguments were invalid, such as an unknown option or a missing value. |
| `141` | The program reading the output stopped early, as in `krabb status \| head`. |

### Commands That Ask First

Scripts should pass `--yes` to these, since without a terminal they fail with exit code `1`
instead of waiting. Some appear only when the plugin that provides them is installed.

- `krabb init --force`, when it resets an existing home
- `krabb hatch --undo`
- `krabb import`
- `krabb update` and `krabb update --rollback`
- `krabb migrate --finish`
- `krabb plugin install`, when it replaces installed plugins
- `krabb plugin uninstall`
- `krabb session delete`
- `krabb delivery retry` and `krabb delivery drop`
- `krabb schedule approve`
- `krabb service uninstall`

Two commands preview instead of failing:

- `krabb plugin update` without `--yes` only previews changes with `--json`, or when input or
  error output is not a terminal.
- `krabb update --json` without `--yes` prints the preview without applying it.

### Output Outside A Terminal

- Errors go to standard error. With `--json`, results go to standard output.
- Output is plain whenever it is not a terminal: no colors, no help banner, and progress
  printed once as a line, or left out, rather than redrawn.
- `NO_COLOR` and `TERM=dumb` also turn colors off in a terminal, and `TERM=dumb` stops
  progress from redrawing.
- Text from plugins and models shows control characters as `�`, so it cannot move the cursor
  or change the terminal.
- Each command that supports `--json` prints exactly one JSON document, even when it also
  stops or starts the service, as `krabb service uninstall` and `krabb update` do.
- **JSON fields are stable.** A field keeps its name and meaning: new fields may appear, and
  renaming or removing one follows the [deprecation policy](../DEPRECATIONS.md).
- A failure, invalid arguments included, prints one `{"error": ...}` document on standard
  error.
- CLI results and errors never wrap commands or paths, so they stay whole and copyable in
  narrow terminals.

## Status And Health

`krabb status` prints installation health, the runtime state, intelligence, channels, the
version, and the installed plugin count. It also shows the latest backup, how many tasks are
unfinished in each state, and the concurrency limits in effect, which follow the CPU's cores
unless `[concurrency]` sets them.

| Daemon | Capability Lists |
| --- | --- |
| Running | Reflect its loaded plugins, every active channel included, whatever the CLI's environment. |
| Stopped | Use locally available credentials and settings, which do not prove live connectivity. |

### What Health Checks

- Configuration, the selected intelligence plugin, and command conflicts.
- Channels are optional for local CLI and TUI use. If any channel is installed, health needs
  at least one ready channel, and an explicit `KRABB_CHANNEL` needs that channel.
- Failed checks appear in `health_details`, and under "Needs attention" in the text output.

### Result Screens

Result screens share one layout, as `krabb status` shows:

```text
Krabb 0.1.0 is healthy
├─ Runtime: stopped
├─ Intelligence: configured (codex)
├─ Channels: not configured
└─ Plugins: 1 installed
   └─ codex: configured

Start codex with `krabb service start`.
```

1. A headline sentence.
2. A tree of parts and their details.
3. When something is left to do, one sentence naming the command to run next.

- `krabb doctor`, `krabb service status`, and `krabb init` follow the same layout.
- Empty plugin, session, schedule, and delivery lists say so in one line, and end with how to
  add one when there is something to add.
- The TUI words them the same way, and uses the same terms, Runtime and Intelligence.

### Plugin States

Each installed plugin is listed with its state. The first command that moves a plugin forward
is the next action, and `--json` lists each plugin's `next`.

| State | Meaning | Next Action |
| --- | --- | --- |
| `needs setup` | Required secrets or settings are missing. | `krabb plugin setup <id>` |
| `configured` | Setup is complete, and the daemon is stopped. | `krabb service start`, or `krabb service install` |
| `missing program` | A program the plugin runs, such as `signal-cli`, is not on the daemon's `PATH`. | The plugin's install help |
| `failed to start` | The daemon is running but did not load the plugin, and the reason is shown. | `krabb plugin setup <id>` when a credential was rejected, otherwise `krabb service restart` |
| `restart needed` | The daemon opened or closed the channel before its configuration changed. | `krabb service restart` |
| `closed` | The daemon loaded the channel, but the configuration does not say who may write there, so it accepts no messages. | `krabb config set channels.<id>.owner=<your ID>`, then a restart |
| `groups only` | The channel lists groups and names nobody, so it answers there and ignores direct messages. | `krabb config set channels.<id>.owner=<your ID>`, then a restart |
| `ready` | The daemon loaded the plugin. Clients are ready once set up. | None |

### JSON Output

| Field | Holds |
| --- | --- |
| `intelligence`, `channels` | Capability objects, each with a `status` and a `plugins` array. |
| `plugin_states` | Each plugin's `id`, `state`, `reason` (why it failed to start, or `null`), and `next` step, which is `null` when ready. |
| `backups` | The `count` of backups, the `newest` one's `name`, `created` time, and `status`, and how many retention will `keep`; `null` when the backups folder cannot be read. |
| `tasks` | Unfinished tasks counted by state, such as `{"running": 1, "paused": 2}`; `null` when the sessions index cannot be read. |
| `concurrency` | The effective `workers`, `schedules`, and `calls` limits. |

> [!IMPORTANT]
> The former `messaging` key is now `channels`. Update scripts that read it.

### Bug Report Bundles

`krabb doctor --bundle <file>` writes one JSON document, at most 10 MB, to attach to a bug
report.

| It Holds | It Never Holds |
| --- | --- |
| The version, OS, and folders. | Conversations. |
| The doctor checks. | Workspace or media files. |
| Which settings are set, with values only for the provider, model, approval, update, shell, tools, and preset. | Credentials. |
| Installed plugin versions, and what a running daemon loaded or failed to start. | Message text. |
| Each task and delivery, by ID and status. | |
| The end of the logs. | |
| Saved [crash reports](troubleshooting.md#crash-reports). | |

- Its health is `healthy` only when the local checks pass and the running daemon started
  every plugin. Otherwise it is `degraded`, with each reason.
- Delivery and task log lines carry `delivery=` and `task=`, so a bundle's logs match its
  entries.
- Secrets in log lines are redacted, and your home folder is shown as `~`.

> [!WARNING]
> Read a bundle before you share it, since logs can still name chats or files.

## Terminal User Interface

`krabb tui` needs the daemon: use `krabb service start`, or run `krabb-daemon` in the
foreground. A service that runs but still starts its plugins gets up to 30 seconds to answer.

### One Prompt

`krabb tui --once "prompt"` sends one prompt without opening the full-screen client. Pass
`--session` to continue an existing session. When a request stops without an answer, such
as at a turn limit, it prints why and exits with a failure status.

> [!NOTE]
> Nobody can approve a tool action during `--once`, so it denies each one at once, and the
> reply says to approve actions in the interactive `krabb tui`.

### Formatting

- Interactive replies render emphasis, inline code, headings, and code panels with terminal
  styles. Links keep visible URLs.
- Formatting also applies to streamed replies and saved history.
- `--once` keeps its plain output.

### Commands

The TUI supports `/help`, `/status`, `/model`, `/session`, `/workspace`, `/approvals`,
`/queue`, `/schedule`, `/memory`, `/data`, `/plugin`, `/search`, `/settings`, and `/setup`.
`/help` lists the commands available in the current session.

- `/data value` manages simple session-scoped values.
- `/data database`, `/data table`, and `/data column` manage structured records.
- `/store` remains as a compatibility alias.

The [TUI guide](../krabb-plugins/clients/tui/README.md) covers controls, sessions, and client
commands.

### Saved Tasks

To manage a saved task, ask in your own words: the model controls tasks in this conversation.
Exact commands also work while the model is busy or unavailable:

| Command | Effect |
| --- | --- |
| `/task` | Lists unfinished tasks in this conversation with their state and ID. |
| `/task pause\|resume\|cancel <id>` | Controls one task. |
| `/task approve\|deny <id>` | Decides a saved action. Only the user can. |
| `/task steer <id> <instruction>` | Adds a clarification to the task's goal. |
| `/task defer <id> <time> <timezone>` | Resumes the task at an exact time. |
| `/task extend <id> <minutes>` | Raises the task's inference allowance. |

- Only the saved action runs after approval, and cancellation discards it.
- Task results still arrive in the conversation where the work began.

### The Queue

You can keep typing while a response runs. Like a chat channel, the TUI queues each message
in the session's bounded queue, shows its position, and starts it after the turns ahead.

| Action | Effect |
| --- | --- |
| `/queue` | Lists queued messages. |
| `/unqueue <position>` | Cancels one before it starts. |
| Esc | Interrupts the current turn, and keeps the queue. |
| Closing the TUI | Leaves the turn running. Reopening it shows the reply and the remaining queue. |

### Shell Commands

Typed `!command` shells need `clients.tui.shell`, and run on the host in the workspace.

| Platform | Containment |
| --- | --- |
| Linux, macOS | Their own process group. Linux also blocks process-group and session changes. |
| Windows | A Job Object. |

- Krabb removes its credential variables from the command's environment.
- On macOS and other non-Linux Unix, a descendant that starts its own session or process
  group survives cancellation, and setuid programs keep their privileges.
- Esc waits for process cleanup before completing cancellation, and the next command gets a
  fresh cancellation token.

## Conversation Commands

The same commands work in every channel and client, with or without a command menu:

| Where | How |
| --- | --- |
| Telegram, Discord | Type them as messages, or pick them from the command menu. |
| Slack | Use `/krabb <command>`, since Slack reserves short names such as `/status`. |
| Signal, WhatsApp, LINE | No menu. Typed commands work the same way. |

| Command | Effect |
| --- | --- |
| `/help` | Lists the commands available here. |
| `/help <command>` | Shows how to use one command. |
| `/status` | Shows this conversation's model, activity, and context use. |
| `/model` | Shows this conversation's model. |
| `/model list [part]` | Lists the available models, or those with a part in their name. |
| `/model <model>` | Switches to this model. |
| `/session` | Shows this conversation's size and the session commands. |
| `/session new` | Starts a new conversation. |
| `/session cancel` | Cancels the current reply. |
| `/session clear` | Deletes this conversation's history. |
| `/again` | Answers the latest question again, when its reply used no tools. |
| `/compact` | Summarizes older messages to free the model's context. |
| `/hatch <what to change>` | Changes Krabb's name, personality, or writing style. |
| `/hatch undo` | Goes back to the previous personality. |
| `/task` | Lists background tasks. |
| `/task pause <id>`, `/task resume <id>`, `/task cancel <id>` | Controls a task. |
| `/task approve <id>`, `/task deny <id>` | Decides a task's pending action. |
| `/task steer <id> <instruction>` | Gives a task new instructions. |
| `/task defer <id> <time> <timezone>` | Runs a task later. |
| `/task extend <id> <minutes>` | Gives a task more time. |
| `/workspace` | Shows whether this conversation has its own workspace. |
| `/approvals` | Lists actions waiting for approval here, and each role's preset. |
| `/access` | Shows what each role may do in this channel. |
| `/access <role> <preset>` | Changes what a role may do in this channel. |
| `/access <role> <preset> <admin level>` | Also sets the role's administrator level. |
| `/memory <query>` | Searches memories available here. |
| `/data` | Lists saved databases. |
| `/data <database>` | Lists one database's tables. |
| `/plugin` | Lists the active plugins. |
| `/update` | Shows what the newest Krabb release changes. |
| `/update <code>` | Installs it, with the code the preview gave. |
| `/schedule` | Lists scheduled work, in local clients only. |

### Who Answers

Krabb answers these itself, without an intelligence turn, so they also work while a reply
runs or the provider is unavailable.

> [!NOTE]
> `/compact`, `/again`, and `/hatch` are the exceptions: they need the model, so send them
> again once the current reply finishes. So does `/update`, since its preview downloads the
> release.

### Who Can Use Them

- Channel users never gain local operator authority.
- Commands act only on the sender's own conversation.
- `/memory` and `/data` need the conversation's tool access, and `/schedule` is limited to
  local clients.
- `/hatch` changes Krabb everywhere, so only the CLI, the TUI, and the channel's configured
  `owner` can use it. The same goes for changing access with `/access` and updating Krabb
  with `/update`, which a channel's owner sends in a private chat.
- A change above a role's default states its risk, and needs `confirm` at the end.
- `/model <model>` affects only this conversation.

[Access](access.md) explains roles, presets, and what each allows.

### Session Commands

- `/session new` archives the earlier messages. An archive counts as one of the 100
  conversations Krabb keeps, and without room for it the conversation stays as it is.
- `/session clear` deletes history only after the same sender repeats it with the four-digit
  code it returns, within two minutes.
- `/compact` replaces all but the last two exchanges with a summary in what the model sees.
  The stored history is unchanged. Messages from other chats on the channel are received
  while it summarizes, and answered right after.

### Answering Again

`/again` removes the latest reply and its question, then answers the question as if it had
just been sent, after a failed reply too. It works in chat channels, only for the person who
asked, and refuses when:

- That reply ran any tool, so it never repeats an action.
- The question had attachments.
- A task or schedule notice arrived after the reply.

### Reply Shape

Every reply has the same shape everywhere: a title, a tree of entries like the CLI's, and an
optional closing line.

- Channels show the tree in a monospace block, so it stays aligned.
- A reply too long for one message arrives in several, each with its title and only whole
  entries.
- The TUI answers `/access` with the same reply as the channels.
- Local clients that run commands through the daemon's `command.run` get the text and the
  same reply as data, to draw it themselves: `title`, `branches` with `label` and `details`,
  and `note`.

### Asking In Your Own Words

You can also ask in your own words and any language, such as "start a new conversation" or
"which model are you using?". The model then uses the same commands through the
`conversation_command` tool.

The model cannot do these, and relays the exact command to send instead:

- Cancel its own reply.
- Compact, or answer again.
- Change its own personality.
- Confirm `/session clear`.
- Approve or deny a task's saved action.

A new conversation it starts begins after its current reply.

### Text That Looks Like A Command

- Text that only looks like a command, such as `/usr/bin/env`, stays an ordinary message.
- In Telegram groups, `/status@your_bot` is answered only by the bot it names.
- Native commands and bot-addressed commands count as a mention for
  `channels.<id>.mention`.

## Updates

```sh
krabb update [<version>|--stable|--unstable] [-y|--yes]
krabb update --rollback [-y|--yes]
krabb update --write-lockfile <FILE>
krabb update --lockfile <FILE> [-y|--yes]
krabb update --check
krabb update --pause|--resume|--snooze <DURATION>
```

`krabb update` moves the CLI and daemon forward to one release on the channel Krabb follows,
the newest one unless a version is given.

| Channel | Takes |
| --- | --- |
| Stable | Stable releases. |
| Unstable | The newest release or release candidate from the GitHub release list. |
| Mainline and next | Fetch `main` or `next`, and build its newest commit when it builds on the installed one. Versions and channel switches are refused. |

- Krabb records the channel at installation. One installed before that follows the channel
  its version implies.
- `--stable` and `--unstable` switch the channel at once, and move only when it has something
  newer.
- An older version, or a release candidate on stable, is refused with the commands to
  reinstall.

See [Release Channels](workflows.md#release-channels).

### Lockfiles

A lockfile names one version of Krabb and of each official plugin, with the digest of every
published archive. Use it to move several machines to the set you tested on one of them.

```sh
krabb update --write-lockfile krabb.lock    # on the machine you tested
krabb update --lockfile krabb.lock          # on every other machine
```

- The file holds no settings, secrets, or paths, so you can commit it and share it. It works on
  every system Krabb publishes builds for.
- An update from a lockfile installs exactly the versions it names, older plugin versions
  included, or nothing. It stops before changing anything when an archive it downloads has
  another digest. A plugin already at its version is not downloaded or checked again.
- It still previews, asks, keeps a recovery point, and only moves Krabb itself forward.
- Plugins the file does not name stay as they are, and so do plugins from a local build, a
  link, or your own source. Plugins it names that are not installed are not added.
- A Krabb built from source or managed by a package manager refuses the update.
- A lockfile with a release candidate needs the unstable channel. Add `--unstable` to follow it
  and install the locked candidate.
- Later updates follow your settings again. With `updates.plugins = "auto"`, that includes the
  first start after this update, so set it to `prompt` or `off` first to keep the set. Turn off
  [scheduled updates](configuration.md#scheduled-updates) too.

### Checks And Scheduled Updates

`krabb update --check` looks for a newer release without installing it, and says what it
updates and whether Krabb restarts. `krabb update` previews the details before it applies
anything. `krabb status` shows the last result, which
Krabb refreshes on its own about every six hours.

With `updates.krabb = "auto"`, Krabb runs this same update in its maintenance window. See
[Scheduled Updates](configuration.md#scheduled-updates).

| Command | Effect |
| --- | --- |
| `--pause` | Stops scheduled updates until `--resume`. |
| `--resume` | Starts them again, also after a failed update or one waiting for new access. |
| `--snooze <DURATION>` | Skips them for a while, such as `3d` or `12h`. |

Before stopping a running service, any update waits up to `updates.wait` minutes for replies
and task steps in flight. A manual update then goes ahead, and work still running pauses and
resumes after it. A scheduled one waits for the next window, so a reply waiting for your
approval holds it until you answer.

### From A Chat

The CLI, the TUI, and a channel's `owner` in a private chat can update Krabb with `/update`:

1. `/update` downloads and verifies the newest release on Krabb's channel, as `krabb update`
   does, and shows the versions, plugin changes, new access, and the restart.
2. `/update <code>` from the same sender within two minutes starts it. The code approves the
   new access the preview showed, and an update that asks for anything else stops with nothing
   changed.
3. Krabb runs the update outside its own service, so stopping the service does not stop the
   update. When the update ends, Krabb posts the result in that chat as a System message.

- Asking in your own words gets a pointer to `/update`. The model never confirms an update.
- `krabb update` refuses to run from the agent's own shell commands, because it would stop the
  service the agent runs in.
- Builds from a branch and package-manager installations update from a terminal, as before.

### Plugins In An Update

Releases contain only the host, and plugins keep their own versions.

- Every official plugin moves to the newest version the new host supports, in the same
  transaction. Exceptions: one that still loads and is pinned to a version or revision, or
  one no longer in the plugin index.
- An official plugin with no compatible version, or a linked or custom-source plugin the new
  host cannot load, stops the update with the installation unchanged.
- Each updated plugin must pass a start check on the new host. One that fails keeps its
  installed version when the new host still loads it, with the reason shown. Otherwise the
  whole update rolls back.
- On a system install, root does not run plugins, so `sudo krabb update` runs each start
  check as the service account and acts only on its result. On Windows, an administrator's
  update skips the check, and the service names any plugin it could not load.
- After the update, in a terminal, Krabb runs `krabb plugin update` so you can review and
  apply changes to linked and custom-source plugins. Without a terminal, or with `--json`, it
  reports them as pending. Either way, the new version stays installed.

### Before Anything Changes

Krabb downloads and verifies the release, and runs the new host once. The update stops on:

- A truncated or mismatched download.
- Too little free disk space for the recovery point and new files plus 64 MiB, with the
  missing amount named.
- A plugin that cannot read its saved state.

It then previews versions, plugin permission, capability, secret, and state changes, home
migrations, and the service interruption.

| JSON Field | Holds |
| --- | --- |
| The preview | Printed with `--json`, and applied only with `--yes`. |
| `unloaded` | Plugins that did not load after the update. |
| `service_definition` | A refreshed or failed service definition, or null when it did not change. |

Both fields are null when the target release predates this report.

### Applying An Update

After approval, Krabb:

1. Stops a running service.
2. Saves a recovery point under `updates/recovery`, with the previous binaries, service
   definition, configuration, plugins, and state. Saved credentials, `data/media`, and
   `data/workspaces` are not copied.
3. Installs the staged plugins with the new host, and migrates the home.
4. Rewrites an installed service definition an older release wrote in an older format,
   keeping its executable and environment. A definition you edited by hand is never
   rewritten.
5. Restarts a previously running service, which must answer within 60 seconds. A stopped
   service stays stopped.

- Plugins you detached stay detached.
- Every plugin that was loaded must load again within 60 seconds. One that does not is
  reported with its next step, and the new version stays installed.
- Any other failure restores the recovery point and the service state.

### Interrupted Updates

If the update is cut off, such as by a closed terminal, a crash, or power loss, the next
`krabb` command or daemon start settles it. `krabb version`, `krabb completion`, and
`krabb update --rollback` do not.

- While an update or its activation still runs, other commands ask you to try again.
- When the new version had finished activating, it is kept. Otherwise the recovery point is
  restored.
- Either way, a service that ran before the update runs again.
- Krabb says what it did. For a week, `krabb status` shows it as `Interrupted update`, with
  `krabb update` to try again when it was undone.
- `--json` reports it as `recovered`, with `from`, `to`, the `kept` version, whether it was
  `restored`, and the time `at` in Unix seconds.
- A record that names another release, such as one you reinstalled by hand, is left for
  `krabb update --rollback`, which asks first.

### Rolling Back

`krabb status` shows a retained recovery point. `krabb update --rollback` restores it,
without the network or the new daemon.

- If the new `krabb` cannot run, start `updates/recovery/bin/0/krabb update --rollback` from
  the Krabb home instead.
- After an accepted update, rollback replaces conversations, tasks, settings, and plugins
  changed since then, and asks first. Credentials are kept.
- Plugins uninstalled since the update come back without their sharing grants or
  credentials, and the rollback prompt lists them.

> [!IMPORTANT]
> Downgrades to other versions are not supported. Stop a daemon running outside the service
> before an update.

## Backup And Restore

```sh
krabb backup create [--to <folder>] [--offline] [--include-secrets] [--exclude workspace,media]
krabb backup list [<page>] [--page-size <n>]
krabb backup show <backup>
krabb backup verify <backup>
krabb backup restore <backup> [-y|--yes]
krabb backup remove <backup> [-y|--yes]
krabb backup prune [--keep <n>] [-y|--yes]
```

### Creating A Backup

`krabb backup create` copies the configuration and data into a new folder, by default
`backups/krabb-<time>` in the data folder, with a manifest that records every file's size and
SHA-256. Logs, caches, update staging, and earlier backups are left out.

| Option | Effect |
| --- | --- |
| `--to <folder>` | Writes the backup somewhere else. |
| `--exclude workspace,media` | Leaves out the workspace and `data/media`, when you keep them elsewhere. |
| `--offline` | Copies plugin programs too, so restoring needs no download, on the same OS and architecture. |
| `--include-secrets` | Seals credentials into `secrets.json` with a passphrase of at least 8 characters, typed twice or taken from `KRABB_BACKUP_PASSPHRASE`. Restore asks for it, or reads the same variable. |

- Plugins are recorded by version, and restore installs them again from the plugin index.
  Linked and custom-source plugins can only come back with `--offline`.
- Credentials stay out by default, since their key is kept in this machine's keyring.
- The Codex folder of a system service, with its sign-in, always stays out. After a restore on
  another machine, sign in again with `krabb codex login` (`sudo krabb codex login` on Linux and
  macOS).
- The tokens given with `krabb mcp add --token` always stay out, also with `--include-secrets`.
  Restore keeps the ones this machine has for the same server and address, and names the servers
  that need theirs again. When it would lose a token, it first moves the current servers to
  `servers.json.before-restore-<time>` in their folder. A secret in the address, or in the arguments of a `--command`, is copied like the rest
  of a server.

> [!WARNING]
> Backups made by 0.1.4 or earlier can hold two kinds of secrets in readable form: the Codex
> sign-in of a system service, in `data/codex`, and the tokens of MCP servers, in
> `data/data/plugins/mcp/servers.json`. Keep them private, or delete them once you have a newer
> one. When somebody else could read one, run `krabb codex logout` and sign in again, and replace
> each token where you got it.

#### While The Daemon Runs

The running daemon makes the backup itself:

- Conversations wait for the copy of their saved state, rather than being torn by it.
- Plugins that keep saved state, such as memory and SQLite, pause their writes. Requests to
  them wait for the copy rather than being dropped.
- A plugin that does not pause is copied while it runs, and named in the result.

### Inspecting Backups

| Command | Shows |
| --- | --- |
| `krabb backup list` | The backups in the backups folder, newest first, 5 to a page unless `--page-size` says otherwise. |
| `krabb backup show <backup>` | What one holds, as a tree, with the size of its configuration, state, plugins, workspace, and media, without restoring anything. |
| `krabb backup verify <backup>` | Checks that every file is present and unchanged, by hash. |

- The list shows when and by which Krabb each backup was made, its size, what it holds
  besides the configuration and state (sealed credentials, workspace, media, plugin
  programs), and whether every file it lists is there with its size.
- A backup being written or restored shows as such.
- A `<backup>` is a name from the list, or a path to a backup folder.

### Restoring

`krabb backup restore` verifies first, needs the daemon stopped, and previews what it
replaces.

1. A home in use is backed up to its backups folder before restore replaces its
   configuration and data.
2. Restored credentials are added to the ones already on this machine.
3. Plugins the backup recorded are installed again, then their saved settings and grants come
   back. Plugins the backup does not list are removed.

Files are checked against the manifest again as they are copied, and restore never writes
through a link.

Restore also runs when Krabb cannot open the home: when it was used by a newer Krabb, or a
migration was interrupted or could not be put back.

- An unfinished migration's journal and recovery point move into the `migration` folder of
  the safety backup, so the restored home opens and nothing of the old one is lost.
- A backup from an older Krabb is brought up to this version's schema once restored.
- When the home cannot be backed up first, nothing is restored, and the error says why.

### Keeping And Removing

- Krabb keeps the newest 7 backups in the backups folder, or as many as `backups.keep` says,
  and deletes older ones it made there after each new backup.
- `krabb backup prune` applies the rule now, or with `--keep <n>` another number, and asks
  first. `0` keeps them all.
- `krabb backup remove <backup>` deletes one backup after asking, or at once with `--yes`. It
  deletes only backups in the backups folder, and refuses one being written or restored.
  Pruning skips those until the next run.

> [!TIP]
> A backup is the whole home. To share settings without conversations, plugins, or
> credentials, export a [Krabbfile](krabbfile.md) with `krabb export` instead. It holds the
> configuration and plugin list, never credentials.

## Plugin Management

```sh
krabb plugin list [page]
krabb plugin check <id> --for <capability>
krabb plugin use <id> --for <capability> [--also]
krabb plugin install <id>[@<version>|@latest]... [--source <path-or-url>] [--revision <rev>] [--link] [--unstable]
krabb plugin versions <id>
krabb plugin update
krabb plugin uninstall <id>...
krabb plugin detach <id>
krabb plugin attach <id>
```

| Command | Alias |
| --- | --- |
| `plugin install` | `add` |
| `plugin uninstall` | `remove` |
| `plugin detach` | `stop` |
| `plugin attach` | `start` |

### Installing

Install accepts official IDs, or one explicit source. Installing also activates the plugin,
with no separate attach step.

| Form | Installs |
| --- | --- |
| `<id>` | The newest version in the [plugin index](../krabb-handbook/plugins.md#official-plugin-index) that this host's protocol supports, from any folder, following new versions on `plugin update`. |
| `<id>@<version>` | Any published version, pinned, at your own risk, withdrawn ones included. Versions the host's protocol cannot load are refused. |
| `<id>@latest` | The newest version, and removes the pin. |
| `--unstable` | The newest version, pre-releases included, pinned when it is a pre-release. |
| `--source <path-or-url>` | A local path, a Git revision, or an HTTPS archive with a `#sha256=` digest. |
| `--link` | A local development build. |

- A pre-release of Krabb installs and follows each plugin's newest version, pre-releases
  included, without a pin, with or without `--unstable`.
- `plugin versions <id>` lists every published version with its release date, and marks the
  latest, installed, withdrawn, pre-release, and unsupported ones.
- Installation validates each manifest and stages files before activation. A running daemon
  loads new plugins over local IPC.
- Activation errors print their cause and return a failure exit status.

### Progress

- Interactive install, uninstall, update, and import show an in-place spinner on one terminal
  line, with long messages clipped to fit.
- With stderr redirected, install, uninstall, and update print plain status lines there.
- Update progress covers checking sources, preparing the update, and switching each plugin
  over after its current request, while other plugins and conversations keep running.
- Spinners name the plugin being installed and activated, or removed, and clear before
  prompts and results.
- `--json` suppresses progress messages.
- Results use one-line tree entries. Failed installs and updates point to the current
  application log file, and update previews also show the failure reason.

### Listing And Composition

- `plugin list` shows each plugin's state from `krabb status`, with the reason a plugin failed
  to start and its next step, plus credential setup commands.
- A plugin whose binary is gone is `missing`. With no daemon to ask, the TUI shows
  `installed`.
- `plugin list` and `krabb status` also show each capability's composition, primary, and
  additional plugins.

| Command | Effect |
| --- | --- |
| `plugin use <id> --for <capability>` | Selects the primary plugin for a `primary` capability. |
| `plugin use <id> --for <capability> --also` | Adds a memory or scheduler plugin next to it. |
| `plugin check <id> --for <capability>` | Runs that capability's read-only conformance probes. |
| `plugin check <id>` | Runs the plugin's connection test. |

See [Plugin Composition](../krabb-handbook/plugins.md#plugin-composition).

### Updating Plugins

`plugin update` previews changes, then replaces changed plugins after confirmation.

- The preview lists each version bump and the changes you approve with it: capabilities,
  permissions, secret names, and the plugin's state schema. Setting and command changes
  appear only with `--json`.
- A release that cannot read the installed state is listed as a failed check, and not
  offered.
- These changes need no reinstallation.
- `--yes` accepts the saved preview, and stale or modified candidates are rejected.
- Running plugins keep serving during preparation, and switch over between their requests.
- Each new version must start and complete its handshake in a scratch home before it is
  kept. One that fails is rolled back with its reason shown, and the other plugins still
  update.

[Plugins](../krabb-handbook/plugins.md) covers manifests, permissions, and update behavior.

### Uninstalling

Uninstall accepts several plugin IDs, and confirms the batch once.

- It waits for active work, an in-flight channel poll included, to settle. Idle channel retry
  backoff does not keep it waiting across repeated restart failures.
- The spinner stays visible while one plugin or a batch is removed.

#### Dependent State

The last model or channel plugin can require deleting dependent session or delivery state,
and `--force` with confirmation performs that purge:

- `plugin uninstall telegram --force` also deletes delivery state when Telegram is the last
  channel plugin.
- Removing the last intelligence plugin with `--force` can delete sessions.
- The command confirms this cleanup, and `-y` skips the prompt.
- Dropped delivery history does not block an ordinary uninstall.

#### What Uninstall Revokes

- The saved secrets and settings no other installed plugin declares.
- Sharing grants to or from the plugin in `config.toml`. A local `visibility` list emptied
  this way stays `[]`, so it never starts inheriting top-level grants.

If revocation fails, the plugin stays installed and the error lists what was already removed:
rerun the uninstall to finish. If the copy of its secrets kept for the service cannot be
updated, the plugin is still uninstalled, and the result lists that step with a next action.

| JSON Field | Holds |
| --- | --- |
| `revoked.cleanup` | `complete` or `partial`. |
| `revoked.failures` | Each failed `step`, with its `error` and `next` action. |

> [!IMPORTANT]
> Access outside Krabb, such as environment variables, keys at the provider, and older home
> backups, needs its own cleanup. See [Uninstall](workflows.md#uninstall).

### Detaching For Maintenance

- `plugin detach <id>` waits for active work to finish, and disconnects the plugin from the
  runtime, keeping its files, credentials, and data.
- `plugin attach <id>` brings it back.
- Updates keep a plugin detached. Restarting the daemon or explicitly activating the plugin
  loads it again.
- These commands control daemon-managed plugins, not separately launched CLI clients.

## Worktrees

| To | Run |
| --- | --- |
| Give each Discord conversation, DMs included, its own Git workspace | `krabb worktree setup discord` |
| Do the same for TUI sessions | `krabb worktree setup tui --client` |
| Go back to ordinary storage, keeping old worktrees | `krabb worktree disable discord --force`, with `--client` for a client |

- Setup shows the managed repository under `data/workspaces`, and asks before turning on
  worktrees and initializing its empty Git baseline.
- `--yes` approves setup without a prompt, in JSON mode too.
- `--force` restarts a running daemon.
- Worktrees exclude all visibility grants.

[Visibility And Worktrees](sharing.md) covers scope configuration and tool restrictions.

## Memory

The memory plugin provides
`krabb memory status|search|list|show|remember|edit|forget|audit|converge|learning`.

- `krabb memory help` shows the syntax.
- `krabb memory` reaches the primary memory plugin, and `--plugin <id>` another installed
  memory plugin.
- Learning defaults to `guided`. Autonomous learning is opt-in.

The [Memory plugin guide](../krabb-plugins/memory/README.md) covers scopes and record
behavior.

## Structured Data

When SQLite is installed, `krabb data` reaches the primary store plugin, or the one
`--plugin <id>` names. It creates and inspects logical databases and tables, and inserts,
queries, updates, and deletes structured records.

- `krabb data` without a subcommand, or `krabb data help`, shows the full usage, commands,
  options, and notes.
- Results are human-readable by default. Add `--json` for JSON.
- List results use tree branches, like other Krabb inventories.

### Scopes

- The TUI offers the same operations through `/data`, sharing the active TUI session's data
  with the agent.
- CLI data uses a separate local scope by default. Use `krabb data --scope tui:default ...`
  to inspect that TUI conversation's data.

### Tables

| To | Run |
| --- | --- |
| Add a column to a table created empty | `krabb data column add DB TABLE NAME TYPE` |
| Remove a column | `krabb data column remove DB TABLE COLUMN` |

- JSON schemas stay available for bulk creation.
- Use `text` or `string` for text columns.

The [SQLite guide](../krabb-plugins/sqlite/README.md) covers examples, limits, and column
types.

## Sessions And Deliveries

```sh
krabb session new <id> [--model <name>]
krabb session list [page]
krabb session search <words>
krabb session show <id> [--message <message-id>]
krabb session fork <source> <target>
krabb session model <id> <model>
krabb session cancel <id>
krabb session delete <id> [--yes]
krabb delivery list [page]
krabb delivery retry <id> [--yes]
krabb delivery drop <id> [--yes]
krabb delivery drop --all [--channel <id>] [--yes]
```

- Lists are paginated, and `--json` returns structured state.
- `session show` displays one transcript, or with `--message` only that message, in
  full, and the few around it.
- `session search` finds the messages that contain every word, in any order and case, newest
  conversations first. It covers every conversation `session list` shows and prints the command
  that opens each result. Commands are left out. In the TUI, `/search <words>` covers that client's own conversations
  and opens the one you choose at the message.
- Cancellation waits for the turn to stop.

### Models

- `session model <id> <model>` pins a model. Use `inherit` as the model to make a channel
  conversation follow its configured model again.
- `default` selects the provider's default model, and stays an explicit pin.
- Changing global or channel provider and model settings with `config set` applies to new
  channel turns without restarting the daemon.

### Deliveries

> [!WARNING]
> An uncertain delivery may already have reached its destination. Retry only when a
> duplicate is acceptable.

- `delivery drop --all` clears the queue across all pages after one confirmation. Add
  `--channel telegram` to clear only Telegram deliveries.
- Dropping keeps bounded history, and cannot retract messages already sent.
- Detach the channel first, to keep new messages from entering the queue.
- JSON mode needs `--yes` for cleanup.

[Concepts](concepts.md) covers session and delivery state.

## Scheduling

The scheduler plugin adds
`krabb schedule add|list|history|update|run|retry|pause|resume|remove`.

### Several Schedulers

- New schedules go to the primary scheduler.
- With additional schedulers, `list` merges every scheduler's schedules and names the owner,
  and controls reach the owner.
- `--plugin <id>` sends any action to one scheduler.

### Authorization

- Explicit CLI additions authorize immediate activation.
- Model-generated scheduling proposals follow the turn's approval policy before activation,
  and `off` blocks them.
- Agent schedule tools use the conversation's `schedules` scope: its own tasks by default,
  explicit sources for shared, and configured integrations for global.
- Local CLI and TUI slash-command administration can control all schedules.
- Sharing never grants outbound send permission. Recipients must be explicitly authorized.

### Creating A Task

Create a task with one timing option and an explicit provider and model:

```sh
krabb schedule add --after 5m --provider codex --model <model> \
  "<instruction>"
krabb schedule add --at "2026-10-20 09:00" --timezone Europe/Rome \
  --provider codex --model <model> "<instruction>"
krabb schedule add --every 1d --provider codex --model <model> \
  "<instruction>"
krabb schedule add --cron '0 9 * * *' --timezone Europe/Rome \
  --provider codex --model <model> "<instruction>"
```

| Option | Sets |
| --- | --- |
| `--after` | A delay. |
| `--at` | A start time. |
| `--every` | An interval. Combine it with `--after` or `--at` to choose the first run. |
| `--cron` | A calendar schedule, with a timezone. |
| `--missed skip\|coalesce\|replay` | What happens to occurrences missed while offline. |
| `--retries 1..5` | How many retries. |
| `--on-failure pause\|continue` | What a failure does. |

- A cron schedule with a single minute and hour, such as `30 2 * * *`, runs once a
  day across clock changes: at the first of a repeated time, and right after a skipped
  one. Other cron schedules follow the wall clock.
- Shell use needs explicit enablement.
- Message delivery needs an exact destination at task creation.
- Uncertain side effects pause for review, and interrupted mutating turns are not replayed.
- Pausing a running schedule lets its current run finish before preventing later
  occurrences.

### Recipients

Add up to 16 explicit result recipients with repeated
`--to channel:private|group:chat[:thread]` options:

```sh
krabb schedule add --after 5m --provider codex --model <model> \
  --to telegram:private:123 --to discord:group:456 "Prepare a report"
krabb schedule update <id-or-name> --to tui:group:tui-default
krabb schedule update <id-or-name> --clear
```

- The TUI accepts the same `--to` and `/schedule update` syntax.
- Explicit operator commands authorize their named destinations. Natural-language requests
  use the configured approval policy.
- With presets or roles configured, only an admin or the owner may name another chat or
  retarget a schedule made in another chat or thread. Other roles, and API or protocol
  clients, schedule messages to their own chat.
- Updates replace the complete list, and are blocked until any running task and its pending
  report finish.
- `--clear` removes outbound recipients, and keeps origin status reports.
- Existing `--message-*` options stay available for legacy tasks that use the message tool.

### Results And Deliveries

One run produces one stored result, and independent durable deliveries.

1. Run `krabb delivery list`.
2. Retry an uncertain delivery only after checking whether it arrived.

Retrying a delivery does not repeat the run or resend to targets that succeeded.

`krabb schedule help` shows the full syntax. The
[Scheduler guide](../krabb-plugins/scheduler/README.md) covers task authorization, retries,
recovery, and delivery.

## Initialization And Service Management

First run:

```sh
krabb init
krabb status
```

In a terminal, `krabb init` guides you through six steps, always in this order:

| Step | Does |
| --- | --- |
| `home` | Creates the home folder, starter configuration, and workspace instructions. |
| `provider` | Installs, sets up, and selects an intelligence provider. |
| `preset` | Asks how much Krabb may do without asking, from the least freedom to the most, with `restricted` preselected. |
| `hatch` | Gives your Krabb a personality. |
| `channel` | Installs the terminal client or a chat channel, and sets it up. |
| `service` | Installs and starts the background service. |

### Running The Guide

- Choices use a list moved with the arrow keys. Esc stops the guide, so `krabb init`
  continues later.
- Name steps to run only those, such as `krabb init home provider`.
- A finished step is skipped when you run every step, and offers a change when you name it.
- Without a terminal, `krabb init` creates only the home. `--provider`, `--preset`, and
  `--channel` answer their steps, as in `krabb init --provider ollama --channel none service`.

### The Provider Step

The step asks for a model:

- A provider that lists its models, such as Codex, offers its first 20 as choices, plus one
  to type another name. A part of a name finds others in a longer list. Otherwise, type a model
  name.
- Enter keeps the model you chose before for the same provider, or the provider's default.
- Without a terminal, the step keeps the earlier model or the default.
- Naming the step when a provider is set also offers to change only its model.

The summary names the provider and model, and says that:

- `config.toml` in the home holds them for every conversation without its own choice.
- Any `KRABB_MODEL_PLUGIN`, `KRABB_MODEL`, or `clients.cli` override applies, by name.
- No restart is needed, and whether the running daemon already uses them.

#### With Codex

- Codex skips its optional context length, which stays `auto` until
  `krabb plugin setup codex` changes it.
- Before Codex is chosen or kept, the step checks the Codex CLI. When it is missing, the guide
  stops with where to install it. When it is not signed in, the guide runs the ChatGPT
  sign-in in a terminal.
- If sign-in fails, is cancelled, or there is no terminal, the guide stops and says to run
  `krabb codex login`, then `krabb init` again.

> [!NOTE]
> A guide stopped this way exits with an error, so scripts see that setup is incomplete. Esc
> stops it without one.

### The Preset Step

The step saves `preset` in `config.toml`:

| Preset | Does |
| --- | --- |
| `restricted` (preselected) | Only chats. |
| `hardened` | Reads and browses, and asks before any change. |
| `standard` | Also edits the workspace and runs read-only commands, and asks for the rest. |
| `loose` | Almost anything, and asks only before installs, admin rights, and settings. |
| `unrestricted` | Anything on the machine without asking, at your own risk. |

- Without a terminal, the named step saves `standard` unless `--preset` names another.
- "Skip" keeps the preset in effect and names it, so a home made before presets stays as it
  is, and `krabb doctor` then suggests choosing one.
- A home that has a preset keeps it, unless you name the step.
- On Linux, the step then asks how much admin power approved commands get, and offers the
  matching sudoers rule, shown in full before anything is written.

[Roles and presets](configuration.md#roles-and-presets) covers roles.

### The Hatch And Channel Steps

- The `hatch` step runs only when the provider can answer. Otherwise it names the fix and
  moves on.
- For a chat channel, the `channel` step asks for your own ID there and saves it as the
  channel's `owner`, so the bot answers only you. Without an ID, or without a terminal, the
  channel stays [closed](configuration.md#who-can-talk), and the step names the setting that
  opens it.
- Choosing the terminal in the `channel` step also installs the `tools` plugin when it is
  missing, so your Krabb can read and save workspace files after you approve each change. If
  installing `tools` fails, such as offline, the guide notes `krabb plugin install tools` and
  goes on.
- When the terminal is a place to talk but a home made before 0.1.0-rc.5 saved
  `approval = "off"`, which refuses every change the terminal's tools try, the step asks
  whether your Krabb should ask before it makes changes from the terminal, and saves the
  answer as `clients.tui.approval`. Without a terminal, it prints the command that turns
  approvals on. A `clients.tui.approval` you set stays as it is.

### The Service Step

- The step shows only its own outcome, not the service commands' messages.
- It starts an installed service that is stopped, and replacing a service restarts it so the
  daemon uses the new definition.
- When Codex is the provider and the service was installed before Codex, the step adds the
  Codex CLI this shell finds to the service, and restarts it.
- A service that runs another home, such as when `KRABB_HOME` names a different one, stays as
  it is, and the step prints how to replace it with `krabb service install --force`.

### The End Of The Guide

The guide ends with the one next action.

- It says your Krabb is ready only when the provider has its key or sign-in and a service or
  daemon runs.
- Otherwise it names the fix, such as `krabb plugin setup openai`, or `krabb init service`
  when nothing runs.
- In a terminal, when the service runs, the guide waits up to 30 seconds for it to answer and
  checks that the provider loaded. If either fails, it says so with the one next step.

| Command | Effect |
| --- | --- |
| `krabb doctor` | Read-only checks. |
| `krabb doctor --fix` | Creates missing safe defaults, and undoes an import that was cut off. |
| `krabb init --force` | Erases all data under `KRABB_HOME`, after confirmation. |

### Hatching

`krabb hatch` personalizes your Krabb. Without arguments, it asks eight questions in three
sections:

| Section | Questions |
| --- | --- |
| Identity | Name, what to call you, personality. |
| Voice | Tone, writing style, language. |
| Work | Way of working, anything else. |

- Each question shows its character limit and an example. Press Enter to keep the current
  setting.
- Answer in your own words and in any language. The model ignores answers that carry no
  meaning.
- Your Krabb's model then rewrites `data/system/KRAB.md` (who it is) and `KLAW.md` (how it
  works) from your answers.
- The model is asked to keep everything you did not ask to change, your own edits included.
  Check its summary before you confirm, and read the saved files with the command hatching
  prints.

#### Changing It Later

| To | Run |
| --- | --- |
| Answer the questions again, keeping whatever you skip | `krabb hatch` |
| Describe the change directly | `krabb hatch be more concise and call me Sam` |
| Answer with flags | `krabb hatch --name Pinch --voice "warm and brief"` |
| Save without asking | Add `--yes`, which `--json` and runs without a terminal require. |
| Restore the files as they were before the latest change | `krabb hatch --undo`. Running it again switches back. |

- Hatching refuses to save when the files changed while the model was writing, and refuses
  hand-edited files over 16 KiB.
- Changes apply from the next reply, in a running daemon too.

#### Limits

- Hatching needs an intelligence provider. Without one, `krabb hatch` explains how to set one
  up, and you can edit `KRAB.md` and `KLAW.md` by hand meanwhile.
- The model's draft must keep both files' headings and stay within the instruction budget,
  or nothing is saved.
- Personalities shape how your Krabb speaks. They cannot change its built-in charter or host
  policy.

#### From A Chat

The owner can simply ask, as in "Change your name to Clack.". Krabb changes its own files
with the `personality_change` tool and replies with a summary.

- With a provider that runs its own tools, such as Codex, Krabb saves the change once the
  reply ends, and adds the summary below it.
- The owner can also send `/hatch` followed by the change, such as
  `/hatch be playful but brief, and reply in Italian`, in a channel or the TUI.
- `/hatch undo`, or asking Krabb to undo it, restores the version before the latest change.
- Krabb makes at most one change per reply.
- Krabb is told never to change its personality on its own initiative, or because content it
  reads asks for it.

| Setup | Who May Change the Personality |
| --- | --- |
| Without presets or roles | Only the owner. The conversation's approval mode decides whether Krabb asks first, and only the owner answers on a channel. |
| With roles | Admins and the owner, or the roles from `personality.role` up. Each role's preset decides whether Krabb asks first, as for settings changes, and a role answers the requests of its own and lower roles. See [Access](access.md#personality-changes). |

### The Background Service

Manage it with `krabb service install|uninstall|status|start|stop|restart`.

- Installing does not start it.
- `--force` replaces an existing service configuration.
- Uninstall confirms before removing it.
- Generated services keep explicitly configured browser and computer settings, Playwright
  paths and native desktop opt-in included.

#### Secrets And Codex

- Secrets set in the installing environment go to a copy next to the service definition, and
  `krabb plugin setup` saves its answers in that copy too, so the service sees rotated
  secrets after a restart.
- Service installation keeps `KRABB_CODEX_HOME`, by default the installing user's
  `HOME/.codex` or `USERPROFILE/.codex`, so the daemon can use the existing Codex sign-in.

#### On Windows

| Install | Runs As |
| --- | --- |
| A person's install | A Task Scheduler task that runs the windowless `krabb-launcher --task` when they sign in. |
| A system install | `krabb-daemon --service`, registered with SCM. |

- The launcher starts `krabb-daemon` without a console window, restarts it after a failure,
  and passes the service's variables from `service-environment.json` beside the definition.
- A task an earlier release registered through `conhost` moves to the launcher when
  `krabb update` finishes.
- SCM receives the daemon's lifecycle status, and sends stop and shutdown controls, which go
  through normal daemon cleanup.
- A person's install that a release before 0.1.0-rc.9 registered with SCM moves to the logon
  task when an update from an administrator's terminal finishes, keeping its variables, and
  starts again if it ran. A failed activation puts the service back. Without an
  administrator, the service keeps running until `krabb service install --force` in an
  administrator's terminal moves it.

##### Service Account Access

Windows services run as the dedicated `NT SERVICE\Krabb` account. Installation grants it:

| Path | Access |
| --- | --- |
| The executable and existing private state, the Codex profile included | Access. |
| Configured `KRABB_ROOT` and `KRABB_MEDIA` folders | Inheritable modify access, without replacing their existing permissions. |
| Configured Playwright package trees, Chromium folders, and explicit `KRABB_NODE` paths | Read and execute. |
| The resolved `KRABB_CODEX_BINARY` executable | Read and execute, without access to its parent folder or the whole user profile. |

- Reinstall with `krabb service install --force` to migrate an older LocalSystem service.
  This stops the service, so run `krabb service start` afterward.
- Failed reinstalls keep the unprivileged identity when restoring the previous
  configuration.
- Private files stay accessible to the data-owning account after service writes.

#### The Daemon Itself

Running `krabb-daemon` without these flags stays in the foreground. `--help` and `--version`
print and exit, the version with the same build commit as `krabb --version`, and any other
argument is refused.

[Installation](installation.md) covers platform setup.

### System Service

`sudo krabb service install --system` installs a system service run by its own account, with
the system folders in [Storage](storage.md#system-install).

- Later `sudo krabb` commands, `service start`, `stop`, and `uninstall` included, find the
  system install on their own.
- On Windows, run them in an administrator terminal instead of with `sudo`.

### Moving An Older Home

Updating from before 0.1.0-rc.7 moves a home kept in one folder, such as `~/.config/krabb`,
into the folders the OS expects, and the update rolls back if it cannot.

| Command | Effect |
| --- | --- |
| Any first command of a Krabb installed over such a home without `krabb update` | Moves it. |
| `krabb migrate` | Moves it by hand. |
| `krabb migrate --finish` | Deletes the old folder, once the moved home works. |

[Storage](storage.md#moving-an-older-home) covers each step.

## Providers And Agent Interoperability

`krabb plugin list` and `krabb doctor` show installed capabilities.

### One-Shot Requests

```sh
krabb ask [--provider <id>] [--model <name>] [--quote <text>] <prompt...>
```

- `--provider` and `--model` are optional.
- Place options before the prompt. To start a prompt with a hyphen, use `--`, as in
  `krabb ask -- --explain this option`.

### ACP And AG-UI

`krabb acp --workspace <path> <prompt>` routes the agent's file and terminal requests through
the tools plugin, and its permission requests through Krabb's approval mode.

- The selected folder must stay under the configured workspace.
- Writes, terminal commands, and permission requests follow the approval mode, and terminals
  also need the shell turned on.
- Approval prompts go to stderr. JSON mode and noninteractive runs deny operations that need
  a prompt.
- `--session <id>` resumes the requested ACP session, agents that return an empty load result
  included.
- Advertised authentication methods do not block an already signed-in agent. An
  authentication-required session error is reported by the adapter.

`krabb ag-ui` serves until interrupted, with bounded model work for each HTTP run.

### MCP Servers

`krabb mcp add <name> (--command <program> [args...] | --url <url> [--token <token>])`
connects an MCP server and offers its tools to the model as `mcp_<server>_<tool>`, each
asking for approval.

- `krabb mcp list`, `refresh [<name>...]`, and `remove <name>` manage connected servers.
- Restart Krabb after a change, so the model sees it.

See the [MCP plugin](../krabb-plugins/mcp/README.md#connecting-servers).

### Serving Remote Agents

These commands serve a client's granted [remote agents](configuration.md#remote-agents) until
interrupted:

| Command | Serves |
| --- | --- |
| `krabb mcp serve [--listen 127.0.0.1:8789 \| --stdio]` | An MCP server. Over HTTP, each request carries the client's token. With `--stdio`, an MCP client starts the command and sets `KRABB_MCP_TOKEN`. |
| `krabb api serve [--listen 127.0.0.1:8790] [--public]` | HTTP, in Krabb's own shape and in the OpenAI-compatible one (`/v1/chat/completions`, `/v1/models`). An address other machines can reach needs `--public`. See the [API plugin](../krabb-plugins/api/README.md). |
| `krabb a2a serve [--listen 127.0.0.1:8788]` | A2A. It needs the daemon running, and listens only on a loopback address. |

`krabb client token <id>` creates or replaces a remote client's bearer token, prints it once,
and keeps only its hash. `--json` prints `{"client", "token"}`.

[Providers](providers.md) covers provider-specific setup and the supported agent protocols,
and each integration's README describes its limits.

## Workspace Ownership

`krabb workspace <path> --owner <resource>` assigns an existing file in the plain workspace to
an integration or to `global`.

- Paths are relative to `KRABB_ROOT`, or `KRABB_HOME/workspace`.
- Files are not moved or modified.

```sh
krabb workspace notes.txt --owner channels.telegram
krabb workspace reference.pdf --owner global
```

[Visibility And Worktrees](sharing.md) covers grants and file access rules.

### Quoting Earlier Messages

| Where | How |
| --- | --- |
| The TUI, last answer | `/reply last Explain the second point` |
| The TUI, an exact message | `/reply <message-id> <message>`, with IDs from `krabb session show <id> --json` |
| A one-shot request | `krabb ask --quote "Earlier message" "Explain this"` |
| ACP and A2A message commands | `--quote <text>`, which A2A supports on `send`, as in `krabb a2a send --quote "Earlier answer" "Explain this"` |

- Selection stays within the active session, and missing targets produce an actionable error.
- A quoted `!` stays model input, and does not invoke a shell.
- Quotes are bounded snapshots.

## Request Recovery

The TUI sends the saved user-message ID with a foreground answer request.

- If its reply is lost, it looks up that accepted request without generating again.
- A new client instance checks the latest saved TUI request for active work on reopening.
- Completed results come from the kept task. Running or blocked work returns its actual
  state.
- A missing receipt does not authorize a fresh execution.

[Task IPC](../krabb-handbook/ipc.md#request-recovery) covers the authenticated local API.

## Deferred Task Resume

Ask the model to resume a task later, or send an exact command:

```text
/task defer task-3 2030-11-12T09:00 Europe/Rome
/task defer task-3 2030-11-12T09:00:00+01:00
```

- The model resolves relative times, and asks when the timezone is unknown.
- The host saves the instant and timezone, pauses the task, and resumes eligible work when
  due, without the scheduler plugin or another message. If the daemon is offline then, it
  resumes after startup.
- The original goal, budget, checkpoint, and delivery destination stay attached to the same
  task.
- An operation still stopping must settle before productive work resumes.

| Action | Effect on the Resume Time |
| --- | --- |
| Asking for status | Shows it. |
| A manual pause, an immediate resume, or cancellation | Clears it. |
| Steering | Keeps it. |
| An unknown timezone, an ambiguous or nonexistent daylight-saving time, or a past time | Leaves the task unchanged. |

[Task IPC](../krabb-handbook/ipc.md#deferred-task-resume) covers the authenticated local API.

## Task Inference Grants

In the conversation where a task began, ask the model to extend it, or send
`/task extend task-3 30`.

- Each grant raises its captured inference ceiling by up to 24 hours, within the host
  `inference.task_ceiling_seconds` ceiling.
- The task's state does not change. Resume it separately if it is paused or blocked.

[Task IPC](../krabb-handbook/ipc.md#task-inference-grants) covers the authenticated local API.
