# Configuration

Krabb reads configuration from `config.toml` in `KRABB_HOME`. The home
directory defaults to the platform application-data directory; set
`KRABB_HOME` when the daemon should use a dedicated location.
Plugin-owned persistent data is kept separately under
`KRABB_HOME/data/plugins/<plugin-id>/`; agent workspaces remain the place for
agent instructions, prompts, and other working files.
Scheduled tasks are stored under `KRABB_HOME/data/schedules/`, and their
full run results are stored under `KRABB_HOME/data/schedules/runs/`. Diagnostic
history is stored under `KRABB_HOME/logs/schedules/`. See [Storage](storage.md)
for the complete layout and upgrade behavior.

Read or change settings without opening the TOML file with `krabb config get`
and `krabb config set KEY=VALUE`. For example, turn off TUI workspace tools with
`krabb config set clients.tui=false` (the long form is
`krabb config set clients.tui.tools=false`). TOML values use normal TOML syntax,
such as `krabb config set 'channels.telegram.allow=["123"]'`, and a plain word is
saved as text, so `krabb config set approval=prompt` works without quotes. The command
validates the complete config before saving and preserves existing comments.
Global/channel `provider` and `model` settings apply to new channel turns without
restarting the daemon. The TUI tools switch applies immediately to new TUI turns;
the TUI theme setting takes effect the next time `krabb tui` starts. TUI shell
access takes effect after the daemon restarts. Other settings are saved and
take effect the next time the daemon starts. Add
`--force` to restart a running daemon and apply restart-required settings.

Media-capable channels use `KRABB_MEDIA` for temporary downloaded content;
when it is unset, transient channel downloads use `KRABB_HOME/data/media`. Admitted
attachments are retained in the selected conversation storage. See
[Files And Attachments](sharing.md#files-and-attachments) for scope and retention.

## Table Of Contents

- [Example](#example)
- [Provider And Model Precedence](#provider-and-model-precedence)
- [Paths](#paths)
- [Channel Policy](#channel-policy)
- [Roles And Presets](#roles-and-presets)
- [Visibility](#visibility)
- [Worktrees](#worktrees)
- [Plugin Selection](#plugin-selection)
- [Remote Agents](#remote-agents)
- [Update Policy](#update-policy)
- [State And Recovery](#state-and-recovery)
- [Troubleshooting](#troubleshooting)

## Example

```toml
name = "Krabb"
update = "prompt"
approval = "prompt"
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

[scheduler]
timezone = "Europe/Rome"
missed = "skip"

[backups]
keep = 7
```

Channel IDs cannot reuse a built-in client name (`tui` or `cli`), and the CLI
shares data under visibility rules only when `[clients.cli]` is configured.

Optional `[concurrency]` settings bound how much work runs at once. Pick a `preset`:
`minimal` runs one thing at a time for small boards, `standard` (the default) follows
the machine's CPU cores, and `parallel` gives large machines more room. Any of these
values set beside the preset overrides it, each from 1 to 64:

- `workers`: steps that run at once for foreground requests, and as many again for
  background tasks, so busy background work never holds back a question.
- `schedules`: scheduled runs in flight at once. Each runs as a background task, so
  `workers` also bounds how many take a step together.
- `calls`: model calls at once on each provider, up to the 4 a plugin accepts.
  `local` and a local Ollama server accept one call at a time.

Steps that only read and answer run side by side; a step that changes files or runs
commands holds its workspace until it ends, so changes in one workspace never mix.

Optional `operations.max_seconds` bounds how long an accepted external operation
may stay active, independently of inference (unset by default). Past it, the host
requests cancellation once where the backend supports it, keeps inspecting the
saved handle until the operation settles, saves its receipt, and blocks the task
for a decision instead of continuing automatically.

`inference.max_seconds` bounds a request's active envelope (1–86400 seconds,
default 3600); `queue_seconds` bounds provider admission wait (1–300, default 60).
The request also retains its caller deadline. These settings do not create a
lifetime deadline for durable tasks. A provider without negotiated deadlines starts with
fixed limits per request class; once Krabb has timed a model, the wait for it makes room
for twice its slowest recent call, so a slow local model gets the time it needs. Background
steps that ran out also grow the next wait by half. The wait stays within `max_seconds`
unless that is below the fixed limit; tools keep their fixed limits.

If the predicted inference cannot fit the admitted envelope, the saved task blocks
before generation with a reason to split the request or change its authorized
limit. It does not retry the same deterministic admission refusal, accumulate
retry context, or charge an inference call that never started. Actual timeouts
and interrupted calls retain their separate accounting and recovery behavior.

Optional `inference.task_tokens` caps cumulative input and output tokens for each saved
host task, following the current setting so raising it lets a blocked task resume. Each
step reserves its estimated input before dispatch and then records the provider's
reported counts; missing counts are charged from host estimates, kept separately, never
as zero. A request the provider refuses before generating, such as a rate limit,
releases its reservation. A step whose estimated input does not fit blocks before
dispatch, as does one that would leave no room for output. Requests carry no output
limit, so the last admitted step's output can exceed the cap; the task then blocks
before its next step. A request without a saved task keeps no account; it is refused
only when its estimated input alone reaches the allowance. Currency cost is not
estimated: provider prices are not reported.

Optional `inference.day_tokens` caps the input and output tokens the daemon's calls use
in one local day. Each call reserves its estimated input first, so a request that would
exceed the cap is refused until midnight; its output is counted once it finishes, so the
last call of the day can go over. Reported counts are used, and host estimates when a
provider reports none; a call that fails stays charged its estimate. `krabb ask` runs
outside the daemon and is not counted.

Optional `inference.task_seconds` caps cumulative inference admission for each saved
host task. It is unset by default. The task retains its captured allowance across
retries, pause/resume, and restart; changing or removing the global setting does
not change an existing task's captured allowance. `inference.task_ceiling_seconds`
(default `86400`, at least `task_seconds`) is the most `/task extend` can raise a
task to; lowering it also restricts the subsequent admission of existing tasks.
Host admission queue time and owned tool/approval waiting
are excluded from confirmed active-use measurements. Incomplete attempts retain their admitted
reservation as unresolved exposure, rather than treating unknown use as free work
or charging daemon downtime as observed computation.

Price and local CPU budgets are separate and remain in the execution plan. Existing tasks from older
catalogs retain unknown earlier usage; they cannot claim a fresh finite allowance. Requests without
durable task identity, such as standalone compaction, are single attempts: each is bounded by
`inference.task_seconds` but keeps no cumulative account. Each scheduled run is a task with its own
account, and a schedule retry is a new run. The `krabb code`, ACP, and AG-UI hosts run a private
provider process per session; each raw generation they request is stopped at `inference.max_seconds`
or `inference.task_seconds`, whichever is lower, without a cumulative task account. Authenticated
local administrators can grant a larger captured ceiling through `task.budget` while the task is
paused, blocked, or idle. In the originating conversation, the model or `/task extend <id>
<minutes>` grants up to 24 hours at a time within `inference.task_ceiling_seconds`. A task migrated
from a version without usage tracking has unknown earlier use; such a grant reviews it and sets its
first known ceiling above all use still recorded. The grant must fit current host policy and retain
prior use and unresolved exposure. It leaves task state unchanged; resume remains a separate user
action. Conversational grant UI and reconciliation of untracked or unresolved usage remain planned.

The scheduler timezone is the default for cron expressions; ask for a timezone
when it is not configured. `missed` controls what happens to tasks that became
due while the daemon was offline: `skip` (the default) skips overdue
occurrences, and `coalesce` runs once for the missed period. A task may opt
into bounded `replay` when it is created. Explicitly requested schedules become
active immediately after any configured approval step. A task interrupted
while it is running pauses for review because its action may already have
happened.

Set `[clients.tui] theme = false` to disable TUI colors and use the terminal's
default foreground color. This can improve contrast in terminals with unusual
foreground/background palettes. The theme is enabled by default; change it with
`krabb config set clients.tui.theme=false` and relaunch `krabb tui`.

Unknown update and approval modes fail validation before the daemon starts.
`name` sets the globally displayed name for Krabb (1–64 visible characters).
The default is `Krabb`.
The default update mode is `prompt`, approval is `prompt`, shell execution is
disabled, and visibility exports nothing by default. Conversations use the plain
workspace with ownership filtering; Git worktrees are an explicit opt-in.

Approved shell commands run in a configured container, then in the OS sandbox (Landlock on
Linux 5.13 or later, the built-in sandbox on macOS), then on the host: Krabb uses the first
one available. The OS sandbox needs no setup and limits commands to the role's `files`
level, the workspace by default, and a temporary folder. On the host the workspace limit
is advisory. See [Shell Placement](safety.md#shell-placement).
Set `KRABB_SANDBOX_RUNTIME` to `docker` or `podman`
and `KRABB_SANDBOX_IMAGE` to an image already present in the local runtime.
Krabb does not pull images. The sandbox disables networking, makes its root
filesystem read-only, drops Linux capabilities, applies process, CPU, memory,
and temporary-storage limits, and mounts only the active workspace as
writable. The image must contain `sh` and its configured user must be able to
write to the workspace. Runtime failures do not fall back to host execution.
Use a local runtime context; remote contexts cannot safely mount the active
host workspace. This boundary supplements, but does not replace, host and
container-engine security.

Approval modes are:

- `off`: Do not expose tools to channel turns.
- `prompt`: Require a signed, single-use inline approval for each mutating
  tool call. Approval buttons expire after five minutes and are bound to the
  channel, chat, thread, session, tool, and exact arguments.
  Approvals show complete arguments: up to 512 JSON bytes for tool calls or 1,024
  for schedules including captured context, within a 2,000-byte message. Oversized
  requests are rejected; shorten them to review in full. File writes in the TUI
  are the exception: longer text shows its size and its first and last lines, and
  `/approvals` shows all of it. Chat channels, patches, task approvals, and ACP
  keep the complete-argument limits; ACP includes the host-selected workspace.
  The proposed action is also saved with its task. If the button expires, the turn is interrupted, or the daemon
  restarts, the task waits for a decision instead of running again. Reply
  `/task approve <id>` or `/task deny <id>` with the task id from the notice in
  the original conversation; the decision has no expiry,
  survives restart, and runs the saved action at most once.
- `auto`: Permit mutating tool calls without an interactive confirmation.

Use `prompt` for interactive Telegram and Discord channels. Slack, Signal, and
WhatsApp cannot show approval prompts, so under `prompt` they run no mutating tool.
Neither does a channel whose plugin is not loaded.
Use `auto` only when the configured channel policy is trusted to run workspace
mutations without a person confirming each request.

## Provider And Model Precedence

Set the global intelligence defaults with top-level `provider` and `model` keys:

```toml
provider = "openrouter"
model = "default"

[channels.telegram]
provider = "codex"

[clients.tui]
provider = "ollama"
model = "qwen3.5:4b"

[clients.cli]
model = "default"
```

Selection uses this priority, highest first:

1. Command-line arguments: `--provider` / `--model` for `krabb ask`, or
   `--plugin` / `--model` for `krabb tui` and `krabb tui --once`.
2. Environment variables: `KRABB_MODEL_PLUGIN` / `KRABB_MODEL`.
3. Scoped `config.toml` settings: `[channels.<id>]`, `[clients.tui]`, or
   `[clients.cli]`.
4. Global `config.toml` settings: top-level `provider` / `model`.
5. Built-in fallback: provider `codex`, model `default`.

In other words, **CLI arguments > environment variables > config.toml**.
Within TOML, scoped values override global ones. Unspecified values inherit from
lower-priority settings. If a layer changes the provider without specifying a
model, selection resets to that provider's `default`; a model belonging to the
previous provider is not carried across. Specifying the same provider preserves
the inherited model. Each adapter resolves `default` to its
[small default model](providers.md#default-models).

Environment values override even channel-specific TOML settings. To keep channels
on different providers, put their choices in TOML and leave the global environment
overrides unset. A service uses its own environment; exporting a variable in a shell
TUI and CLI are local clients, not channels. `[clients.cli]` applies to
`krabb ask` and the model used by `krabb session new`. Other plugin commands use
global defaults through their existing environment contract; their own options
remain plugin-specific. Provider-specific default variables such as
`KRABB_OPENROUTER_MODEL` only resolve implicit model names inside that adapter;
they do not replace an explicit concrete model selected above.

Channel conversations follow their channel's configured model on each new turn,
preserving history. `krabb config set` applies global/channel provider and model
changes without restarting the daemon. An in-progress turn keeps its selection.
Use `krabb session model <id> <model>` to pin a conversation's model, or
`krabb session model <id> inherit` to follow channel configuration again. `default`
pins the provider's default model; it does not mean channel inheritance.
Existing channel sessions from versions without pin metadata follow configuration
after upgrading; reapply any explicit pins you want to keep. Local TUI sessions
and scheduled tasks retain their saved selections.

Direct TOML edits require restarting the daemon. Local CLI requests and newly
launched TUI clients read the current TOML settings. You can edit them with:

```sh
krabb config set 'provider="openrouter"'
krabb config set 'model="default"'
krabb config set 'channels.telegram.provider="codex"'
krabb config set 'clients.tui.provider="ollama"'
```

## Paths

Krabb keeps operational state, working files, and installed plugin files in
separate locations under `KRABB_HOME`:

| Location | Purpose |
| --- | --- |
| `data/` | Durable runtime state, including session records, client and delivery state, and plugin-owned data or settings. This is storage, not telemetry collection. |
| `logs/` | Daily application diagnostics, including plugin stderr, in sortable UTC-dated `YYYY-MM-DD.log` or `.jsonl` files. |
| `logs/debug/` | Raw per-command log captures created by `--verbose` and `--debug`. |
| `logs/schedules/` | Append-only per-schedule JSONL outcome logs named `<schedule-name>-<id>.jsonl`. |
| `workspace/` | The default agent working area for project files and context instructions. `KRAB.md` and `KLAW.md` are loaded into turns; file tools are confined to the active workspace. |
| `plugins/<plugin-id>/` | Installed plugin files and their `krabb-plugin.toml` manifests. A manifest declares capabilities; plugin code supplies them through the plugin protocol. |

`KRABB_HOME` contains configuration, the plugin registry, credential
references, durable session state, IPC markers, and a `workspace/` directory
for your Krabb's global personal data and instructions. When the optional
memory plugin is installed, it lazily creates `data/memories/` on its first saved
record or learning-mode setting; no memory directory is created when the
plugin is absent or unused.
`init` creates
`data/system/KRAB.md` and `data/system/KLAW.md`, which `krabb hatch` and `/hatch`
rewrite from your own words, keeping the previous versions as `KRAB.previous.md` and
`KLAW.previous.md`; Krabb injects their current
contents into each model turn alongside the persisted, bounded conversation.
Changes to either file apply on the next turn. These files guide model behavior
but cannot grant capabilities or override host policy.

Together, they share an 8 KiB context budget; excess content is truncated, so
put the most important guidance first and keep both files concise.

TUI-created session IDs use an internal `tui-` namespace. Names shown in the
TUI omit that prefix, and channel sessions remain separately routed, so a TUI
session named `work` does not share history with a channel conversation.

`KRABB_ROOT` is the default workspace exposed to file and search tools. If
unset, it defaults to `KRABB_HOME/workspace`; setting it selects a different
default. A session's explicit workspace replaces that default for the session.
Tool paths are canonicalized and confined to the active session workspace, or
to `KRABB_ROOT` when no session workspace is selected. A root by itself does
not enable tools: channel `tools = true` and daemon approvals are still
required, and shell remains separately disabled by default.

The TUI is a local daemon client. Its `tools` setting defaults to `true` and its
`shell` setting to `false`. Set either under `[clients.tui]` to change them for TUI
turns, and the global approval mode still applies to mutating tools. Other clients and
every channel default to `tools = false`.

The host resolves declared secrets and settings from nonempty environment overrides
first, then from the encrypted file named by `KRABB_CREDENTIALS`, defaulting to
`credentials.json` in Krabb's home. Unset settings use their manifest defaults. `krabb plugin setup <id>` securely prompts
and saves before the plugin is active. The random encryption key is stored in
the OS keyring by default, or a protected key file when no keyring is available.
See [credential storage](authentication.md#provider-credentials) for backend selection,
custom paths, migration, and backups. Personal Codex
authentication is managed by the Codex CLI app-server. Krabb never reads or
forwards Codex access tokens. `KRABB_CODEX_HOME` selects the Codex profile
directory and defaults to the standard `.codex` directory. Set
`KRABB_CODEX_BINARY` to select a non-default executable. When installing the
background service, Krabb records the absolute path of `codex` found on the
installing shell's `PATH`, so user-local installs remain available to the
service. Reinstall with `krabb service install --force` after changing the
executable or its path.

All Krabb configuration variables use the `KRABB_` prefix:

| Variable | Purpose |
| --- | --- |
| `KRABB_HOME` | Krabb state, plugins, and global agent workspace |
| `KRABB_ROOT` | Override the default `KRABB_HOME/workspace` tool root; file tools never read `KRABB_HOME` through it |
| `KRABB_CREDENTIALS` | Encrypted credential file; defaults to `credentials.json` in Krabb's home |
| `KRABB_CHANNEL` | Default channel plugin ID for diagnostics; all loaded channels receive messages |
| `KRABB_MODEL_PLUGIN` | Default intelligence plugin ID |
| `KRABB_MODEL` | Default model identifier |
| `KRABB_MEMORY` | Override the optional memory plugin's JSON index path; Markdown records live under a sibling `records/` directory |
| `KRABB_TIMER` | Legacy timer state path, imported into the scheduler on upgrade |
| `KRABB_DB` | SQLite path; defaults to `data/plugins/sqlite/krabb.db` under Krabb home |
| `KRABB_MEDIA` | Download storage override; defaults to `data/media` under Krabb home |
| `KRABB_WHISPER` | Default speech plugin ID |
| `KRABB_WHISPER_COMMAND` | Local Whisper-compatible executable |
| `KRABB_WHISPER_ARGS` | JSON array of arguments for that executable, with `{input}` for the audio file |
| `KRABB_PLAYWRIGHT_MODULE` | Explicit Playwright package entry point for the browser plugin |
| `KRABB_PLAYWRIGHT_BROWSERS_PATH` | Optional Chromium cache directory when it differs from Playwright's default |
| `KRABB_NODE` | Optional Node.js executable path for the browser worker |
| `KRABB_BROWSER_ALLOWED_HOSTS` | Comma-separated exact host allowlist for browser requests |
| `KRABB_BROWSER_EGRESS_PROXY` | Required controlled HTTP proxy for browser network access; only the browser plugin receives it |
| `KRABB_COMPUTER_MODE` | `isolated` for Linux Xvfb, or `interactive` for native macOS and Windows desktop control |
| `KRABB_COMPUTER_ALLOW_HOST_CONTROL` | Must be `1` to enable interactive macOS or Windows desktop control |
| `KRABB_COMPUTER_DISPLAY` | Dedicated Xvfb display number, above `:0`, for Linux computer control |
| `KRABB_XVFB` | Optional path to the Xvfb executable; defaults to `Xvfb` on `PATH` |
| `KRABB_COMPUTER_STARTUP` | Optional absolute path to one fixed application started in the Linux isolated display |
| `KRABB_COMPUTER_STARTUP_ARGS` | Optional JSON array of fixed arguments for that Linux application |
| `KRABB_OPENAI_KEY` | OpenAI API key |
| `KRABB_OPENAI_MODEL` | Default OpenAI model |
| `KRABB_OPENAI_BASE_URL` | OpenAI-compatible API base |
| `KRABB_ANTHROPIC_KEY` | Anthropic API key |
| `KRABB_ANTHROPIC_BASE_URL` | Anthropic-compatible API base |
| `KRABB_GEMINI_KEY` | Gemini Developer API key |
| `KRABB_GEMINI_BASE_URL` | Gemini-compatible API base |
| `KRABB_OLLAMA_HOST` | Override the saved Ollama endpoint; default `https://ollama.com` |
| `KRABB_OPENAI_CONTEXT_LENGTH` | OpenAI context budget: `auto` uses the model-family catalog; otherwise a token count greater than one |
| `KRABB_CODEX_CONTEXT_LENGTH` | Codex context budget: `auto` uses the model-family catalog; otherwise a token count greater than one |
| `KRABB_OLLAMA_THINK` | Ollama thinking mode: `false` (default), `true`, `auto`, `low`, `medium`, or `high`; model support varies |
| `KRABB_OLLAMA_CONTEXT_LENGTH` | Ollama context override in tokens; default `auto` leaves allocation to the server/model |
| `KRABB_OLLAMA_API_KEY` | Ollama cloud API key |
| `KRABB_LOCAL_URL` | Local server base URL, such as `http://127.0.0.1:8000/v1`; default `auto` finds a running server |
| `KRABB_LOCAL_KEY` | API key for a local server started with one |
| `KRABB_LOCAL_CONTEXT_LENGTH` | Local server context in tokens; default `auto` uses the length the server reports |
| `KRABB_TELEGRAM_TOKEN` | Telegram bot token |
| `KRABB_DISCORD_TOKEN` | Discord bot token |
| `KRABB_DISCORD_GATEWAY_URL` | Optional Discord Gateway URL |
| `KRABB_DISCORD_INTENTS` | Discord Gateway intent bitmask |
| `KRABB_OPENROUTER_KEY` | OpenRouter API key |
| `KRABB_OPENROUTER_MODEL` | Default OpenRouter model slug |
| `KRABB_OPENROUTER_BASE_URL` | OpenRouter-compatible API base |
| `KRABB_OPENROUTER_REFERER` | Optional OpenRouter attribution URL |
| `KRABB_OPENROUTER_TITLE` | Optional OpenRouter attribution title |
| `KRABB_WHATSAPP_TOKEN` | WhatsApp Cloud API token |
| `KRABB_WHATSAPP_APP_SECRET` | WhatsApp webhook signing secret |
| `KRABB_WHATSAPP_VERIFY` | WhatsApp webhook verification token |
| `KRABB_WHATSAPP_PHONE` | WhatsApp phone number ID |
| `KRABB_WHATSAPP_LISTEN` | Local WhatsApp webhook listener |
| `KRABB_WHATSAPP_GRAPH_URL` | Versioned Graph API base |
| `KRABB_SIGNAL_ACCOUNT` | Signal account managed by signal-cli |
| `KRABB_SIGNAL_COMMAND` | Optional signal-cli executable |
| `KRABB_SLACK_BOT_TOKEN` | Slack bot token |
| `KRABB_SLACK_APP_TOKEN` | Slack Socket Mode app token |
| `KRABB_SLACK_CHANNELS` | Comma-separated Slack conversation IDs; saved by `krabb slack setup` |
| `KRABB_CODEX_HOME` | Codex configuration directory |
| `KRABB_CODEX_BINARY` | Optional Codex CLI executable |
| `KRABB_ACP_COMMAND` | External ACP agent executable |
| `KRABB_ACP_ARGS` | JSON array of ACP executable arguments |
| `KRABB_A2A_AGENT_CARD` | Remote A2A agent card URL |
| `KRABB_A2A_RPC_ORIGIN` | Explicit trusted RPC origin when different from the configured agent card origin |
| `KRABB_A2A_TOKEN` | Optional bearer token bound to the configured A2A origin or explicit RPC mapping |
| `KRABB_A2A_TOKEN_URL` | OAuth token endpoint for client credentials; HTTPS except on loopback |
| `KRABB_A2A_CLIENT_ID` | OAuth client ID, used with `KRABB_A2A_TOKEN_URL` |
| `KRABB_A2A_CLIENT_SECRET` | OAuth client secret, kept in the credential vault |
| `KRABB_A2A_SCOPE` | Optional space-separated OAuth scopes |
| `KRABB_AG_UI_LISTEN` | Loopback AG-UI address; defaults to `127.0.0.1:8787` |
| `KRABB_API_RATE` | Requests per minute from one address to `krabb api serve`; defaults to `60` |
| `KRABB_API_WAIT` | Seconds an API request waits for a reply; defaults to `300` |
| `KRABB_SANDBOX_RUNTIME` | `docker`, `podman`, or `off`; optional shell container that takes precedence over the OS sandbox and the host shell |
| `KRABB_SANDBOX_IMAGE` | Locally available image used by the shell sandbox |

Without `KRABB_MODEL`, new host and TUI sessions select `default`. Each intelligence
plugin resolves it to its [documented default](providers.md#default-models).
Legacy `unset` selections also resolve through that adapter; explicit names take precedence.

Operating-system variables such as `HOME`, `USERPROFILE`, `PATH`, and
`XDG_CONFIG_HOME` retain their platform-defined names and are not Krabb
configuration. Tool-native variables used to constrain subprocesses, such as
Git's `GIT_CONFIG_NOSYSTEM`, also retain their required names.

## Channel Policy

Every loaded channel plugin receives messages concurrently. Installing and setting up
WhatsApp keeps Telegram active. `KRABB_CHANNEL` does not restrict the receive loops.
The runtime supervises up to 64 channel loops, including plugins activated while it
is running. Sessions, incoming cursors, and replies remain scoped to their channel.

Channels inherit the global provider and model unless overridden according to
[selection precedence](#provider-and-model-precedence). To use different
intelligence providers simultaneously, configure each channel in `config.toml`:

```toml
[channels.telegram]
provider = "codex"

[channels.whatsapp]
provider = "openai"
model = "default"
```

Install and authenticate both providers. Use `krabb config set` to change channel
selections live, or restart after editing TOML directly. When a channel selects a
different provider without a `model`, its model
is `default`; the global model name is not passed to it. Each adapter resolves that
selection to its [small default model](providers.md#default-models). Existing channel
sessions follow the model setting unless explicitly pinned. Use
`krabb session model <session-id> inherit` to release a pin.
Independent provider processes can generate concurrently. Calls to the same
provider process are serialized.

`krabb whatsapp setup` saves the phone number ID, versioned Graph API base, and
listener address alongside the three secrets. The daemon supplies these values
to WhatsApp on activation and restart; service-file edits are unnecessary.
Nonempty environment variables remain overrides. The webhook listener defaults
to `127.0.0.1:8787`; press Enter at its setup prompt to accept it. Meta still needs
a public HTTPS callback URL routed to that listener and a WABA app subscription;
see the [WhatsApp setup guide](../krabb-plugins/channels/whatsapp/README.md#setup).

`krabb slack setup` saves both Slack tokens and the `KRABB_SLACK_CHANNELS`
conversation list in encrypted storage, then reloads the plugin. The list is
required for Socket Mode and history polling, including DMs. No service-file
changes are needed unless an existing environment override must be removed.
See the [Slack setup guide](../krabb-plugins/channels/slack/README.md#setup).

`krabb signal setup` saves the account identifier for an already registered or
linked `signal-cli` account and activates the Signal plugin. The daemon must run
as the account data's OS user and be able to execute `signal-cli`. The optional
`KRABB_SIGNAL_COMMAND` executable override belongs in the daemon environment;
it is not a setup prompt. See the
[Signal setup guide](../krabb-plugins/channels/signal/README.md#setup) for linking,
native ARM64 builds, direct messages, groups, and troubleshooting.

Direct messages are accepted by default, but tool schemas are not exposed
unless the sender also satisfies the channel policy and daemon approval mode.
Group messages require an `allow` entry. `owner`, `admin`, and `member` match
sender IDs; `topic` and `thread` match platform metadata; `mention` requires
the configured marker in message text. A message must satisfy every configured
policy filter. Set `tools = true` only for channels whose senders are trusted.
Set `shell = true` as well to allow authorized turns to run shell commands on
the daemon's machine; it defaults to `false` and has no effect unless tools are
enabled and the sender is authorized. Use `approval = "prompt"` or
`approval = "auto"` to enable channel tools. Scheduled tasks capture these
effective permissions when created and use them for their later runs.

`search = true` or `false` allows or forbids the provider's own web search for everyone
in a channel or client, and a role's own `search`, such as `[roles.member] search = true`,
decides for that role. Left unset, presets from `standard` up allow it. See
[Search](providers.md#search).

`updates` sets how often long work reports progress: `quiet` (the default, at
most 5 updates per turn or task step), `frequent` (half the quiet intervals,
tasks still at most every 2 minutes), or `off`, which also skips the routing
progress message at the start of a thoughtful turn. Set it at top level, under a
channel, or under a client; a channel or client value overrides the top-level
one. Scheduled runs send no updates.

```toml
updates = "quiet"

[channels.telegram]
updates = "frequent"

[clients.tui]
updates = "off"
```

## Roles And Presets

`config.toml` accepts a global `preset`, per-role defaults in `[roles]`, and the same
two keys in any channel or client section. Roles are `owner`, `admin`, `member`, and
`guest`; presets are `restricted`, `hardened`, `standard`, `loose`, and `unrestricted`. A
role takes a bare preset or a table that may also set `visibility` (`chat`, `integration`,
`all`), `files` (`folder`, `workspace`, `home`, `system`), and `elevation` (`none`,
`packages`, `services`, `full`):

```toml
[roles]
member = "standard"

[channels.discord.roles]
admin = { preset = "loose", visibility = "integration" }
```

Unknown roles, values, and keys fail validation before the daemon starts.

[Access](access.md) explains what each role, preset, and lever allows, their defaults,
how they combine, and which settings are risky. Without any `preset` or `roles` key, Krabb
keeps its behavior from before presets: the channel policy, `tools`, `shell`, and
`approval` decide what runs.

`krabb init preset` writes the sudoers rule for the owner's admin level to
`/etc/sudoers.d/krabb` after `visudo` checks it: `packages` names only the installed apt,
dnf, pacman, and zypper, `services` adds `systemctl start`, `stop`, and `restart`, and
`full` allows any command. On Linux, plugins other than `tools` can never gain privileges,
so helpers that need setuid, such as rootless Podman's `newuidmap`, do not work inside
them.
`krabb doctor` reports whether the rule is there. On macOS, Homebrew installs need no
admin rights, and on Windows, winget installs follow the same approval rule.

`krabb access set telegram admin loose` saves a role, and `--elevation services` adds an
admin level; `--yes` skips the risk question. See [Access](access.md#commands) for every
access command.

Always allow rules are saved in `config.toml` (see [Access](access.md#the-five-levers)):

```toml
[[rules]]
id = "3f9c2a1b"
scope = "telegram:42"
tool = "shell_run"
command = "cargo test"
saved_by = "owner"
```

`krabb approval rules` lists the rules and `krabb approval forget <id>` removes one; Krabb
keeps at most 256.

Without a person at a chat or terminal, the CLI answers approvals as the owner through
the daemon's local API. `krabb approval list` shows each waiting request with its ID,
place, fact line, and exact request; `krabb approval approve <id>` or `deny <id>`
answers it, and `--always` also saves the rule Always allow would. `krabb approval allow
telegram:42 shell_run --command "cargo test"` saves a rule ahead of time, with the same
admin-level check. While the daemon runs, saved and forgotten rules apply at once; every
answer and rule is logged with its source.

## Visibility

`visibility` is a list of outgoing grants, configurable globally or per channel/client:

```toml
[[visibility]]
data = ["memory"]
resources = ["clients"]

[[channels.telegram.visibility]]
data = ["files", "context", "memory", "records"]
resources = ["channels.discord"]
```

Telegram's explicit list replaces the inherited list: Discord can read Telegram's
selected data, while clients receive no Telegram grant. Access is directional;
Discord must grant Telegram separately for reverse access. An explicit empty list
exports nothing. Missing rules mean no exports. Resources accept `global`,
`channels`, `clients`, named integrations, or `isolated`; typed agent selectors are
reserved for future agent support. Tool permissions remain independent of visibility.
See [Visibility And Worktrees](sharing.md) for all data categories and precedence.

## Worktrees

`worktree = false` is the default. Ordinary conversations use the plain workspace
with file ownership and visibility filtering. No Git setup is required.

```sh
krabb worktree setup discord --force
krabb worktree setup tui --client --force
```

Setup confirms a managed repository under `data/workspaces/repository`. Each
conversation gets a checkout under `worktrees/` at runtime, including DMs. Host
state stays under `data/workspaces/conversations/<conversation>`; system instructions stay under
`data/system`. Worktrees bypass all visibility grants and expose only capabilities
that enforce their boundary. `--force` restarts the daemon; otherwise restart it.

`krabb worktree disable discord --force` returns to the plain workspace while
preserving private files and data. For clients, add `--client`. See the
[worktree guide](sharing.md#worktrees) for capability and retention details.

## Plugin Selection

`[plugins.<capability>]` selects plugins for a capability whose composition is
`primary`: `memory`, `store`, `scheduler`, `speech`, or `runner`. With one plugin,
or with no table, nothing needs configuring: Krabb's own plugin serves when installed, and
otherwise the first plugin by ID.

```toml
[plugins.memory]
primary = "zep"
also = ["memory"]

[plugins.scheduler]
primary = "scheduler"
```

- `primary` is the plugin that takes writes and commands.
- `also` lists up to eight additional plugins. Only `memory` and `scheduler`
  accept it: memory reads merge, and each schedule stays with its scheduler.

Krabb rejects other capabilities, repeated IDs, and plugins that are not
installed or do not declare the capability. `krabb plugin use <id> --for
<capability> [--also]` edits this table, keeps the rest of the file, and applies
it to a running daemon. See [Plugin Composition](../krabb-handbook/plugins.md#plugin-composition).

## Remote Agents

Other agents reach Krabb through named agents. Each `[agents.<name>]` picks a
provider, an optional model, and optional instructions of up to 4 KiB that frame
every request it takes. A remote client is a `[clients.<id>]` entry that lists the
agents it may reach and holds the hash of its bearer token:

```toml
[agents.travel]
provider = "openai"
model = "gpt-5.5"
instructions = "Plan trips by rail."

[clients.partner]
agents = ["travel"]
```

`krabb client token partner` creates or replaces the client's token, prints it once,
and saves only its hash as `token`. Restart Krabb with `krabb service restart` so it
takes the new token. A remote client gets tools and the shell only when its entry
sets `tools = true` or `shell = true`, whatever the preset. Its approval is `off`
unless set: tools that change anything are refused and the turn continues. With
`prompt`, such an action waits in the client's task until whoever holds the client's
token approves or denies it, as `task_approve` and `task_deny` with the approval's ID,
or over the [API plugin](../krabb-plugins/api/README.md#approvals); with `auto`, it
runs. A2A callers cannot answer approvals, so give an A2A client `off` or `auto`.
`grants` sets what a remote client may do with its agents: `read` lists them and
reads the tasks, approvals, and conversations the client started, and `create` also
starts and cancels tasks and answers their approvals. `control` pauses, resumes and
steers the tasks the client started. `commands` runs read-only conversation
commands, such as `/status` or `/task list`, in the client's own conversations, and
answers with the same reply channels show. A client without `grants` has `read` and
`create`, as in `grants = ["create"]`, but never `control` or `commands`, which must
be named; an empty list is refused, and only remote clients take grants.
[The MCP plugin](../krabb-plugins/mcp/README.md#serving-krabb-agents) and
[the API plugin](../krabb-plugins/api/README.md) serve these agents too. A remote
client's ID cannot be a built-in client's, and it takes no
`worktree`.
Agent instructions guide the model, while grants, approvals, and tool settings are
what Krabb enforces. [The A2A plugin](../krabb-plugins/a2a/README.md#server-mode)
serves these agents.

## Update Policy

Plugin sources and hashes are stored in `plugins.lock`. The `update` setting
controls startup checks:

- `off` never checks remote sources.
- `check` reports changed sources.
- `prompt` reports changes and waits for `krabb plugin update`.
- `auto` stages, health-checks, and activates updates automatically.

Explicit Git revisions remain pinned. Archive sources require HTTPS and a
`#sha256=` fragment. Updates are staged before activation, and a failed health
check or lock write keeps the previous plugin active.

## State And Recovery

Session transcripts, queued turns, leases, delivery outboxes, and deduplication
records are persisted through the configured store. In-flight turns are
recovered only when their lease is replay-safe; turns that may have run a
mutating tool are marked interrupted. Cancellation clears the lease without
requeuing the turn. Delivery sends are marked uncertain after ambiguous
transport failures and require an explicit operator retry or drop. Session
deletion is rejected while work is active and reports worktree cleanup failures
for retry at the next daemon start.

`backups.keep` is how many of the newest backups in the backups folder Krabb keeps
after each `krabb backup create`; older ones it made there are deleted, and `0` keeps
them all. Backups written elsewhere with `--to` and folders you put there yourself are
never deleted. `krabb backup prune` applies the rule on demand.

## Troubleshooting

Run these commands from the same user account as the daemon:

```sh
krabb doctor
krabb plugin list
krabb service status
```

`doctor` is read-only unless `--fix` is supplied. Use `krabb doctor --fix` to
create missing safe defaults, including the workspace and instruction files;
existing config and instruction files are not overwritten. If a provider is
missing, install or link its plugin and run `krabb doctor` again. If a channel
is silent, verify its token, plugin status, `allow` list, mention filter, and
daemon logs. If tools are unavailable, check `KRABB_ROOT`,
`tools = true`, and that approval is set to `prompt` or `auto`.
When the daemon is stopped, session commands may use the locked offline store;
stale IPC marker files do not establish daemon ownership.
