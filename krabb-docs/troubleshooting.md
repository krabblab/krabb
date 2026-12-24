# Troubleshooting

Use these checks to diagnose installation, channel, tool, and provider problems.

## Table Of Contents

- [Check The Installation](#check-the-installation)
- [No Channel Replies](#no-channel-replies)
- [Tools Are Unavailable](#tools-are-unavailable)
- [Provider Errors](#provider-errors)
- [Stale State](#stale-state)
- [A Failed Update](#a-failed-update)
- [Crash Reports](#crash-reports)
- [Report A Bug](#report-a-bug)

## Check The Installation

1. Check the version, plugins, and health.

   ```sh
   krabb --version
   krabb plugin list
   krabb doctor
   ```

2. Confirm that the daemon and the CLI use the same `KRABB_HOME`.
3. If a plugin is missing, build or install it, then run `krabb doctor` again.

`krabb doctor` changes nothing by default. What to do with what it finds:

| Finding | Fix |
| --- | --- |
| A missing home, default configuration, plugins folder, workspace, or instruction file | `krabb doctor --fix` creates the safe defaults, without overwriting existing configuration or instructions. |
| Invalid configuration | Correct it by hand. |
| A plugin integrity failure | Reinstall or update the plugin. |
| No backup yet | `krabb backup create`. |
| A damaged newest backup | `krabb backup verify <backup>` names what is missing; make a new backup. |
| An unreadable backups folder | Let the user that runs Krabb read the `backups` folder in the data folder. |

> [!WARNING]
> `krabb init --force` erases all Krabb home data: configuration, plugins, sessions, and
> workspace. It asks for confirmation. Use it only when you mean to start over.

## No Channel Replies

Check:

1. `krabb doctor`. A channel that is installed but missing from the configuration is closed
   and accepts no messages, and the check names the setting that opens it.
2. The channel token and the plugin's status.
3. That the channel's `owner` is your own ID, and not the bot's. See
   [Your Own ID](configuration.md#your-own-id).
4. The configured `allow` list.
5. For group messages: the chat ID, the mention filter, the topic or thread filter, and the
   sender's role.

> [!NOTE]
> A channel may poll successfully while policy intentionally drops an unauthorized event.

### The Bot Could Not Create An Isolated Workspace

Check the daemon log for `Conversation workspace isolation failed.` Worktrees are explicitly
enabled for this integration, and the failure applies to direct messages too. Replace
`discord` with the affected channel:

| To | Run |
| --- | --- |
| Check and prepare the workspace | `krabb worktree setup discord --force` |
| Go back to shared conversation storage | `krabb worktree disable discord --force` |

With `--force`, both commands restart the running daemon. For a client such as the TUI, add
`--client`.

### The Bot Says “I couldn't finish your request”

1. Send the request again.
2. If it keeps happening, run `krabb doctor` and check the daemon log for the model failure.

Related cases:

- **A response-limit notice** means you can ask the agent to continue the answer.
- **Codex personal sign-in** uses its configured default when no model is selected.
- **An explicit provider rejection** ends the turn without an automatic replay. Correct the
  model or account settings before you retry.

### Long Discord Replies

Long Discord replies are split into messages, and a short rate-limit rejection retries only
the rejected chunk.

> [!WARNING]
> A longer delay or a failed transport leaves delivery uncertain. Check the channel before
> you retry a delivery, so you do not send duplicate messages.

## Tools Are Unavailable

The default tool workspace is `KRABB_HOME/workspace`. Set `KRABB_ROOT` to use another
folder.

| Tools Need | Setting |
| --- | --- |
| Tools on, in the TUI | `[clients.tui] tools = true` |
| Tools on, in a channel | `tools = true` in that channel's policy |
| Mutating tools | `approval = "prompt"` for inline confirmation, or `approval = "auto"` for unattended approval |
| Shell | `clients.tui.shell = true` and the configured approval mode |

## Provider Errors

A failed reply names its cause and the one step to take, the same in every channel, client,
and the CLI. A reason that already names a `krabb` command keeps that command instead.

| Cause | Next Step |
| --- | --- |
| The provider does not have the model | Choose an available model with `krabb init provider`. |
| The provider rejected the request | Check the model and its settings with `krabb init provider`, then try again. |
| A refused credential | Sign in to the provider again with `krabb init provider`. |
| Krabb's own policy | See what is allowed here with `/status`. |
| One of Krabb's token, time, or context limits | Raise the limit with `krabb config set`, then try again. |
| The provider's plan or credit | Check your plan or credit with the provider, then try again. |
| The provider asked to slow down | Wait a moment, then try again. |
| The provider did not answer | Check the provider with `krabb status`, then try again. |

Other failures in the CLI end with how to see their details.

### Codex

1. Check that Codex is found: `command -v codex` and `krabb codex status`.
2. The background service records Codex's absolute path when it is installed. If Codex was
   installed or moved later, run `krabb service install --force` from a shell where `codex`
   is on `PATH`, then restart the service.
3. To choose a specific executable, set `KRABB_CODEX_BINARY`.

### Other Providers

- Verify the plugin's declared credential name.
- Inspect the redacted daemon diagnostic.
- Reproduce a provider parsing problem with a local fixture.

> [!WARNING]
> Never paste provider responses or authorization headers into an issue.

## Stale State

- Run `krabb service status` and stop any duplicate daemon before you use offline session
  commands.
- Stale IPC marker files do not prove ownership. The advisory lock is authoritative.
- `krabb doctor` reports interrupted sessions and pending worktree cleanup, and the next
  daemon start retries them.

## A Failed Update

Before an update changes your saved data, Krabb copies what it will change into a recovery
point, `.migration` in the home folder. If the disk fills up or the update is stopped, Krabb
puts that copy back before the daemon starts, so the next `krabb update` starts from your
old data.

| Message | What It Means | What to Do |
| --- | --- | --- |
| "The recovery point could not be saved, so nothing was migrated" | Your data is untouched. | Free some disk space and run the update again. |
| "was rolled back" | Your data is as it was before the update. | If the disk was full, free some space. Then run the update again. |
| "The home could not be put back from its recovery point" | Krabb keeps the recovery point, and the daemon does not start until it is restored. | Free disk space if it is full, then run `krabb update` again. |

> [!WARNING]
> Do not delete `.migration`.

## Crash Reports

When Krabb or one of its plugins fails with an internal error, it saves a report in
`logs/crashes/` in the [state folder](storage.md), and prints where. The newest 10 stay, and a
new failure at the same place replaces its earlier report.

- **Nothing is sent.** A report leaves your computer only when you share it, on its own or in
  a `krabb doctor --bundle` file.
- **It says where Krabb failed, not on what.** It holds the version, system, program, place in
  the code, and the functions that led there. An error message appears only when it is fixed
  text or numbers, since others can quote a conversation or a credential.
- On Windows, the names of the functions may be missing.
- A process the system ends, such as when memory runs out, leaves no report. Neither does the
  separate process that reads a PDF, which may fail on a damaged file without harm.
- An administrator's commands on a system install leave none either, since they keep no log files.

## Report A Bug

Include:

- The version and operating system
- The command you ran
- The expected and the actual result
- Redacted logs

`krabb doctor --bundle krabb-bundle.json` collects most of it in one file, without
conversations or credentials.

> [!WARNING]
> Never include tokens, credential files, private message content, or a full workspace
> transcript.
