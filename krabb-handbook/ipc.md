# Task IPC

The daemon methods authenticated local clients use to recover requests and control saved
tasks. [Commands](../krabb-docs/commands.md#request-recovery) covers the user-facing
behavior.

## Table Of Contents

- [Request Recovery](#request-recovery)
- [Deferred Task Resume](#deferred-task-resume)
- [Task Inference Grants](#task-inference-grants)

## Request Recovery

### Looking Up A Receipt

Call `task.receipt` with the conversation, the client, and the request's saved message ID:

```json
{"session": "tui-work", "client": "tui", "request": "saved-message-id"}
```

| Case | Response |
| --- | --- |
| A kept task | `found`, `task: {id, state}`, `provider`, and nullable `text`. Text appears only for a verified reporting or completed result. |
| Retention removed the task | `{"found": true, "expired": true, "task": {id, state}}`, with no text. Answering or queueing that request ID again is refused, so it never runs twice. |
| An unknown ID | `found: false`. |
| Conflicting legacy records | Need review. |

- Lookup bypasses occupied work slots and plugin-update locks.
- It uses the conversation's captured client identity and the kept task records, and is
  bounded by task retention.
- Older daemons without receipt lookup keep their existing behavior.

### Answering With A Stable ID

`session.answer` accepts the same stable ID as an optional `request`.

- A repeated accepted request returns its receipt or saved answer before provider discovery,
  with `done` true only when the saved answer is final.
- Without `request`, the host uses the conversation's saved last user message from that
  client as the identity. A client that resends after a lost reply gets the saved result,
  not a second execution.
- Repeated reserved message appends are idempotent while the saved message remains. Reusing
  its identity with different content is rejected.
- A turn that stops without an answer ends with `done: true`, an empty `text`, and
  `task: {id, state, reason}`, where `reason` is the notice the conversation stores, clipped to
  2,000 bytes. It is empty when the task saved none, and a repeated request
  returns no reason.
- Unknown IDs must match the latest saved user message before admission.
- Reusing an accepted identity with a different provider is rejected.

> [!IMPORTANT]
> Conversational task discovery and controls belong to the originating conversation.
> Context-sharing visibility grants never grant task-control rights.

### Temporary Conversations

One-shot TUI requests keep their temporary conversation while saved work, pending results,
or uncertain effects still need it, and print a reopen command.

- `session.cleanup` takes `id`. It returns `deleted: false` while the client conversation is
  needed, and otherwise removes the idle conversation and its private records.
- Ordinary deletion also rejects protected task state.
- If cleanup is unavailable or its result cannot be confirmed, the client reports that
  uncertainty and gives a command to check the conversation. It never claims deletion or
  retention.

## Deferred Task Resume

Call `task.defer` with `id` and a command:

```json
{"id": "task-3", "command": {"id": "defer-1", "revision": 7, "when": {"at": 1918022400, "timezone": "Europe/Rome"}}}
```

| Field | Value |
| --- | --- |
| `at` | Whole Unix seconds. |
| `timezone` | A valid named zone or UTC offset. |
| `revision` | The current task revision. |
| `command.id` | A stable ID, for retries. |

- The response holds a durable receipt and the current state. Repeating the request returns
  the kept receipt without rescheduling.
- `task.list` shows the active `resume` time.
- These host controls bypass occupied execution slots and plugin-update locks, and never call
  a model.
- Saved authority is checked again before execution, and uncertain effects need review
  instead of an automatic resume.

## Task Inference Grants

Inspect `task.list`, then grant a larger cumulative inference ceiling with `task.budget`:

```json
{
  "id": "task-123",
  "grant": {
    "id": "grant-123",
    "revision": 4,
    "sequence": 2,
    "limit_millis": 7200000
  }
}
```

- Use the task revision and sequence from the current listing, and a stable grant ID for
  retries.
- The amount is the new total ceiling.
- Grants keep confirmed use and unresolved exposure, fit the configured host ceiling, and
  leave the paused or blocked state unchanged.
- Receipts survive a restart, and duplicate requests return the kept receipt. Receipt history
  holds 32 grants.

### When A Grant Is Rejected

- The task changed.
- It has an active reservation.
- It has untracked historical usage.
- It is terminal.
- The request ID conflicts.

### Beyond The Host Ceiling

If the proposed total exceeds `inference.task_seconds`:

1. An administrator must first raise the host ceiling.
2. They restart the daemon, to load that policy. This alone does not raise the saved task's
   ceiling.
3. They resume the saved task separately, after reviewing the grant receipt.

> [!NOTE]
> This API uses local daemon administrative authority and bypasses occupied work slots. Model
> task tools cannot call it. A conversational grant UI and usage reconciliation are still
> planned.
