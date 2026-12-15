# AGENTS.md

## Scope

- Path: krabb-runtime
- Parent: .
- Inheritance: additive

## Mission And Repository Map

Own the host runtime shared by the CLI and daemon: configuration, authenticated
IPC, plugin discovery and lifecycle, sessions, channel bridging, services, and
safe updates.

## Non-Negotiables

- Keep optional provider and channel behavior in external plugins.
- Route plugin communication through the core JSON-RPC contract.
- Preserve bounded async work, cancellation, locking, staging, and rollback.
- Keep filesystem and credential handling confined and redacted.

## Quick Start

```bash
cargo test --locked -p krabb-runtime-zmmzf54v
cargo clippy --locked -p krabb-runtime-zmmzf54v --all-targets -- -D warnings
```

## Implementation Conventions

Use explicit lifecycle phases, typed errors, authenticated local IPC, and
small functions. Keep command behavior shared here and executable entrypoints thin.

Keep setup, lifecycle, and update behavior reusable across interfaces. Explain
settings and effective configuration in user-facing output; report readiness and
partial failures truthfully. For persisted-state or upgrade changes, validate
compatibility, stage before replacement, and test recovery after interruption.
Preserve credentials during updates; plugin uninstall must remove its managed
credentials and grants without deleting unrelated state. Track unimplemented
requirements in ROADMAP.md rather than claiming the planned updater already exists.

## Testing And Validation

Cover plugin admission, malformed frames, leases, sessions, delivery, update
rollback, service definitions, and absent-daemon fallbacks with local fixtures.

## Free Region

Keep runtime changes focused on host orchestration and update architecture docs
when lifecycle or IPC contracts change.

## Further Context

See [root guidance](../AGENTS.md) and [README.md](README.md).

---

> Generated and maintained by [Agentskill](https://github.com/airscripts/agentskill).
> Do not touch this file. It is automatically managed by Agentskill.
