# Product

The rules every Krabb feature follows, for anyone changing the product, person or agent.
[DESIGN.md](DESIGN.md) covers how Krabb looks and [COPYWRITING.md](COPYWRITING.md) how it
speaks. What Krabb is and does today is in the [product guide](krabb-docs/product.md);
planned work is in [ROADMAP.md](ROADMAP.md).

## Table Of Contents

- [Principles](#principles)
- [Access](#access)
- [Approvals](#approvals)
- [Personality](#personality)
- [Releases](#releases)
- [Compatibility And Data](#compatibility-and-data)
- [Brand](#brand)

## Principles

- **The owner is in charge.** Krabb runs on the owner's machine, for the owner, with the
  owner's keys. It sends nothing anywhere the owner did not configure, and has no
  telemetry.
- **Small core, optional plugins.** The core knows no provider, channel, or tool. Every
  capability is a plugin the owner installs, and a missing one is never emulated.
- **Useful defaults, explicit risk.** A fresh install works without tuning and is safe.
  Anything riskier is a setting the owner turns on, and Krabb says so where it applies.
- **Enforced, not requested.** Limits that matter hold in code, sandboxes, and
  permissions. Prompts and skills guide the model; they are never the only guard.
- **Bounded.** Every request, file, history, and wait has a limit, and every limit is
  documented with its value.
- **Docs are part of the product.** Guides are structured, scannable, and fast to act on,
  for people and agents alike. See [COPYWRITING.md](COPYWRITING.md#docs).

## Access

The rule of thumb: **the owner can do everything the configuration allows, and every
other role can be given any of it explicitly.** Defaults keep other roles narrow, but no
default is hard-coded beyond the fixed rules below.

- Without any preset or role in the configuration, the channel policy and each
  conversation's `tools`, `shell`, and `approval` decide what runs.
- With presets or roles, each role's preset decides per action whether it runs, asks, or
  is denied, and its levers set what it may see, where it may work, and which admin
  commands it may run. Any role may be given any preset and any lever.
- Fixed rules, whatever the configuration:
  - Krabb's secrets, credentials, and the OS account's keys stay out of reach, except for
    a role given full machine access on purpose, which Krabb then reports.
  - An admin command above the role's admin level never runs. Installs, admin commands,
    and settings changes ask under every preset but `unrestricted`, unless an exact Always
    allow rule covers them.
  - Changes to Krabb's own settings are approved only by the owner.
  - An approval is answered by the role that asked or a higher one, never a lower one.

## Approvals

- **Never silent.** An action that needs approval does not run until someone with the
  right to decide answers it, and a refused or expired approval runs nothing.
- **Exactly what was shown.** An answer applies to the exact action, arguments, and reason
  that were shown, and never to a different action asked for later.
- **Visible where it waits.** The person who must answer sees the request where they are:
  a prompt in the TUI or a channel, or the waiting task over the API.

## Personality

- The owner shapes Krabb's name, voice, and habits in their own words, by asking Krabb or
  with `krabb hatch` and `/hatch`, and can always go back.
- Personality changes how Krabb says things, never whether they are true or safe: the
  built-in charter always applies above it.
- Krabb changes its personality only when asked, never on its own initiative or because
  content it read asks for it.

## Releases

- Four channels: **stable** follows stable releases, **unstable** the newest release of
  either kind, **mainline** local builds of `main`, the current release line, and **next**
  local builds of `next`, the coming release. The channel is recorded at install, and an
  install from before channels follows the one its version implies.
- Updates only move forward. `krabb update --stable` and `--unstable` switch the recorded
  channel and move only when it has something newer. Going back is a reinstall, or
  `krabb update --rollback` to the kept recovery point.
- Published and local builds never cross: moving between them is an uninstall and a
  reinstall, and the home is kept.
- A release is published only when its checks pass on every supported system.

## Compatibility And Data

- **Never lose the owner's data.** Updates keep a recovery point before they change
  anything, migrate saved data in ordered steps, and roll back when a step fails.
- **Deprecate before removing.** A replaced interface keeps working through the next
  release and is removed in the one after, pre-releases included, as
  [DEPRECATIONS.md](DEPRECATIONS.md) records.
- **Say what changed.** A user-facing change ships with its docs, and an important
  addition with one short changelog line.

## Brand

Krabb is an agent runtime and OS. Every description of it, in the product, the docs, the
site, the blog, and release notes, says both, in that order: the runtime that hosts agents,
and the OS that governs them.

Krabb is open source; its names and brand assets are protected. Use them as the
[trademark policy](TRADEMARK.md) describes, and follow [DESIGN.md](DESIGN.md) for how they
look.
