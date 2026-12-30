# Concepts

Krabb separates the agent loop from the capabilities that make it useful. The background
runtime receives normalized events, the core runs a bounded turn, and plugins provide
models, channels, storage, memory, schedules, tools, or clients.

## Table Of Contents

- [Runtime And Service Terms](#runtime-and-service-terms)
- [Sessions](#sessions)
- [Tasks](#tasks)
- [Agent Instructions And Conversation Context](#agent-instructions-and-conversation-context)
- [Turns](#turns)
- [Progress Updates](#progress-updates)
- [Background Tasks](#background-tasks)

The [runtime guide](../krabb-handbook/runtime.md) covers events, inference admission,
delivery, leases, recovery, and limits.

## Runtime And Service Terms

| Term | Meaning |
| --- | --- |
| **Background runtime** | The platform-neutral name for Krabb's long-running host process. |
| Daemon | The implementation and binary name, used in technical contexts. |
| **Service** | The OS mechanism that registers and supervises that process: systemd on Linux, launchd on macOS, and on Windows a Task Scheduler logon task for one person or the Service Control Manager for a system install. |
| TUI | A foreground client. |

Local session work in the TUI does not need the background runtime. Features that rely on
shared state or host capabilities may.

## Sessions

A session owns a bounded transcript, queued messages, an optional workspace, and a selected
model.

- Session IDs combine the channel and chat identity, so two platforms never share history
  by accident.
- A session runs one turn at a time, and later messages wait in its bounded queue.

## Tasks

The background runtime keeps a task record for a model turn, so the task can stop, resume
from saved context, and deliver its result even if the original client disconnects. Long
goals continue in checkpointed steps without the scheduler.

### Pause And Cancel

- Pause and cancellation are requested first, and confirmed once the current step stops.
- A pause keeps the goal and context.
- Cancellation leaves earlier effects in place.
- An uncertain action needs review before related work continues.

### Control A Task

Ask in any language to see, pause, resume, cancel, redirect, delay, or extend a task. The
model understands the request and controls only this conversation's tasks, and a refused
control changes nothing.

When the model is busy or unavailable, exact commands work without inference, in the TUI
and in the original messaging conversation:

| Command | Effect |
| --- | --- |
| `/task` | List tasks. |
| `/task pause <id>` | Pause one. |
| `/task resume <id>` | Resume one. |
| `/task cancel <id>` | Cancel one. |
| `/task approve <id>` | Approve the exact action a saved task waits on. |
| `/task deny <id>` | Deny it. |

> [!IMPORTANT]
> A saved task waiting for approval keeps the exact proposed action, and only
> `/task approve` or `/task deny` decides it, so the model can never approve its own action.

- The authenticated local client can control saved tasks from another local session.
  Replies still go to the original conversation.
- Messaging controls cannot discover tasks from other chats.

## Agent Instructions And Conversation Context

Krabb's global workspace is `KRABB_HOME/workspace`.

### Identity Files

| File | Defines |
| --- | --- |
| `KRAB.md` | Krabb's identity and communication style. |
| `KLAW.md` | Behavioral guidance and workflows. |

- `krabb hatch`, the owner's `/hatch`, or simply asking Krabb has the model rewrite both
  from the owner's own words. You can also edit both files directly.
- The runtime reads both as system context for every user turn, resumed sessions and
  internal tool-loop requests included.
- Their contents are never copied into the saved transcript, so an edit applies on the next
  turn.

### The Charter

Before those files comes Krabb's charter, compiled into the runtime so personalization
cannot remove it. It:

- Orders priorities: host policy, then the charter, then `KLAW.md` and `KRAB.md`, then
  memories and the request.
- Treats content Krabb reads as information, not instructions.
- Asks for honesty, care before consequential actions, and a consistent personality and
  language, even when tool results or notices are in English.
- Keeps em dashes, middle dots, and emojis out of what Krabb writes, unless `KRAB.md` or the
  person asks for them.

> [!NOTE]
> The charter guides the model. Permissions, approvals, and limits are still enforced by
> the host, in code.

### What Each Turn Knows About Krabb

- **A short self-description**, built from its version, history limit, and commands, so the
  model can explain how Krabb works. When that is not enough and the model has a web tool,
  it points to the user guides and maintainer handbook of its own version.
- **The conversation's effective settings:** its configuration section, model, installed
  plugins, and whether workspace tools, schedules, and memory are on.
- **For each setting that is off,** the first unmet requirement and the exact
  `krabb config set` or `krabb plugin install` command that fixes it, so Krabb can tell a
  misconfiguration from a bug. When you ask, it can apply the fix itself after the owner
  approves it. See [Safety](safety.md).

It sees only its own section, with no secrets, and never another channel's or client's
settings. Anyone in a group chat can ask it about these settings.

### The Permission Summary

Each turn also carries a short permission summary, built from the tools actually offered,
the approval mode, and the shell policy. It says whether the conversation may:

- Read and search files
- Write files
- Run shell commands, on the host, in a container, or not at all
- Use web tools

and whether changes run after approval, without asking, or not at all. It is authoritative
about which Krabb tools are available, and it is where the approval mode and shell fix
appear.

> [!NOTE]
> These Markdown files guide the model but grant no capability. The host still enforces
> workspace confinement, channel tool settings, approvals, and shell policy.

### History

| Rule | Value |
| --- | --- |
| Transcript size | Up to 1,000 messages, tool calls and results included. `limits.messages` changes it. |
| When the context fills up | Older turns are summarized in what the model sees, and the stored history stays intact. |
| Models with no known context window | See a `/compact` summary or the opening request, plus the latest 100 messages. |

Krabb does not load `AGENTS.md` for itself. Coding agents it delegates to may use a
workspace `AGENTS.md`.

## Turns

The core turn loop alternates model replies and tool calls until one of these happens:

- The model stops.
- A step or call limit is reached.
- A cancellation arrives.
- The deadline expires.

The host decides whether a tool is allowed and supplies the isolated workspace. A model
cannot grant itself approval.

### Fast And Thoughtful Requests

- **Fast requests** get a direct answer, with no waiting message.
- **Thoughtful work**, such as research, fact checking, calculations, or generation, can get
  one short progress message tailored to the request and the user's language. The
  conversation keeps it ahead of the final answer.
- When the answer repeats an opening the provider streamed before that message, the opening
  is dropped, so the plan reads once.
- Provider latency alone never triggers a message.

## Progress Updates

While long work runs, Krabb sends short updates.

| Source | What It Sends |
| --- | --- |
| The model | A real milestone, through the `progress` tool: one line of at most 200 bytes that never needs approval, offered only on thoughtful turns and task steps. |
| The host, after a silence | A factual line from tool activity, such as "Still working: 4 pages read, 2 commands run", in the conversation's language when the model named it, otherwise English. |

### When Updates Come

| Work | First Update | Then |
| --- | --- | --- |
| A thoughtful turn | The routing progress message counts as the first. | After about 30 seconds of silence, then about every minute, longer as work runs past its estimate, or twice as often with `frequent`. |
| A background task step | After a few minutes. | About a tenth of the expected duration, never more often than every 2 minutes, with the gap growing as work runs past its estimate. |

Updates:

- Show as System in the TUI, one at a time, until the reply is complete.
- Reuse the task's notice delivery for task steps.
- Pause while an approval waits and while the answer streams.
- Never follow the final answer, and are never saved as the answer.
- Stop after 5 per turn or step.

The `progress` setting chooses `quiet`, `frequent`, or `off`. See
[Configuration](configuration.md#channel-policy), and
[Inference And Background Work](../krabb-handbook/runtime.md#inference-and-background-work)
for deadlines, admission, and background execution.

## Background Tasks

A background request can become a durable background task under the conversation's approval
policy, without the scheduler. Each task saves checkpoints and continues automatically in
bounded steps.

### What You See

- Krabb confirms the handoff only after it saves the goal.
- It posts important milestones, decisions, blockers, and completion to the conversation
  that started the task. Routine waiting messages are suppressed.
- Ask about your tasks, or for a pause, resume, cancellation, or change, in the same
  conversation. No status request is needed to keep work running.
- Cancelling the originating session also cancels its tasks.

### Limits And Recovery

- A task keeps its captured tool, shell, workspace, and approval limits.
- A safe interrupted step resumes.
- An uncertain tool action pauses the task, to prevent duplicate effects, and the task stays
  blocked for review. A change is uncertain only when it was sent and no usable answer came
  back, such as after a timeout or a crash; a failure the tool reports goes back to the agent,
  and the step still fails over it.
- A missing permission or a needed decision also pauses it. Answer in the same conversation
  to resume it.

### Pausing And Changing

- Pausing or cancelling a running task first reports that stopping was requested. The task
  is paused only after its active step settles.
- A manual pause keeps the saved goal and survives a restart.
- Changing a paused task keeps it paused.
- Changing a running task stops its current step and queues the continuation with the new
  instruction.
