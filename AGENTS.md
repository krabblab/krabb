# AGENTS.md

## Mission And Repository Map

Krabb is a small, self-hosted Rust agent with an experimental process-plugin
protocol.

- `krabb-core` owns normalized types, the turn loop, policy, and protocol.
- `krabb-runtime` owns host orchestration, daemon state, IPC, and plugin
  lifecycle; `krabb` and `krabb-daemon` are thin entrypoints.
- `krabb-libs/file` owns shared crash-safe filesystem primitives.
- `krabb-plugins` owns process integrations. `krabb-plugins/intelligence/`,
  `krabb-plugins/channels/`, and `krabb-plugins/clients/` group integrations. A2A, ACP,
  AG-UI, MCP, memory, stores, tools, scheduler, speech, and TUI are plugins.
- `krabb-docs/`, `krabb-scripts/`, `.github/`, and release files own user guidance,
  automation, and project support.

## Non-Negotiables

- Keep the core capability-free and provider-neutral.
- Keep plugin stdout as protocol-only JSON-RPC messages framed by JSONL; send
  diagnostics to stderr.
- Normalize external payloads before they cross a plugin boundary.
- Gate file and shell access by role presets (owner and admin `standard`, others narrower),
  and keep secrets out of logs, manifests, issues, and planning files.
- Use one precise word for names whenever it remains clear.

## Don’ts

- Do not add network clients, databases, UI code, or vendor wire types to the core.
- Do not add telemetry or silently emulate unsupported capabilities.
- Do not replay mutating tools after an interrupted turn.
- Do not use vague `utils`, `helpers`, `common`, `misc`, or `manager` modules.
- Do not commit, tag, push, publish, or change remotes unless explicitly asked.

## Quick Start

```bash
lefthook install
make precommit
krabb init
krabb doctor
```

## Change Routing

Put shared contracts in `krabb-core`, host orchestration in
`krabb-runtime`, thin entrypoint behavior in `krabb` or `krabb-daemon`,
filesystem primitives in `krabb-libs/file`, and provider/channel/capability
behavior in its plugin. Update `krabb-docs/`, tests, and `CHANGELOG.md` with
public behavior changes.

## Engineering Principles

- Choose the simplest complete solution; justify new abstractions, dependencies,
  settings, and processes.
- Reuse shared contracts and lifecycle behavior. Keep authorization, durable state,
  and coordination host-owned; optional capabilities belong in plugins.
- Keep workflows short, defaults useful, and language clear. Align CLI/TUI spacing,
  hierarchy, progress, errors, and next actions with plugin output.
- Bound idle overhead, active work, context, and storage. Measure resource claims;
  separate host costs from inference and plugins.
- Design state changes and upgrades for interruption, compatibility checks, and
  recovery. Preserve user data and permissions.
- Enforce security and resource limits in code; prompts and skills are guidance.
- Treat [ROADMAP.md](ROADMAP.md) as planned acceptance criteria, not shipped support.
  Deliver tested increments without speculative scaffolding.

## Implementation Conventions

Use four spaces, a 100-column limit, typed errors, bounded async work,
cancellation, and no unexplained comments. Prefer explicit phases and small
files. Public protocol changes require compatibility tests.

## Testing And Validation

Run `make precommit` for code changes; CI is the full gate, and `make gate` runs it
locally. For documentation-only changes, check
links, whitespace, and applicable guidance validation without the full build.
Automated tests must not call paid provider APIs. Test protocol framing, malformed
plugins, path policy, approvals, crashes, retries, and update rollback.

## Common Change Playbooks

For a plugin, update its manifest, protocol tests, README install line, and
release matrix. For a CLI change, update command tests and the command guide.
For a public behavior change, update the implementation ledger and changelog.

## Free Region

Keep `COMPATIBILITY.md` as simple checkbox tables for basic functionality per
OS/architecture and the detailed component matrix. When recording results,
only tick existing checkboxes after verified functional success. Do not add
status phrases, dates, versions, evidence links, or narrative notes.

For the current `0.1.0` changelog, add entries only under `Added`. Include only
important, shipped, user-facing additions, each in one very short sentence.
Carefully assess the value to users; routine or minor additions need no entry.
Do not add entries for internal work, tests, documentation, or planning.

Version bumps are releases: run `make bump`; pass `--yes` only after a person
confirms. After `0.1.0`, log changes under `Unreleased`.

Maintainer policy: keep changes unstaged unless asked. Use lowercase
conventional commits. Keep the implementation ledger current. Do not run
release or publication commands without explicit approval. When the active plan
is complete, clear its completed details from `PLAN.md` and keep future work in
`ROADMAP.md`.

Rust style: separate logical phases with blank lines, including transitions
around control flow, complex match arms, and distinct setup or assertion groups.
Apply this spacing consistently across every crate and preserve it when
formatting code.

For Rust code edits, run `make precommit` before pushing and fix CI until it is
green, coverage gates included; do not lower coverage thresholds to mask missing
coverage.

## Further Context

See [AGENTS.reference.md](AGENTS.reference.md) for provenance and decisions.

---

> Generated and maintained by [Agentskill](https://github.com/airscripts/agentskill).
> Do not touch this file. It is automatically managed by Agentskill.
