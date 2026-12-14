# Product

Krabb is a self-hostable, open-source agent runtime and OS for building, running, and
orchestrating native and external AI agents. This page covers the product's purpose,
capabilities, and boundaries.

## Table Of Contents

- [Summary](#summary)
- [What Krabb Includes](#what-krabb-includes)
- [Channels And Sessions](#channels-and-sessions)
- [Models](#models)
- [Daemon And CLI](#daemon-and-cli)
- [Terminal UI](#terminal-ui)
- [Plugins](#plugins)
- [Identity And Instructions](#identity-and-instructions)
- [Media](#media)
- [Memory, Data, And Scheduling](#memory-data-and-scheduling)
- [Tools, Browser, And Desktop](#tools-browser-and-desktop)
- [Providers And Protocols](#providers-and-protocols)
- [Privacy](#privacy)
- [Product Boundary](#product-boundary)

Related reading:

- The [engineering principles](../krabb-handbook/principles.md) cover architecture,
  delivery, and verification.
- [PLAN.md](../PLAN.md) holds only active work, and [ROADMAP.md](../ROADMAP.md) holds
  future expansions.

## Summary

Krabb is a self-hosted Rust agent runtime and OS with a deliberately capability-free core. Model
providers, channels, persistence, tools, memory, scheduling, speech recognition, MCP, and
the TUI are all process plugins you install independently.

| Positioning | Text |
| --- | --- |
| Primary claim | A self-hostable agent runtime and OS for native and external AI agents. |
| Primary description | Krabb is a self-hostable, open-source agent runtime and OS for building, running, and orchestrating native and external AI agents. |
| GitHub description | A self-hostable, open-source agent runtime and OS for building, running, and orchestrating native and external AI agents. |

## What Krabb Includes

| Area | Supported |
| --- | --- |
| Channels | Telegram, Discord, Slack, WhatsApp, Signal, and LINE. |
| Intelligence | OpenAI, Anthropic, Gemini, OpenRouter, Codex, Ollama Local and Cloud, and local inference servers. |
| Protocols | ACP, A2A, AG-UI, and MCP. |
| Clients | A full terminal UI. |
| Tools | Local coding tools. |
| Memory and scheduling | Persistent memory and scheduled tasks. |
| Speech | Local Whisper transcription. |
| Computer control | An isolated desktop on every OS: Xvfb on Linux, a hidden desktop on Windows, and a dedicated account's own session on macOS. The signed-in desktop only after an explicit opt-in. |
| Browser automation | An optional plugin, with its own system dependencies. |

## Channels And Sessions

### Many Channels At Once

- Channels run concurrently, each with independent sessions and an optional provider and
  model of its own.
- Adding a channel or an intelligence provider never replaces the existing ones.
- Local concurrency fixtures verify provider overlap, separate cursors, plugin activation
  and removal, and single claims of queued replies.

### Queues And Approvals

- Queued messages use exact saved channel routes, also after a session is renamed.
- Legacy queues without channel or chat details stay intact until their route is known.
- Each approval resumes its own turn, independently of approvals pending on other channels.

### A Shared Platform

| Separate per Conversation | Shared on Purpose |
| --- | --- |
| Conversation history and delivery state. | Global memories, instructions, and workspace resources. |

> [!NOTE]
> A separate channel does not make a separate agent. Agent-owned memories, context,
> instructions, and workspaces belong to the planned multi-agent runtime.

### Sessions

- Sessions support new, resume, fork, cancel, and model switching.
- One turn runs per session: later messages queue, and stop cancels.
- Bounds cover steps, time, and tokens.
- A crash interrupts the turn, and mutating tools are never replayed.

### Telegram And Discord

- Telegram uses long polling by default, and Discord uses the Gateway.
- Both support direct messages, allowlisted Telegram topics, Discord channels and threads,
  mention-only groups, owner, admin, and member roles, and signed expiring approvals.

### Progress And Replies

In every channel, progress shows separately for tool work and slow turns, typing shows in
bursts like a person writing, and final answers arrive as fresh channel-safe chunks with
completion notifications.

## Models

### Defaults

- An implicit model choice resolves to a verified small, efficient model, with separate
  local and cloud Ollama defaults.
- An explicit choice is always kept.
- Defaults never download models or upgrade to a bigger model on their own.

### Where A Choice Comes From

Global and per-channel or per-client defaults live in TOML. When several are set, the first
one wins:

1. CLI arguments
2. Environment variables
3. Scoped TOML defaults
4. Global TOML defaults

- One-shot CLI requests can leave out the provider and model flags.
- Channel conversations follow live configuration changes unless their model is pinned,
  and their history is kept.

### Formatting

- Channels negotiate Markdown input and keep supported formatting through their adapters,
  for progress, final answers, and scheduled delivery.
- Plugins without formatting support get readable plain text with visible source URLs.
- Terminal formatting is unchanged.
- Research guidance puts exact supplied URLs first and reports tool results factually.
  Codex sign-in explicitly uses live search.

## Daemon And CLI

- **A persistent daemon** with authenticated local IPC, opt-in OS keyring credentials, a
  protected-file fallback, and systemd-user, launchd-agent, and Windows Service support.
- **Core commands:** `init`, `doctor`, `status`, `version`, plugin `install`, `link`,
  `list`, `update`, and `uninstall`, and `session`, `delivery`, `service`, `export`,
  `validate`, and `import`.
- **Capability commands** such as `session`, `delivery`, `schedule`, `memory`, `tui`, and
  `data` appear when their backing capability is available. Plugins add others, such as
  `code` and `codex`.
- **`ask` is always listed**, and reports an actionable error when no model is ready.
- **Output** is human-readable by default. JSON and non-interactive confirmation are
  explicit flags.

## Terminal UI

- Chat, sessions, model and workspace switching, approvals, schedules, memory, plugin
  health, and streamed activity.
- Answers stream with separate tool status and inline approvals.
- Session transcripts keep displayed TUI command exchanges alongside model turns.

### Typed Shell Commands

Typed shell commands run on the host on Linux, macOS, and Windows, without Krabb's
credential variables.

| Platform | Containment |
| --- | --- |
| Linux and Windows | Every descendant process is contained. |
| macOS and other non-Linux Unix | A descendant that starts its own session or process group survives cancellation, and setuid programs keep their privileges. |

- Commands and manual compaction keep exclusive ownership of the session until execution
  and cleanup finish.
- Automatic compaction shares the model turn's deadline and retires failed requests before
  generation resumes.
- Stream failures finish the turn after cleanup, and approval history stays writable while
  an uninstall waits for active turns.

## Plugins

| Command | Effect |
| --- | --- |
| attach, detach | Control runtime membership without uninstalling. `start` and `stop` are aliases. |
| install, uninstall | `add` and `remove` are aliases. Force cleanup is explicit. |

- Uninstall revokes the plugin's secrets and sharing grants, and reports any cleanup step
  it could not finish.
- Dropping deliveries covers all pages and exact channel filters, with one confirmation and
  a durable batch update.
- Dropped delivery history never blocks an uninstall.

## Identity And Instructions

| File | Defines |
| --- | --- |
| `KRABB_HOME/data/system/KRAB.md` | Krabb's identity and communication style. |
| `KRABB_HOME/data/system/KLAW.md` | Behavioral guidance and workflows. |

- `krabb hatch` and `/hatch` have the model rewrite both from the owner's own words, with
  undo.
- Both load into every model turn, after Krabb's built-in charter and alongside the bounded
  session transcript.
- Krabb does not load `AGENTS.md` itself. Delegated coding agents may use it.

## Media

- Krabb accepts text, images, safe text and code files, and voice.
- Media is gated by model support and limits.
- Raw voice is deleted after transcription. Other cached attachments expire after 24 hours
  unless pinned.
- Retained images and caches are bounded. When storage is full, only unreferenced durable
  images are reclaimed, and omissions are reported.

[Media persistence](../krabb-handbook/architecture.md#turn-flow) covers the retention
guarantees, and [Media](media.md) covers each channel.

## Memory, Data, And Scheduling

### Memory

- The optional memory plugin keeps scoped, auditable records you can search, edit, and
  delete.
- **Guided learning** is the default: it saves only when you explicitly ask.
- **Autonomous learning** keeps stable, useful facts, without secrets or sensitive
  inferences.
- Its private `memory/` folder is created only after the plugin is installed and first used.

### Structured Data

- SQLite gives the agent durable structured databases and typed tables for your data, with
  scoped record CRUD and bounded queries.
- Its separate store methods also provide key-value values, leases, and deduplication.
- Daemon message delivery stays in runtime state.

### Scheduling

- Approved one-time and recurring agent tasks, including cron expressions with IANA
  timezones.
- Model proposals follow the approval policy.
- Remote controls are scoped to their conversation, and local administration covers every
  task.
- Automatic retries pause after a possible mutation, failed response saves included.
- Missed tasks default to skip-and-notify, with configurable once recovery.

## Tools, Browser, And Desktop

### Tools

- Root-confined files, search, patches, Git status, diff, and worktrees, and an optional
  shell.
- Shell is off by default, and each command needs approval.
- Approvals show the complete arguments, and requests over the
  [approval limits](configuration.md) are rejected.

### Containers

- Docker or Podman isolation is optional, and takes precedence over the host shell on every
  platform.
- Containers are local-only, networkless, and read-only at the root, with only the active
  workspace writable.
- Direct Git and Git-backed patches share the host shell's descendant containment.

### Workspaces

- All conversations default to isolated scopes in ordinary folders.
- Worktrees are opt-in, through a guided Git setup, owner direct messages and TUI sessions
  included.

### Browser

- Browser observations can reach vision-capable models as temporary image inputs.
- The Playwright plugin needs Node.js, Playwright, and Chromium, installed separately.

> [!WARNING]
> Browser network interception does not replace OS egress controls.

### Desktop

- On Linux, the computer plugin starts an authenticated Xvfb session.
- On macOS and Windows, it controls the signed-in desktop only when the operator sets
  interactive mode and explicitly enables host control.

> [!WARNING]
> Native desktop access is not isolated. Process, filesystem, and network isolation remain
> the operator's responsibility.

### Speech

Whisper downloads its local models separately and is CPU-first.

## Providers And Protocols

| Provider or Protocol | How It Works |
| --- | --- |
| Codex | Signs in with a personal ChatGPT account through its installed runtime, owner-only by default. Uses the installed Codex CLI app-server, with runtime protocol validation. The MCP servers Codex inherits are each disabled before model threads, which leaves Krabb's dynamic tools under host approval. |
| Shared deployments | Can use provider API keys, without tying in a Codex account. |
| Anthropic | API keys only, with no Claude OAuth or Claude Code delegation. |
| Ollama | Local unauthenticated use, and Cloud with `KRABB_OLLAMA_API_KEY`. |
| A2A | Discovery cannot redirect task content or bearer credentials to an unrelated RPC origin. Separate discovery and RPC origins need explicit configuration. |

## Privacy

- Krabb collects no telemetry.
- Logs redact credentials, tokens, authorization headers, and sensitive paths.
- WebSocket transport logs are suppressed at every verbosity, to protect connection
  credentials and message payloads.

## Product Boundary

These are outside the current product boundary:

- Video and text-to-speech
- Telegram webhooks
- Email, calendar, and smart-home integrations
- Hosted multi-tenancy
- Claude Code delegation and Claude subscription OAuth

Each needs a proven use case and a design that keeps Krabb's core small before it can enter
the roadmap.
