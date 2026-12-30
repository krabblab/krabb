# TUI

The TUI is a terminal client for daemon-managed conversations, sessions, tools,
and approvals. Install it with:

```sh
curl -fsSL https://krabb.sh/install.sh | sh -s -- tui
```

## Table Of Contents

- [Start And Chat](#start-and-chat)
- [Tabs](#tabs)
- [Commands](#commands)
- [Tools And Safety](#tools-and-safety)
- [Search](#search)
- [Setup And Settings](#setup-and-settings)
- [Preferences And History](#preferences-and-history)

## Start And Chat

Start the daemon with `krabb service start` or run `krabb-daemon` in the
foreground. Then open the client:

```sh
krabb tui
krabb tui --once "prompt"
```

`--once` prints one reply without opening the full-screen UI. It uses and
deletes an idle temporary session unless you pass `--session <id>`. Saved work
or pending results retain it. Unconfirmed cleanup is reported with a reopen command. Nobody
can approve a tool action during `--once`, so it denies each one at once and its reply says
to approve actions in the interactive `krabb tui`. Interactive sessions resume the last
session or start `default`.

Ask the model in any language to pause, resume, cancel, delay, or extend a saved
task. While inference is busy, use exact commands: `/task` lists tasks, and
`/task pause <id>`, `/task resume <id>`, `/task cancel <id>`, `/task approve <id>`,
or `/task deny <id>` controls one. Use
`/task defer <id> 2030-11-12T09:00 Europe/Rome` to save a one-off resume time
without the scheduler. Use the conversation where the task began. Existing
visibility can share context without allowing another conversation to control
that task.
After a lost daemon response, the TUI looks up the saved request instead of
generating it again. Reopening a conversation checks up to eight recent TUI user
messages for the latest accepted request, skipping control-only messages. Other
retained tasks remain available through `/task`.

Press Enter to send, Ctrl+O to add a line, and Escape or Ctrl+C to quit.
Typing and pasting work while Krabb answers, and Enter then queues the message in
the session's queue, as a chat channel would; queued messages appear above the input
with their positions and start in order. A full queue says so and keeps the text in
the input. Every TUI window on a session shows the same queue, and any open window
starts the next message once the session is free. Quitting during a turn leaves it running;
reopening the session shows its reply and the remaining queue once. Queued
messages wait while no TUI window is open on the session, and the next window to
open starts them. `/approvals` lists every waiting approval with who asked for it,
and each can be approved or denied on its own, in any order.
While Krabb is busy, Escape interrupts the turn or does nothing, so use Ctrl+C to quit.
Shift+Enter and Alt+Enter also add a line where the terminal reports them, so
Ctrl+O is the key that works everywhere. Use Up/Down for input history,
Page Up/Page Down or the mouse wheel to scroll. Typed text, including
capitals, shifted symbols, and Option or AltGr characters, arrives as the
keyboard layout produces it.

Drag with the mouse to select text in the conversation or the prompt, and release to
copy it. Double-click selects a word, triple-click a whole message, and Escape clears the
selection. Copied text keeps the reply's own line breaks and leaves out names, rails,
times, and the breaks the window added. The TUI copies through the terminal's OSC 52
sequence, which also works over SSH, and through the system clipboard where one is
available. A notice at the top right of the prompt says how many characters it copied, or
why it could not and what to do instead. Hold Shift while dragging to use the terminal's
own selection. A terminal that ignores OSC 52 can show the notice without copying; use
Shift there.

Click in the prompt to move the cursor there. Typing or Backspace replaces text selected
in the prompt. Click Approve or Deny in an approval prompt to answer it exactly as the
typed `/approve` or `/deny` command would. A click runs an action only when the button is
pressed and released on it without dragging, so scrolling and selecting never run one.

When the TUI closes for any reason other than quitting, such as lost terminal
input or an error, it prints why and how to open it again.
When the daemon restarts, for example after `krabb config set`, the TUI reconnects
on its own for about half a minute and clears approval prompts the restart dropped.
If it cannot reconnect, it says so once and asks you to reopen it with `krabb tui`.
Replies the daemon cannot save while it restarts or another turn runs are saved once the
session is free, after anything other channels or clients added meanwhile, which is
never overwritten; the status says how many messages arrived from elsewhere. A reply whose
identity another message already holds is saved as a new message, and the status says so
if a reply still cannot be saved after about half a minute.
A new message tries those saves first and waits until they succeed, so the
conversation keeps its order.
Approval prompts close when you answer them or when the daemon expires them, after five
minutes or `limits.approval_minutes`.
Notices Krabb writes itself, such as retries, failures, and approval results, appear
as System rather than as your Krabb.
While a long reply or task runs, short updates appear above the answer. Krabb's own
updates stay in the conversation. A host line such as "Still working: 4 pages read"
shows as System, gives way to the next one, and leaves when the reply is complete.
The reply stays one message under Krabb's name whatever arrives while it streams.
Set `progress = "frequent"` or `"off"` under `[clients.tui]` to change how often
updates appear.

Attach images, PDFs, text or code files, and audio with `/attach <path>` or by
pasting or dragging their absolute paths into the prompt, or attach a clipboard
image with Ctrl+V, or Alt+V on Windows, whose terminals keep Ctrl+V for text.
Each attachment appears in the message as a placeholder such as `[Image #1]`,
numbered within the session; Backspace after it removes it with its attachment.
Send them once Krabb's current turn ends. See
[Media](../../../krabb-docs/media.md) for what Krabb reads.

Assistant replies display bold, italic, strikethrough, headings, and inline code
with terminal text styles. Code blocks appear in language-labeled panels, and a
built-in highlighter colors keywords, strings, comments, and numbers in Rust, Python,
JavaScript, TypeScript, shell, JSON, TOML, YAML, Go, and diffs. Other languages stay
plain. Unified diffs show added lines in green and removed lines in red, even without
a `diff` label.
Tables keep their columns aligned inside borders and wrap long cells to fit the window.
Nested bullet and numbered lists keep hanging indents, and task lists show `[✓]` or
`[ ]`. Links show their label and site, such as `ANSA (ansa.it)`, or their whole
address when it has no plain web host; terminals that support OSC 8 open the whole
address on click, usually with Ctrl or Cmd held, and copying a selection keeps it.
Colors come from the terminal's own palette plus the Krabb Coral accent, so they read
on light and dark themes. With `NO_COLOR` set, bold, italic, and underline still mark
keywords, comments, and links.
Formatting stays readable while replies stream and when revisiting saved sessions: a
link or table appears whole once it is complete instead of as half-typed markup, and a
plan the model also sent as a progress update shows once. When a reply ends, its
updates and text read as the saved session holds them, so reopening it does not
rearrange them.
Krabb wraps each message once and re-wraps only the one that changes, so long
conversations and fast streaming stay smooth. Input and system command output remain
literal.

## Tabs

Open up to ten sessions as tabs in one TUI. Ctrl+T opens a tab with a new session,
Ctrl+W closes the current one, Ctrl+PageUp and Ctrl+PageDown move between them, and
Alt+0 to Alt+9 jump to one. `/tab new [session]`, `/tab close [n]`, `/tab next`,
`/tab prev`, `/tab <n>`, and `/tab <name>` do the same, and clicking a tab in the bar
switches to it while its `×` closes it.

The bar appears once a second tab opens and marks each one: `…` while it works, `●`
for a reply that arrived while it was hidden, and `!` for an approval waiting there. A
tab keeps its own input, draft, scroll position, and attachments. Tabs in the
background keep receiving replies and approvals, and an approval there shows a notice
in the tab you are looking at. Closing a tab never cancels its session's work, and the
open tabs come back the next time the TUI starts.

## Commands

Use `/help` for commands available in the current session. Common commands:

- `/status` shows the same status as `krabb status`, and `/plugin` lists plugins
  as `krabb plugin list` does.
- `/approval`, `/approvals`, `/approve <id>`, and `/deny <id>` manage pending
  approvals, including while a turn waits for one. `/approvals` names who asked
  and what each one does, and approvals can be decided one by one in any order.
- `/queue` lists queued messages, and `/unqueue <position>` cancels one before it
  starts.
- `/session`, `/new`, `/model`, and `/workspace` manage conversation context.
- `/deliveries`, `/retry`, and `/drop` inspect delivery state.
- `/schedule`, `/memory`, and `/data` are available when their plugins are
  installed. Use `/data value` for simple session values; `/store` remains a
  compatibility alias.
- `/compact` summarizes older turns; `/clear` clears an idle session.

The TUI stores its command exchanges and completed model turns in the shared
session history. See [Commands](../../../krabb-docs/commands.md) for CLI
operations and plugin guides for detailed schedule and memory behavior.

## Tools And Safety

The TUI is the owner. What each role may do in channels, and how far tools reach, is in
[Access](../../../krabb-docs/access.md).

Live approvals open with what Krabb is about to do, then show the exact action with `│` before
each of its lines, and then what the action does. `/approvals` lists the same parts:

```text
Approval needed.
I'll remove the old build before rebuilding.

│ rm -rf build

Delete files and folders: build.

Approve: /approve 3f2a…
Deny: /deny 3f2a…
```

Large file writes show a marked preview in the live approval; `/approvals` shows all of
the text. The host rejects prompt-mode requests that exceed its review limits before
issuing a challenge.

TUI model tools are enabled by default, and `krabb init` installs the `tools` plugin with
the TUI. Turn them off in `config.toml`:

```toml
[clients.tui]
tools = false
```

The global approval mode still controls mutating tools. To enable direct shell
commands entered with `!`, also set `shell = true`; restart the daemon after
changing that setting. A typed `!` command is an explicit user action, while
shell commands requested by the model remain subject to approval policy.
Workspace tools stay confined to the active session workspace.

## Search

`/search <words>` lists past messages that contain every word, in any order and case, from this
client's conversations. Choose one with the arrow keys and Enter to open its conversation at
that message. `krabb session search <words>` searches every conversation from a shell.

## Setup And Settings

A new Krabb lists what is left to set up in an empty conversation: a provider, a channel, and
a first chat. Each step says how to complete it, and the list goes away once all
three are done. `/setup` shows it any time, and `/setup hide` keeps it out of empty
conversations.

`/settings` opens a menu to change the model, the provider, what Krabb may do without asking,
and each channel's owner, group chats, and model. Move with the arrow keys, choose with Enter,
and go back with Esc. Every choice runs a command you can also type, which `/settings help`
lists, so the menu is optional.

- The daemon checks each value before it saves it.
- A new model or provider applies at once. Access, owners, and group chats apply after a
  restart, and `/settings` says when one is waiting.
- Access that lets Krabb do more than the default asks you to confirm its risk first.
- Secrets show only as set or not set. Change them with `krabb plugin setup <channel>`.

## Preferences And History

Use `/history list`, `/history clear`, or `/history help` to manage input
history. `/compact` asks the selected model to summarize older turns; the TUI
also compacts automatically when saved conversation history reaches its limit.

Set `theme = false` under `[clients.tui]` to use the terminal's default colors.
Use `/statusline` to choose which details appear in the footer. Preferences are
saved under `KRABB_HOME/data/plugins/tui/` and apply to the next launch where
noted.


The TUI uses `--plugin` / `--model` first, then `KRABB_MODEL_PLUGIN` /
`KRABB_MODEL`, then `[clients.tui]` and global `provider` / `model` settings in
`config.toml`. With no configured selection it uses `codex` and `default`, resolved
by the intelligence plugin to its small model. Existing sessions retain their
model; `--model <id>` or `/model set <id>` changes it. Sessions saved as `unset`
can also generate using the provider default. See
[selection precedence](../../../krabb-docs/configuration.md#provider-and-model-precedence).

Use `/reply last <message>` to quote the last assistant answer, or
`/reply <message-id> <message>` for a specific message in the active session.
`krabb session show <id> --json` exposes message IDs. The selected text is sent as
bounded reference context alongside the new message. Replying to a system notice
requires its exact ID; `/reply last` skips system notices.
