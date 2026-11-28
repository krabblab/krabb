# Product

Krabb is a self-hostable, open-source agent operating system for building,
running, and orchestrating native and external AI agents. This document
describes the product’s purpose, capabilities, boundaries, and engineering
principles. [PLAN.md](../PLAN.md) contains only active work, while
[ROADMAP.md](../ROADMAP.md) contains future expansions.

## Table Of Contents

- [Summary](#summary)
- [Architecture And Interfaces](#architecture-and-interfaces)
- [Product Behavior](#product-behavior)
- [Engineering, Governance, And Delivery](#engineering-governance-and-delivery)
- [Verification And Acceptance](#verification-and-acceptance)

## Summary
capability-free core. Model providers, channels, persistence, tools,
memory, scheduling, speech recognition, MCP, and the TUI are independently
installed process plugins.

The supported experience includes Telegram, Discord, Codex, Anthropic and
OpenAI APIs, Ollama Local/Cloud, ACP, A2A, AG-UI, a full terminal UI, local
coding tools, persistent memory, scheduled tasks, MCP integrations, and local
Whisper transcription. Experimental browser automation and computer control are
available as optional plugins with separate system dependencies. Computer
control uses isolated Xvfb on Linux and explicitly enabled interactive desktop
access on macOS and Windows.

Follow Krabblab's workspace architecture, CI/CD conventions, documentation
organization, release automation, and Agentskill orchestration. Use Apache-2.0,
with a root license, notice, SPDX metadata, and no CLA/DCO requirement.

Brand positioning:

- Primary claim: A self-hostable agent OS for native and external AI agents.
- Primary description: Krabb is a self-hostable, open-source agent operating
  system for building, running, and orchestrating native and external AI agents.
- GitHub description: A self-hostable, open-source agent operating system for
  building, running, and orchestrating native and external AI agents.

## Architecture And Interfaces

- Rust edition 2024, MSRV 1.96, committed lockfile, strict formatting,
  Clippy/rustdoc, typed errors, bounded queues, cancellation, and unsafe
  forbidden in first-party application code.
- krabb-core owns normalized types, the agent loop, context, policy, routing,
  protocol/SDK contracts, and provider-neutral supervision primitives.
- krabb-runtime owns daemon lifecycle, bootstrap, configuration, service
  management, installers, and updater; krabb and krabb-daemon are thin
  entrypoints over that runtime.
- krabb-plugins contains one independently buildable Rust project per
  official plugin.
- The core contains no channel, model, database, memory, scheduler, tool,
- Official plugins include intelligence providers, channels, tools,
  memory and storage, browser and isolated desktop controls, and optional agent
  interoperability through ACP, A2A, and AG-UI.

### Core, Runtime, And Plugin Responsibilities

- **Core** owns provider-neutral agent behavior and contracts: normalized
  messages and tools, the turn loop, context, policy, and plugin protocol types.
  It does not know SQLite, plugin IDs, or database schemas.
- **Runtime** hosts the core behavior. It owns daemon lifecycle, configuration,
  plugin discovery and process management, IPC, and routing between agent
  requests and installed plugins. It can expose a first-party command or tool
  only when the plugin that implements its capability is available.
- **Plugins** implement capabilities and their external I/O. The SQLite plugin
  owns database and record persistence. Runtime exposes the agent's `data_query`
  tool and routes its requests to SQLite; core sees only the generic tool and
  plugin contracts.

This division means a capability can be a first-party Krabb feature while its
implementation remains an optional plugin. Its command can therefore be
conditional on that plugin being installed.

- Every plugin uses versioned JSON-RPC 2.0 over strict LF-delimited stdio. stdout is
  protocol-only and stderr is for redacted logs. Require handshake, protocol
  range negotiation, capability advertisement, health, shutdown, correlated
  requests, streams, cancellation, deadlines, bounded frames and queues,
  restart backoff with capped delays and retries until shutdown or recovery.
- Plugins may call host services but never call one another directly.
- Normalize content, model streams, channel events, tool schemas, approvals,
  results, and artifacts before crossing a plugin boundary.
- Model plugins advertise request capabilities, including image-input support,
  during handshake; the host performs that preflight before dispatching media.
- Plugin bundles contain a manifest, executable, configuration schema,
  permissions, secrets, capabilities, protocol range, target metadata, and
  checksums. plugins.lock records source, revision, hash, protocol, version,
  and approved permissions.
- Protocol 0.x is stable within minor releases. First-party plugins release in
  lockstep; community plugins use declared protocol ranges and may be written
  in any language.
- Support public/private Git revisions, verified archives, and local links.
  Source builds may use recognized Cargo builds; arbitrary install scripts are
  prohibited.
- The MCP plugin supports stdio and Streamable HTTP, tools, resources,
  prompts, OAuth where applicable, cancellation, and negotiation.

Channels run concurrently, with independent sessions and optional provider/model
selection per channel. Additional channels and intelligence providers activate without
replacing existing ones. Local concurrency fixtures verify provider overlap, separate
cursors, plugin activation/removal, and single claims of queued replies.
Queued messages use exact persisted channel routes, including after session
renaming. Legacy queues without channel or chat metadata remain intact until
their route is established. Each approval resumes its own turn independently
of pending approvals on other channels.

The AOS is a shared platform: conversation history and delivery state are separate,
while global memories, instructions, and workspace resources are intentionally shared.
Agent-owned memories, context, instructions, and workspaces belong to the planned
multi-agent runtime. Channel separation does not create an independent agent.

Intelligence adapters resolve implicit model selections to verified small/efficient
models, including separate local and cloud Ollama defaults. Explicit selections are
preserved. Defaults never trigger automatic model downloads or fallback upgrades.

Global and per-channel/client intelligence defaults are configurable in TOML.
CLI arguments take precedence over environment variables, which take precedence
over scoped and global TOML defaults. One-shot CLI requests can omit provider
and model flags. Channel conversations follow live configuration changes unless
their model is explicitly pinned; their history is preserved.
- Channels negotiate Markdown input and preserve supported formatting through
  their adapters for progress, final answers, and scheduled delivery. Plugins without
  formatting support receive readable plain text with visible source URLs.
  Terminal formatting is unchanged. Research guidance prioritizes exact supplied
  URLs and factual tool-result reporting. Codex sign-in explicitly uses live search.
- Persistent daemon with authenticated local IPC, opt-in OS keyring
  credentials, protected-file fallback, and systemd-user, launchd-agent, and
  Windows Service support.
- CLI commands include init, doctor, status, version, plugin
  install/link/list/update/uninstall, session, delivery, service, export,
  validate, and import. Conditional native commands such as `session`,
  `delivery`, `schedule`, `memory`, `tui`, and `data` appear when their backing
  capability is available. The `ask` command is always listed and reports an
  actionable error if no model is ready. Other plugin-specific commands include
  `code` and `codex`. Human output is default; JSON and noninteractive
  confirmation are explicit.
- TUI supports chat, sessions, model/workspace switching, approvals, schedules,
  memory, plugin health, and streamed activity. Session transcripts retain
  displayed TUI command exchanges alongside model turns.
  Typed shell commands run on the host on Linux, macOS, and Windows without Krabb's
  credential variables. Linux and Windows contain every descendant; on macOS and other
  non-Linux Unix, a descendant that starts its own session or process group survives
  cancellation, and setuid programs keep their privileges. Commands and manual compaction
  retain exclusive session ownership until execution and cleanup finish.
  Automatic compaction shares the model turn's deadline and retires failed requests before
  generation resumes. Stream failures finalize turns after cleanup; approval history writes
  remain available while uninstall waits for active turns.
- Sessions support new, resume, fork, cancel, and model switching. One turn
  runs per session; later messages queue; stop cancels. Bounds cover steps,
  time, and tokens. Crashes interrupt turns and mutating tools are never
  replayed.
- Plugin attach/detach controls runtime membership without uninstalling; start/stop and
  add/remove alias attach/detach and install/uninstall. Force cleanup is explicit.
  Uninstall revokes the plugin's secrets and sharing grants and reports any cleanup step
  it could not finish.
  Delivery dropping supports all pages and exact
  channel filtering, with one confirmation and a durable batch update. Terminal dropped
  history does not block uninstall.
- `KRABB_HOME/data/system/KRAB.md` defines Krabb's identity and communication
  style; `KLAW.md` defines behavioral guidance and workflows. `krabb hatch` and
  `/hatch` have the model rewrite both from the owner's own words, with undo. Both
  are loaded into every model turn after Krabb's built-in charter and alongside the
  bounded session transcript. Krabb does not load `AGENTS.md` itself; delegated
  coding agents may use it.
- Telegram uses long polling by default; Discord uses Gateway. Support DMs,
  allowlisted Telegram topics, Discord channels/threads, mention-only groups,
  owner/admin/member roles, and signed expiring approvals.
- Show separate progress for tool work and slow turns, show typing in bursts like a
  person writing, and send final answers as fresh channel-safe chunks with completion
  notifications.
  Terminal clients stream answers with separate tool status and inline approvals.
- Accept text, images, safe text/code files, and voice. Gate media by model
  support and limits. Delete raw voice after transcription and expire other
  cached attachments after 24 hours unless pinned. Bound retained images and caches;
  reclaim only unreferenced durable images and report omissions when storage is full.
  See [media persistence](architecture.md#turn-flow) for retention guarantees.
- Browser observations can reach vision-capable models as temporary image
  inputs. The Playwright plugin requires separately installed Node.js,
  Playwright, and Chromium; network interception does not replace OS egress
  controls.
- The computer plugin starts an authenticated Xvfb session on Linux. On macOS
  and Windows it can control the signed-in desktop only when the operator sets
  interactive mode and explicitly enables host control. Native desktop access
  is not isolated; process, filesystem, and network isolation remain the
  operator's responsibility.
- Whisper downloads local models separately and is CPU-first.
- SQLite gives the agent durable structured databases and typed tables for
  user data, with scoped record CRUD and bounded queries. Its separate store
  methods also provide key/value values, leases, and deduplication; daemon
  message delivery remains in runtime state.
- The optional memory plugin provides scoped, auditable, searchable, editable,
  and deletable records. Guided learning is the default and saves only on an
  explicit user request; autonomous learning retains stable, useful facts
  without secrets or sensitive inferences. Its private `memory/` home is
  created only after the plugin is installed and first used.
- Scheduling supports approved one-time and recurring agent tasks, including
  cron expressions with IANA timezones. Model proposals follow approval policy;
  remote controls are conversation-scoped and local administration covers all tasks.
  Pause automatic retries after possible mutations, including failed response saves.
  Missed tasks default to skip-and-notify, with configurable once recovery.
- Tools provide root-confined files, search, patches, Git status/diff/
  worktrees, and optional shell. Shell is disabled by default and each
  command requires approval. Display complete arguments and reject requests exceeding
  the [approval limits](configuration.md).
  Docker/Podman isolation is optional and takes precedence over the host shell on every
  platform. Containers are local-only,
  networkless, read-only-root, and limited to a writable active workspace.
  Direct Git and Git-backed patches share host shell descendant containment.
  All conversations default to isolated scopes in ordinary folders. Worktrees are opt-in
  through guided Git setup, including owner DMs and TUI sessions.
- Codex signs in with a personal ChatGPT account through its
  installed runtime, owner-only by default. Anthropic uses API keys with no
  Claude OAuth or
  Claude Code delegation. Ollama supports local unauthenticated use and Cloud
  with KRABB_OLLAMA_API_KEY.
- Personal Codex sign-in uses the installed Codex CLI app-server, with runtime
  protocol validation; shared deployments can use provider API keys without
  Codex account coupling. Inherited MCP servers are individually disabled before
  model threads, leaving Krabb dynamic tools under host approval.
- A2A discovery cannot redirect task content or bearer credentials to an unrelated
  RPC origin. Separate discovery and RPC origins require explicit configuration.
- Collect no telemetry and redact credentials, tokens, authorization headers,
  and sensitive paths from logs. Suppress WebSocket transport logs at every verbosity
  to protect connection credentials and message payloads.

## Engineering, Governance, And Delivery

- PLAN.md contains only active work; completed details move out of the active
  plan and future work belongs in ROADMAP.md.
- Project documentation covers contribution, conduct, security, support,
  governance, releases, plugins, dependencies, and licensing.
- Agentskill maintains root and scoped guidance with provenance, signatures,
  evidence validation, and semantic checks.
- CI covers verification, builds, tests, security, Agentskill, release
  preparation, packaging, and checksums.
- Stable and MSRV builds, all-target compilation, doctests, Clippy, formatting,
  dependency audits, documentation validation, and at least 80% core and 50% host
  package line coverage are release requirements.
- Releases provide the host archive for Linux, macOS, and Windows on x86_64 and
  ARM64, with checksums. Plugins have independent versions in the plugin index,
  with per-target digests.
- Unix and PowerShell installers support core and one-line plugin installation.
- Crates and container images are not part of the current distribution model.
- Update modes are off, check, prompt, and auto, with prompt default.
  Stage, verify, back up, migrate, health-check, activate atomically, and
  roll back failures. Never silently activate incompatibilities.

## Verification And Acceptance

- Test framing, schema compatibility, compaction, policy, path confinement,
  cron/DST behavior, migrations, redaction, malformed plugins, hangs, crashes,
  backpressure, cancellation, and protocol mismatch.
- Provider tests use deterministic fixtures and no live paid accounts.
- Channel tests cover deduplication, groups, threads, attachments, streams,
  roles, callback expiry, and approval spoofing.
- Storage/update tests cover crash recovery, outbox idempotency, checksum
  failure, rollback, permission expansion, and interrupted turns.
- Cross-platform tests cover IPC, services, TUI snapshots, installers,
  archives, and plugin discovery.
- Acceptance flows cover a Telegram DM with text/image/voice/tools/memory/
  scheduler, a Discord thread with authorization and a worktree, provider
  switching without history loss, core-only diagnostics, and update rollback.
  Track basic functionality per operating system and architecture in [Compatibility](../COMPATIBILITY.md)
  and each user-testable crate or plugin once in the
  [functional test matrix](../FUNCTIONAL.md). Record verified
  functional success only by ticking existing checkboxes; do not add status
  phrases, dates, versions, evidence links, or narrative notes. Leave partial,
  untested, or unsupported checks unchecked.

Browser automation, video, text-to-speech, Telegram webhooks,
email/calendar/smart-home integrations, hosted multi-tenancy, Claude Code
delegation, and Claude subscription OAuth are outside the current product
boundary. They require a proven use case and a design that preserves Krabb’s
small core before entering the roadmap.
