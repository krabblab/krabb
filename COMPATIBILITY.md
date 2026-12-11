# Compatibility

Track functional checks on each operating system and on each architecture. Mark
`[x]` only after the check passes on that system or architecture; builds, unit
tests, and protocol handshakes alone do not qualify. Record results only by ticking the existing
checkboxes; do not add status prose, dates, versions, evidence links, or notes.

## Checklist

Run these checks on an installed system. Use test accounts and a disposable
channel for external integrations.

- **Setup:** Run `krabb init` and `krabb doctor`; confirm plugin health.
- **Daemon:** Start, stop, and restart the daemon; confirm persistent state.
- **Intelligence:** Complete a model turn with a configured intelligence provider.
- **Channel:** Complete a message round trip through a configured channel.
- **Client:** Connect through a client, such as the TUI, and complete an interaction.
- **Plugins:** Successfully install at least one plugin.

Tick each check separately in both tables: once for the operating system and once
for the architecture of the machine tested. A completed row means the basic checks
passed. Track individual crates and plugins in the
[functional test matrix](FUNCTIONAL.md).

| System  | Setup | Daemon | Intelligence | Channel | Client | Plugins |
| ------- | ----- | ------ | ------------ | ------- | ------ | ------- |
| Linux   | [x]   | [x]    | [x]          | [x]     | [x]    | [x]     |
| macOS   | [x]   | [x]    | [x]          | [x]     | [x]    | [x]     |
| Windows | [x]   | [x]    | [x]          | [x]     | [x]    | [x]     |

| Architecture | Setup | Daemon | Intelligence | Channel | Client | Plugins |
| ------------ | ----- | ------ | ------------ | ------- | ------ | ------- |
| x86_64       | [x]   | [x]    | [x]          | [x]     | [x]    | [x]     |
| aarch64      | [x]   | [x]    | [x]          | [x]     | [x]    | [x]     |

See [installation](krabb-docs/installation.md), [workflows](krabb-docs/workflows.md),
[providers](krabb-docs/providers.md), [commands](krabb-docs/commands.md), and
[safety](krabb-docs/safety.md) for instructions.
