# AGENTS.md

## Scope

- Path: krabb-daemon
- Parent: .
- Inheritance: additive

## Mission And Repository Map

An empty bridge package. The daemon and launcher binaries live in the `krabb`
package; this one only keeps `cargo build -p krabb -p krabb-daemon` working for
Krabb 0.1 source builds until 0.3, as `../DEPRECATIONS.md` records.

## Non-Negotiables

- Keep it empty apart from its `krabb_bridge::bridge!` line.
- Change daemon behavior in `../krabb/src/daemon.rs` and `krabb-runtime`.
- Remove the package in 0.3 with its ledger row and registry entry.

## Quick Start

```bash
cargo check --locked -p krabb-daemon
```

## Free Region

Keep daemon changes focused on process startup and update the service guide for
public lifecycle changes.

## Further Context

See the root guidance and [README.md](README.md).

---

> Generated and maintained by [Agentskill](https://github.com/airscripts/agentskill).
> Do not touch this file. It is automatically managed by Agentskill.
