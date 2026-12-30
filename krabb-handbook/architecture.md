# Architecture

Krabb's process boundaries, runtime, and plugin protocol.

## Table Of Contents

- [Architecture Style](#architecture-style)
- [Plugin Onboarding And Credentials](#plugin-onboarding-and-credentials)
- [Clients And Status](#clients-and-status)
- [Model Admission](#model-admission)
- [Tasks And Background Work](#tasks-and-background-work)
- [Plugin Lifecycle](#plugin-lifecycle)
- [Windows Service](#windows-service)
- [Plugin Boundaries](#plugin-boundaries)
- [Turn Flow](#turn-flow)
- [Persistence](#persistence)
- [Protocol](#protocol)
- [Extension Rules](#extension-rules)
- [Security](#security)
- [Channel Supervisor](#channel-supervisor)
- [Test Organization](#test-organization)
- [Schedule Results And Storage Ownership](#schedule-results-and-storage-ownership)
- [Reply Context](#reply-context)

## Architecture Style

Krabb uses a layered, hexagonal host and plugin architecture, with a microkernel-style core,
isolated JSON-RPC plugins, and a client and daemon runtime.

- The Core defines provider-neutral contracts.
- The Runtime provides host adapters and lifecycle management.
- Plugins provide optional capabilities, out of process.

This applies dependency inversion: the Runtime depends on Core, while Core stays independent of
the Runtime and external providers.

| Layer | Role |
| --- | --- |
| `krabb` | The user-facing CLI. It handles local commands, and uses authenticated local JSON-RPC IPC when a command needs the daemon. The TUI needs the same daemon runtime for turns and session state. |
| `krabb-daemon` | The long-running service entrypoint. It starts the runtime and keeps the agent, state, bridges, and plugin processes alive. |
| `krabb-runtime` | The host layer shared by the CLI, the daemon, and the TUI's daemon-mediated turns. It owns configuration, persistence, lifecycle, installation and updates, session orchestration, channel bridges, and local IPC. |
| `krabb-core` | The provider-neutral agent foundation. It owns normalized messages, the turn loop, policy, routing, protocol types, and plugin process contracts, and does not depend on the runtime. |
| `krabb-plugins/` | Optional capabilities, as separate processes that talk to the runtime through bounded JSON-RPC 2.0 messages. |
| `krabb-libs/` | Shared libraries for dates, logging, files, the keyring, proofs of origin, and process management. Consumers link only the ones they need. They are not plugin processes or agent capabilities. |

```mermaid
flowchart TB
    cli[CLI] <-->|"Authenticated IPC"| daemon[Daemon]
    tui[TUI Client] <-->|"Authenticated IPC"| daemon
    cli -. "In-Process API" .-> runtime[Runtime]
    daemon -. "In-Process API" .-> runtime
    runtime <-->|"Core API"| core[Core]
    runtime <-->|"Plugin JSON-RPC"| plugins[Process Plugins]
    runtime -. "Shared Crates" .-> libs[Shared Libraries]
    plugins -. "Shared Crates" .-> libs
```

### Process Boundaries

- Runtime and shared-library calls stay in-process. Runtime-to-plugin JSON-RPC and
  client-to-daemon IPC cross process boundaries.
- The `krabb-libs/` crates are compiled into their consumers, so plugins depend only on the
  libraries they use.
- Plugins do not connect to Core at runtime. They implement its contracts and communicate
  through Runtime.
- The CLI and TUI use authenticated IPC when they need daemon state or turns.

### Plugin Folders

- Intelligence providers live under `intelligence/`, channels under `channels/`, and clients
  such as the TUI under `clients/`.
- These folders change no plugin IDs, capabilities, configuration, or protocol contracts.
- Local discovery still accepts the former `messaging/` and top-level TUI layouts. Saved local
  sources using those paths resolve to the new locations when the old folders are absent.

### Without Plugins

The core is useful without plugins: `version`, `init`, `doctor`, `status`, and plugin
management still work.

- A model plugin handles `generate` with a normalized `ModelRequest`, and returns a
  `ModelReply`.
- The host is responsible for policy, session ownership, approvals, timeouts, and durable
  state. Model events cannot grant their own approval.
- Plugins never call one another directly, and may register bounded CLI commands through
  JSON-RPC.
- Store, memory, scheduler, MCP, speech, browser, isolated desktop, and client plugins are
  explicit extension seams. Only model, channel, and tool routing is enabled in the initial
  daemon flow.

## Plugin Onboarding And Credentials

Plugin onboarding is host-owned.

- `krabb plugin setup <id>` and the `krabb <id> setup` shortcuts read the installed secret and
  setting declarations, without launching the plugin.
- Optional `[[settings]]` manifest entries carry environment variable names and public
  defaults, and are pinned in the plugin lock beside secrets. Older manifests and locks
  default to no settings.
- The host saves secrets and configured settings atomically, in the same encrypted store, then
  asks for authenticated `plugin.setup` IPC with only the ID and credential path.
- The daemon checks its credential source before invoking the existing loader.
- More channels and providers can activate without replacing the defaults.
- An older daemon rejects the new method, which leaves activation pending.
- Provider account flows such as Codex login stay plugin commands. The plugin protocol and the
  capability-free core are unchanged.

### Encryption

| Part | Behavior |
| --- | --- |
| Cipher | AES-256-GCM, with a CSPRNG-generated 256-bit key and a fresh 96-bit nonce per write. |
| Envelopes | Versioned. They authenticate their format, key backend, and key identifier. Existing envelopes pin their key backend. |
| Key | In the OS keyring when available. The fallback key file has restricted permissions and its own path. |

- Environment values override storage. Nonempty environment values override stored settings,
  and manifest defaults fill missing settings.
- Decryption errors prevent the plugin launch, rather than becoming a missing process
  environment.
- The core JSON-RPC protocol is unchanged.

### Idle Channel Recovery

- Idle channel recovery releases the lifecycle guard during retry backoff, and reacquires it
  for each restart attempt.
- The attempt checks that the plugin is still the current registry instance before restarting
  it.
- Repeated startup failures therefore leave room for uninstall, detach, and replacement.
  Active conversation turns still settle before destructive lifecycle operations.

## Clients And Status

### Status

- Status queries the authenticated `plugin.active` inventory to report the daemon's loaded
  intelligence and channels, without rechecking their credentials in the CLI's environment.
- Without a daemon, status falls back to local configuration readiness.
- The JSON capability fields are `intelligence` and `channels`.
- The daemon renders the same status for the TUI's `/status` through the `status.report` IPC
  method, so channel and credential readiness there reflect the daemon's environment.

### The TUI

The TUI is a terminal client, not a second agent runtime.

- `settings.read` reports the saved provider, model, access, and channels, what they may change
  to, and the setup steps left. `settings.write` checks and saves one of them. A secret is
  reported only as set or not set, and neither method accepts one.
- It submits turns over authenticated local IPC. The daemon selects the model plugin, applies
  tool and approval policy, runs tools, and saves every interaction.
- Terminal rendering, the typewriter reveal, and scroll state stay inside the TUI plugin.
- TUI tool use is on by default, off with `[clients.tui] tools = false`, and subject to the
  global approval mode, which defaults to `prompt`.

### Session Storage

Session data lives under `KRABB_HOME/data/sessions/`:

| Path | Holds |
| --- | --- |
| `index.json` | The global catalog. |
| `records/` | Opaque-keyed session records. |
| `state/clients/` | Runtime client state. |
| `state/deliveries/` | The delivery index and records. |

An existing root `sessions.json` and offline TUI session data are imported on the first daemon
start. The daemon's copy wins on ID collisions, and source files are kept.

### Live Selection Changes

- Global and channel provider and model changes use authenticated `config.selection.reload`
  IPC after saving validated configuration.
- The daemon snapshots only the selection policy. Channel workers resolve it at each new
  event, without restarting the worker or interrupting a turn.
- Channel-created sessions follow configuration unless their model is explicitly pinned.
- Legacy sessions without pin metadata inherit channel configuration. Local sessions and
  scheduled selections keep their existing behavior.

## Model Admission

Model admission separates bounded queue wait from active generation.

- For providers that advertise deadline support, a deterministic policy uses deployment and
  model timing observations, with conservative priors.
- The host holds the provider slot across metadata lookup, prediction, context preparation,
  and dispatch. Queue waiting does not reset the caller deadline.
- Summary calls and final generation get the remaining admitted allowance.
- Ollama applies it to HTTP and stream timers, and a provider restart invalidates cached
  execution metadata.
- Legacy providers keep one-, five-, and ten-minute class allowances.
- Tasks have no overall lifetime limit.

### Timing Observations

- A bounded, reconstructible cache, independent of task state and authority.
- They hold phase measurements and token counts, not prompts.
- A bounded trace records completed, failed, timed-out, cancelled, interrupted, and handed-off
  attempts.
- Dropped futures keep censored observations with unknown usage. Rejected admission has no
  execution observation.
- Recent failures lower estimator confidence, without granting resources.

### Inference Accounting

Durable inference allowance accounting is stored separately, in the task catalog.

- Each admitted call reserves before dispatch, settles confirmed occupied time after
  completion, and keeps uncertain exposure after an interruption.
- Task ceilings stay binding across retries and restarts.
- Owned tool and approval waiting has its own meter boundary, and waiting never becomes
  confirmed active inference usage.
- Authenticated local IPC grants can raise a settled tracked ceiling within host policy, with
  task revision checks, account sequence checks, and durable receipts.
- Pending accounts are protected from retention.
- Ordinary model task tools cannot grant resources.

> [!NOTE]
> Token and currency charges, a conversational grant UI, reconciliation, other request
> routes, renewal, typed adapter failure phases, and fairness are still planned.

### Execution Envelopes

- Clients that opt into execution metadata get a finite request envelope.
- The TUI honors it without rendering the metadata or renewing it on progress.
- Older clients keep their existing wire behavior, and newer clients keep their fallback when
  an older daemon sends no envelope.

## Tasks And Background Work

### Asynchronous Operations

- Optional asynchronous operations save their intent and a backend handle, then release
  inference.
- The worker inspects that handle with bounded calls and backoff, with no operation lifetime
  deadline.
- It collects a terminal receipt once, before admitting more productive work.
- Pause and cancellation keep their requested state until existing external work settles.
- Lost start receipts block replay, for review.

### Foreground And Background

Foreground and background execution share host task records.

- Foreground admission saves a private context journal, and a saved result can be delivered
  after a lost client connection without running inference again.
- The host does not parse natural language. The model interprets task requests in any
  language and calls a `task_<action>` tool, such as `task_pause`. The host enforces
  conversation scope, approval policy, revisions, and allowance limits.

### Exact Task Commands

Exact `/task` commands are the language-neutral fallback.

- Authenticated `task.message` and channel intake apply them outside ordinary work admission,
  so they work while the model is busy or unavailable.
- Commands keep the active conversation lease, and are left out of model context.
- Channel intake continues during model execution, queues later questions durably, and sends
  command receipts through the outbox. Channel latency still depends on the adapter's polling
  and delivery.
- Channel cancellation keeps the answer future alive through provider cleanup and task
  settlement, before later queued work can run.

### Queued Client Questions

- Authenticated `session.enqueue` admits client questions independently of occupied work
  slots.
- The request, task identity, and private context commit together, and request IDs
  deduplicate repeated submissions.
- The worker serializes foreground requests from the same conversation, and includes the
  preceding completed answer when preparing queued context.
- Client interruption can target the current turn without cancelling queued questions.

### Background Modes

Background execution has two capability modes, with the same durability guarantees.

| Mode | Runs |
| --- | --- |
| Minimal | Ordinary bounded, checkpointed agent turns in the host. |
| Extended | Through the optional [runner plugin](../krabb-plugins/runner/README.md). |

- The host owns one generic registry, durable identity and checkpoints, permissions, resource
  accounting, control receipts, recovery coordination, and pending delivery.
- The runner owns the extended execution machinery, and negotiates start, inspection and
  events, supported interruption, answers to waiting work, and collection capabilities.
- Core holds only normalized contracts.
- `operation.input` needs no declaration flag: an older runner answers `-32601`, and the host
  takes the answer from its store before sending it, so an interrupted send is never repeated.
- Scheduler triggers are independent of either mode.

#### The Runner

- New extended tools are advertised only for the runner and its negotiated operations.
- The first runner operation delegates to a durable external A2A backend, using the existing
  transport library.
- Saved legacy adapter handles still reconcile through the same host path.
- Without the runner, generic task controls stay available, and pause and cancel record their
  intent until an effective interruption is confirmed.
- Unsupported extended work is never downgraded into repeated synchronous attempts.

### Background Handoff

Substantial multi-stage autonomous work can use `background` mode before performing side
effects.

1. The host applies the conversation's approval policy.
2. It saves the goal in its session catalog.
3. Only then does it acknowledge the handoff.

- This worker is independent of the scheduler plugin, which keeps owning time-based triggers.
- Up to two background steps run concurrently, and share workspace coordination with scheduled
  work.
- Checkpoints record completed work, the next action, and optional meaningful updates. They can
  yield at once, or wait up to a day before the next step.
- Completion needs a checkpoint confirming the entire goal.
- Task status, checkpoints, and pending notices survive a restart. Tool receipts and checkpoint
  transitions share an atomic snapshot.

#### Limits Of A Step

A step ends at its tool rounds (`limits.steps`), its 16 tool calls, or its tokens
(`limits.turn_tokens`, or else twice the window of the model).

- Before each call but the first, the host checks that the call and a checkpoint after it still
  fit. If not, it offers only `task_checkpoint` and asks for one.
- The message that begins a step says what the step may use, and the host tells the model when half
  and three quarters of it are used.
- Results over 4,096 characters are cut to their first 1,024 once two newer replies exist and the
  cut saves at least 24,576 characters. Doing it rarely keeps the provider's prompt cache useful.
  The journal keeps the full results, and `task_read` returns them by name.
- Without a usable checkpoint the task still goes on. The next step gets a note of the work that
  the journal holds since the last checkpoint: each call on a short line with its outcome,
  approvals and denials included, and details of the newest, within 28 KiB. It says so when older
  calls had to be left out. A step after a crash or a retry gets the same note.
- A step goes on only when each of its actions has a saved answer. Results of tools that a provider
  runs inside its own call are not saved, so a change made there still pauses the task for review.
- Two steps in a row that end at a limit with no result that is new since the last checkpoint stop
  the task, with the reason. So do five in a row without a checkpoint, whatever they found.
- `inference.task_tokens` and `inference.day_tokens` also count the checkpoints.

#### Retries

- Typed transient failures retry with saved backoff, honoring bounded provider retry guidance.
- Every HTTP intelligence adapter classifies a rejected status and `Retry-After` through the
  shared `krabb-http` library before reading the body, so throttling and outages retry, while
  authentication, quota, and invalid requests block.
- Three consecutive failures block for review, and productive checkpoints reset the streak.
- Retry waits and cumulative inference charges survive pause, resume, and restart.
- Unknown, permanent, and uncertain failures never authorize automatic retry.
- Interruptions after a possible mutation pause, instead of replaying the action.

#### The Turn Queue

- Each provider admits model and compaction calls through one turn queue.
- Interactive requests lead. Background and scheduled requests get the next turn after three
  consecutive interactive admissions while they wait.
- Expired waiters leave the queue.

### Identities And Task IPC

- Client and channel identities use the normalized `Principal` type.
- Local client notifications append to their session. Channel notifications also use the
  durable outbox.
- Built-in client IDs are shared constants, and other client identities use the same typed
  path. Older routing fields stay readable for compatibility.
- Authenticated local IPC exposes `task.list`, `task.control`, and `task.defer`. Commands
  carry a stable command ID and an expected revision.
- This path has its own admission capacity, and bypasses inference and plugin update locks.
- Local daemon authority can inspect or control saved tasks. Channel tools stay restricted to
  the originating conversation.
- The session answer and command APIs accept an explicit configured `client` identity,
  defaulting to TUI for older clients, and a command uses that client's shell setting.

#### Receipts And Leases

- `task.receipt` finds an admitted client request by conversation and stable user-message ID,
  without inference, even when the provider is unavailable.
- Foreground and queued admission share identity checks, and conflicting kept identities need
  review.
- The TUI uses this path after a lost response, and when reopening saved active work.
- Foreground connection guards release their owned session lease on abandonment, and before
  writing the final response. Standalone compaction keeps the client's explicit lease.
- IPC response and progress writes have their own ten-second delivery limit, so a stalled
  reader cannot hold them open indefinitely or renew inference time.
- `session.cleanup` keeps client conversations that protected tasks still need.

> [!IMPORTANT]
> Conversational task discovery and controls stay bound to their originating chat. Existing
> visibility and context sharing do not grant task-control rights. Richer conversational
> intent handling is still planned.

#### Deferred Resume

- One-off resume times belong to the task catalog, independently of recurring scheduler
  triggers.
- The host keeps an absolute instant and timezone, pauses through the same stop fence, and
  releases due work only after an effective pause.
- Startup catches up once, without replaying missed intervals or resetting the task's budget.
- Manual controls can override the timer, and execution checks the captured authority again
  before resuming.
- The destination is fixed to the origin.

#### Progress And Replies

- Optional progress is deduplicated and limited to one update per minute. Completion and
  blockers bypass that limit.
- Pending notifications are published atomically with their transcript and delivery records.
- Progress has its own durable delivery record, so a failed progress send cannot block the
  final answer.
- Where supported, typing comes in bursts with irregular pauses until the turn ends. A channel
  whose indicator cannot pause briefly, such as WhatsApp, keeps it steady instead.
- Final answers use fresh messages and adapter chunking, keeping completion notifications.
- Terminal clients keep streamed text, and separate contextual progress from the final answer.
- Provider-independent research guidance requires checking the exact supplied URL and
  reporting actual tool results.

### Remote Schedule Controls

- Remote schedule controls carry a host-supplied conversation identity through the
  scheduler's `control` RPC, with typed source and conversation access and worktree
  exclusions.
- The scheduler filters lists before pagination, and authorizes mutations against the
  captured origin while holding the mutation lock.
- Local CLI and TUI administration uses the existing methods over authenticated IPC.
- Unsupported scoped controls fail closed, without retrying an unscoped request.

## Plugin Lifecycle

The runtime keeps a live registry of verified plugin processes.

| Command | Lifecycle |
| --- | --- |
| `plugin install`, `plugin link` | Ask for authenticated IPC activation after committing the plugin. |
| `plugin uninstall` | Reserves the daemon lifecycle, waits for active channel, TUI, and scheduled work to settle, then guards state, unloads the plugin, and removes its files while holding the reservation. |
| `plugin update` | Sends an authenticated `plugin.update` request bound to the confirmed snapshot and its content hash. |
| `plugin detach` | Uses authenticated `plugin.detach` with the same exclusive lifecycle reservation, keeping installation and durable state. |
| `plugin attach` | Loads an inactive plugin, and keeps an already active instance. |
| `delivery.drop` | Also reserves the lifecycle before changing the queue, so a concurrent send settles first. |

### Uninstall

- New dependent work waits until removal or restoration finishes.
- Cancellation, approval replies, and reservation-checked approval history writes stay
  available.
- Offline purge, guard checks, and removal hold the daemon lock throughout.

### Activation

- The bridge wakes when a channel or model is added, so a daemon need not restart to
  discover it.
- Selected model plugins load when installed, and their own request handling reports missing
  authentication.
- Channels still load only when their credentials are ready.

### Live Updates

1. The daemon stages and starts one candidate while the old process serves.
2. It reserves the lifecycle at a turn boundary.
3. It commits files and metadata, with rollback.
4. It atomically replaces the live registry entry, then retires the old process.

- New turns wait during the handover, and no active turn is cancelled or replayed.
- Inactive plugins stay inactive.
- Private, leased executable images keep running and restarted processes independent of
  mutable installed paths, on Windows too.
- A preparation failure leaves the old process serving, and a commit failure restores the old
  installation. The daemon stays running.

### Detach And Drop

- The channel supervisor stops workers whose plugins leave the registry, and scheduled tasks
  respect explicit provider detachment.
- Bulk drops optionally match an exact channel ID, and save the batch in one store change with
  rollback on save failure.
- Dropped history is terminal, and is left out of uninstall's pending-delivery guard.

## Windows Service

- The daemon's service entrypoint connects to SCM through the shared process library.
- The runtime reports readiness after plugin startup and IPC publication, keeps reporting
  progress while starting or stopping, and routes SCM stop and shutdown controls through the
  same stop signal and cleanup as foreground IPC.
- Service environment snapshots pin the installing user's Codex profile, and Windows includes
  that path when migrating private state access to `NT SERVICE\Krabb`.
- Forced reinstalls stop the previous service before migration, and rollback keeps the
  unprivileged identity.
- Forced configuration changes use the same shutdown-aware restart as `service restart`.

### Access Grants

Windows services use the dedicated virtual account, with only the required directory traversal
privilege.

| Path | Grant |
| --- | --- |
| Configured external workspace and media folders, memory and SQLite parent folders | Additive, inheritable modify grants that keep existing user permissions. |
| Missing persistence folders | Created. |
| Existing records, locks, and database sidecars | The same access. |
| Existing external memory files and their writer locks | Private ACLs granting the service full access, so memory privacy checks can update their DACLs. Parent permissions stay additive. |
| Configured Playwright packages (sibling dependencies included), Chromium folders, and explicit Node.js executable paths | Additive read and execute grants. |

## Plugin Boundaries

### ACP

- ACP host tool approvals normalize the workspace before showing complete arguments.
- Requests over the approval display limits are rejected before confirmation. Only reviewed
  arguments and the host approval flag reach the tools plugin.
- ACP permission requests use the additive `host/approve` method without a protocol bump. The
  host shows a printable, bounded question, and a plugin on an older host treats its `-32601`
  answer as a denial.
- ACP response reads use the shared bounded JSONL decoder, rejecting oversized frames without
  waiting for a newline or EOF.

### Remote Clients

- Remote clients are configured clients with a token hash and a list of named agents.
- The daemon authenticates each `remote.*` IPC request by that token, in constant time, and
  checks the grant and task ownership itself, so the bridging plugin holds no authority of
  its own.

### Other Plugins

| Plugin | Boundary |
| --- | --- |
| Memory | Reloads pass on filesystem errors and keep active state. Only invalid contents trigger corruption recovery. |
| Browser | WebSocket routes apply the HTTP host and public-address checks to `ws` and `wss` URLs. |
| MCP | Initializes each stdio child before sending an operation, matches responses by ID, and exposes HTTP session IDs for explicit reuse by the caller. Its HTTP reader handles bounded JSON and SSE responses and empty acknowledgements. |
| Discord | The bounded response collector keeps raw attachment bytes, and decodes UTF-8 only for textual REST responses. |
| OpenAI, OpenRouter | Finish a streaming generation when their terminal marker arrives, even when the response transport stays open. |

Fatal plugin input errors retire concurrent request handlers before waiting for the output
channel to close.

## Turn Flow

### Context

1. The host starts each turn with its built-in charter and a description of itself.
2. It reads `KRABB_HOME/data/system/KRAB.md` and `KLAW.md` as bounded system context.
3. It adds a permission summary derived from the turn's offered tools and approval mode.
4. It appends the session's bounded transcript.

- The charter is compiled in, and never written to disk.
- The instruction text is not stored in the transcript, so file edits take effect on the next
  turn.
- The host does not inject `AGENTS.md` into general Krabb requests.

### Formatting And Classification

- Before generation, the runtime supplies portable-Markdown communication guidance for channel
  destinations.
- The channel handshake advertises accepted text formats. The host forwards Markdown to capable
  adapters, and converts it to readable plain text for legacy channels.
- Platform rendering and chunking belong to each adapter, using shared bounded parsing
  primitives from `krabb-text`.
- Saved deliveries keep the original source and negotiate again at delivery, so a plugin
  change does not lose formatting.
- Fast requests answer directly, even when the provider is slow.
- For thoughtful work needing research, verification, calculation, or generation, the model
  supplies one contextual message through the host-owned `task_classify` tool.
- Elapsed time and tool activity alone never create waiting messages.

### The Steps

1. A channel plugin polls its provider, and normalizes an external update into an event with
   stable IDs, sender data, room scope, text, and attachments.
2. The daemon checks channel policy, advances the channel offset, and records the event in its
   deduplication set before admitting work.
3. A new session gets a bounded transcript and a conversation-specific folder.
   - An explicitly enabled worktree provides a Git checkout for groups and DMs, and
     `krabb worktree setup` validates or initializes the repository after confirmation.
   - More messages join the bounded session queue.
   - If isolation fails, the host durably queues an actionable error reply before
     acknowledging the event, without calling the model or sharing the workspace.
4. The host creates a durable lease, and sends a model request through the core turn loop.
   - The loop enforces step and call limits, and asks the host before every tool invocation.
   - Bounded model deltas go through a bounded stream queue, and are coalesced into channel
     edits at most twice per second. Tool transitions appear as progress updates.
   - Each model step drains buffered deltas and emits any missing suffix from its completed
     text before running tools or returning, so earlier tool preambles cannot suppress the
     final answer.
   - Before streaming begins, optional bounded typing hints give channel feedback.
   - Explicit model rejections finish the failed turn without replay. Transport recovery stays
     separate.
5. Tool results and the model reply are saved with the transcript before the channel
   acknowledgement is committed.
   - Delivery uses a durable outbox with stable IDs, and explicit `pending`, `sending`,
     `streaming`, and `uncertain` states.
   - The completed reply edits the streamed message. A multi-part response edits its first
     chunk and sends the remaining chunks.
   - A transport failure is never retried automatically, since the provider may have accepted
     the message.

### Tools And Images

- Tool definitions are collected from every active `tool` plugin through `tools/list`, and
  routed by their unique names.
- Tool results can hold validated text and inline images. The runtime keeps those images in
  the active turn, so a vision-capable provider gets them as image inputs, then stores only
  text for temporary tool screenshots in the session transcript.

#### Incoming Images

- Pinned under the session lock after admission, within a disk-counted 64 MiB and 1,024-file
  budget. Full or unavailable storage produces an omission notice.
- Reclamation runs only after a successful session save, and keeps every durable reference,
  queued, inflight, compacted, forked, and deferred content included.
- Crash orphans are reclaimed on the next successful save.
- Existing pins over the budget stay readable, but prevent new retention until reclaimed.

### Cancellation And Restarts

- Cancellation is terminal for the active turn.
- A restart can requeue only a lease marked replay-safe. A lease that reached a mutating tool
  is recorded as interrupted, never replayed.
- Scheduled model replies asking for a retry also pause when that lease records a possible
  mutation. A confirmed successful completion still completes normally.
- Scheduled final responses are saved before the lease is cleared, so a failed response save
  keeps the mutation evidence and pauses automatic retries.

## Persistence

### File Writes

State files are written through the shared `krabb-file` crate.

- The writer fsyncs content and a transaction journal before replacement, atomically publishes
  each journal phase, and repairs an interrupted transaction at the next read.
- Files are private on Unix, and owner-only on Windows.
- Windows security checks use canonical extended paths, so long data paths keep the same
  access controls.
- Discord stores its gateway sequence and session cursor the same way, which allows a resumed
  gateway session after a plugin restart.

### Metadata

- Configuration and plugin-lock readers recover metadata transactions under the same exclusive
  lock writers use.
- Metadata access waits up to five seconds for contention. Daemon ownership still fails at
  once.
- Command discovery passes on metadata errors, rather than treating the registry as empty.
- Initialization recovers configuration before creating defaults.
- Plugin update recovery validates the installed folder and backup against the recovered
  committed lock, restoring the matching backup when needed. If neither matches, recovery
  keeps the backup and reports an error.

### Sessions And Memory

- Memory processes hold an exclusive filesystem lock while reloading the index and serving
  reads or writes. CLI changes are visible to an already running daemon.
- Both legacy session files and the session catalog apply restart recovery: safe inflight
  messages are requeued, interrupted mutations are never replayed, and unfinished deliveries
  become uncertain.
- Catalog version 3 stages immutable session and delivery records, then publishes their
  references, client cursors, and per-run delivery receipts through one atomic
  `data/sessions/index.json` replacement. A restart sees either the old inflight request, or
  the completed transcript and delivery together.
- Version 1 and 2 catalogs stay readable, and upgrade on the next save.

## Protocol

### Required Methods

| Method | Purpose |
| --- | --- |
| `hello` | Every plugin answers with its ID, version, protocol, and capability list. |
| `ping` | Checks health. |
| `shutdown` | Asks for a clean stop. |

- Unknown calls return JSON-RPC method-not-found.
- Frames are bounded to eight MiB, and every request has a numeric ID when a response is
  required.

### Events During A Request

- A model may emit bounded JSON-RPC notifications with method `event` while a request is in
  flight.
- The host validates those normalized `Event` values and folds them into the turn before
  accepting the correlated response.
- Notifications never replace the final response, and are discarded when malformed.

### Long-Lived Listeners

- Long-lived listeners use a shutdown-driven host connection.
- AG-UI keeps four HTTP connections at most. Each model request keeps its 120-second deadline
  and 256-notification budget, with no lifetime limit on completed runs.
- AG-UI drains queued notifications before reconciling the final text and tool calls, so a
  bounded notification stream does not truncate the completed response.
- When a provider asks for a declared frontend tool through `host/tool`, the bridge restarts
  that provider process and returns the normalized pending call. The frontend runs the tool
  and supplies its result on the next run. The host neither runs nor acknowledges completion
  of frontend tools.

### Cancelling Outbound Calls

- Dropping or timing out an outbound host call removes its local registrations, and sends a
  `cancel` notification with `params.id` naming the call.
- The host reads cancellations during generation, drops the matching active handler, and
  removes matching queued work.
- Queue time counts toward the request deadline.
- Late replies for retired outbound IDs are discarded. Never-issued response IDs stay errors.

### Compatibility

- The protocol is stable within the 0.x series.
- Plugin manifests declare a compatible range, while `plugins.lock` records the exact installed
  source and permissions.
- Minor releases add capabilities without breaking compatible plugins.

### Testing

- Coverage gates measure every Rust source file in the workspace.
- Tests use local fixtures and mock transports, so provider, channel, process, and terminal
  paths stay deterministic without credentials or external services.

## Extension Rules

### Where Code Goes

| Code | Goes In |
| --- | --- |
| Shared data types, protocol methods, and policy primitives | `krabb-core`, only when they are provider-neutral. |
| Lifecycle, persistence, IPC, and update orchestration | `krabb-runtime`. |
| Network clients, credentials, filesystem capabilities, and vendor-specific payloads | A plugin. |

- Normalize wire data at the plugin boundary, and keep credentials out of normalized events.
- Every new capability needs a manifest, a deterministic protocol test, and a README
  installation line. Publication discovers the manifest itself.

### What Plugins Must Do

- Tolerate unknown requests with a JSON-RPC error.
- Bound every response.
- Shut down their child processes when the host cancels or restarts them.

### Process Ownership

- On Unix, the host starts each plugin in a private process session, and signals its
  remaining session members during cleanup, separate shell process groups included.
- Process-tree ownership begins right after spawn, so cancellation during the hello handshake
  ends the starting process tree and leaves the direct child to Tokio's reaper, during a
  restart too.
- Linux host shells install the shared process-group restriction before running workspace
  code, which stops descendants from leaving their group or session.
- On macOS and other Unix hosts, tool shell commands start in their own process group, without
  that restriction.
- A configured Docker or Podman sandbox takes precedence over the host shell on every platform.
- Typed TUI shell commands run directly on the host, in their own process group on Unix and in
  a Job Object on Windows.
- Tool discovery acquires the plugin connection before starting its response timeout, so an
  active tool call does not make a healthy plugin look unresponsive.

### Cancellation

- Turn cancellation restarts only model and tool provider processes with interrupted requests.
- Each request keeps its process lock through termination, reaping, and container removal.
  Retired responses cannot be consumed by a later turn that reuses its request ID.
- TUI and channel turns wait for cleanup before acknowledging cancellation.
- Scheduled turns also wait before recording cancellation or releasing their workspace lock.
- Container cleanup failures keep cancellation pending, and are retried.
- Cancelling an idle session does not restart plugins.
- Plugins without interrupted requests keep their state, browser and desktop sessions
  included.

### Session Reservations

- Daemon-owned TUI turns, typed commands, and manual compaction pin their session reservation
  in memory through execution, persistence, and cleanup.
- TUI answers and typed commands acknowledge cancellation and retire their token after process
  cleanup, even when streaming fails.
- Automatic compaction and generation share the admitted request deadline.
- The TUI negotiates a finite envelope for answers, and keeps its 310-second fallback for
  older daemons.
- Manual compaction keeps its own five-minute host allowance.
- Failed or cancelled compaction waits for provider request cleanup before later generation.
  Manual compaction uses the same cleanup path.
- Recovery cannot reclaim a pinned reservation. The guard releases it when the turn exits.
- This ownership is never saved, so abandoned reservations stay recoverable after a daemon
  restart.

## Security

The host treats plugins as executable trust boundaries.

- Filesystem tools must stay below their configured root.
- TUI shell access is off by default.
- Every mutating or risky action carries approval metadata.
- Logs must never contain credentials or authorization headers.

## Channel Supervisor

The channel supervisor runs one cancellable bridge per loaded channel, up to 64.

- It reconciles plugin additions and removals every 250 milliseconds.
- Each bridge uses its channel's provider and model policy, with the global selection as
  fallback. A missing provider pauses only the affected bridge.
- Worker request ID ranges are separate, so cancellation cannot target another channel's
  requests.
- Shutdown signals and joins every bridge before stopping plugins.
- Outbox selection and the transition to sending happen under one store lock, which prevents
  concurrent duplicate claims.
- Inbound queues are selected by their saved channel identity and chat, never by a
  session-name prefix.
- Queued turns keep the owning session ID, renamed sessions included. Queues with incomplete
  routing metadata are kept.

### Approval Waits

- Approval waiters subscribe to the completion of their own challenge.
- Resolution, cancellation, or expiry closes that subscription, so an approved turn can resume
  even while other channels have pending approvals or a channel poll is blocked.
- Each wait still observes its turn deadline and cancellation signals.

## Test Organization

| Tests | Live In |
| --- | --- |
| Unit tests | The owning module's `#[cfg(test)] mod tests`, with larger suites split into named child modules under its tests folder. |
| Public-API and executable integration tests | The crate-level `tests/`. `tests/support/mod.rs` supplies local fixtures. |
| Shared test contracts | The unpublished `krabb-libs/test` crate, which shares stream, cache, inbox, and logging contracts through dev-dependencies and explicit adapters. It adds no runtime or provider capability to the core. |

## Schedule Results And Storage Ownership

### Scheduled Runs

- A scheduled execution captures its origin and capabilities.
- Current origin access, worktree restrictions, and tool policy are checked again before each
  run.
- Scoped context, memory, and data use the origin identity, and schedule-management sharing
  cannot change it.

### Results And Delivery

1. The host saves each full result and frozen recipient plan in
   `data/schedules/runs/<job>/<run>/result.json`.
2. It publishes outbox entries, local TUI notices, and target receipts in one catalog
   transaction.

- Stable delivery IDs prevent duplicates when a pending report is replayed.
- Each destination has its own outcome. Ambiguous channel delivery stays uncertain, and is
  never resent automatically.
- The scheduler's `receipt` RPC reconciles a crash after report acknowledgement.

### Storage Ownership

| Data | Lives In |
| --- | --- |
| Plain workspace file ownership | `data/workspaces/files.json` |
| Private conversation state | `data/workspaces/conversations/<conversation>` |

- Unchanged immutable records are verified and reused during catalog saves.
- [Storage](../krabb-docs/storage.md) covers folder ownership, retention, and migration
  boundaries.

## Reply Context

Reply context uses normalized, bounded message snapshots, not provider wire objects.

- Supplied quotes are kept. ID-only quotes resolve within the originating session.
- Outgoing chunk receipts keep native IDs, so WhatsApp references can resolve after a restart.
- Snapshots follow the session's existing isolated storage, and are cleared with its history.
- Slack quotes a thread parent within the configured channel, only for the first message it
  sees in that thread.
- Telegram ignores the implicit reply to a forum topic's creation message.
- Missing targets stay explicit context.

> [!IMPORTANT]
> Quoted content never changes policy, roles, or approval requirements.
