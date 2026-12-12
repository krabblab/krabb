# Scheduler

The scheduler runs one-time and recurring agent tasks through the daemon.
Install the plugin with:

```sh
curl -fsSL https://krabb.sh/install.sh | sh -s -- scheduler
```

## Table Of Contents

- [Create Tasks](#create-tasks)
- [Execution And Safety](#execution-and-safety)
- [Timing And Recovery](#timing-and-recovery)
- [Inspect And Control Tasks](#inspect-and-control-tasks)
- [Storage And Migration](#storage-and-migration)

## Create Tasks

CLI tasks require a provider and model. Choose a delay, start time, interval,
or cron expression:

```sh
krabb schedule add --after 5m --provider codex --model <model> \
  "<instruction>"
krabb schedule add --at "2026-10-20 09:00" --timezone Europe/Rome \
  --provider codex --model <model> "<instruction>"
krabb schedule add --every 1d --provider codex --model <model> \
  "<instruction>"
krabb schedule add --cron '0 9 * * *' --timezone Europe/Rome \
  --provider codex --model <model> "<instruction>"
```

`--every` can be combined with `--after` or `--at` to set the first run.
Cron schedules require an IANA timezone. A single minute and hour, such as
`30 2 * * *`, runs once a day across clock changes: at the first of a repeated
time, and right after a skipped one; other cron schedules follow the wall clock.
Explicit `krabb schedule add` commands activate immediately. Model-generated
proposals follow the configured approval policy: `prompt` requires approval
before creating the task, `off` rejects it, and `auto` authorizes it. Approval
covers the instruction, timing, captured workspace and tool permissions, and
outbound message destination.

## Execution And Safety

The daemon runs up to four tasks concurrently. Each task uses the provider,
model, workspace, and tools captured at creation. It must explicitly confirm
completion in its final response; otherwise the run pauses for review.

- Shell is disabled by default. CLI tasks need `--shell` and the matching
  configuration. TUI and channel tasks capture their client or channel settings.
- A task can send a message only to a destination explicitly captured when it
  was created. Messages use the durable delivery queue.
- Scheduling authorizes only the task's captured capabilities. The daemon does
  not wait for an interactive approval while a task runs.
- Interrupted tasks and uncertain side effects pause for review. They are not
  replayed automatically.
- A run recalls the memory its conversation may reach, as a turn there would,
  and starts its provider when it is installed but not running.

## Timing And Recovery

- `--missed skip` drops runs missed while the daemon was offline. `coalesce`
  catches up once; `replay` runs up to five missed occurrences.
- `--retries 1..5` retries failures only when no mutating action may have run.
  Retries use exponential backoff.
- Recurring tasks pause after retry exhaustion by default. Set
  `--on-failure continue` to skip that occurrence and keep the schedule active.
- If an action may already have happened, the task pauses even when retries
  remain. Manual retries can repeat side effects.
- After a restart, the scheduler hands out no run until the daemon has recovered
  the runs it left in flight, so none runs twice or goes missing.
- Uninstalling the scheduler ends its runs in flight the next time the daemon
  starts. They are recorded as cancelled and no longer keep their conversation
  from being deleted.

The schedule list shows 20 tasks per page and includes each task's latest
outcome. Up to 1,000 tasks are retained; new tasks are rejected at the limit.

## Inspect And Control Tasks

Each due run is a background task: `/task list` shows it with its own ID,
`/task pause`, `/task resume`, and `/task cancel` act on it, and after a restart
it continues from its last checkpoint instead of starting over. Cancelling a run
pauses its schedule; resume the schedule to run it again. A run that needs
review, such as one whose provider is detached, pauses the schedule too.

Use `krabb schedule help` for command syntax. The CLI and TUI support listing,
history, run, retry, pause, resume, and remove operations. `run` starts a task
now without shifting a recurring task's next scheduled time. Removing a
running task requests cancellation; completed side effects cannot be undone.

Agent schedule tools list and manage the current conversation's tasks by default.
The `schedules` scope can authorize named source integrations or all configured
integrations. The host supplies typed caller access; model arguments cannot override
it. Listing is filtered before pagination. Tool and approval policy still apply.
Changing recipients requires authorization and cannot change the execution origin.
Tasks without a captured owner require local administration.

Update the scheduler with the host to enable scoped controls and multi-destination
results. Unsupported controls fail without an unrestricted fallback. Authenticated
operator CLI/TUI commands can administer all schedules.

Use repeated `--to channel:private|group:chat[:thread]` options to deliver a single
result to up to 16 destinations. `krabb schedule update ID --to ...` replaces the
list, and `--clear` removes it. The TUI supports the same options. Updates cannot
alter a running task or one whose report is pending. Existing single-destination
message-tool tasks keep their original behavior.

Pausing a running task lets its current run finish, then keeps the schedule
paused so no later occurrences start. The schedule list shows when this pause
is pending.

Full results and frozen recipient plans are stored under
`KRABB_HOME/data/schedules/runs/<job>/<run>/result.json`. Diagnostic JSONL history
under `KRABB_HOME/logs/schedules/` contains bounded excerpts, not full results, and
a schedule's file is removed after 30 days without a run. The daemon reports
results to the originating conversation. See
[Commands](../../krabb-docs/commands.md) for CLI usage.

## Storage And Migration

Task state is stored in `KRABB_HOME/data/schedules/schedules.json`. On upgrade,
tasks in the configured `KRABB_TIMER` file are imported once and activated.
Corrupt scheduler state prevents startup; the plugin preserves the file for
repair instead of discarding tasks.

Each run executes once; result publication atomically queues independent deliveries
and local TUI notices. Successful targets are not resent during recovery. Uncertain
delivery is reviewed through `krabb delivery`; delivery retry never reruns the agent.
Current origin access and capability policy are checked before every execution.
Worktree execution remains unavailable and fails closed. See
[Visibility And Worktrees](../../krabb-docs/sharing.md#schedules).
