# Runtime

How the background runtime admits events, runs turns, delivers replies, and recovers after a
crash. [Concepts](../krabb-docs/concepts.md) covers sessions, tasks, and agent instructions,
and [Safety](../krabb-docs/safety.md) covers defaults and confinement.

## Table Of Contents

- [Events](#events)
- [Inference And Background Work](#inference-and-background-work)
- [Delivery](#delivery)
- [Leases](#leases)
- [Recovery](#recovery)
- [Limits](#limits)

## Events

Channel plugins convert provider payloads into stable events before the host sees them.

| Field | Holds |
| --- | --- |
| ID | Used for deduplication. |
| Channel, chat, sender | Where the event came from. |
| Privacy scope | Who may see it. |
| Text, attachments | The content. |
| Topic, thread | Optional platform metadata. |

The host advances the channel cursor only after durable admission.

## Inference And Background Work

### Allowances

- Providers that advertise execution deadlines get an allowance estimated from bounded
  deployment and model observations, with conservative fallback priors.
- A healthy slow local model can exceed one minute without changing a request's semantic
  class.
- Context preparation and generation share the admitted deadline.
- Legacy providers keep one-minute fast and five-minute thoughtful allowances.
- The `[inference]` configuration bounds active request and queue allowances. Prediction is
  advisory admission policy.

### Saved Tasks

- Saved host tasks keep cumulative inference allowance accounts across retries and restarts,
  and `inference.task_seconds` optionally sets a ceiling.
- Task token limits are supported. Currency cost limits are not.

### Who Goes First

- Conversations take a provider's next free slot ahead of background and scheduled work.
- A waiting background request runs after at most three consecutive conversation turns.
- A busy single-slot provider still answers one request at a time.

### Background Tasks

- Negotiated inference uses the adaptive allowance. Legacy inference and ordinary tool calls
  keep their ten-minute background limit.
- Durable external operations can outlive a step.
- A task can span days, with no overall lifetime deadline.
- Waiting tasks do not call the intelligence provider until their next step is due.

| Mode | Runs With |
| --- | --- |
| Minimal | Ordinary agent turns, with no other executor. |
| Extended | Optional runner operations with durable handles. |

- Both modes use the same saved task state and automatic delivery.
- The runner handles specialized execution, and the scheduler supplies timed and recurring
  triggers.
- A missing runner keeps saved state and generic controls. Unsupported extended work needs an
  available capability before it can start.

## Delivery

1. Replies are saved with the transcript and placed in a durable outbox.
2. The host marks a send before dispatch.
3. Any non-success response is quarantined as uncertain, and operators decide whether a retry
   is safe.

- Channel acknowledgement is separate from reply generation.
- Deduplication keeps a provider retry from creating a second session message.

## Leases

An active turn holds a durable lease.

| Lease | After A Restart |
| --- | --- |
| Safe | Can be restored. |
| May have reached a mutating tool | Recorded as interrupted, never replayed. |
| Cancelled | Cleared, and the cancelled message is not retried. |

The cancel command reports success only after the active turn has stopped and acknowledged
the request.

## Recovery

- Accepted events, leases, transcripts, and outbox entries are durable.
- A crash can retry only a lease proven safe. A mutating phase is never replayed.
- A cancelled turn is discarded.
- Ambiguous deliveries are not retried automatically, and an explicit delivery retry does not
  rerun model or tool work.

### Process Cleanup

| Platform | How Commands Are Cleaned Up |
| --- | --- |
| Unix | Plugins run in private process sessions. Host cancellation and restart cleanup end shell commands in those sessions, even when they use separate process groups. |
| Linux | Host shells inherit a syscall filter that rejects `setsid` and `setpgid`, so descendants cannot detach from cleanup. |
| macOS, other non-Linux Unix | Host shells start in their own process group without that filter. A descendant that starts its own session or process group survives cancellation, and setuid programs keep their privileges. The container sandbox is the stronger choice there. |
| Windows | Tool commands start suspended and enter a kill-on-close Job Object before running. Completion, failure, cancellation, and plugin termination stop their descendants, background commands whose parent already exited included. |

## Limits

Protocol frames, model context, session history, queues, archive extraction, search work,
plugin metadata, provider bodies, and saved values are all bounded. When a limit is reached,
Krabb reports an error or dead-letters the item, rather than silently using more resources.
