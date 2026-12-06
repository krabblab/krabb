# Troubleshooting

Use these checks to diagnose installation, channel, tool, and provider problems.

## Table Of Contents

- [Check The Installation](#check-the-installation)
- [No Channel Replies](#no-channel-replies)
- [Tools Are Unavailable](#tools-are-unavailable)
- [Provider Errors](#provider-errors)
- [Stale State](#stale-state)
- [A Failed Update](#a-failed-update)
- [Report A Bug](#report-a-bug)

## Check The Installation

```sh
krabb --version
krabb plugin list
krabb doctor
```

Confirm that the daemon and CLI use the same `KRABB_HOME`. If a plugin is
missing, build or install it, then run `krabb doctor` again.

`krabb doctor` does not change local state by default. If the home directory,
default configuration, plugins directory, workspace, or instruction files are
missing, use `krabb doctor --fix` to create those safe defaults without
overwriting existing configuration or instructions. Invalid configuration and
plugin integrity failures require manual correction or plugin reinstall/update.
`krabb init --force`
resets all Krabb home data and requires confirmation; use it only when
intentionally erasing configuration, plugins, sessions, and workspace data.

## No Channel Replies

Check the channel token, plugin status, and configured `allow` list. For group
messages, verify the chat ID, mention filter, topic or thread filter, and the
sender role. A channel may poll successfully while policy intentionally drops
an unauthorized event.

If the bot reports that it could not create an isolated workspace, check the
daemon log for `Conversation workspace isolation failed.` Worktrees are explicitly enabled
for this integration; the failure also applies to DMs. Run `krabb worktree setup discord --force` to check and prepare the
workspace, or `krabb worktree disable discord --force` to use the shared
conversation storage again. Replace `discord` with the affected channel. Both commands
restart the running daemon when `--force` is supplied. For a client such as TUI, add `--client`.

If the bot replies “I couldn't finish your request,” try sending the request again.
If it keeps happening, run `krabb doctor` and check the daemon log for the model failure.
A response-limit notice means you can ask the agent to continue the answer. Codex personal sign-in uses its configured
default when no model is selected. Explicit provider rejections end the turn
without automatic replay; correct the model or account settings before retrying.

Long Discord replies are split into messages. Short rate-limit rejections retry
only the rejected chunk. Longer delays or failed transports leave delivery uncertain;
check the channel before retrying a delivery to avoid duplicate messages.

## Tools Are Unavailable

The default tool workspace is `KRABB_HOME/workspace`; set `KRABB_ROOT` to
TUI has `[clients.tui] tools = true`, or that the channel has
`tools = true`. Mutating tools also require `approval = "prompt"` for inline
confirmation or `approval = "auto"` for unattended approval. Shell execution
requires `clients.tui.shell = true` and the configured approval mode.

## Provider Errors

For Codex, check `command -v codex` and `krabb codex status`. The background
service records the absolute Codex executable path when it is installed. If
Codex was installed or moved later, run `krabb service install --force` from a
shell where `codex` is on `PATH`, then restart the service. You can set
`KRABB_CODEX_BINARY` to choose a specific executable.

For other providers, verify the plugin's declared credential name and inspect
the redacted daemon diagnostic. Do not paste provider responses or
authorization headers into an issue. Use a local fixture when reproducing a
provider parsing problem.

## Stale State

Run `krabb service status` and stop a duplicate daemon before using offline
session commands. Stale IPC marker files do not prove ownership; the advisory
lock is authoritative. Interrupted sessions and pending worktree cleanup are
reported by `krabb doctor` and retried during the next daemon start.

## A Failed Update

Before an update changes your saved data, Krabb copies what it will change into a
recovery point, `.migration` in the home folder. If the disk fills up or the update is
stopped, Krabb puts that copy back before the daemon starts, so the next `krabb update`
starts from your old data.

- "The recovery point could not be saved, so nothing was migrated" means your data is
  untouched. Free some disk space and run the update again.
- "The home could not be put back from its recovery point" means Krabb keeps the
  recovery point, and the daemon does not start until it is restored. Free some disk
  space if the disk is full, then run `krabb update` again. Do not delete `.migration`.

## Report A Bug

Include the version, operating system, command, expected result, actual result,
and redacted logs; `krabb doctor --bundle krabb-bundle.json` collects most of it in one
file, without conversations or credentials. Never include tokens, credential files, private message
content, or a full workspace transcript.
