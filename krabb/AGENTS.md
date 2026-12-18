# AGENTS.md

## Scope

- Path: krabb
- Parent: .
- Inheritance: additive

## Mission And Repository Map

Own the thin `krabb` CLI, `krabb-daemon` (`src/daemon.rs`), and Windows
`krabb-launcher` (`src/launcher.rs`) entrypoints and their exit status, published
together as the `krabb` crate. Command parsing,
setup, configuration selection, host lifecycle, authenticated IPC, services, and
update activation belong to `krabb-runtime`.

## Non-Negotiables

- Keep command handlers thin and delegate host behavior to `krabb-runtime`
  and capability behavior to plugins.
- Keep human output default and support stable JSON output where exposed.
- Never print secrets or run shell commands implicitly.
- Preserve staged update verification and rollback.

## Quick Start

```bash
cargo run -p krabb -- version
cargo run -p krabb -- doctor
cargo run -p krabb --bin krabb-daemon
cargo test -p krabb
```

## Implementation Conventions

Use simple command and function names, four spaces, typed errors, explicit
confirmation for destructive changes, and comments only for reasons. Route output
changes through the shared runtime command path; do not duplicate renderers here.

## Testing And Validation

Test CLI parsing, config safety, manifest discovery, JSON output, missing
capabilities, and update failures without external services.

## Further Context

Inherit [root guidance](../AGENTS.md).

## Free Region

Keep host changes focused and update the command guide for public command
changes.

See [AGENTS.reference.md](AGENTS.reference.md).

---

> Generated and maintained by [Agentskill](https://github.com/airscripts/agentskill).
> Do not touch this file. It is automatically managed by Agentskill.
