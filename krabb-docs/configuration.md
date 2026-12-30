# Configuration

Krabb reads its settings from `config.toml` in `KRABB_HOME`. The home defaults to the
platform application-data folder. Set `KRABB_HOME` when the daemon should use a dedicated
location.

## Table Of Contents

- [Changing Settings](#changing-settings)
- [Example](#example)
- [Work Limits](#work-limits)
- [Approval](#approval)
- [Provider And Model Precedence](#provider-and-model-precedence)
- [Paths](#paths)
- [Environment Variables](#environment-variables)
- [Channel Policy](#channel-policy)
- [Roles And Presets](#roles-and-presets)
- [Visibility](#visibility)
- [Worktrees](#worktrees)
- [Plugin Selection](#plugin-selection)
- [Remote Agents](#remote-agents)
- [Update Policy](#update-policy)
- [State And Recovery](#state-and-recovery)
- [Troubleshooting](#troubleshooting)

## Changing Settings

Read or change settings without opening the TOML file:

| To | Run |
| --- | --- |
| Read a setting | `krabb config get KEY` |
| Change a setting | `krabb config set KEY=VALUE` |
| Turn off TUI workspace tools | `krabb config set clients.tui=false`, the short form of `krabb config set clients.tui.tools=false` |
| Set a TOML value | `krabb config set 'channels.telegram.allow=["123"]'` |
| Set plain text | `krabb config set approval=prompt`, since a plain word is saved as text without quotes |

The command validates the complete config before saving, and keeps existing comments.

### When Changes Apply

| Setting | Applies |
| --- | --- |
| Global and channel `provider` and `model` | To new channel turns, without restarting the daemon. |
| The TUI `tools` switch | At once, to new TUI turns. |
| The TUI theme | The next time `krabb tui` starts. |
| TUI shell access | After the daemon restarts. |
| Everything else | The next time the daemon starts. |

Add `--force` to restart a running daemon and apply restart-required settings.

### Where Data Lives

- Plugin-owned persistent data is kept apart, under `KRABB_HOME/data/plugins/<plugin-id>/`.
  Agent workspaces stay the place for agent instructions, prompts, and other working files.
- Scheduled tasks are stored under `KRABB_HOME/data/schedules/`, and their full run results
  under `KRABB_HOME/data/schedules/runs/`. Diagnostic history goes under
  `KRABB_HOME/logs/schedules/`.
- Media-capable channels use `KRABB_MEDIA` for temporary downloads. When it is unset,
  transient channel downloads use `KRABB_HOME/data/media`.
- Admitted attachments are kept in the selected conversation storage. See
  [Files And Attachments](sharing.md#files-and-attachments) for scope and retention.

[Storage](storage.md) covers the complete layout and upgrade behavior.

## Example

```toml
name = "Krabb"
approval = "prompt"
timezone = "Europe/Rome"
provider = "openrouter"
model = "default"

[channels.telegram]
allow = ["-1001234567890"]
mention = "@krabb"
owner = "42"
admin = ["7"]
member = ["9"]
topic = ["12"]
thread = ["topic-12"]
tools = false
shell = false
worktree = false

[channels.discord]
allow = ["123456789012345678"]
mention = "@krabb"
tools = true
shell = false
worktree = false

[clients.tui]
tools = true
shell = false
theme = true

[inference]
max_seconds = 3600
queue_seconds = 60

[operations]
max_seconds = 86400

[concurrency]
preset = "standard"

[limits]
steps = 12

[prompts]
charter = "Answer briefly, and put the result first."

[schedules]
missed = "skip"

[updates]
plugins = "prompt"

[backups]
keep = 7
```

- Channel IDs cannot reuse a built-in client name, `tui` or `cli`.
- The CLI shares data under visibility rules only when `[clients.cli]` is configured.

### Defaults

| Setting | Default |
| --- | --- |
| `name`, the displayed name for Krabb, 1 to 64 visible characters | `Krabb` |
| `updates.plugins` | `prompt` |
| `approval` | `prompt` |
| Shell execution | Off. |
| Visibility | Exports nothing. |
| Conversations | The plain workspace with ownership filtering. Git worktrees are an explicit opt-in. |

Unknown update and approval modes fail validation before the daemon starts.

Settings are grouped by topic, such as `[updates]` or `[schedules]`. When a setting moves to
a new place, the next update moves it in your `config.toml` for you, and a configuration
written with an old name says where it went.

### TUI Theme

Set `[clients.tui] theme = false` to turn off TUI colors and use the terminal's default
foreground color, which can improve contrast in terminals with unusual palettes. The theme
is on by default. Change it with `krabb config set clients.tui.theme=false`, then relaunch
`krabb tui`.

### Schedules

| Setting | Effect |
| --- | --- |
| `timezone` | Where you are, as an IANA name such as `Europe/Rome`. It is the default for cron expressions. Without it, a cron schedule is refused until it names a timezone, so the agent asks you for one. |
| `schedules.timezone` | Overrides `timezone` for schedules only. |
| `schedules.missed = "skip"` (default) | Skips occurrences that came due while the daemon was offline. |
| `schedules.missed = "coalesce"` | Runs once for the missed period. |

- A task may opt into bounded `replay` when it is created.
- Explicitly requested schedules become active right after any configured approval step.
- A task interrupted while running pauses for review, because its action may already have
  happened.

## Work Limits

### Concurrency

Optional `[concurrency]` settings bound how much work runs at once.

| Preset | For |
| --- | --- |
| `minimal` | Small boards. Runs one thing at a time. |
| `standard` (default) | Follows the machine's CPU cores. |
| `parallel` | Large machines, with more room. |

Any of these values set beside the preset overrides it, each from 1 to 64:

| Key | Bounds |
| --- | --- |
| `workers` | Steps that run at once for foreground requests, and as many again for background tasks, so busy background work never holds back a question. |
| `schedules` | Scheduled runs in flight at once. Each runs as a background task, so `workers` also bounds how many take a step together. |
| `calls` | Model calls at once on each provider, up to the 4 a plugin accepts. `local` and a local Ollama server accept one call at a time. |

Steps that only read and answer run side by side. A step that changes files or runs commands
holds its workspace until it ends, so changes in one workspace never mix.

### Reply, Task, And Storage Limits

Optional `[limits]` settings move bounds that suit most homes. A value outside its range stops
the start with a message that names it.

| Key | Bounds | Range and Default |
| --- | --- | --- |
| `steps` | Rounds of tool calls in one reply. | 1 to 32, default 8. |
| `turn_tokens` | Input and output tokens of one reply, or of one step of a task, all its calls together. | 16000 to 4096000. Without it twice the context of the model, and at least 128000. |
| `reply_tokens` | Tokens the model may write in one step. | 256 to 32768, default 4096. |
| `reply_seconds` | One request to the model. | 30 to 3600. Without it 120 on most providers, 115 on Codex, and 600 on `local`. |
| `shell_seconds` | One shell command. | 5 to 540, default 110. In a reply at most 240, since only a task has more time. |
| `browser_sessions` | Browsers open at once. | 1 to 8, default 2. |
| `idle_minutes` | How long an unused browser or computer session stays open. | 1 to 60, default 10. |
| `attachment_mebibytes` | One file, picture, or voice message. | 1 to 5, default 4. |
| `cache_mebibytes` | Downloaded media that each channel keeps, for at most 24 hours. | 16 to 1024, default 64. |
| `attempts` | Failures in a row before a task stops and asks you. | 1 to 10, default 3. |
| `approval_minutes` | How long an approval waits for your answer. | 1 to 60, default 5. |
| `messages` | Messages kept in each conversation, tool calls and results included. | 100 to 10000, default 1000. |
| `progress_seconds` | Silence before the first progress update. The later ones, and those of tasks, move in proportion. | 10 to 3600, default 30. |
| `log_days` | Days that logs are kept. | 1 to 365, default 30. |
| `log_mebibytes` | Size of each folder of logs, in MiB. | 1 to 1024, default 64. |

- More `steps` and `reply_tokens` also use more tokens, so raise a `turn_tokens` that you set.
- A task goes on by itself at `steps` or `turn_tokens`: it saves where it stands and starts a new
  step. It stops only when two steps in a row bring nothing new, or when five in a row save
  nothing. To cap what a whole task or a day may use, set `inference.task_tokens` or
  `inference.day_tokens`.
- To use fewer tokens, a step of a task shortens large results of its earlier tools before it sends
  them again. The model can still read the full ones, and it knows how much of its step is left.
- `reply_tokens` never exceeds what the model reports, or half of a small context. A server behind
  an OpenAI address may refuse more than its model can write.
- Ollama agrees its waits with Krabb, so it follows `inference.max_seconds` instead of
  `reply_seconds`.
- With a `reply_seconds` above 120, a turn lasts as much longer, so its tools keep their time.
- A command gets less than `shell_seconds` when the turn has less time left, and one you type in
  the TUI follows its own limits.
- An admin command on Windows ends after 110 seconds, whatever `shell_seconds` says.
- A lower `messages` or `log_days` deletes what is beyond it, and raising it later does not
  bring that back.
- A low `messages` makes the model summarize a long conversation at almost every reply, which
  uses tokens.
- One conversation also stays within 15 MiB, whatever `messages` says.

### Time Limits

| Setting | Bounds | Range and Default |
| --- | --- | --- |
| `inference.max_seconds` | A request's active envelope. | 1 to 86400 seconds, default 3600. |
| `inference.queue_seconds` | The wait for provider admission. | 1 to 300 seconds, default 60. |
| `operations.max_seconds` | How long an accepted external operation may stay active, independently of inference. | Unset by default. |

- The request also keeps its caller deadline. These settings create no lifetime deadline for
  durable tasks.
- Past `operations.max_seconds`, the host asks for cancellation once where the backend
  supports it, keeps inspecting the saved handle until the operation settles, saves its
  receipt, and blocks the task for a decision instead of continuing on its own.

#### Learned Waits

- A provider without negotiated deadlines starts with fixed limits per request class.
- Once Krabb has timed a model, the wait for it leaves room for twice its slowest recent call,
  so a slow local model gets the time it needs.
- Background steps that ran out also grow the next wait by half.
- The wait stays within `max_seconds`, unless that is below the fixed limit. Tools keep their
  fixed limits.

#### Requests That Cannot Fit

If the predicted inference cannot fit the admitted envelope, the saved task blocks before
generation, with a reason to split the request or change its authorized limit.

- A model Krabb has not timed yet still runs, within the time left. It is refused only when that
  is too short to load it, or when a call since its last answer already ran out of as
  much time.
- It does not retry the same deterministic refusal, pile up retry context, or charge an
  inference call that never started.
- Actual timeouts and interrupted calls keep their separate accounting and recovery.

### Token Caps

| Setting | Caps |
| --- | --- |
| `inference.task_tokens` | Cumulative input and output tokens for each saved host task. |
| `inference.day_tokens` | Input and output tokens the daemon's calls use in one local day. |

Both are optional.

#### Per Task

- The cap follows the current setting, so raising it lets a blocked task resume.
- Each step reserves its estimated input before dispatch, then records the provider's
  reported counts. Missing counts are charged from host estimates, kept separately, never as
  zero.
- A request the provider refuses before generating, such as for a rate limit, releases its
  reservation.
- A step whose estimated input does not fit blocks before dispatch, as does one that would
  leave no room for output.
- Requests carry no output limit, so the last admitted step's output can exceed the cap. The
  task then blocks before its next step.
- A request without a saved task keeps no account. It is refused only when its estimated
  input alone reaches the allowance.

#### Per Day

- Each call reserves its estimated input first, so a request that would exceed the cap is
  refused until midnight.
- Its output is counted once it finishes, so the last call of the day can go over.
- Reported counts are used, and host estimates when a provider reports none. A call that
  fails stays charged its estimate.
- `krabb ask` runs outside the daemon and is not counted.

> [!NOTE]
> Currency cost is not estimated, because providers do not report prices.

### Task Time Allowance

| Setting | Effect | Default |
| --- | --- | --- |
| `inference.task_seconds` | Caps cumulative inference admission for each saved host task. | Unset. |
| `inference.task_ceiling_seconds` | The most `/task extend` can raise a task to. At least `task_seconds`. | `86400` |

- A task keeps its captured allowance across retries, pause and resume, and restarts.
  Changing or removing the global setting does not change an existing task's allowance.
- Lowering `task_ceiling_seconds` also restricts later admission of existing tasks.
- Confirmed active use leaves out host admission queue time and owned tool and approval
  waits.
- Incomplete attempts keep their admitted reservation as unresolved exposure, rather than
  treating unknown use as free work or charging daemon downtime as observed computation.
- Price and local CPU budgets are separate, and stay in the execution plan.

#### Who Has An Account

| Work | Account |
| --- | --- |
| Tasks from older catalogs | Keep unknown earlier usage, and cannot claim a fresh finite allowance. |
| Requests without durable task identity, such as standalone compaction | Single attempts, each bounded by `inference.task_seconds`, with no cumulative account. |
| Each scheduled run | A task with its own account. A schedule retry is a new run. |
| The `krabb code`, ACP, and AG-UI hosts | A private provider process per session. Each raw generation stops at `inference.max_seconds` or `inference.task_seconds`, whichever is lower, with no cumulative account. |

#### Granting More

- Authenticated local administrators can grant a larger captured ceiling through
  `task.budget` while the task is paused, blocked, or idle.
- In the originating conversation, the model or `/task extend <id> <minutes>` grants up to
  24 hours at a time, within `inference.task_ceiling_seconds`.
- A task migrated from a version without usage tracking has unknown earlier use. Such a
  grant reviews it, and sets its first known ceiling above all use still recorded.
- A grant must fit current host policy, and keeps prior use and unresolved exposure.
- A grant leaves task state unchanged. Resuming stays a separate user action.

> [!NOTE]
> A conversational grant UI and reconciliation of untracked or unresolved usage are still
> planned.

## Approval

| Mode | Effect |
| --- | --- |
| `off` | Tools are not exposed to channel turns. |
| `prompt` | Each mutating tool call needs a signed, single-use inline approval. |
| `auto` | Mutating tool calls run without an interactive confirmation. |

### Prompt Mode

- Approval buttons expire after five minutes, or after `limits.approval_minutes`. They are bound
  to the channel, chat, thread, session, tool, and exact arguments.
- The time you take to answer does not count for the tool. It counts for
  `inference.max_seconds`, which ends the wait too. An agent that runs tools inside its own
  reply, such as Codex, ends the wait with that reply.
- While a task waits for the button, it keeps its place among the `workers`, and its workspace.
- Approvals show complete arguments: up to 512 JSON bytes for tool calls, or 1,024 for
  schedules including captured context, within a 2,000-byte message. Oversized requests are
  rejected, so shorten them to review in full.
- File writes in the TUI are the exception: longer text shows its size and its first and last
  lines, and `/approvals` shows all of it.
- Chat channels, patches, task approvals, and ACP keep the complete-argument limits. ACP
  includes the host-selected workspace.

#### Saved Decisions

The proposed action is also saved with its task. If the button expires, the turn is
interrupted, or the daemon restarts, the task waits for a decision instead of running again.

- Reply `/task approve <id>` or `/task deny <id>` in the original conversation, with the task
  ID from the notice.
- The decision has no expiry, survives a restart, and runs the saved action at most once.

### Choosing A Mode

| Channel | Use |
| --- | --- |
| Telegram, Discord | `prompt`, for interactive approval. |
| Slack, Signal, WhatsApp, LINE | These cannot show approval prompts, so under `prompt` they run no mutating tool. |
| A channel whose plugin is not loaded | Runs no mutating tool under `prompt` either. |

> [!WARNING]
> Use `auto` only when the configured channel policy is trusted to run workspace changes
> without a person confirming each request.

### Shell Sandbox

Approved shell commands run in the first of these that is available. See
[Shell Placement](safety.md#shell-placement).

1. A configured container.
2. The OS sandbox: Landlock on Linux 5.13 or later, or the built-in sandbox on macOS. It needs
   no setup, and limits commands to the role's `files` level, the workspace by default, and a
   temporary folder.
3. The host, where the workspace limit is advisory.

To use a container, set:

| Variable | Value |
| --- | --- |
| `KRABB_SANDBOX_RUNTIME` | `docker` or `podman`. |
| `KRABB_SANDBOX_IMAGE` | An image already present in the local runtime. Krabb does not pull images. |

- The sandbox turns networking off, makes its root filesystem read-only, drops Linux
  capabilities, applies process, CPU, memory, and temporary-storage limits, and mounts only
  the active workspace writable.
- The image must contain `sh`, and its configured user must be able to write to the
  workspace.
- Runtime failures never fall back to host execution.
- Use a local runtime context. Remote contexts cannot safely mount the active host workspace.

> [!WARNING]
> This boundary supplements host and container-engine security, but does not replace it.

## Provider And Model Precedence

Set the global intelligence defaults with the top-level `provider` and `model` keys:

```toml
provider = "openrouter"
model = "default"

[channels.telegram]
owner = "42"
provider = "codex"

[clients.tui]
provider = "ollama"
model = "qwen3.5:4b"

[clients.cli]
model = "default"
```

Selection uses this priority, highest first:

1. **Command-line arguments:** `--provider` and `--model` for `krabb ask`, or `--plugin` and
   `--model` for `krabb tui` and `krabb tui --once`.
2. **Environment variables:** `KRABB_MODEL_PLUGIN` and `KRABB_MODEL`.
3. **Scoped `config.toml` settings:** `[channels.<id>]`, `[clients.tui]`, or `[clients.cli]`.
4. **Global `config.toml` settings:** the top-level `provider` and `model`.
5. **Built-in fallback:** provider `codex`, model `default`.

In short: **CLI arguments > environment variables > config.toml**.

### How Layers Combine

- Within TOML, scoped values override global ones.
- Unspecified values inherit from lower-priority settings.
- A layer that changes the provider without a model resets the selection to that provider's
  `default`. A model of the previous provider is not carried across.
- Naming the same provider keeps the inherited model.
- Each adapter resolves `default` to its [small default model](providers.md#default-models).
- Provider-specific default variables, such as `KRABB_OPENROUTER_MODEL`, only resolve implicit
  model names inside that adapter. They never replace an explicit concrete model chosen
  above.

> [!IMPORTANT]
> Environment values override even channel-specific TOML settings. To keep channels on
> different providers, put their choices in TOML and leave the global environment overrides
> unset. A service uses its own environment: exporting a variable in a shell does not change
> an already-running daemon.

### Clients

- The TUI and CLI are local clients, not channels.
- `[clients.cli]` applies to `krabb ask` and to the model `krabb session new` uses.
- Other plugin commands use the global defaults through their existing environment contract,
  and their own options stay plugin-specific.

### Sessions

- Channel conversations follow their channel's configured model on each new turn, keeping
  history.
- An in-progress turn keeps its selection.
- `krabb session model <id> <model>` pins a conversation's model, and
  `krabb session model <id> inherit` makes it follow the channel configuration again.
- `default` pins the provider's default model. It does not mean channel inheritance.
- Channel sessions from versions without pin metadata follow configuration after upgrading,
  so reapply any explicit pins you want to keep.
- Local TUI sessions and scheduled tasks keep their saved selections.

### Applying Changes

`krabb config set` applies global and channel provider and model changes without restarting
the daemon. Direct TOML edits need a daemon restart. Local CLI requests and newly launched
TUI clients read the current TOML settings.

```sh
krabb config set 'provider="openrouter"'
krabb config set 'model="default"'
krabb config set 'channels.telegram.provider="codex"'
krabb config set 'clients.tui.provider="ollama"'
```

## Paths

Krabb keeps operational state, working files, and installed plugin files apart under
`KRABB_HOME`:

| Location | Purpose |
| --- | --- |
| `data/` | Durable runtime state, including session records, client and delivery state, and plugin-owned data or settings. This is storage, not telemetry collection. |
| `logs/` | Daily application diagnostics, plugin stderr included, in sortable UTC-dated `YYYY-MM-DD.log` or `.jsonl` files. |
| `logs/debug/` | Raw per-command log captures from `--verbose` and `--debug`. |
| `logs/schedules/` | Append-only per-schedule JSONL outcome logs, named `<schedule-name>-<id>.jsonl`. |
| `workspace/` | The default agent working area, for project files and context instructions. File tools are confined to the active workspace. |
| `plugins/<plugin-id>/` | Installed plugin files and their `krabb-plugin.toml` manifests. A manifest declares capabilities, and plugin code supplies them through the plugin protocol. |

`KRABB_HOME` also holds the configuration, the plugin registry, credential references,
durable session state, and IPC markers. Its `workspace/` folder holds your Krabb's global
personal data and instructions.

When the optional memory plugin is installed, it creates `data/memories/` on its first saved
record or learning-mode setting. No memory folder is created when the plugin is absent or
unused.

### KRAB.md And KLAW.md

- `init` creates `data/system/KRAB.md` and `data/system/KLAW.md`.
- `krabb hatch` and `/hatch` rewrite them from your own words, keeping the previous versions
  as `KRAB.previous.md` and `KLAW.previous.md`.
- Krabb injects their current contents into each model turn, alongside the saved, bounded
  conversation. Changes apply on the next turn.
- They guide model behavior, but cannot grant capabilities or override host policy.

> [!TIP]
> Both files share an 8 KiB context budget, and excess content is truncated. Put the most
> important guidance first, and keep both concise.

### Added Instructions

Optional `[prompts]` settings add your own text after Krabb's built-in instructions:

| Key | Added To |
| --- | --- |
| `charter` | Every conversation and task. |
| `tasks` | Work in the background only. |

- They never replace the built-in instructions, whose safety rules win where the two differ.
- Each holds up to 4,096 bytes, and is sent with every request.
- Use KRAB.md for who Krabb is, and these for how it works on this machine.

### The Tool Workspace

`KRABB_ROOT` is the default workspace for file and search tools. Unset, it is
`KRABB_HOME/workspace`.

- A session's explicit workspace replaces that default for the session.
- Tool paths are canonicalized and confined to the active session workspace, or to
  `KRABB_ROOT` when no session workspace is selected.
- A root alone does not turn on tools: channel `tools = true` and daemon approvals are still
  required, and shell stays separately off by default.

### TUI Sessions And Tools

- TUI-created session IDs use an internal `tui-` namespace, and names shown in the TUI leave
  out that prefix.
- Channel sessions are routed separately, so a TUI session named `work` does not share history
  with a channel conversation.
- The TUI is a local daemon client. Its `tools` setting defaults to `true` and its `shell` to
  `false`. Set either under `[clients.tui]` for TUI turns. The global approval mode still
  applies to mutating tools.
- Other clients and every channel default to `tools = false`.

### Secrets And Settings

The host resolves declared secrets and settings in this order:

1. Nonempty environment overrides.
2. The encrypted file named by `KRABB_CREDENTIALS`, by default `credentials.json` in Krabb's
   home.
3. The manifest defaults, for unset settings.

- `krabb plugin setup <id>` prompts securely and saves before the plugin is active.
- The random encryption key is stored in the OS keyring by default, or in a protected key file
  when no keyring is available.

[Credential storage](authentication.md#provider-credentials) covers backend selection, custom
paths, migration, and backups.

#### Shared Secrets

Krabb keeps one value per variable name, so a plugin that declares another plugin's secret
would receive its value. Installing, updating, or starting such a plugin is refused, and the
error names the variable and the other plugin.

- Official plugins may share a secret with each other.
- `secrets.shared` accepts a share the owner trusts, by variable name, or `"*"` for every
  share.

```toml
[secrets]
shared = ["KRABB_OPENAI_KEY"]
```

### Codex Sign-In

- Personal Codex authentication is managed by the Codex CLI app-server. Krabb never reads or
  forwards Codex access tokens.
- `KRABB_CODEX_HOME` selects the Codex profile folder, by default the standard `.codex`
  folder.
- `KRABB_CODEX_BINARY` selects a non-default executable.
- When installing the background service, Krabb records the absolute path of the `codex` on
  the installing shell's `PATH`, so user-local installs stay available to the service.
  Reinstall with `krabb service install --force` after changing the executable or its path.

## Environment Variables

All Krabb configuration variables use the `KRABB_` prefix.

### Core

| Variable | Purpose |
| --- | --- |
| `KRABB_HOME` | Krabb state, plugins, and the global agent workspace. |
| `KRABB_ROOT` | Overrides the default `KRABB_HOME/workspace` tool root. File tools never read `KRABB_HOME` through it. |
| `KRABB_CREDENTIALS` | The encrypted credential file. Default: `credentials.json` in Krabb's home. |
| `KRABB_CHANNEL` | The default channel plugin ID for diagnostics. It opens or closes no channel. |
| `KRABB_MODEL_PLUGIN` | The default intelligence plugin ID. |
| `KRABB_MODEL` | The default model identifier. |
| `KRABB_MEMORY` | Overrides the optional memory plugin's JSON index path. Markdown records live in a sibling `records/` folder. |
| `KRABB_TIMER` | A legacy timer state path, imported into the scheduler on upgrade. |
| `KRABB_DB` | The SQLite path. Default: `data/plugins/sqlite/krabb.db` under Krabb's home. |
| `KRABB_MEDIA` | Overrides download storage. Default: `data/media` under Krabb's home. |
| `KRABB_SANDBOX_RUNTIME` | `docker`, `podman`, or `off`. An optional shell container that takes precedence over the OS sandbox and the host shell. |
| `KRABB_SANDBOX_IMAGE` | A locally available image for the shell sandbox. |

Without `KRABB_MODEL`, new host and TUI sessions select `default`, which each intelligence
plugin resolves to its [documented default](providers.md#default-models). Legacy `unset`
selections also resolve through that adapter, and explicit names take precedence.

### Speech, Browser, And Computer

| Variable | Purpose |
| --- | --- |
| `KRABB_WHISPER` | The default speech plugin ID. |
| `KRABB_WHISPER_COMMAND` | A local Whisper-compatible executable. |
| `KRABB_WHISPER_ARGS` | A JSON array of arguments for that executable, with `{input}` for the audio file. |
| `KRABB_PLAYWRIGHT_MODULE` | An explicit Playwright package entry point for the browser plugin. |
| `KRABB_PLAYWRIGHT_BROWSERS_PATH` | An optional Chromium cache folder, when it differs from Playwright's default. |
| `KRABB_NODE` | An optional Node.js executable path for the browser worker. |
| `KRABB_BROWSER_ALLOWED_HOSTS` | A comma-separated exact host allowlist for browser requests. |
| `KRABB_BROWSER_EGRESS_PROXY` | The required controlled HTTP proxy for browser network access. Only the browser plugin receives it. |
| `KRABB_COMPUTER_MODE` | `isolated` for Linux Xvfb, or `interactive` for native macOS and Windows desktop control. |
| `KRABB_COMPUTER_ALLOW_HOST_CONTROL` | Must be `1` to allow interactive macOS or Windows desktop control. |
| `KRABB_COMPUTER_DISPLAY` | A dedicated Xvfb display number, above `:0`, for Linux computer control. |
| `KRABB_XVFB` | An optional path to the Xvfb executable. Default: `Xvfb` on `PATH`. |
| `KRABB_COMPUTER_STARTUP` | An optional absolute path to one fixed application started in the Linux isolated display. |
| `KRABB_COMPUTER_STARTUP_ARGS` | An optional JSON array of fixed arguments for that Linux application. |

### Intelligence

| Variable | Purpose |
| --- | --- |
| `KRABB_OPENAI_KEY` | OpenAI API key. |
| `KRABB_OPENAI_MODEL` | The default OpenAI model. |
| `KRABB_OPENAI_BASE_URL` | An OpenAI-compatible API base. |
| `KRABB_OPENAI_CONTEXT_LENGTH` | OpenAI context budget: `auto` uses the model-family catalog, otherwise a token count greater than one. |
| `KRABB_ANTHROPIC_KEY` | Anthropic API key. |
| `KRABB_ANTHROPIC_BASE_URL` | An Anthropic-compatible API base. |
| `KRABB_GEMINI_KEY` | Gemini Developer API key. |
| `KRABB_GEMINI_BASE_URL` | A Gemini-compatible API base. |
| `KRABB_OLLAMA_HOST` | Overrides the saved Ollama endpoint. Default: `https://ollama.com`. |
| `KRABB_OLLAMA_API_KEY` | Ollama cloud API key. |
| `KRABB_OLLAMA_THINK` | Ollama thinking mode: `false` (default), `true`, `auto`, `low`, `medium`, or `high`. Model support varies. |
| `KRABB_OLLAMA_CONTEXT_LENGTH` | Ollama context override in tokens. The default, `auto`, leaves allocation to the server and model. |
| `KRABB_LOCAL_URL` | The local server base URL, such as `http://127.0.0.1:8000/v1`. The default, `auto`, finds a running server. |
| `KRABB_LOCAL_KEY` | The API key for a local server started with one. |
| `KRABB_LOCAL_CONTEXT_LENGTH` | Local server context in tokens. The default, `auto`, uses the length the server reports. |
| `KRABB_OPENROUTER_KEY` | OpenRouter API key. |
| `KRABB_OPENROUTER_MODEL` | The default OpenRouter model slug. |
| `KRABB_OPENROUTER_BASE_URL` | An OpenRouter-compatible API base. |
| `KRABB_OPENROUTER_REFERER` | An optional OpenRouter attribution URL. |
| `KRABB_OPENROUTER_TITLE` | An optional OpenRouter attribution title. |
| `KRABB_CODEX_HOME` | The Codex configuration folder. |
| `KRABB_CODEX_BINARY` | An optional Codex CLI executable. |
| `KRABB_CODEX_CONTEXT_LENGTH` | Codex context budget: `auto` uses the model-family catalog, otherwise a token count greater than one. |

### Channels

| Variable | Purpose |
| --- | --- |
| `KRABB_TELEGRAM_TOKEN` | Telegram bot token. |
| `KRABB_DISCORD_TOKEN` | Discord bot token. |
| `KRABB_DISCORD_GATEWAY_URL` | An optional Discord Gateway URL. |
| `KRABB_DISCORD_INTENTS` | The Discord Gateway intent bitmask. |
| `KRABB_WHATSAPP_TOKEN` | WhatsApp Cloud API token. |
| `KRABB_WHATSAPP_APP_SECRET` | WhatsApp webhook signing secret. |
| `KRABB_WHATSAPP_VERIFY` | WhatsApp webhook verification token. |
| `KRABB_WHATSAPP_PHONE` | WhatsApp phone number ID. |
| `KRABB_WHATSAPP_LISTEN` | The local WhatsApp webhook listener. |
| `KRABB_WHATSAPP_GRAPH_URL` | The versioned Graph API base. |
| `KRABB_LINE_TOKEN` | LINE channel access token. |
| `KRABB_LINE_SECRET` | LINE channel secret, which signs webhook requests. |
| `KRABB_LINE_LISTEN` | The local LINE webhook listener. Default: `127.0.0.1:8791`. |
| `KRABB_SIGNAL_ACCOUNT` | The Signal account managed by signal-cli. |
| `KRABB_SIGNAL_COMMAND` | An optional signal-cli executable. |
| `KRABB_SLACK_BOT_TOKEN` | Slack bot token. |
| `KRABB_SLACK_APP_TOKEN` | Slack Socket Mode app token. |
| `KRABB_SLACK_CHANNELS` | Comma-separated Slack conversation IDs, saved by `krabb slack setup`. |

### Agents And API

| Variable | Purpose |
| --- | --- |
| `KRABB_ACP_COMMAND` | The external ACP agent executable. |
| `KRABB_ACP_ARGS` | A JSON array of ACP executable arguments. |
| `KRABB_A2A_AGENT_CARD` | The remote A2A agent card URL. |
| `KRABB_A2A_RPC_ORIGIN` | An explicit trusted RPC origin, when it differs from the agent card's origin. |
| `KRABB_A2A_TOKEN` | An optional bearer token, bound to the configured A2A origin or explicit RPC mapping. |
| `KRABB_A2A_TOKEN_URL` | The OAuth token endpoint for client credentials. HTTPS, except on loopback. |
| `KRABB_A2A_CLIENT_ID` | The OAuth client ID, used with `KRABB_A2A_TOKEN_URL`. |
| `KRABB_A2A_CLIENT_SECRET` | The OAuth client secret, kept in the credential vault. |
| `KRABB_A2A_SCOPE` | Optional space-separated OAuth scopes. |
| `KRABB_AG_UI_LISTEN` | The loopback AG-UI address. Default: `127.0.0.1:8787`. |
| `KRABB_API_RATE` | Requests per minute from one address to `krabb api serve`. Default: `60`. |
| `KRABB_API_WAIT` | Seconds an API request waits for a reply. Default: `300`. |

### Other Variables

Operating-system variables such as `HOME`, `USERPROFILE`, `PATH`, and `XDG_CONFIG_HOME` keep
their platform-defined names, and are not Krabb configuration. Tool-native variables that
constrain subprocesses, such as Git's `GIT_CONFIG_NOSYSTEM`, also keep their required names.

## Channel Policy

Every loaded channel plugin that is open receives messages concurrently. One
that does not say who may write is [closed](#who-can-talk).

- Installing and setting up WhatsApp keeps Telegram active.
- `KRABB_CHANNEL` does not restrict the receive loops.
- The runtime supervises up to 64 channel loops, plugins activated while it runs included.
- Sessions, incoming cursors, and replies stay scoped to their channel.

### Providers Per Channel

Channels inherit the global provider and model unless overridden, following the
[selection precedence](#provider-and-model-precedence). To use different intelligence
providers at the same time, configure each channel:

```toml
[channels.telegram]
owner = "42"
provider = "codex"

[channels.whatsapp]
owner = "15551234567"
provider = "openai"
model = "default"
```

- Install and authenticate both providers.
- Use `krabb config set` to change channel selections live, or restart after editing TOML by
  hand.
- A channel that selects a different provider without a `model` gets `default`, and the
  global model name is not passed to it. Each adapter resolves that to its
  [small default model](providers.md#default-models).
- Existing channel sessions follow the model setting unless explicitly pinned. Release a pin
  with `krabb session model <session-id> inherit`.
- Independent provider processes can generate concurrently. Calls to the same provider
  process are serialized.

### Channel Setup

| Command | Saves | Notes |
| --- | --- | --- |
| `krabb whatsapp setup` | The phone number ID, the versioned Graph API base, and the listener address, beside the three secrets. | The daemon supplies them on activation and restart, so service-file edits are not needed. The listener defaults to `127.0.0.1:8787`: press Enter at its prompt to accept it. |
| `krabb line setup` | The channel access token and channel secret, in encrypted storage, and the listener address. | The listener defaults to `127.0.0.1:8791`, a port no other plugin uses. |
| `krabb slack setup` | Both Slack tokens and the `KRABB_SLACK_CHANNELS` conversation list, in encrypted storage, then reloads the plugin. | The list is required for Socket Mode and history polling, DMs included. Service files need changes only to remove an existing environment override. |
| `krabb signal setup` | The account identifier of an already registered or linked `signal-cli` account, then activates the plugin. | The daemon must run as the account data's OS user and be able to run `signal-cli`. The optional `KRABB_SIGNAL_COMMAND` override belongs in the daemon environment, not in a setup prompt. |

- Nonempty environment variables stay overrides.
- WhatsApp and LINE still need a public HTTPS address routed to their listener, as
  [Webhooks](webhooks.md) explains. WhatsApp also needs a WABA app subscription.

Setup guides: [WhatsApp](../krabb-plugins/channels/whatsapp/README.md#setup),
[LINE](../krabb-plugins/channels/line/README.md#setup),
[Slack](../krabb-plugins/channels/slack/README.md#setup), and
[Signal](../krabb-plugins/channels/signal/README.md#setup), which covers linking, native
ARM64 builds, direct messages, groups, and troubleshooting.

### Who Can Talk

A channel is closed until its `[channels.<id>]` section says who may write: it accepts no
messages, and whoever writes there gets no answer. That holds without a section, and with one
that only sets something else, such as `provider`. Name yourself the owner to open it, then
restart Krabb:

```sh
krabb config set channels.telegram.owner=<your ID>
```

`krabb init channel` asks for your ID, and [Your Own ID](#your-own-id) says where to find it.

| Conversation | Policy |
| --- | --- |
| Any, on a channel without `owner`, `admin`, `member`, or `allow` | Refused. Krabb does not even ask the plugin for messages. |
| Direct messages | Accepted from the people `owner`, `admin`, and `member` name, from a chat `allow` lists, or from everybody when the section names nobody and has `allow = []`. Tool schemas are exposed only when the sender also satisfies the channel policy and the daemon approval mode. |
| Group messages | Need an `allow` entry. |

> [!WARNING]
> `allow = []` without an owner, admin, or member opens direct messages to everybody who finds
> the bot. That is only for a public bot: `krabb config set 'channels.telegram.allow=[]'`.

`allow` lists group chats, not people. A channel that lists groups and names nobody answers in
those groups and ignores direct messages, and Krabb says so until you name yourself. From then
on it answers only people you name, so list the others from the groups as `member`. A bot that
is public both in groups and in direct messages is therefore not possible.

- `krabb doctor`, `krabb status`, and the daemon's log name each closed channel with the
  setting that opens it. So does `krabb config set` when it changes a closed channel.
- A change of `owner`, `admin`, `member`, or `allow` applies when Krabb restarts. Until then
  `krabb status` and `krabb doctor` say that a restart is needed, and people taken out can
  still write.
- An empty name, such as `owner = ""`, names nobody and closes a channel without another name.
- `krabb update` and the notice of a scheduled update name the channels that are closed, answer
  in groups only, or are open to everybody. Without `updates.notify` the notice stays in the
  log.
- A closed channel still delivers what Krabb sends there itself, such as a scheduled report.
- The terminal, the CLI, and API clients are not channels. The first two are always yours, and
  an API client needs its token.

| Filter | Matches |
| --- | --- |
| `owner`, `admin`, `member` | Sender IDs. |
| `topic`, `thread` | Platform metadata. |
| `mention` | The configured marker in the message text. |

A message must satisfy every configured filter.

### Your Own ID

| Channel | Where To Find It |
| --- | --- |
| Telegram | Your numeric user ID, which a bot such as `@userinfobot` tells you. |
| Discord | Turn on **Developer Mode** under **Settings**, **Advanced**, then right-click your name and choose **Copy User ID**. |
| Slack | Open your profile, then **More**, then **Copy member ID**. It starts with `U` or `W`. |
| WhatsApp | Your phone number with its country code, digits only, such as `15551234567`. |
| Signal | Your own phone number with `+` and its country code, not the bot's. If you hide your number from others, Signal gives Krabb your account's UUID instead: write to the bot once, stop Krabb, and run `signal-cli -a <bot number> listContacts`. It is the `ACI` beside your profile name. |
| LINE | **Your user ID**, at the end of **Basic settings** in the LINE Developers Console. |

### Tools And Shell

| Setting | Effect |
| --- | --- |
| `tools = true` | Turns on tools for the channel. Set it only where senders are trusted. |
| `shell = true` | Lets authorized turns run shell commands on the daemon's machine. Default `false`, and it has no effect unless tools are on and the sender is authorized. |
| `approval = "prompt"` or `"auto"` | Needed to turn on channel tools. |

Scheduled tasks capture these effective permissions when created, and use them for their later
runs.

### Search

- `search = true` or `false` allows or forbids the provider's own web search for everyone in a
  channel or client.
- A role's own `search`, such as `[roles.member] search = true`, decides for that role.
- Left unset, presets from `standard` up allow it.

See [Search](providers.md#search).

### Progress Updates

`progress` sets how often long work reports progress:

| Value | Effect |
| --- | --- |
| `quiet` (default) | At most 5 updates per turn or task step. |
| `frequent` | Half the quiet intervals, with tasks still at most every 2 minutes. |
| `off` | No updates, and no routing progress message at the start of a thoughtful turn. |

Set it at top level, under a channel, or under a client. A channel or client value overrides
the top-level one. Scheduled runs send no updates.

```toml
progress = "quiet"

[channels.telegram]
owner = "42"
progress = "frequent"

[clients.tui]
progress = "off"
```

## Roles And Presets

`config.toml` accepts a global `preset`, per-role defaults in `[roles]`, and the same two keys
in any channel or client section.

| Item | Values |
| --- | --- |
| Roles | `owner`, `admin`, `member`, `guest` |
| Presets | `restricted`, `hardened`, `standard`, `loose`, `unrestricted` |

A role takes a bare preset, or a table that may also set:

| Key | Values |
| --- | --- |
| `visibility` | `chat`, `integration`, `all` |
| `files` | `folder`, `workspace`, `home`, `system` |
| `elevation` | `none`, `packages`, `services`, `full` |

`personality.role` names the lowest role that may change Krabb's personality from a chat,
`admin` by default. See [Personality Changes](access.md#personality-changes).

```toml
[personality]
role = "member"

[roles]
member = "standard"

[channels.discord.roles]
admin = { preset = "loose", visibility = "integration" }
```

- Unknown roles, values, and keys fail validation before the daemon starts.
- Without any `preset` or `roles` key, Krabb keeps its behavior from before presets: the
  channel policy, `tools`, `shell`, and `approval` decide what runs.

[Access](access.md) explains what each role, preset, and lever allows, their defaults, how
they combine, and which settings are risky.

### Admin Rights

`krabb init preset` writes the sudoers rule for the owner's admin level to
`/etc/sudoers.d/krabb`, after `visudo` checks it:

| Level | Allows |
| --- | --- |
| `packages` | Only the installed apt, dnf, pacman, and zypper. |
| `services` | Adds `systemctl start`, `stop`, and `restart`. |
| `full` | Any command. |

- On Linux, plugins other than `tools` can never gain privileges, so helpers that need setuid,
  such as rootless Podman's `newuidmap`, do not work inside them.
- `krabb doctor` reports whether the rule is there.
- On macOS, Homebrew installs need no admin rights. On Windows, winget installs follow the
  same approval rule.
- `krabb access set telegram admin loose` saves a role, `--elevation services` adds an admin
  level, and `--yes` skips the risk question. [Access](access.md#commands) lists every access
  command.

### Always Allow Rules

Always allow rules are saved in `config.toml`. See [Access](access.md#the-five-levers).

```toml
[[rules]]
id = "3f9c2a1b"
scope = "telegram:42"
tool = "shell_run"
command = "cargo test"
saved_by = "owner"
```

| To | Run |
| --- | --- |
| List the rules | `krabb approval rules` |
| Remove one | `krabb approval forget <id>` |

Krabb keeps at most 256 rules.

### Answering From The CLI

Without a person at a chat or terminal, the CLI answers approvals as the owner, through the
daemon's local API.

| To | Run |
| --- | --- |
| See each waiting request, with its ID, place, fact line, and exact request | `krabb approval list` |
| Answer one | `krabb approval approve <id>` or `krabb approval deny <id>` |
| Answer and also save the rule Always allow would | Add `--always`. |
| Save a rule ahead of time, with the same admin-level check | `krabb approval allow telegram:42 shell_run --command "cargo test"` |

While the daemon runs, saved and forgotten rules apply at once. Every answer and rule is
logged with its source.

## Visibility

`visibility` is a list of outgoing grants, configurable globally or per channel or client:

```toml
[[visibility]]
data = ["memory"]
resources = ["clients"]

[[channels.telegram.visibility]]
data = ["files", "context", "memory", "records"]
resources = ["channels.discord"]
```

- Telegram's explicit list replaces the inherited one: Discord can read Telegram's selected
  data, while clients get no Telegram grant.
- Access is directional. Discord must grant Telegram separately for the reverse.
- An explicit empty list exports nothing, and missing rules mean no exports.
- Resources accept `global`, `channels`, `clients`, named integrations, or `isolated`. Typed
  agent selectors are reserved for future agent support.
- Tool permissions stay independent of visibility.

[Visibility And Worktrees](sharing.md) covers all data categories and precedence.

## Worktrees

`worktree = false` is the default: ordinary conversations use the plain workspace with file
ownership and visibility filtering, and need no Git setup.

| To | Run |
| --- | --- |
| Turn on worktrees for a channel | `krabb worktree setup discord --force` |
| Turn them on for a client | `krabb worktree setup tui --client --force` |
| Go back to the plain workspace, keeping private files and data | `krabb worktree disable discord --force`, with `--client` for clients |

`--force` restarts the daemon. Without it, restart the daemon yourself.

- Setup confirms a managed repository under `data/workspaces/repository`.
- Each conversation gets a checkout under `worktrees/` at runtime, DMs included.
- Host state stays under `data/workspaces/conversations/<conversation>`, and system
  instructions under `data/system`.
- Worktrees bypass all visibility grants, and expose only capabilities that enforce their
  boundary.

The [worktree guide](sharing.md#worktrees) covers capabilities and retention.

## Plugin Selection

`[plugins.<capability>]` selects plugins for a capability whose composition is `primary`:
`memory`, `store`, `scheduler`, `speech`, or `runner`. With one plugin, or with no table,
nothing needs configuring: Krabb's own plugin serves when installed, otherwise the first
plugin by ID.

```toml
[plugins.memory]
primary = "zep"
also = ["memory"]

[plugins.scheduler]
primary = "scheduler"
```

| Key | Meaning |
| --- | --- |
| `primary` | The plugin that takes writes and commands. |
| `also` | Up to eight more plugins. Only `memory` and `scheduler` accept it: memory reads merge, and each schedule stays with its scheduler. |

- Krabb rejects other capabilities, repeated IDs, and plugins that are not installed or do
  not declare the capability.
- `krabb plugin use <id> --for <capability> [--also]` edits this table, keeps the rest of the
  file, and applies it to a running daemon.

See [Plugin Composition](../krabb-handbook/plugins.md#plugin-composition).

## Remote Agents

Other agents reach Krabb through named agents.

- Each `[agents.<name>]` picks a provider, an optional model, and optional instructions of up
  to 4 KiB that frame every request it takes.
- A remote client is a `[clients.<id>]` entry that lists the agents it may reach and holds
  the hash of its bearer token.

```toml
[agents.travel]
provider = "openai"
model = "gpt-5.5"
instructions = "Plan trips by rail."

[clients.partner]
agents = ["travel"]
```

### The Token

1. Run `krabb client token partner`. It creates or replaces the client's token, prints it
   once, and saves only its hash as `token`.
2. Restart Krabb with `krabb service restart`, so it takes the new token.

### Tools And Approvals

A remote client gets tools and the shell only when its entry sets `tools = true` or
`shell = true`, whatever the preset.

| Approval | Tools That Change Anything |
| --- | --- |
| `off` (default) | Are refused, and the turn continues. |
| `prompt` | Wait in the client's task until whoever holds the client's token approves or denies them, as `task_approve` and `task_deny` with the approval's ID, or over the [API plugin](../krabb-plugins/api/README.md#approvals). |
| `auto` | Run. |

> [!NOTE]
> A2A callers cannot answer approvals, so give an A2A client `off` or `auto`.

### Grants

`grants` sets what a remote client may do with its agents:

| Grant | Allows |
| --- | --- |
| `read` | Lists the agents, and reads the tasks, approvals, and conversations the client started. |
| `create` | Also starts and cancels tasks, and answers their approvals. |
| `control` | Pauses, resumes, and steers the tasks the client started. |
| `commands` | Runs read-only conversation commands, such as `/status` or `/task list`, in the client's own conversations, answering with the same reply channels show. |

- A client without `grants` has `read` and `create`, as with `grants = ["create"]`, but never
  `control` or `commands`, which must be named.
- An empty list is refused, and only remote clients take grants.
- A remote client's ID cannot be a built-in client's, and it takes no `worktree`.

> [!IMPORTANT]
> Agent instructions guide the model. Grants, approvals, and tool settings are what Krabb
> enforces.

These agents are served by [the MCP plugin](../krabb-plugins/mcp/README.md#serving-krabb-agents),
[the API plugin](../krabb-plugins/api/README.md), and
[the A2A plugin](../krabb-plugins/a2a/README.md#server-mode).

### Conversations

Each context a remote client names is a conversation of its own, and a new one never takes a
client past `conversations` of them, 10 by default and at most 100. A client already past the
limit, such as after the limit is lowered, keeps its conversations, and with `evict` each new
one replaces one old one.

| `overflow` | When A New Context Would Pass The Limit |
| --- | --- |
| `evict` (default) | Deletes one: the client's own conversation that changed longest ago, as `krabb session delete` would. One with a running or queued turn, a pending approval, or a task with work or results left is never deleted. |
| `refuse` | Starts nothing, and the client continues an existing context instead. |

When nothing can make room, the request is refused and says so. Other clients' and channels'
conversations never count toward the limit, and are never deleted for it.

```toml
[clients.partner]
agents = ["travel"]
conversations = 25
overflow = "refuse"
```

## Update Policy

Plugin sources and hashes are stored in `plugins.lock`. The `updates.plugins` setting controls
startup checks:

| Mode | Effect |
| --- | --- |
| `off` | Never checks remote sources. |
| `check` | Reports changed sources. |
| `prompt` | Reports changes and waits for `krabb plugin update`. |
| `auto` | Stages, health-checks, and activates updates on its own. |

- Explicit Git revisions stay pinned.
- Archive sources need HTTPS and a `#sha256=` fragment.
- Updates are staged before activation, and a failed health check or lock write keeps the
  previous plugin active.

### Scheduled Updates

Krabb asks GitHub for the newest release about every six hours, sending nothing about you,
and shows it in `krabb status`. It
installs one on its own only when you opt in:

```toml
[updates]
krabb = "auto"             # off, check (default), or auto
window = "03:00-05:00"     # local time, may cross midnight
pin = "0.2"                # optional: stay on the 0.2 releases
wait = 10                  # minutes to wait for replies and task steps
notify = "telegram"        # optional: one channel ID, or "tui"
```

| Setting | Effect |
| --- | --- |
| `krabb = "off"` | Never checks. `krabb update --check` still looks when you ask. |
| `krabb = "check"` (default) | Checks, and reports a newer release. |
| `krabb = "auto"` | Checks, and updates Krabb and the plugins it needs in the window. |
| `window` | The daily span updates may start in. |
| `timezone` | The window's timezone, which overrides the top-level `timezone`. Without either, the machine's. |
| `pin` | A release line, such as `0.2`. A newer line is reported, and waits for you. |
| `wait` | How long an update waits for replies and task steps in flight, from 1 to 1440 minutes. |
| `notify` | Where outcomes go besides status, doctor, and the logs: your private chat in that channel, or the latest TUI conversation. Without it, they stay local. |

The release channel is the one you follow, which `krabb update --stable` and `--unstable`
choose. `updates.plugins` keeps choosing how plugins update when the daemon starts.

- Checks space themselves out with some randomness, and a failed check waits longer each time,
  up to a day.
- A window tries once. If Krabb was asleep or offline through it, the update waits for the
  next window, and missed windows never run later.
- A window starting in an hour daylight saving skips opens when the clock resumes, and a
  repeated hour opens it once.
- A scheduled update is `krabb update` itself: the same download checks, recovery point,
  health checks, and rollback.
- Before stopping Krabb, it waits up to `wait` minutes for replies and task steps to finish.
  If work is still running, the update waits for the next window.
- An update that asks for new permissions, capabilities, or secrets waits for you. Run
  `krabb update` to review and approve it.
- After a failed update, Krabb restores the previous version and scheduled updates stop until
  you run `krabb update` or `krabb update --resume`.
- Installations whose files this account cannot write, such as package-manager installs,
  are not updated on a schedule.

Control scheduled updates with `krabb update --pause`, `--resume`, and `--snooze 3d`. Update
now with `krabb update`. Turn them off with `krabb config set updates.krabb=check`.

## State And Recovery

Session transcripts, queued turns, leases, delivery outboxes, and deduplication records are
saved through the configured store.

- In-flight turns are recovered only when their lease is replay-safe. Turns that may have run
  a mutating tool are marked interrupted.
- Cancellation clears the lease without requeuing the turn.
- Delivery sends are marked uncertain after ambiguous transport failures, and need an explicit
  operator retry or drop.
- Session deletion is rejected while work is active, and reports worktree cleanup failures for
  a retry at the next daemon start.

### Backups

`backups.keep` is how many of the newest backups in the backups folder Krabb keeps after each
`krabb backup create`.

- Older ones it made there are deleted, and `0` keeps them all.
- Backups written elsewhere with `--to`, and folders you put there yourself, are never
  deleted.
- `krabb backup prune` applies the rule on demand.

## Troubleshooting

Run these commands as the same user account as the daemon:

```sh
krabb doctor
krabb plugin list
krabb service status
```

`doctor` is read-only unless you add `--fix`. `krabb doctor --fix` creates missing safe
defaults, the workspace and instruction files included, and never overwrites existing config
or instruction files.

| Problem | Check |
| --- | --- |
| A provider is missing | Install or link its plugin, then run `krabb doctor` again. |
| A channel is silent | Its token, plugin status, `allow` list, mention filter, and the daemon logs. |
| Tools are unavailable | `KRABB_ROOT`, `tools = true`, and that approval is `prompt` or `auto`. |

When the daemon is stopped, session commands may use the locked offline store. Stale IPC marker
files do not establish daemon ownership.
