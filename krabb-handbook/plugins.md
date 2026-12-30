# Plugin Development

Official plugins are small Rust binaries under `krabb-plugins/`, each folder with a manifest
and a one-line installation example. Community plugins may use another language, as long as
they implement the JSON-RPC 2.0 protocol.

## Table Of Contents

- [Manifest](#manifest)
  - [Plugin State](#plugin-state)
  - [Backups](#backups)
- [Credentials And Sign-In](#credentials-and-sign-in)
- [Requests](#requests)
- [Authoring](#authoring)
  - [Channel Formatting](#channel-formatting)
  - [Tool Discovery And Results](#tool-discovery-and-results)
  - [Asynchronous Operations](#asynchronous-operations)
- [Create A Custom Plugin](#create-a-custom-plugin)
- [Plugin Composition](#plugin-composition)
  - [New Capabilities](#new-capabilities)
- [Install And Update Lifecycle](#install-and-update-lifecycle)
  - [Official Plugin Index](#official-plugin-index)
- [Official Plugin Notes](#official-plugin-notes)
- [Agent Interoperability](#agent-interoperability)
- [Guarded Storage Operations](#guarded-storage-operations)
- [Runner](#runner)

## Manifest

```toml
id = "example"
version = "0.1.0"
capabilities = ["model"]
permissions = ["network"]
secrets = ["KRABB_EXAMPLE_KEY"]
krabb = "0.1.0"

[protocol]
major = 0
minor = 2

[[commands]]
name = "example"
description = "Run the example command."
interactive = false
```

### Rules

- Use a stable one-word ID.
- Declare secret names, never secret values.
- Declare every permission and external endpoint, so installation and updates can show the
  operator what changes.
- Command names must be unique across installed plugins, and cannot shadow native commands.
- Capability, permission, and secret lists are checked for known, unique values before a
  plugin can be installed or started.
- Secret and setting declarations must use the `KRABB_` prefix. The host rejects manifests
  that declare unprefixed configuration variables.

### Protocol And Krabb Versions

- Protocol minor versions are backward-compatible: this host accepts plugins declaring 0.0
  through 0.2.
- The current protocol is 0.2, and every bundled plugin declares 0.2.
- The optional `krabb` key names the oldest Krabb version the plugin works with, for a plugin
  that relies on host behavior the protocol does not cover, such as a tool name. Older Krabb
  versions refuse to install it, and say which version it needs.

### The Lock

`plugins.lock` records the canonical source, revision marker, SHA-256 of the manifest and
executable, protocol, version, capabilities, permissions, secrets, and state schema.

- An explicit Git `--revision` is pinned for later updates. Unpinned Git sources follow their
  configured default revision.
- Local and remote updates health-check staged binaries before activation, and refresh the
  hash only after staged activation succeeds. A lock persistence failure restores the previous
  plugin bytes.

### Sources

| Source | Rules |
| --- | --- |
| Git | HTTPS, SSH, or local `file://` URLs. |
| Archives | `.tar`, `.tar.gz`, `.tgz`, or `.zip`, with a SHA-256 fragment. Remote archives need HTTPS. |
| Release archives | Plugin executables sit in `bin/`, beside their manifest. |

Krabb rejects embedded URL credentials, unsafe archive paths, and archive symbolic links.

### Plugin State

A plugin that keeps saved state declares its schema in a `[state]` table:

```toml
[state]
schema = 3
from = [1, 2]
```

| Key | Meaning |
| --- | --- |
| `schema` | The version of the state this release reads and writes, starting at 1. |
| `from` | The older schemas this release migrates to `schema` itself. Up to 64, each lower than `schema`. |

> [!IMPORTANT]
> Krabb never migrates plugin state, and the protocol has no migration method. Migrate on the
> first request that needs the state, not during `hello`, because Krabb starts a new release
> once to check it before the replacement is final.

#### Before Replacing A Plugin

Through `krabb update`, `krabb plugin update`, automatic updates, `krabb plugin install`, or
`krabb import`, Krabb compares the schema recorded for the plugin with the new release's:

| Case | Result |
| --- | --- |
| The same schema, or neither release declaring one | Nothing to do. |
| A release that declares state for the first time | Starts recording it. Update previews show `state: starts recording schema 3`. |
| A schema listed in `from` | A pending migration. Update previews show `state: schema 1 → 3 when it starts`. |
| A lower schema, a schema missing from `from`, or a release that stops declaring state | Refused before anything changes, naming the schemas involved. Under `krabb update`, this refuses the whole update. |

- Uninstalling a plugin keeps its saved data and its recorded schema, so reinstalling an older
  release is refused the same way.
- Keep `[state]` in every later release, and keep older schemas in `from` for as long as
  installs may still hold them.

### Backups

While the daemon runs, `krabb backup create` asks each loaded plugin that declares `[state]` to
pause:

1. The host sends an optional `quiesce` request.
2. The plugin answers once its saved state is complete on disk, such as a SQLite store after
   folding its WAL into the database file.
3. The host copies the state, before the workspace. It sends a paused plugin no other request
   meanwhile: calls wait in the host, so nothing writes and nothing is dropped, and they go
   through after.
4. The host sends `resume` once the copy ends, also when it fails. Answer it with any result.

#### Timing

- A plugin gets 5 seconds to free its current request, and 5 more to answer.
- One still busy keeps working while its state is copied, and one that answers late is
  restarted.
- Either way, and when it answers `quiesce` with an error, the backup names it as copied while
  running.

> [!IMPORTANT]
> A plugin that declares `[state]` must answer `quiesce` or reject it at once, as an unknown
> method. Ignoring it costs a restart. Plugins built before this request reject it, and are
> copied that way, as before. The official memory and SQLite plugins implement it.

## Credentials And Sign-In

### Secrets

For simple tokens and API keys, list their environment-variable names in the manifest's
`secrets` array.

- Krabb supplies `krabb plugin setup <id>`, then passes only the declared stored values into
  the plugin's environment.
- Every declared secret is asked for, optional ones included.
- Cleared and skipped secrets are left out of the plugin environment. The plugin stays
  responsible for requiring credentials when needed.

### Settings

Declare more setup fields with `[[settings]]` entries:

```toml
[[settings]]
name = "KRABB_EXAMPLE_PHONE"

[[settings]]
name = "KRABB_EXAMPLE_LISTEN"
default = "127.0.0.1:8787"
```

- Each setting names a `KRABB_` environment variable. Names must be unique across secrets and
  settings.
- An optional `default` must be nonempty, single-line, and at most 16 KiB.

> [!WARNING]
> Only public defaults belong in manifests. Never put credentials there.

- Setup asks for secrets first, then settings in declaration order. Secret input stays hidden,
  and setting input is shown.
- All values are saved together in the encrypted credential store.
- The host resolves each field from a nonempty environment override, then the saved value,
  then the manifest default, and passes the result to the plugin on launch and reload, so
  services need no extra environment entries.
- Plugin-specific validation stays in the plugin.
- Manifest and lock records without `settings` keep their existing behavior. Settings and
  defaults are recorded in the plugin lock.

### Describing Fields

Describe each secret or setting with an optional `[setup.NAME]` table, so setup explains what
to enter instead of showing only the variable name:

```toml
[setup.KRABB_EXAMPLE_TOKEN]
label = "Bot token"
help = "Create a bot in the example dashboard and copy its token."
url = "https://example.com/bots"
example = "123456:ABC..."
required = true

[setup.KRABB_EXAMPLE_LISTEN]
label = "Webhook listener"
kind = "address"
```

| Key | Meaning |
| --- | --- |
| `label` | A short name shown in the prompt and summary, at most 64 characters. |
| `help` | A one-line explanation, at most 320 characters. |
| `url` | The HTTPS page where the user gets the value. |
| `example` | A public, made-up sample value, never a real credential. |
| `required` | Refuses empty and cleared answers. Default: `false`. |
| `kind` | `text` (default), `integer`, `boolean`, `url`, or `address` (`host:port`). |
| `accept` | Literal values accepted beside `kind`, such as `["auto"]`. |

- Every key names a declared secret or setting, and a setting default must match its kind.
- Older hosts ignore the table, and manifests without it keep the previous prompts.
- Metadata is read from the installed manifest, and is not recorded in the plugin lock.

### Other Manifest Flags

| Flag | Effect |
| --- | --- |
| `check = true` | The plugin answers `check`. After setup saves, the host starts the plugin with the saved values and sends `check` with empty params. |
| `approvals = true` | A channel plugin answers `approval` by showing approve and deny buttons, and reports each press as a `callback` event. `markdown` holds the request with its exact action in a code block, and `text` the same request without formatting. |

#### The Connection Check

- Use a read-only request, such as asking the provider who the credential belongs to.
- Return `{}` when the credential works, and a short JSON-RPC error when it is rejected. Setup
  shows no other result fields.
- Error text is redacted and clipped before setup shows it.
- Setup reports the result but never fails because of it, and skips plugins without the flag
  or that answer method-not-found.

#### Approval Buttons

- Under the `prompt` approval mode, a channel without `approvals` runs no mutating tool, and
  the model is told why.
- The official `telegram` and `discord` plugins can prompt without the flag, since their older
  versions showed approvals before it existed.

### Typing

Declare a channel's typing indicator in a `[typing]` table, so the host can show typing in
bursts with pauses, like a person writing:

```toml
[typing]
lifetime = 5
stop = false
```

| Key | Meaning |
| --- | --- |
| `lifetime` | How many seconds, from 3 to 300, the platform keeps the indicator after one `typing` call. |
| `stop` | `true` when the plugin clears the indicator for a `typing` call carrying `"stop": true`. |

- The host refreshes a second before indicators of up to six seconds expire, at most every four
  seconds, and two seconds before longer ones expire, at most every 30 seconds.
- Without a stop, pauses outlast the lifetime so the indicator visibly disappears. When that
  would exceed the longest human-like pause, typing stays steady.
- A channel without the table keeps the steady four-second refresh, and older plugins never get
  `stop`.

### Required Programs

Declare each external program the plugin runs, which Krabb cannot install for it, in a
`[[requires]]` entry:

```toml
[[requires]]
program = "signal-cli"
setting = "KRABB_SIGNAL_COMMAND"
help = "Install signal-cli from https://github.com/AsamK/signal-cli#installation."
```

| Key | Meaning |
| --- | --- |
| `program` | A plain file name, looked up on `PATH`. |
| `setting` | An environment variable whose value, a file name or an absolute path, overrides it. With no `program`, the requirement applies only once that variable is set. |
| `off` | The setting's values that need no program, such as `off = ["off"]`. |
| `help` | One line, up to 300 bytes, saying how to install or start the program. |

- When a set-up plugin's program is missing, `krabb status` and `krabb plugin list` report
  `missing program` with this help, and `krabb doctor` lists the plugin under "Plugin
  programs".
- A running daemon checks its own environment and `PATH`, which can differ from the shell's.
- A plugin may declare up to eight requirements. Older hosts ignore the table.

### Update Previews

- Update previews show the capabilities, permissions, secret names, settings, and commands
  before and after.
- Confirming the update also accepts these declaration changes, so a separate reinstall is
  unnecessary.
- `--yes` authorizes the saved preview, or creates and applies one when none exists.
- Credential values never appear in the preview.
- Invalid declarations and incompatible protocols stay errors.

### Custom Sign-In

For a custom sign-in flow, declare a command named after your plugin and implement a
subcommand such as `login`. Krabb delegates it to the plugin, as with `krabb codex login`.

- The plugin must be able to start without credentials to offer that flow.
- `setup` never redirects to `login`: a plugin may support both API-key setup and account
  sign-in.
- The host reserves `<id> setup` when secrets or settings are declared. Other subcommands stay
  yours.
- Plugins without either get no generated setup shortcut. Use `krabb plugin setup <id>` when an
  ID conflicts with another command.
- Document which route users should choose, any non-secret settings they need, and whether
  activation starts network activity.

[Plugin Setup](../krabb-docs/authentication.md#plugin-setup) covers the user-facing behavior.

## Requests

### Generate

Model plugins accept `generate` with a `ModelRequest` holding a model name, normalized
messages, a stream flag, and an optional active workspace path.

- The workspace field is backward-compatible, and gives providers the isolated session root
  instead of making them infer it from process state.
- Streamed requests may emit bounded `event` notifications before the correlated response.
  Each must hold a normalized `Event` object, and malformed notifications are rejected.
- Providers that support streamed tool calls route each request through the host's policy
  callback.
- They return `ModelReply`, or a JSON-RPC error.
- Keep stdout for JSON-RPC frames, and write diagnostics to stderr.
- Model plugins that accept images declare the `vision` capability in both their manifest and
  `hello` response. The host checks it before dispatching an image turn. It describes
  request-shape support, not whether every selected model accepts vision.

### Context

Model plugins may advertise the additive `context` capability, and implement:

| Method | Contract |
| --- | --- |
| `model.info` | Takes `{ "model": "..." }`. Returns optional `window: { tokens, output }`, `without_search`, `compact: bool`, and `search: bool`. `tokens` is the total context capacity, and `output` the reserved generation space. When the provider's own search accepts less than the model, `window` is the one with search, and `without_search` the larger one of requests that cannot search. |
| `model.compact` | When `compact` is true. Takes `model`, normalized `messages`, `max_tokens` (the desired summary length), and optional `output` (the total generation allowance). Returns `{ "text": "portable summary" }`. |

- The host owns compaction, fallback summarization, caching, and final truncation. Providers
  only supply limits and integrations.
- `ModelRequest.generation` carries `output`, `summary`, and `search`. Summary requests must
  turn off tools and search.
- A system message with the ID `krabb-web-search` tells the model whether search is on. A provider
  that finds out only while it builds a request that search cannot run replaces it, as
  `krabb_core::context::drop_search` does.
- An advertised capability with invalid metadata fails closed.
- Legacy plugins without `context` keep their existing request path, and get no automatic
  budgeting.

### Execution Metadata

Model metadata may include optional `execution` information:

| Field | Values |
| --- | --- |
| `deployment` | `unknown`, `local`, or `remote`. |
| `identity` | Opaque. It must change with the deployment, model, or configuration, and must not hold an endpoint URL or credential. |
| `streaming`, `cancellation`, `usage`, `recoverable`, `deadlines` | Explicit booleans. |

- Ollama also exposes this object through `model.execution`.
- Cancellation means confirmed cessation of provider computation. Closing an HTTP request
  alone does not establish that guarantee.

### Deadlines

After deadline negotiation, `generation.limits` can hold `first_millis`, `idle_millis`, and
`total_millis`.

- Each must be positive, first and idle cannot exceed total, and total cannot exceed
  86,400,000 milliseconds.
- They bound one inference call, independently of a durable task's lifetime.
- The host restricts admitted limits to its remaining allowance, and keeps them through context
  preparation and summary generation.
- Automatic forwarding needs an output allowance. Providers without a context window can get
  explicitly admitted generation metadata.
- Requested deadlines fail when the provider does not advertise support.
- Legacy requests leave out the new fields.

#### Renewal

A provider that also advertises `renewal` can get `generation.limits.ceiling_millis` on
streaming calls: the highest total the host may later admit.

- The provider applies its transport timeout at that ceiling, but enforces `total_millis`.
- During the call, the host may send the note `generation.renew`, with `id` (the call ID) and a
  larger `total_millis` no greater than the ceiling.
- The host first saves the extension in the task account, renews only after real output since
  its last check, renews at most three times by half the original total, and never renews a
  silent call.
- Providers without `renewal` keep their fixed admitted envelope.

#### Ollama

- Applies the admitted HTTP timeout instead of its default client timeout.
- Enforces silent-prefill and inactivity limits, and keeps its total limit fixed unless a
  valid renewal raises it within the admitted ceiling.
- Text, reasoning-token progress, and changed tool content count as activity. Transport
  heartbeats and unchanged tool snapshots do not.
- Reasoning text is neither kept nor shown.
- Execution metadata refreshes after a provider restart.

### Timing And Allowances

The host picks an allowance from bounded local timing observations and conservative priors.

- Optional `ModelReply.timing` reports `load_millis`, `prefill_millis`, and `decode_millis`.
  Missing phases stay unknown.
- The host keeps impossible reports out of learning.
- Ollama converts final response timings from nanoseconds, and leaves cached prefill out of
  fresh-prompt rate learning.

| Limit | Value |
| --- | --- |
| Profiles | At most 64, with 32 observations each, expiring after seven days. |
| Rate estimates | Need eight reports and at least 512 input or 128 output tokens, using the conservative 90th percentile. |
| Margin | 50% plus two seconds. |

Configuration identity and context-window changes isolate samples.

#### Priors

| Deployment | Cold Loading | Per Input Token | Per Planned Output Token |
| --- | --- | --- | --- |
| Local, unknown | 120 seconds | 100 milliseconds | One second |
| Remote | Five seconds | Two milliseconds | 50 milliseconds |

- Predictions also include warm floors and separate inactivity limits.
- These priors and synthetic held-out fixtures are not hardware performance guarantees.
- Requests predicted from measured rates to exceed the remaining hard allowance fail before
  generation. Priors alone never refuse one: it runs within what remains of the allowance,
  unless that is too short to load the model or a call since the last answer ran out of as much.
- Current forecasts use 512 planned output tokens for fast work and 1,024 for other work, plus
  summary preparation where needed. The provider's actual output bound is kept.

#### Attempts

- Observations distinguish completion, failure, host timeout, cancellation, interruption, and
  intentional handoff.
- Incomplete attempts keep a bounded elapsed time with unknown token usage and phase timings.
  This is a censored observation, not a zero-cost charge or a measured decode rate.
- Recent failures lower confidence and use at least the fallback priors, without shortening
  measured rates kept in history. Both phase rates need eight valid fresh reports after the
  last failure to restore measured confidence.
- Cancelled and handed-off attempts do not mark the provider as failed.
- Cancellation records a local request outcome, and does not confirm that remote computation
  stopped.
- Unknown adapter failure causes stay unknown, rather than being classified from message text.
- Measured responsiveness and resource benchmarks are tracked in the [roadmap](../ROADMAP.md).

### Opaque Context

Optional `Event::Context` and `Content::Context` carry a bounded opaque `state`, with
`provider`, `model`, and `data`.

- Only the matching provider and model may interpret it.
- It is kept with assistant tool calls, left out of display and summaries, and never treated as
  host instructions.
- Do not modify signed provider payloads.
- Upgrade new hosts and plugins together for this protocol 0.1 extension. Older hosts cannot
  decode the new content and event variants.

### Host Methods For Agent Plugins

| Method | Use |
| --- | --- |
| `host/model_stream` | Gets normalized text and tool events in `ModelReply.events`. The host collects them and returns them with the completed reply. |
| `host/approve` | Relays an external agent's permission request with a `question`. |
| `host/remote.catalog`, `host/remote.call` | Serve remote clients, each with the remote caller's `token`. |

#### Model Streams

- Bridges should keep opaque context and thought signatures with assistant tool calls.
- The host has a bounded live continuation cache for clients that leave these fields out. It
  does not survive a daemon restart.

#### Approvals

The host answers `{"approved": bool}` from the approval mode:

| Mode | Answer |
| --- | --- |
| `off` | Denies. |
| `auto` | Allows. |
| `prompt` | Asks the person. JSON and non-interactive runs deny. |

- The host shows the question with control characters replaced, and refuses one beyond the
  approval display limit.
- Hosts without this method answer `-32601`, which a plugin must treat as a denial.

#### Remote Clients

A plugin command that serves remote clients, such as `krabb a2a serve`, calls these through the
CLI, which forwards them to the daemon. The daemon matches the token's hash to a configured
client and acts only as that client. The plugin never gets the daemon's IPC token.

- `catalog` answers the client and the `operations` its grants allow, each with a `name`,
  `description`, JSON Schema `input`, and whether it `mutates`, so a server lists them without
  deciding what is allowed.
- `call` runs one `operation` with its `arguments`. For `agent_send`, a request `id` replays a
  repeated request, also one sent without a `context`.
- Tasks are only those the same client started.

| Operation | Grant | Arguments |
| --- | --- | --- |
| `agents_list`, `task_read` | `read` | |
| `agent_send` | `create` | An `agent` the client lists, `text`, and an optional `context`. |
| `task_cancel` | `create` | |

| Code | Refusal |
| --- | --- |
| `-32001` | An unknown token. |
| `-32003` | An agent the client may not reach. |
| `-32004` | A task it cannot see. |
| `-32005` | An operation its grants do not allow. |
| `-32602` | An unknown operation, or invalid arguments. |

### Before Publishing

Test plugins with malformed frames, oversized frames, cancellation, process exit, unknown
methods, and protocol mismatch before publishing an archive.

## Authoring

Start a plugin as an independent process that reads and writes bounded JSON-RPC 2.0 messages
over the host framing transport.

- Complete the `hello` handshake before serving requests.
- Keep diagnostics on stderr.
- Return a JSON-RPC error for malformed or unsupported calls.
- Use bounded reads, bounded writes, and a clean `shutdown` path. The host may end the process
  tree after a timeout.
- Never add a direct dependency from one plugin to another.

The smallest useful plugin usually needs these handlers:

```text
hello     describe the plugin ID, version, protocol, and capabilities
ping      confirm that the process is healthy
shutdown  stop accepting work and exit cleanly
command   run a manifest-registered CLI command
```

### Parallel Calls

- The host's `hello` request asks `"parallel": true`.
- A plugin that serves several calls at once answers `"parallel": N`, the most calls it
  accepts, and from then on adds `"call": <id>` to the params of each event and host request it
  sends for a call, so the host can tell concurrent calls apart.
- A plugin that says nothing gets one call at a time, as before.
- `serve_events_concurrent` in `krabb-core` does all of this, and `serve_events_parallel` sets
  a lower limit, such as 1 for a local engine.
- The host sends `cancel` with the call's ID when it stops waiting for one.
- A stderr line that starts with `[call <id>] ` belongs to that call, so the host logs it with
  the call's task or delivery ID. `Emitter::diagnose` writes this prefix when the host asked
  for parallel calls. Without a prefix, the host attributes a line only when one call could
  own it.
- A model plugin changes files and runs commands only through Krabb's tools, which hold the
  workspace for the change.

### Capability Methods

Capability methods are typed by the normalized protocol, not by vendor wire formats.

| Plugin | Implements |
| --- | --- |
| Model | `generate`. |
| Channel | `poll`, `send`, and acknowledgement methods. Media-capable channels may expose `media`, to resolve a normalized external reference into a bounded private file. |
| Tool | Only the operations it declares. |

### Typing

Channels may implement `typing`, with the same chat, channel, and thread routing fields as
`send`, without text or a delivery ID, and return `true` on success.

- The host also supplies `message` (the incoming event ID as a string) and `private` (whether
  the conversation is a DM), so plugins can reference the incoming message or tell individual
  and group recipients apart. Older handlers may ignore them.
- For a channel that declares `stop = true` in `[typing]`, the host adds `stop` (`true`) when
  the plugin should clear the indicator instead of showing it.

#### How The Host Shows It

- In bursts of 4 to 15 seconds with irregular pauses, refreshing within each burst before the
  declared lifetime ends.
- Typing never pauses in the first six seconds of a turn, or within four seconds after reply
  text arrives. Reply text and an answered approval end a pause.
- A pause clears a stoppable indicator, retrying a failed stop once, and a cancelled or
  interrupted turn clears it too.
- Unsupported methods turn this hint off for the current turn. Failures and the two-second
  timeout wait for the next beat. They never fail or replay the turn.

| Channel | Typing |
| --- | --- |
| Discord, Signal | Direct and group conversations. |
| WhatsApp | Also marks the incoming message as read. |
| LINE | The loading animation in private chats. Groups and a stop return `false`, since LINE has no way to end it early. |
| Slack | Assistant status in DM threads, when the app has access to that API. Ordinary channels and unthreaded messages return `false`, without sending a placeholder message. |

### Channel Formatting

The optional `hello.formats` array advertises accepted text input formats.

- A channel that accepts portable CommonMark with GFM strikethrough, tasks, and tables returns
  `"formats": ["markdown"]`.
- The host then sends `"format": "markdown"` beside the original `text` in `send` and `edit`.
- The adapter owns rendering to its platform's supported markup, entities, or rich-text blocks,
  including safe escaping, Unicode offset conversion, and chunking.
- Unsupported structures must stay readable, link destinations must not disappear, and literal
  code is kept.

#### Without Formats

- Leaving out `formats`, or advertising only unknown formats, keeps the legacy contract: the
  host converts Markdown to plain text and leaves out `format`.
- An absent `format` always keeps the adapter's existing text semantics.
- This is an additive protocol 0.1 extension, and older hosts ignore the optional handshake
  field.
- New platforms opt in through their handshake, without changing a host platform list.

#### Drafts

- Streaming sends and edits may include `"draft": true`. A rich adapter sends or edits only its
  first rendered chunk for such previews.
- The final call leaves out `draft`, edits the preview, and sends overflow chunks once.
- Never retry an uncertain delivery just to fall back to another format.
- Outbox records keep the original Markdown, so retries and scheduled deliveries negotiate
  against the currently loaded channel adapter.

### Tool Discovery And Results

A plugin that advertises the `tool` capability can expose its model-callable tools through
`tools/list`.

- Return an object with a `tools` array. Every entry uses the normalized `ToolSpec` fields
  `name`, optional `description`, and JSON Schema `schema`.
- Name each tool `radix_action`, such as `browser_open`. [Tools](../krabb-docs/tools.md) lists
  the names Krabb already uses.
- Keep names unique across all active tool plugins. The runtime rejects duplicate names, rather
  than routing a call to an arbitrary provider.
- The legacy `tools` plugin keeps its built-in schemas as a fallback, for older installed
  binaries that do not implement `tools/list`.

#### Purpose

- For each tool that may need approval, the runtime adds an optional `purpose` string to the
  schema the model sees, so the model can say in one line why it wants the call.
- The runtime removes `purpose` before it validates the call, binds the approval, and sends the
  call, so plugins never get it.
- A tool that declares its own `purpose` property keeps it, and gets no host purpose.

#### Results

Tool methods may return the legacy `{ "text": "..." }` result, or normalized multimodal
content:

```json
{
  "content": [
    { "kind": "text", "text": "Screenshot captured." },
    {
      "kind": "image",
      "uri": "data:image/png;base64,...",
      "alt": "Browser viewport"
    }
  ],
  "metadata": { "width": 1280, "height": 720 }
}
```

- The runtime validates inline PNG and JPEG image data, and enforces its image and protocol
  limits before adding it to the next model request.
- The selected model must advertise vision support.
- Temporary tool images stay available during the current turn, and are replaced with text in
  saved transcripts.

#### The Trusted Envelope

For non-`tools` providers, invocation parameters use a trusted envelope:

```text
{ "arguments": <model arguments>, "host": { "session": "...", "turn": "..." } }
```

> [!IMPORTANT]
> The runtime supplies the host values after validating the model arguments. A plugin must use
> them for ownership and turn-scoped observations, and never accept model-supplied values in
> their place.

#### Browser And Computer

- The `browser` plugin needs Node.js, Playwright 1.64.1, and a separately installed Chromium
  build. Install those dependencies explicitly: browser turns never download executable
  packages.
- Its URL allowlist and request filters are defense in depth, and do not replace an
  operating-system egress boundary. See
  [`krabb-plugins/browser/README.md`](../krabb-plugins/browser/README.md).
- The [Computer plugin guide](../krabb-plugins/computer/README.md) covers its Linux isolated
  display and opt-in macOS and Windows desktop modes. A virtual display confines no processes,
  files, or network access.

### Asynchronous Operations

Plugins can expose optional operation endpoints beside their existing capabilities.
`operation.list` returns an `operations` array of normalized specs, each with its input schema
and whether it supports cancellation. Hosts discover this interface once per runner process
before using it.

| Method | Input | Result |
| --- | --- | --- |
| `operation.start` | `id`, `name`, `arguments` | A normalized operation receipt. |
| `operation.inspect` | `name`, `handle` | The current state and any final result. |
| `operation.cancel` | `name`, `handle` | The backend state after the cancellation request. |
| `operation.result` | `name`, `handle` | A terminal receipt, or an error while work continues. |
| `operation.input` | `name`, `handle`, `text` | A receipt after the backend took the person's answer. |
| `operation.pause` | `name`, `handle` | A receipt after the backend paused the task. |
| `operation.resume` | `name`, `handle` | A receipt after the backend resumed it. |
| `operation.recover` | `id`, `name`, `arguments` | The receipt of the task a repeated start returns. |

#### Receipts

- A receipt holds `state`, an optional opaque `handle`, an optional normalized tool `result`,
  and an optional `detail`.
- Active states need a handle, and successful completion needs a result.
- Start arguments are limited to 64 KiB, handles to 4 KiB, and receipts to 256 KiB.
- An error response to `operation.start` means nothing started, so the task continues.
- Unknown outcomes need reconciliation before another external start.
- The host owns authorization and durable coordination. Adapters own external handles and wire
  payloads.
- The A2A adapter implements these endpoints, with endpoint pinning and authenticated status
  retrieval.

#### How The Host Uses Them

- For durable foreground and background tasks with tool permission, the runtime offers
  discovered operations as `<plugin>_<name>`, such as `runner_delegate`. Isolated workspaces
  and scheduled runs do not expose this interface.
- The configured mutation approval policy applies before admission.
- The model supplies a contextual acknowledgement. The host saves the intent before dispatch,
  and the receipt before handoff.
- Monitoring uses no inference, and backs off to at most five minutes between inspections.
- Adapter outages retry inspection of the saved handle, never the external start.

#### Input

- When an operation waits for input, the person's answer in the originating conversation goes
  to `operation.input` once.
- A runner without the method answers `-32601`, and the host blocks the task with a notice
  instead of dropping the answer.
- A runner answers `-32010` when the backend certainly did not take the answer, and the host
  shows its message. After any other error the host reports that it could not confirm the
  answer. It never sends an answer again.
- Backend input requests are surfaced as blockers. Sending more input through an existing
  external handle is not supported yet.

#### Time Limits And Cancellation

- An operation past the optional `operations.max_seconds` allowance gets a cancellation request
  when supported, and blocks for review once it settles.
- A cancellation call that fails or is refused is sent again. One interrupted by a restart is
  reconciled by inspection instead.
- Cancellation requests are dispatched at most once, followed by inspection of the actual
  state. A running receipt does not mean an effective cancellation.
- The task has no lifetime deadline, though each inspection has a bounded transport allowance.

#### Pause

- Pause fences further productive actions.
- A runner that can pause the backend task gets `operation.pause` once when the task pauses,
  and `operation.resume` once when it runs again. One that cannot answers `-32601`, and is not
  asked again.
- Without backend pause support, running external work keeps the task pausing until it
  settles.
- A backend waiting for input also gives a pause boundary, and minimal receipt inspection can
  continue while paused.

#### Lost Starts And Results

- A lost start receipt goes to `operation.recover` once, with the original start. Only a runner
  whose backend returns the same task for a repeated start answers with its receipt.
- Any other answer, such as `-32601`, blocks related work for review, as does an unknown
  outcome.
- Terminal receipts are collected once, and included as external data when inference resumes.

## Create A Custom Plugin

Custom plugins are supported today. A plugin source folder needs a manifest and a built
executable, with this layout:

```text
hello/
├── krabb-plugin.toml
└── bin/
    └── krabb-plugin-hello
```

- On Windows, use `krabb-plugin-hello.exe`.
- The manifest ID, the executable name, and the command install ID must match.

A command-only plugin can start with no capabilities:

```toml
id = "hello"
version = "0.1.0"
capabilities = []
permissions = []
secrets = []

[protocol]
major = 0
minor = 2

[[commands]]
name = "hello"
description = "Run the Hello plugin."
interactive = false
```

- The executable must complete the `hello` handshake, and implement `ping`, `shutdown`, and
  `command`.
- Keep protocol responses on stdout and diagnostics on stderr, and use bounded JSON-RPC 2.0
  lines.
- Add capability-specific handlers only for the capabilities the manifest declares.

### Develop And Install

Build the executable, then link it into a local Krabb installation for development, or install
a copy for regular use:

```sh
krabb plugin install hello --source ./hello --link
krabb plugin list
krabb doctor
krabb hello
```

Linking validates the manifest, checks the executable, runs a health check, records the
canonical source and checksum in `plugins.lock`, and hot-loads the plugin when the daemon is
running. A stopped daemon discovers it on its next start.

### Distribute

Publish the source or a checksummed archive, and install it with a pinned revision:

```sh
krabb plugin install hello https://github.com/example/hello.git \
  --revision COMMIT_SHA
```

- Private repositories work when Git authentication is already configured on the operator's
  machine.
- Review permissions, secrets, and source revisions before installing a custom plugin.
- The planned `krabb-plugins/template` starter will provide a complete Rust example. Until
  then, use this guide and the existing plugins as protocol references.

## Plugin Composition

Krabb fixes how plugins that declare the same capability combine. A plugin declares
capabilities in its manifest and handshake, but cannot change their composition.

| Composition | Capabilities | Behavior |
| --- | --- | --- |
| `stack` | `channel`, `tool`, `mcp`, `client`, `resource`, `agent` | Every installed plugin contributes at once. |
| `select` | `model`, `context`, `vision` | Each conversation uses one model plugin, chosen by the [model selection](../krabb-docs/configuration.md#provider-and-model-precedence). `context` and `vision` are features of that plugin. |
| `primary` | `memory`, `store`, `scheduler`, `speech`, `runner` | One primary plugin takes writes and commands. |

### The Primary

- With one plugin for a primary capability, there is nothing to configure.
- Without a selection, Krabb's own plugin serves when installed (`memory`, `sqlite`,
  `scheduler`, `whisper`, `runner`), and otherwise the first plugin by ID, so installing or
  updating another plugin never takes a capability over.
- Installing a second plugin for a primary capability never takes over: Krabb saves the
  current one as the primary, and prints how to select the new one.

```sh
krabb plugin check zep --for memory
krabb plugin use zep --for memory
krabb plugin use cron --for scheduler --also
```

| Command | Effect |
| --- | --- |
| `plugin check <id> --for <capability>` | Runs read-only conformance probes for the protocol methods Krabb calls on that capability, such as memory `index`, `search`, and `list`, or scheduler `list` and `due`. Fails when a method is missing or answers in the wrong shape. Run it before selecting a plugin. |
| `plugin use` | Saves the selection in [`[plugins.<capability>]`](../krabb-docs/configuration.md#plugin-selection), and applies it to a running daemon. A daemon that refuses it keeps the previous configuration. |

- Configured plugins must be installed and declare the capability.
- Uninstalling a plugin drops it from the selection.

### Where The Primary Applies

- The runtime resolves memory, store, scheduler, speech, and runner through the primary
  everywhere.
- `krabb memory`, `krabb data`, `krabb schedule`, and the TUI's `/memory`, `/data`, and
  `/schedule` follow it. On the CLI, add `--plugin <id>` to reach another installed plugin of
  that capability.
- A plugin of the same capability may provide the `memory` or `data` command, and the selection
  picks which one answers.
- A configured primary that is unavailable leaves the capability unavailable. Krabb never
  substitutes another plugin.
- A runner starts external work for the owner, so only the plugin named `runner` serves it,
  unless `[plugins.runner] primary` names another.

### Combining With Also

Memory and scheduler plugins combine. `also` adds plugins next to the primary:

| Capability | How They Combine |
| --- | --- |
| Memory | Reads, the context index, `memory_search`, and IPC `search` and `index` merge the primary's entries with every additional plugin's, each marked with its source. The index stays within the usual context bound. Writes go to the primary, unless a command names another with `--plugin`. |
| Scheduler | Each schedule belongs to the scheduler that holds it, and each scheduler runs its own. Lists merge, with a scheduler column. Pause, resume, run, retry, update, and cancel reach the owner. New schedules go to the primary. |

- Roles, visibility, presets, and approvals apply to every plugin the same way.
- Store, speech, and runner have one provider, so `also` is refused for them.

### Switching The Primary

Switching the primary keeps data where it is.

| Capability | After A Switch |
| --- | --- |
| Memory, scheduler | The previous primary stays as an additional plugin, so its memories stay readable and its schedules keep running. Undo with `krabb plugin use <previous> --for <capability>`. |
| Speech, runner | They hold no data. |
| Store | Holds Krabb data the store protocol cannot export, so Krabb refuses to switch it, and names the next step instead. |

### New Capabilities

New ideas grow in three levels:

1. **Tools.** A plugin exposes a new idea, such as a classifier, as tools with no host change:
   declare the `tool` capability, and answer `tools` and `execute` as
   [Tool Discovery And Results](#tool-discovery-and-results) describes. For example, a
   `classify_text` tool takes text and returns labels. Tools stack, follow the approval policy,
   and need no selection.
2. **Custom capabilities.** A plugin will declare a namespaced capability of its own, which
   other plugins and the host can discover and call. This level is planned, and tracked in
   issue #387.
3. **Promotion.** When a custom capability is widely used, Krabb can promote it to a system
   capability: the host adds it to the composition table, defines its protocol methods,
   conformance probes, and export or import, and integrates it with roles, visibility, and
   approvals. Promotion is a Krabb release with a protocol minor version, so existing plugins
   keep working.

## Install And Update Lifecycle

### Installing From The Index

When `plugin install` gets one or more IDs without `--source`, Krabb installs each from the
[official plugin index](#official-plugin-index): the newest stable, non-withdrawn version whose
protocol this host supports and that has a build for this target.

| Form | Installs |
| --- | --- |
| `<id>` | That version. The lock records the source as `index:<id>`, which `plugin update` follows to newer versions. |
| `<id>@<version>` | One published version, pinned and recorded as `index:<id>@<version>`. A pinned version other than the latest is used at your own risk. |
| `<id>@latest` | Returns to following updates. |
| `--unstable` | The newest version, pre-releases included, pinned when it is a pre-release. Run it again to move to a newer one. |

- A pre-release of Krabb picks the newest such version with pre-releases included, whatever its
  number.
- A pre-release plugin installed this way stays after Krabb moves to a stable release, until a
  newer stable plugin version replaces it.
- Krabb never compiles a plugin when no build exists for the target. Pass an explicit local path
  or Git URL with `--source` instead. Explicit sources apply to one plugin ID per command.

### Official Plugin Index

Plugins are versioned and published independently of Krabb releases, which contain only the
host.

- Every published version is a tag in one public OCI repository,
  `ghcr.io/krabblab/krabb/plugins`.
- The repository's `index` tag holds a summary that release automation rebuilds from those
  tags, so it never drifts from what is published.
- Each plugin lists every published version with its protocol, the oldest Krabb it works with
  when its manifest names one, release date, permissions, secret names, an optional withdrawal
  reason, and one SHA-256 digest and size per target.

```json
{
  "schema": 1,
  "registry": "ghcr.io/krabblab/krabb/plugins",
  "signed": 1798182000,
  "plugins": {
    "telegram": [
      {
        "version": "0.1.0",
        "protocol": {"major": 0, "minor": 2},
        "krabb": "0.1.0",
        "released": "2026-11-20",
        "permissions": ["network", "filesystem"],
        "secrets": ["KRABB_TELEGRAM_TOKEN"],
        "artifacts": {
          "x86_64-unknown-linux-gnu": {"sha256": "…", "size": 4194304}
        }
      }
    ]
  }
}
```

#### Proof Of Origin

- The official index counts only with the proof beside it that Krabb's Index workflow made it on
  `main`. That workflow signs no archive that Publish did not sign, so the digests in the index
  stand for our own builds.
- `signed` is the time it was made. Krabb uses no index older than its last one, since an old one
  could hide a withdrawal. A new installation has no last one to compare with.
- When an index does not count, Krabb says why and uses the last one that did.
- An index from `KRABB_PLUGIN_INDEX` and plugins from elsewhere have no such proof. Krabb logs
  when it uses another index, and whoever sets it answers for it.

#### Downloads

- Archives are blobs in that repository, addressed by their digest.
- Krabb asks for an anonymous pull token, downloads the index or an archive by digest, and
  verifies it, so published versions are immutable and need no GitHub account or other tools.
- Krabb reads the index on each install, update, or `plugin versions` call, reusing it for a
  minute, and keeps a copy of each index location under `cache/` for when that index is
  unreachable.
- `KRABB_PLUGIN_INDEX` reads another index from an OCI reference such as
  `ghcr.io/owner/plugins:index`, an `https://` URL, or a `file://` path. A `file://` index may
  also name a `file://` registry folder laid out as `blobs/sha256/<digest>`.

#### Which Versions Install

- A version installs automatically when its protocol has the host's major version and a minor
  version no newer than the host's, and when the host is at least the `krabb` version the
  plugin names, if any.
- On a stable Krabb, pre-release versions such as `0.2.0-rc.1` install only when named, or with
  `--unstable`. A pre-release of Krabb installs them by default.

### Local Development

- With `--link` and no `--source`, Krabb looks for each plugin in the local
  `krabb-plugins/<id>` folder, or in a category folder such as `krabb-plugins/channels/<id>`.
  Run the command from the repository root, and build each plugin first in the workspace's
  `target/debug` folder.
- By default, `krabb plugin install` copies the verified executable into the Krabb home, so it
  is independent of its source.
- `--link` uses the local development workflow instead: Krabb canonicalizes the source,
  validates the manifest, stages the executable, runs a health check, and links the built
  executable into the Krabb home, copying it if symlinks are unavailable.
- Rebuilding and running the command again picks up local changes.
- `krabb plugin update` repeats the process for locked entries, and keeps installed files in
  place until each staged replacement passes validation.

> [!IMPORTANT]
> Linked plugins depend on the checkout staying at the same path. If you move it, build in the
> new checkout and run `krabb plugin install codex tui --link --yes` from its root, with the IDs
> you linked. This refreshes both executable links and recorded sources, without resetting
> configuration or credentials. Running `make` installs the CLI and daemon, and does not
> relocate existing plugins.

### Listing And Health

- `plugin list` reports binary presence, not authentication or running health, and shows the
  credential setup command where available.
- Its JSON `health` field keeps `ready` and `missing` for binary presence.
- `krabb doctor` checks local installation integrity, and `krabb status` checks runtime
  availability.
- Update checks report unavailable local sources directly. Restore the source, or reinstall from
  its new location, before updating.

### Activation

- After `install` commits the plugin and lock entry, the CLI asks a running daemon to start it
  through authenticated local IPC, so it becomes available without restarting the daemon or
  reinstalling the core.
- When no daemon runs, it is discovered at the next daemon start.
- A selected model plugin loads when installed, and reports missing authentication when a
  request needs it.
- Channel plugins load only when their required credentials are ready.
- An activation error leaves the verified plugin installed, prints the reason, and returns a
  failure exit status.
- After upgrading the daemon binary itself, restart the service once so it understands new host
  capabilities.

### Live Updates

`plugin uninstall` unloads an active process before deleting its files. `plugin update`
prepares and verifies each replacement while the old process keeps serving, then switches that
plugin over between its requests.

1. The request in flight finishes on the old version.
2. The plugin's next requests wait only for the switch, while other plugins, channels, clients,
   and conversations keep running.
3. The old process stops before the new one starts, so a channel's inbox, socket, or webhook
   port never has two owners.
4. The daemon commits the files and lock record, and publishes the new version under the same
   process slot, so turns already under way continue on it.

- As after a restart, state a plugin keeps only in memory does not carry over. The host keeps
  conversations, deliveries, and provider continuations.
- Before the new version starts for real, it starts once in a scratch home and completes its
  handshake within 30 seconds, so a version that cannot start never runs a tool, or reads,
  writes, or migrates the state Krabb keeps for the installed version. Installs and offline
  updates run the same start check.
- A failed check, start, or commit restores the installed files, and restarts the previous
  version from its running image. If it cannot restart, the plugin is unloaded and the update
  says to run `krabb service restart`.
- Inactive plugins stay inactive, and the daemon does not restart.
- If a single request runs longer than 310 seconds, the update is deferred and the old plugin
  keeps running.

#### Executable Images

- Running processes use private executable copies, so replacing installed files does not change
  the executable an existing turn or its recovery uses.
- Copies are removed on shutdown, and startup reclaims abandoned copies without deleting leased
  live images.
- An older running daemon without the update operation is left untouched, and gets an
  actionable upgrade or restart message.
- Offline updates hold the daemon lock.

### Releasing Changes

- When a plugin changes its capabilities, permissions, secrets, settings, or protocol range,
  bump its version and update its README.
- Merging a version bump to `main` publishes that version to the plugin index. See
  [plugin releases](release.md#plugin-releases).
- Keep explicit Git revisions pinned for reproducible deployments.

> [!WARNING]
> Never place credentials in the manifest, source URL, archive name, or diagnostic output.

### Credentials At Runtime

- The host honors dedicated environment variables first, then decrypts stored credentials with
  the keyring or the configured key file.
- Plugins get only their declared secret values in their process environment, and need not
  implement encryption or access the master key.
- Keep credential and key files outside version control. See
  [credential storage](../krabb-docs/authentication.md#provider-credentials).

## Official Plugin Notes

### MCP

The MCP plugin exposes bounded `stdio` and Streamable HTTP bridges.

| Bridge | Rules |
| --- | --- |
| Stdio | Requests need an explicit `approved: true` flag, since they start an operator-selected process. It initializes the child and sends `notifications/initialized` before performing an operation. |
| HTTP | Accepts only HTTPS or loopback endpoints, with strict host-boundary checks, and never invokes a shell. It negotiates JSON and SSE responses, and accepts empty 202 acknowledgements. Callers perform initialization, and pass the returned `session_id` and negotiated `protocol_version` on later calls to the same authenticated endpoint. |

It forwards normalized JSON-RPC requests without letting one plugin call another directly. See
the [MCP transport contract](../krabb-plugins/mcp/README.md).

### API

The API plugin serves named agents over plain HTTP, through the same remote-client methods as
the A2A and MCP servers.

- It passes each caller's bearer token to the daemon unread, so the daemon decides the client,
  its agents, its tasks, and its conversations.
- It follows a task by reading it, rather than by holding a turn open.
- It listens on loopback unless `--public` is given, and bounds each address's request rate, the
  request size, and concurrent connections.

See the [API plugin](../krabb-plugins/api/README.md).

### Channels And Attachments

- Channel plugins split outgoing text at Telegram, Discord, and WhatsApp message limits, and
  keep normalized attachment metadata for providers.
- Telegram, Discord, and WhatsApp media operations resolve opaque provider references into
  bounded private files, keeping binary image and audio bytes. Generated daemon replies are
  currently text only.
- Host outbox entries expose stable IDs and explicit uncertainty. Plugins get the ID with each
  send, so operators can correlate a provider receipt.

The host reads attached files the same way for every channel and client:

| File | Becomes |
| --- | --- |
| PNG, JPEG, GIF, WebP, by their bytes | Images. GIF and WebP reach the model as a PNG of their first frame, decoded within fixed size and memory bounds. |
| PDF | Its extracted text. |
| UTF-8 text and code | Included directly. |
| Video | Not downloaded. |
| Unreadable files | A short note naming the file and the reason, never a silent omission. |

- PDF extraction runs one PDF at a time, in a short-lived child process of the Krabb binary,
  without the host's environment. It stops after 30 seconds per message and, on Linux, is capped
  at 1 GiB of memory.
- PDF and text content is cut off after 64 KiB, and files over `limits.attachment_mebibytes` are
  not read.
- Clients upload attachments with `session.attach`, which reads them before the message is
  saved.

[Media](../krabb-docs/media.md) has the per-channel matrix.

### SQLite

The SQLite plugin uses WAL mode and idempotent schema migrations.

- When it is installed and agent tools are on, Krabb adds a `data_query` tool to model
  requests.
- The agent can create logical databases and tables with typed columns, insert structured JSON
  records, query by exact field values, update a record by ID, add or remove optional columns,
  and delete records or structures.
- The tool gets a host-assigned scope for the current channel and conversation, and models
  cannot select or change that scope.
- Mutating operations follow the configured tool approval policy. Raw SQL is not exposed.
- The plugin also keeps key-value methods, owner-scoped leases, a durable queue,
  acknowledgements, retries, and expiring event deduplication. These are SQLite persistence
  methods. Daemon channel delivery and its retry policy stay in runtime state.

| Where | How |
| --- | --- |
| The local CLI | `krabb data ...`, in its own local scope. |
| The TUI | `/data ...`, sharing the active TUI conversation's scope with the agent. `/data value` manages session-scoped values, and `/store` remains as a compatibility alias. |

The [SQLite plugin guide](../krabb-plugins/sqlite/README.md) covers commands, limits, column
types, and examples.

### Memory, Scheduler, And Whisper

| Plugin | Guide |
| --- | --- |
| Memory | The [Memory plugin guide](../krabb-plugins/memory/README.md) covers record scopes, learning modes, and commands. Memory tools still follow channel and client policy. |
| Scheduler | The [Scheduler plugin guide](../krabb-plugins/scheduler/README.md) covers task creation, authorization, timing, retries, recovery, and history. |
| Whisper | The [Whisper plugin](../krabb-plugins/whisper/README.md) runs a configured local executable, and returns normalized transcription text. |

### Git Tools

Git tools and Git-backed patches need shell access and tool approval, status and diff included,
since Git filters can run repository-configured programs. They are unavailable when shell access
is off.

## Agent Interoperability

### ACP

ACP starts a configured local agent, creates or resumes its protocol sessions, and forwards
text, progress, and tool status updates.

- Its filesystem and terminal callbacks use Krabb's confined tools and approval policy, and its
  permission requests go to the host through `host/approve`.
- Terminals run each command to completion through the shell tool.
- The adapter does not implement cancellation.
- ACP agents run their own tools and model workflow.

### A2A

A2A is a client for discovering remote agents, sending messages, streaming task updates,
checking status, and asking for cancellation.

- Streamed artifact replacements and appended parts are gathered in the final command result,
  so `--json` keeps the answer after a completion status update.
- It does not expose Krabb agents as A2A services, or implement OAuth.

### AG-UI

AG-UI accepts runs on a loopback HTTP endpoint, and emits run, text, frontend tool-call, state
snapshot, and error events.

- Frontend tools are returned to the client to run. The backend does not invoke client-supplied
  tools, and human approval for frontend tools stays the frontend's responsibility.
- Every POST needs `Authorization: Bearer <token>`. Configure a random token of at least 32 ASCII
  characters through `KRABB_AG_UI_TOKEN`.
- Browser origins must be listed explicitly in `KRABB_AG_UI_ORIGINS`, as comma-separated, exact
  loopback origins. Browser access is off when that list is empty.
- Incomplete HTTP requests expire after 10 seconds.

#### AG-UI Limits

- Its transport emits chunked SSE events, but the host model call returns a complete reply
  before text and tool events are written.
- It gives no live token delivery, keeps no AG-UI thread state, does not change frontend state,
  and does not pass client disconnects on as model cancellation.

### The Retired Coding-Session Adapter

The retired coding-session adapter supplied a model-context handoff and an authenticated local
bridge for host read, write, patch, search, Git, shell, and list tools.

- No current protocol recreates that combined workflow.
- ACP agents use their own tools, while A2A and AG-UI have remote-collaboration and
  user-interface roles.
- Workflows that depended on the old host-mediated coding tools must be adapted to the chosen
  external agent and its supported protocol.

## Guarded Storage Operations

The host uses `scoped` for private memory, structured records, and speech:

```json
{"jsonrpc":"2.0","id":5,"method":"scoped","params":{"workspace":"/home/krabb/worktrees/discord-123","method":"index","params":{"scope":"provider:discord:123","visibility":["provider:discord:123"],"excluded":[]}}}
```

Plugins validate the host-assigned checkout under `KRABB_HOME/worktrees`.

| Plugin | Uses |
| --- | --- |
| Memory | `data/workspaces/conversations/<id>/memory` |
| SQLite | `data/workspaces/conversations/<id>/records` |
| Whisper | Only the selected checkout's `attachments/`. Its `retained` method checks the file owner and the integration attachment folder for ordinary workspace audio. |

- Inner methods are allowlisted.
- Unsupported guarded operations fail without an unguarded fallback.

### Visibility Lists

- Memory retrieval and record reads accept host-issued `visibility` and `excluded` lists of exact
  scopes, or prefixes ending in `*`.
- The host overwrites model-supplied access metadata.
- A record `source` selects an authorized namespace, for reads only. Writes keep their
  originating scope.

### Workspace Files

- Ordinary file operations use the tools plugin's `visible` wrapper, with `method`, `params`, and
  typed `access`.
- Provenance is stored outside the workspace, under `data/workspaces/files.json`.
- Reads, lists, and searches filter by owner, and writes cannot overwrite foreign ownership.
- Unknown files need an operator assignment.
- Old direct calls stay available for trusted standalone callers.

[Visibility And Worktrees](../krabb-docs/sharing.md) covers configuration and capability
boundaries.

### Reply References

Channel events may include an additive `reply` object, with `id`, an optional `sender`, and
optional `text`.

| Field | Limit |
| --- | --- |
| IDs, senders | 256 bytes. |
| Quoted text | 4096 UTF-8 bytes, with a visible clipping marker. |
| `message` | The optional native message ID, when it differs from the event cursor, as for Telegram. |

- Older events without these fields stay valid.
- Adapters normalize provider fields before emitting this contract.
- References never change sender roles or authorization.

#### Sent References

- Successful sends may return an additive `references` array of these objects, one per sent text
  chunk.
- The host stores up to 128 snapshots in the matching session, using its channel, chat, and
  thread route.
- ID-only replies resolve from this history, and missing references are explicitly marked
  unavailable.
- Clearing session history removes the snapshots.
- The host does not fetch arbitrary channels or attachment URLs for quotes.

#### Client Replies

- Authenticated IPC `session.append` and `session.append_reserved` accept an optional `reply_to`
  message ID, or `last`.
- Targets are resolved from that session's own history and saved with the user message, which
  keeps context across client restarts.
- The response returns the saved `message`, so clients show the same reference the model reads.
- An idle session that already holds a `session.append` message ID saves nothing and returns the
  saved message, so a client can retry a save whose reply was lost.

## Runner

The optional [runner plugin](../krabb-plugins/runner/README.md) provides extended background
operations.

- Its `runner` handshake capability and `operation.list` declarations control tool
  availability.
- Ordinary minimal continuation and generic host task controls do not need the runner.
- The scheduler supplies independent timed and recurring triggers.
- The host keeps one task catalog, journals, receipts, accounting, and delivery path for both
  execution modes.

### The Delegate Operation

- The first `delegate` operation uses the A2A transport library, with the runner's own
  configuration and declared secret.
- Saved handles survive plugin replacement or absence.
- Unsupported operations do not fall back to synchronous retries.
- Existing A2A operation handles stay reconcilable, but new extended work goes through the
  runner.
