# Engineering Principles

The principles that shape how Krabb is built, governed, and verified.
[Product](../krabb-docs/product.md) covers its capabilities and boundaries.

## Table Of Contents

- [Conventions](#conventions)
- [Architecture And Interfaces](#architecture-and-interfaces)
- [Engineering, Governance, And Delivery](#engineering-governance-and-delivery)
- [Verification And Acceptance](#verification-and-acceptance)

## Conventions

- Follow Krabblab's workspace architecture, CI/CD conventions, documentation organization,
  release automation, and Agentskill orchestration.
- Use Apache-2.0, with a root license, notice, and SPDX metadata, and no CLA or DCO
  requirement.

## Architecture And Interfaces

### The Rust Baseline

- Rust edition 2024, MSRV 1.96, and a committed lockfile.
- Strict formatting, Clippy, and rustdoc.
- Typed errors, bounded queues, and cancellation.
- `unsafe` is forbidden in first-party application code.

### Crates

| Crate | Owns |
| --- | --- |
| `krabb-core` | Normalized types, the agent loop, context, policy, routing, protocol and SDK contracts, and provider-neutral supervision primitives. |
| `krabb-runtime` | Daemon lifecycle, bootstrap, configuration, service management, installers, and the updater. |
| `krabb`, `krabb-daemon` | Thin entrypoints over the runtime. |
| `krabb-plugins` | One independently buildable Rust project per official plugin. |

- The core holds no channel, model, database, memory, scheduler, tool, MCP, speech, or TUI
  implementation.
- Core-only startup still supports configuration, diagnostics, plugin management, and version
  reporting.
- Official plugins cover intelligence providers, channels, tools, memory and storage, browser
  and isolated desktop controls, and optional agent interoperability through ACP, A2A, and
  AG-UI.

### Core, Runtime, And Plugin Responsibilities

| Layer | Responsibility |
| --- | --- |
| Core | Provider-neutral agent behavior and contracts: normalized messages and tools, the turn loop, context, policy, and plugin protocol types. It knows no SQLite, plugin IDs, or database schemas. |
| Runtime | Hosts the core behavior: daemon lifecycle, configuration, plugin discovery and process management, IPC, and routing between agent requests and installed plugins. It exposes a first-party command or tool only when the plugin that implements its capability is available. |
| Plugins | Implement capabilities and their external I/O. For example, the SQLite plugin owns database and record persistence, the runtime exposes the agent's `data_query` tool and routes its requests to SQLite, and the core sees only the generic tool and plugin contracts. |

A capability can therefore be a first-party Krabb feature while its implementation stays an
optional plugin, and its command can depend on that plugin being installed.

### The Plugin Protocol

- Every plugin uses versioned JSON-RPC 2.0 over strict LF-delimited stdio. stdout is
  protocol-only, and stderr is for redacted logs.
- It requires a handshake, protocol range negotiation, capability advertisement, health,
  shutdown, correlated requests, streams, cancellation, deadlines, bounded frames and queues,
  and restart backoff with capped delays and retries until shutdown or recovery.
- Plugins may call host services, but never call one another directly.
- Content, model streams, channel events, tool schemas, approvals, results, and artifacts are
  normalized before they cross a plugin boundary.
- Model plugins advertise request capabilities in the handshake, image input included, and
  the host checks them before dispatching media.

### Bundles And Sources

- Plugin bundles hold a manifest, executable, configuration schema, permissions, secrets,
  capabilities, protocol range, target metadata, and checksums.
- `plugins.lock` records the source, revision, hash, protocol, version, and approved
  permissions.
- Protocol 0.x is stable within minor releases. First-party plugins release in lockstep, and
  community plugins use declared protocol ranges and may be written in any language.
- Sources can be public or private Git revisions, verified archives, and local links. Source
  builds may use recognized Cargo builds. Arbitrary install scripts are prohibited.

### MCP

- The MCP plugin connects stdio and Streamable HTTP servers, and offers their tools to the
  model under Krabb's approvals.
- It serves named agents to MCP clients, with per-client tokens the host checks.
- It does not offer their resources or prompts, and authenticates with a bearer token only.

## Engineering, Governance, And Delivery

### Planning And Documentation

- `PLAN.md` holds only active work. Completed details move out of it, and future work belongs
  in `ROADMAP.md`.
- Project documentation covers contribution, conduct, security, support, governance,
  releases, plugins, dependencies, and licensing.
- Agentskill maintains root and scoped guidance, with provenance, signatures, evidence
  validation, and semantic checks.

### Release Requirements

- CI covers verification, builds, tests, security, Agentskill, release preparation,
  packaging, and checksums.
- Stable and MSRV builds, all-target compilation, doctests, Clippy, formatting, dependency
  audits, and documentation validation are release requirements.
- Line coverage of at least 80% for core and 50% for host packages is a release requirement.

### Distribution

- Releases ship the host archive for Linux, macOS, and Windows on x86_64 and ARM64, with
  checksums.
- Plugins have independent versions in the plugin index, with per-target digests.
- Unix and PowerShell installers support the core and one-line plugin installation.
- Crates and container images are not part of the current distribution model.

### Updates

- Update modes are `off`, `check`, `prompt`, and `auto`, with `prompt` as the default.
- Updates stage, verify, back up, migrate, health-check, activate atomically, and roll back
  failures.
- An incompatibility is never activated silently.

## Verification And Acceptance

### What Tests Cover

| Area | Covers |
| --- | --- |
| General | Framing, schema compatibility, compaction, policy, path confinement, cron and DST behavior, migrations, redaction, malformed plugins, hangs, crashes, backpressure, cancellation, and protocol mismatch. |
| Providers | Deterministic fixtures, and no live paid accounts. |
| Channels | Deduplication, groups, threads, attachments, streams, roles, callback expiry, and approval spoofing. |
| Storage and updates | Crash recovery, outbox idempotency, checksum failure, rollback, permission expansion, and interrupted turns. |
| Cross-platform | IPC, services, TUI snapshots, installers, archives, and plugin discovery. |

### Acceptance Flows

- A Telegram DM with text, image, voice, tools, memory, and the scheduler.
- A Discord thread with authorization and a worktree.
- Switching providers without losing history.
- Core-only diagnostics.
- Update rollback.

### Recording Results

- Track basic functionality per operating system and architecture in
  [Compatibility](../COMPATIBILITY.md), and each user-testable crate or plugin once in the
  [functional test matrix](../FUNCTIONAL.md).
- Record verified functional success only by ticking existing checkboxes, with no status
  phrases, dates, versions, evidence links, or narrative notes.
- Leave partial, untested, or unsupported checks unchecked.
