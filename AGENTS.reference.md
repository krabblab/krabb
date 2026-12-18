# AGENTS.reference.md

## Provenance And Decisions

- Agentskill Version: `2.1.0`.
- Evidence Schema Version: `4`.
- Repository Revision: `54b964d852910346a469c5f2d7c02bc1d4578ba5`.
- Configuration: default signature enabled.
- Maintainer-Confirmed Decisions: capability-free core; process plugins over JSONL; Apache-2.0; one-word naming where clear; Lefthook pre-commit gates; `make precommit` is the local gate and CI the full gate, with `make gate` as an optional deep local check (2026-11-28); Gitfleet-style releases; the implementation ledger is authoritative; security presets replace the earlier "shell disabled by default" rule, with the owner and admins on `standard` and other roles narrower unless granted more (#376; owner default moved from `loose` to `standard` in #526, 2026-12-04). Published crates are named after their folder with the suffix `-zmmzf54v` and keep their `[lib]` names; the daemon binaries live in the `krabb` package (#942, 2026-12-15).
- Unresolved Uncertainty: vendor OAuth terms remain provider-specific. Roadmap capabilities require
  implementation evidence; full host upgrades, migrations, and rollback must not be inferred from
  existing plugin update safeguards.

## Maintainer Principles And Evidence

The maintainer confirmed simplicity, consistent CLI/TUI output, low resource use,
shared implementations, safe upgrades, credential cleanup on uninstall, and
verified recovery as development requirements. ROADMAP.md records future scope;
it does not establish that these features already ship. Documentation-only work
uses targeted checks; Rust edits run `make precommit` locally, and CI enforces full verification
and coverage gates.

This update used Agentskill 2.1.0 scope discovery and evidence (schema 4), with
signature auto and deep workflow scope for existing managed root, runtime, CLI,
plugin, and TUI guidance. Evidence facts `configuration.signature`,
`tool.rust.formatter`, and `test.command.1` were checked against configuration
and Makefile. Direct inspection covered Cargo.toml, krabb/src/main.rs,
krabb-core/src/agent.rs, runtime setup and updates, plugin update tests, and TUI
entrypoints. The working tree included the maintainer's uncommitted roadmap.

Root principles are inherited; scoped guidance adds local responsibilities.
Generated guidance preserves each Free Region. No runtime personality templates
or newly suggested guidance scopes are part of this update.

## Boundaries And Ownership

`krabb-core` owns normalized types, JSON-RPC framing, policy, and the bounded
turn loop. `krabb-runtime` owns host orchestration, daemon state, authenticated
IPC, and plugin lifecycle, while the `krabb` package builds the thin `krabb`
and `krabb-daemon` entrypoints. `krabb-libs/file` owns shared filesystem primitives. Plugin
crate directories under `krabb-plugins` are process boundaries; `krabb-plugins/intelligence/`
and `krabb-plugins/channels/` only group plugins. Manifests declare capabilities.
`krabb-docs` is the user-facing source of truth; `krabb-scripts` contains
release, metrics, verification, and review helpers.

## Development Workflow

Lefthook runs `make precommit` before a commit: formatting, spacing of files changed
since the main branch, then Clippy and tests of the affected packages. CI runs the full
checks, limited to affected packages and changed files on pull requests. `make gate`
runs formatting, Clippy, locked check, tests, coverage, build, and metrics locally.
Coverage uses cargo-llvm-cov without source exclusions.

## Testing Topology

Unit tests live beside Rust code. Protocol tests use in-memory JSONL fixtures.
Provider tests must use deterministic fake responses and never call live paid
APIs. Release scripts must validate `VERSION`, changelog headings, archives,
and checksums.

## Nested Scopes

Child scopes inherit this document additively:

- `krabb-core/` — kernel, policy, types, and protocol.
- `krabb-runtime/` — host orchestration, daemon state, IPC, and plugin lifecycle.
- `krabb-libs/file/` — shared private and crash-safe filesystem primitives.
- `krabb-plugins/` — independently released capability processes.
- `krabb/` — thin CLI, daemon, and Windows launcher entrypoints, published as `krabb`.
- `krabb-daemon/` — empty bridge package for Krabb 0.1 source builds, removed in 0.3.

## Naming

Prefer `load`, `save`, `send`, `route`, `approve`, and `retry` over redundant
compound names. Keep public artifact prefixes only where package uniqueness
requires them.

---

> Generated and maintained by [Agentskill](https://github.com/airscripts/agentskill).
> Do not touch this file. It is automatically managed by Agentskill.
