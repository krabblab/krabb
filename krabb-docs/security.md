# Security

Krabb keeps policy in the host, treats external input as untrusted, and collects no
telemetry. This page summarizes the security model. [Safety](safety.md) and
[Configuration](configuration.md) cover the operating details.

## Table Of Contents

- [Security Model](#security-model)
- [Operator Checklist](#operator-checklist)
- [Report A Vulnerability](#report-a-vulnerability)

## Security Model

### Credentials

- **Environment first.** Environment overrides take priority over stored credentials.
- **Encrypted at rest.** Persistent credentials use AES-256-GCM with a random key, kept in
  the OS keyring or, when no keyring is available, in a separate restricted key file.
- **Only what each plugin declares.** The runtime passes a plugin only the secrets it
  declares.
- **No silent fallback.** Missing keys and authentication failures are rejected, and no
  replacement key is generated for an unreadable store.
- **Migration.** Legacy plaintext files migrate on the next setup.
- **Codex.** Codex authentication is delegated to Codex CLI, and Krabb does not read its
  token files.

> [!WARNING]
> Protect and back up the key separately from the credential file. Anyone holding both
> files can read the credentials.

### Plugins

- Installed plugins are trusted executable code. Review their source, revision,
  permissions, and declared secrets before you install them.
- Remote archives require HTTPS and a SHA-256 digest.

### Tools

- File access is confined to the active workspace.
- Shell is off by default. In channels, tools also need an authorized sender and an
  enabled approval policy.
- A container sandbox can further limit approved shell commands.

### Browser And Desktop

| Area | Protection |
| --- | --- |
| Browser | Network access requires an allowlist and a controlled egress proxy. |
| Linux desktop | Computer control uses an isolated Xvfb display. |
| macOS and Windows desktop | Krabb controls the signed-in desktop only after an explicit opt-in. |

The [Browser](../krabb-plugins/browser/README.md) and
[Computer](../krabb-plugins/computer/README.md) guides cover each in detail.

### State And Recovery

- State writes are crash-safe.
- A turn that may have run a mutating tool is interrupted, never replayed.
- An ambiguous channel send waits for an explicit retry or drop decision.

### Limits

Plugin requests, stored values, searches, and commands all have bounded sizes or run times.

> [!WARNING]
> `krabb init --force --yes` deletes all data under `KRABB_HOME`. Verify the path and stop
> the daemon before you run it.

## Operator Checklist

- Keep Krabb state, credentials, and workspace files private to the daemon user.
- Leave shell off until its policy and isolation are configured.
- Allow group messages only from explicit channel IDs.
- Enable tools only for trusted senders.
- Review interrupted turns, pending worktree cleanup, and uncertain deliveries.
- Run `krabb doctor` after any configuration or plugin change.

## Report A Vulnerability

Report vulnerabilities privately to
[francesco@airscript.it](mailto:francesco@airscript.it). Include:

- The affected version and platform.
- The steps to reproduce it.
- Its impact.
- A safe mitigation, if you know one.
