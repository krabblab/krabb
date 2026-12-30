# Changelog

All notable Krabb changes are documented here using Keep a Changelog and
Semantic Versioning.

## [Unreleased]

### Added

- Errors name their cause and the one step that fixes it, in every channel and the CLI.
- Follow one request through the logs by its task or delivery ID.
- `krabb status` shows the latest backup, unfinished tasks, and concurrency limits.
- Krabb can update itself in a maintenance window you choose.
- Update Krabb from a chat with `/update`.
- Talk to Krabb on LINE, in private chats and groups.
- Run Krabb with Docker, Podman, Compose, or Kubernetes from the official image.
- Install Krabb with Homebrew, Scoop, winget, the AUR, Nix, Cargo, or a `.deb` or `.rpm`.
- Move several machines to the same Krabb and plugin versions with a lockfile.
- Check which workflow and commit built a release file with `gh attestation verify`.
- Each release lists every dependency it is built from, in CycloneDX format.
- Change the model, provider, access, and channels from the TUI with `/settings`.
- Find past messages with `krabb session search`, or `/search` in the TUI, which opens them in place.
- A new Krabb lists what is left to set up in the TUI, and `/setup` shows it any time.
- Internal errors leave a crash report on your computer, without your data and never sent.
- Build main or next from your own fork or mirror, and keep updating from it.
- Choose a model from a list with Anthropic, OpenAI, Gemini, and OpenRouter, too, in setup, `/settings`, and `/model list`. Search a long one by a part of a name, such as `/model list opus`. Ollama lists its newest models first.
- Change the limits of replies, commands, tasks, approvals, browsers, attachments, history, and logs with `[limits]`, and add your own instructions with `[prompts]`.

### Changed

- The Krabfile is now called Krabbfile, and the old name still works until 0.3.0.
- Settings are grouped by topic, and updating moves yours to their new names for you.
- The mainline channel is now called main, and installations on it move over by themselves.
- Release archives are named after what they install, such as `krabb-v0.2.0-<target>`.
- `krabb import` keeps client tokens and saved approvals, shows what it would add, change, and remove before it asks, and restarts a running Krabb. A channel, client, or role the Krabbfile no longer names goes together with its approvals and token, and so does an approval whose access or tools change, so Krabb asks again. An import that fails puts everything back, one that is cut off is named until you import again or undo it with `krabb doctor --fix`, and importing the same Krabbfile again changes nothing.
- Background tasks save where they stand and go on by themselves when a step reaches a limit, instead of stopping halfway. A task stops only when two steps in a row bring nothing new, or when five in a row save nothing, and says what it tried.
- Without `limits.turn_tokens`, a reply may use twice the context of its model, and at least 128,000 tokens. A finished answer is no longer thrown away for going over.
- OpenAI models use their whole context where web search is off, and Codex models 272,000 tokens, instead of 128,000. Where it is on, OpenAI accepts no more than that. A longer context costs more, and `KRABB_OPENAI_CONTEXT_LENGTH` or `KRABB_CODEX_CONTEXT_LENGTH` limits it.
- `/status` shows how much of the context is in use with every provider, not only with a Codex sign-in.
- A stop at a limit names the limit, its value, and the setting that moves it.
- The time you take to approve an action no longer counts against it.
- Krabb runs on older Linux releases, back to glibc 2.28, such as Debian 10 and RHEL 8.

### Security

- A chat channel now accepts no messages until the configuration says who may write there. Before, direct messages from anybody were accepted when the channel had no `[channels.<id>]` section, or one without `owner`, `admin`, `member`, and `allow`, such as one that only sets `provider`. If your bot stops answering after the update, add yourself with `krabb config set channels.telegram.owner=<your ID>` and restart Krabb. A channel that lists groups in `allow` and names nobody still answers there, but no longer in direct messages from anybody. Once you name an owner there, it answers only people you name, so list the others in `member`. To keep direct messages open to everybody, use `krabb config set 'channels.telegram.allow=[]'` instead, which lists no groups. A Krabbfile exported by 0.1.x has `allow = []` in every channel that listed no groups, so importing one opens each channel that names nobody. `krabb update` and the notice of a scheduled update name each channel that is closed, answers in groups only, or is open to everybody. `krabb status` and `krabb doctor` name the first two, and `krabb init channel` asks for your ID when a channel is closed.
- `krabb update` installs only what Krabb's own release workflow built. It checks the signed proof of each release from 0.2.0 on before anything of it runs.
- The installers at krabb.sh install only releases that our own release workflow built.
- Official plugins come only from an index that Krabb's own workflow signed, and only with archives that our release workflow built.
- Backups leave out the Codex sign-in of a Krabb installed as a system service, and the tokens of MCP servers. Keep backups made by 0.1.4 or earlier private, since they can hold both in readable form.
- Another of your programs can no longer cut Krabb off from the keyring, or from the screen, with a message it does not know (RUSTSEC-2026-0724). Keys that are saved stay as they are.

### Fixed

- Stopping the service lets Krabb finish its work and stop its plugins, instead of ending it at once.
- Scheduled runs recall their conversation's memory and start their provider when needed.
- Uninstalling a scheduler ends its runs in flight, so their conversation can be deleted.
- An update that runs out of disk space while migrating says to free some, after rolling back.
- A release check whose result cannot be saved waits before the next one, instead of repeating every minute.
- Krabb hears its name in a group in any script and case, not only in English.
- Git shows file names in any language to the agent, instead of numeric codes.
- Ask for a web search that cannot run, and Krabb says why and how to turn it on, instead of answering without a word about it.
- A refused `sudo` password is recognized when the system is not in English.
- The Windows service keeps its settings when Windows is not in English.
- `krabb export --path krabb.toml` works with a bare file name, instead of failing and leaving a stray file behind.
- A home restored without any plugins passes `krabb doctor`, instead of missing a folder.

## [0.1.4] - 2026-12-23

### Changed

- Approvals open with what Krabb is about to do, in your language, then show the exact action in a code block.
- `/task` lists tasks in the same layout as every other list, with each task's goal, state, and ID.
- Krabb writes without em dashes, middle dots, or emojis unless you ask for them.

### Fixed

- Uninstalling never deletes a folder whose path climbs out of the Krabb home with `..`.
- `/session new` works in channels again, instead of silencing the whole channel, and a command that fails now says so.
- Answer the first messages on a local model Krabb has not timed yet, instead of refusing them.
- Show why a request stopped without an answer in `krabb tui --once`, and exit with a failure status.
- A model that names a missing tool or sends wrong arguments hears what was wrong and can correct itself, instead of ending the reply.
- An error of Krabb's own no longer restarts the model provider, which cut off replies in other chats and clients.
- Service commands on Windows no longer take up to two minutes on Windows on Arm.
- Report when the Windows service does not start, instead of saying it started.
- Remote clients with tools and approval off, the default, get answers again, and tools that change anything stay refused.
- Many addresses at once no longer lock new callers out of the API.
- Say when a remote agent refused your answer, and why, instead of saying Krabb could not confirm it.
- Cancelling a conversation whose task waits for an approval works, and no longer keeps Krabb from starting.
- Commands end quietly when their output is cut short, as in `krabb status | head`, instead of showing a crash.
- `krabb doctor` names a client that lacks a token, instead of hiding the reason.
- A task whose approval nobody answered in time waits for the decision, instead of getting stuck.
- A scheduled run that worked no longer says "Scheduled task paused", and names its schedule.
- A new chat no longer silences a channel for everybody once 100 conversations are kept; it waits, and known chats keep getting answers.
- Replies left blocked, such as by a provider outage, no longer fill the task table and stop every chat from answering.
- A file patch can no longer change files that the path check did not see, by hiding them behind a damaged hunk line.
- A typed terminal command is refused when its sandbox cannot be built, instead of running without one.
- Messages Krabb sends to Discord no longer ping `@everyone`, roles, or members.
- File search passes over files and folders it may not open, instead of failing.
- Deleting a conversation no longer makes everything else wait while Git removes its worktree.
- A command after a shell word such as `!`, `exec`, `then`, or `do` is judged for what it does, so an install or a service change behind one asks as it should.
- Package commands with `apt`, `dnf`, `pacman`, or `zypper` stay at the `packages` admin level only with options known to be harmless, so one that loads configuration, hooks, or another root needs `full` however it is spelled.
- An admin command that runs out of time is stopped and reported, instead of being left running when its limit and the host's ended together.
- Commands on Windows no longer run the AutoRun commands of the registry first.
- A service command counts as a lookup only when its action is one, so `systemctl stop x status` asks like any other stop.
- Reach an A2A agent on this machine by its IPv6 address, `[::1]`.

## [0.1.3] - 2026-12-21

### Fixed

- Tell A2A callers when a task is blocked, instead of showing it as working, and why it blocked or failed.
- Name the missing tool when a task stops because the model asked for one that does not exist.
- Hand a failure a tool reports to the agent, instead of pausing the task or ending the reply.
- Run, pause, or change a schedule in chat by its name; new schedule IDs stay exact in JavaScript clients.

## [0.1.2] - 2026-12-18

## [0.1.1] - 2026-12-11

### Added

- Install and uninstall Krabb from krabb.sh, such as `curl -fsSL https://krabb.sh/install.sh | sh`.
- Allow or forbid the provider's own web search per channel or client with `search`.
- Collect a redacted diagnostic bundle for bug reports with `krabb doctor --bundle`.
- Back up, verify, and restore Krabb with `krabb backup`, credentials sealed by a passphrase.
- Keep the newest backups automatically, 7 by default, set with `backups.keep`.
- Start each updated plugin before keeping it, and roll back a version that cannot start.
- Browse backups with `krabb backup list` and `show`, and delete one with `remove`.
- Memory and SQLite pause their writes while a running Krabb backs them up.
- Conversation commands answer with the same tree layout in every channel and client.
- Save TUI replies after messages sent elsewhere while it reconnects, never over them.
- Answer questions while background work runs, sized by `[concurrency]` presets.
- Give slow local models the time they need.
- Build Krabb from `main` or `next` with the mainline and next channels, which replace edge.
- Cap daily tokens with `inference.day_tokens`.
- Pause, resume, and cancel scheduled runs with `/task`; they continue after a restart.
- Let API clients granted `commands` run read-only commands such as `/status`.
- Let remote clients granted `control` pause, resume, and steer their own tasks.
- Pause remote A2A tasks with their Krabb task, and resend lost starts safely.

### Changed

- `krabb plugin update` previews only version bumps and the changes you approve.

### Fixed

- Stop the daemon within seconds even when a task hangs, so uninstalls finish in one run.
- Start the Windows background service at sign-in through a windowless launcher, without conhost.
- Ask Codex in chat to change Krabb's personality; the change is saved when the reply ends.
- Keep answering a chat after `/session cancel`; only messages sent just before it are dropped.
- Chats recover by themselves after a channel fails mid-reply.
- Ask before shell commands that `xargs --max-lines` or `sort -y` made look read-only.
- Refuse patches that create links, and ask before applying a patch under `standard`.
- Under presets, only an admin or the owner may schedule messages to another chat.
- On a system install, root restores only recovery points kept in its own update folder.
- Channels keep accepting new chats while background tasks hold sessions of their own.
- A full memory makes room in the chat that writes before any other.
- On macOS and Windows, an admin level below `full` covers the whole command line it approves.
- `krabb backup restore` refuses a backup made by a newer Krabb instead of locking the home.
- `krabb tui --once` prints replies without terminal control sequences.
- In the terminal, reply text can no longer pose as a message from you or the system.
- Long non-English output no longer shows broken characters in the terminal.
- A channel keeps answering when a chat's attachment storage is full, leaving the attachment out.
- The terminal no longer closes when browsing history after another tab cleared it.
- `/tab new <name>` opens the same session `/session switch <name>` does.
- `/always <id>` answers an approval that waits while no reply is being written.
- Opening a computer session asks for approval, as acting on the screen does.
- Under presets, only admins and the owner may change the personality in chat, set with `hatch`.
- Each remote client keeps at most 10 conversations, set with `conversations` and `overflow`.
- A plugin that declares another plugin's secret is refused unless `shares` accepts it.
- `krabb backup restore` runs on a home Krabb cannot open, as its errors advise.
- Attachments no conversation names any longer are removed, so chats keep room for new ones.
- A cron task at a fixed time runs once on days the clock changes, never twice or not at all.
- A remote client's message that fails to start leaves no empty conversation behind.
- Patches apply in a workspace inside a larger Git repository, and a refused patch shows Git's reason.
- On Windows, a system install's service is restored from the definition it would write when its file was changed.
- On a system install, `sudo krabb update` checks plugins as the service account, not as root.
- On macOS and Windows, other confined plugins and changed Krabb programs cannot use admin access.
- On a Windows system install, an administrator's terminal no longer starts plugins.
- File tools refuse `.git` and `.krabb` in every spelling a case-insensitive file system accepts.
- On a macOS system install, launchd no longer opens the daemon's log file as root.
- A computer session opened on the isolated desktop never falls back to the real one.
- Ollama keeps every tool call of a streamed reply, wherever it places their index.
- Plugin archives whose owner names look like dates no longer slip past the unpacked size limit.
- The uninstall scripts remove the admin rights `krabb init preset` granted, or say how.
- On Windows, the admin task learns from Windows which process asked, not from the request.
- A macOS system service keeps its early crash output in a folder only root can change.
- On macOS and Windows, admin access is granted again after Krabb or its tools plugin updates.

## [0.1.0] - 2026-12-05

### Added

- Call Krabb from any service or device over HTTP, including OpenAI-compatible routes.
- Open several sessions as tabs in the TUI, switched with keys, `/tab`, or a click.
- Keep files in the folders each OS expects; updating moves older homes there.
- Run Krabb as a system service under its own account with `krabb service install --system`.
- Shape your Krabb's name, personality, and style by asking it, or with `krabb hatch`.
- Get short progress updates while long replies and tasks run, set with `updates`.
- Keep Krabb honest and careful with a built-in charter that personalization cannot remove.
- Ask Krabb why a capability is off and get the exact command that turns it on.
- Choose a security preset for each role, channel, or client, from restricted to unrestricted.
- Answer an approval with Always allow to stop Krabb asking for the same action.
- Let approved admin commands use sudo, with the sudoers rule offered by `krabb init`.
- Answer approvals and save rules from the CLI with `krabb approval`.
- Let Krabb read the GIFs, stickers, PDFs, and audio files you send in chat.
- Attach files and clipboard images in the TUI by pasting a path or pressing Ctrl+V.
- Queue several TUI messages while Krabb answers, like in a chat, and cancel any before it starts.
- Select and copy text with the mouse in the TUI, and click to move the cursor or approve.
- Render highlighted code, diffs, tables, task lists, and clickable links in the TUI.
- Let Krabb turn its own tools, shell, or approval on or off when you ask and approve.
- See what each approval does in plain words, with Krabb's reason, before you decide.
- Install official plugins from the plugin index without a source checkout.
- List and install any published plugin version with `krabb plugin versions`.
- Install pre-release plugins with `krabb plugin install --unstable`.
- Recover interrupted home upgrades and `krabb update` runs automatically.
- Update Krabb and every installed plugin with `krabb update`.
- Uninstall Krabb with one script, and purge every trace of it with `--purge`.
- Install any release with the installer attached to it, which installs that release.
- Preview plugin state migrations and block updates that cannot read saved state.
- Update busy plugins live without pausing other channels or conversations.
- Revoke a plugin's secrets and grants on uninstall.
- Guide setup prompts and test the connection after saving.
- Rerun a plugin's connection test with `krabb plugin check`.
- Choose which plugin serves memory, data, schedules, or speech with `krabb plugin use`.
- Use shared slash commands in every channel and client.
- Compact a conversation with `/compact` and answer again in chat channels with `/again`.
- Show context use in `/status` and let Krabb explain how it works.
- Let Krabb see its own conversation settings and name the one to change.
- Set up Krabb in one guided command with `krabb init`, or run only the steps you name.
- Choose your provider's model during `krabb init`.
- Ask Krabb to save files in the TUI right after `krabb init`, approving each change.
- Show each plugin's state and next step in `krabb status`.
- Approve or deny a saved task's pending action after restarts.
- Retry throttled or unavailable intelligence providers automatically.
- Answer conversations before queued background work on a shared model.
- Extend a saved task's inference allowance on request.
- Cap each saved task's cumulative token use.
- Recover accepted requests after client disconnection.
- Resume saved tasks at explicit or relative times without the scheduler.
- Run extended background operations through the optional runner plugin.
- Save new questions while another response runs.
- Control saved tasks in any language, or with `/task` commands when the model is busy.
- Answer simple requests directly and deliver complex background tasks automatically.
- Include quoted messages as context when replying across channels and terminal clients.
- Receive separate progress and fresh final answers with completion notifications.
- Update plugins through a graceful handover with declaration review and rollback.
- Handle oversized histories without repeated failure replies.
- Compact conversation history across intelligence providers before truncating it.
- Enable native web search for supported models.
- Configure Ollama thinking and context through setup.
- Change channel models live while preserving conversations.
- Allow daemon model requests to use the full five-minute turn budget.
- Clear saved plugin keys through interactive setup.
- Switch local and cloud Ollama hosts through interactive setup.
- Use vLLM, llama.cpp, LM Studio, and other local inference servers with the `local` plugin.
- Configure Slack conversations through interactive setup.
- Display rich text and code panels in terminal conversations.
- Control data visibility between integrations and isolate conversations with worktrees.
- Show typing on Discord, WhatsApp, Signal, and Slack threads, in human-like bursts where it can pause.
- Isolate Git test fixtures from inherited hook and worktree settings so pre-commit
  checks cannot overwrite the contributor's branch, index, or Git configuration.
- Preserve supported rich formatting in channels, including streamed edits and scheduled messages.
- Research user-supplied URLs with live Codex search and distinguish retrieval failures from missing pages.
- Give agents file, Git, shell, browser, and desktop tools with access controls on every platform.
- Run desktop control on a private desktop the person never sees, on Linux, Windows, and macOS.
- Keep each role's data in its own chat and its shell within its files level, using Landlock, the macOS sandbox, or a Windows AppContainer.
- Connect agents and tools through ACP, A2A, AG-UI, and MCP.
- Let other agents reach named Krabb agents over A2A and MCP, each client with its own token and grants.
- Save memories and organize data across conversations.
- Run scheduled tasks once and deliver results independently to multiple chats.
- Send images to supported models and transcribe voice locally.
- Add loops for speeding up development and improving robustness.
- Make contribloop recover from stale verification, commit-hook failures, and invalid PR metadata until checks pass.
- Poll pending contribution CI every five minutes by default, configurable with `--ci-interval`.
- Infer concise, single-word contribution branch names from the changes.
- Set up plugins from environment variables with `setup --from-env`, without a terminal.
- Follow the stable, unstable, or edge channel, and see the commit Krabb was built from.
