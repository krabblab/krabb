# Deprecations

How Krabb retires old behavior without carrying bridge code forever, and what is
pending removal.

## Policy

### Interfaces

The policy covers every interface people, scripts, or plugins depend on:

- CLI commands, flags, and output fields
- configuration keys
- local IPC methods and fields
- plugin protocol messages and manifest keys
- model-facing tool names and arguments

**A replaced interface keeps working through the next release.** This holds for every
release, pre-releases included:

1. **Release N** introduces the replacement. The old form keeps working, warns once
   where a person can see it, and names its replacement.
2. **Release N+1** still keeps the old form working.
3. **Release N+2** removes it.

For example, a flag replaced in 0.1.0-rc.7 still works in 0.1.0-rc.8 and goes in the
release after, 0.1.0-rc.9 or 0.1.0. Its bridge's `Removed in` is `0.1.0-rc.9`, and 0.1.0
counts as later, so whichever comes first removes it.

A security fix may remove an interface at once; its release notes say so.

### Plugin Compatibility

Two checks keep a plugin off a Krabb it cannot work with:

- **The plugin protocol** covers the messages between Krabb and plugins. Raise its
  minor version when plugins start relying on a new or changed message or field, and
  its major version when Krabb stops accepting older plugins. A Krabb refuses plugins
  with a newer protocol than its own.
- **The `krabb` manifest key** names the oldest Krabb a plugin version works with.
  Set it when a plugin relies on host behavior the protocol does not cover, such as a
  tool name or a setup field kind. Plugin versions stay independent of Krabb's.

### Saved Data

Changes to the data in a Krabb home are versioned migrations, never compatibility
code in the read path. Migrations are the steps an update needs to reach the new
version, not deprecations: every one is required, none can be skipped or postponed, and
one that fails makes the update fail and roll back to the previous version.

- **Steps:** each change is a `krabb-migrations` step that moves the home schema from
  `n` to `n + 1`. Steps run in order, each from a verified recovery point. One that
  fails or is interrupted is rolled back before anything opens the home. Readers then
  read only the current format.
- **The schema floor:** every release states the oldest home schema it updates from.
  A home below it is refused before anything changes, and updates through an earlier
  release first.
- **Raising the floor** retires the oldest steps. It counts as a deprecation, so the
  release before announces it in the ledger.
- **Pre-releases** never set the floor.
- **Moving the home** is a migration too: an update from before 0.1.0-rc.7 moves a home
  kept in one folder into the folders each OS expects, and fails and rolls back if it
  cannot.

Stored names are part of the data format, not a bridge. For example, the session
catalog keeps saving background tasks under `jobs`. Renaming a stored name is a
migration.

**This applies from the stable 0.1.0 release on.** The data format 0.1.0 ships is the
baseline. The session catalog's own upgrades from earlier pre-release formats are not
steps. They stay only so homes created by 0.1.0 pre-releases keep loading, and they go
when a release raises the floor. Every change to saved data after 0.1.0 is a step.

### Bridges

A bridge is any code that keeps an old interface working.

- **Placement:** each bridge lives in one named place, such as an alias table or a
  migration step, never scattered through the code that serves the current interface.
- **Marking:** the bridge's code is marked `#[deprecated(since = …, note = …)]`, with
  `#[allow(deprecated)]` where Krabb itself still calls it, and a
  `krabb_bridge::bridge!("<bridge>", removed_in: "<release>")` line beside it.
- **Registration:** each bridge is registered in `krabb-runtime/src/deprecation.rs`
  with the release that removes it, and listed below.
- **Enforcement:** three checks stop a release that still carries a bridge it should
  remove. `make bump` refuses to set that version, `bridge!` stops the build once the
  version reaches it, and a test fails when a registered bridge is late or missing from
  this ledger.

### Removal

The release that reaches a bridge's `Removed in` removes it, in the same pull request
as the version bump: the `#[deprecated]` code and the calls to it, the `bridge!` line,
the entry in `deprecation.rs`, and the ledger row. Nothing deletes a bridge on its own,
since removing one means deciding what the code without it does; the checks above only
make sure the release cannot ship until someone has.

## Ledger

| Bridge | Deprecated in | Removed in |
| --- | --- | --- |
| The `chat` preset name | 0.1.0-rc.11 | 0.1.0-rc.13 |

`chat` still reads as `restricted` in the configuration, `/access`, and `krabb access set`.
Updating renames it in `config.toml` as a migration step, which also keeps `standard` for the
owner of a home that set presets or roles without choosing the owner's preset.

## Home Schema Floor

| Release | Oldest home schema it updates from |
| --- | --- |
| 0.1.0 | 0 |
