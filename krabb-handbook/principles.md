# Engineering Principles

These principles shape how Krabb is built, governed, and verified. See
[Product](../krabb-docs/product.md) for its capabilities and boundaries.

## Table Of Contents

- [Conventions](#conventions)
- [Architecture And Interfaces](#architecture-and-interfaces)
- [Engineering, Governance, And Delivery](#engineering-governance-and-delivery)
- [Verification And Acceptance](#verification-and-acceptance)

## Conventions

Follow Krabblab's workspace architecture, CI/CD conventions, documentation
organization, release automation, and Agentskill orchestration. Use Apache-2.0,
with a root license, notice, SPDX metadata, and no CLA/DCO requirement.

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
  MCP, speech, or TUI implementation. Core-only startup still supports
  configuration, diagnostics, plugin management, and version reporting.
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
- The MCP plugin connects stdio and Streamable HTTP servers and offers their
  tools to the model under Krabb's approvals, and serves named agents to MCP
  clients with per-client tokens the host checks. It does not offer their resources
  or prompts, and it authenticates with a bearer token only.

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
