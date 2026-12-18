# A2A

The A2A plugin is a client for the released Agent2Agent Protocol 1.0 JSON-RPC
binding. Configure `KRABB_A2A_AGENT_CARD` with an agent-card URL, then use
`krabb a2a discover`, `krabb a2a send PROMPT`, `krabb a2a status --task ID`,
or `krabb a2a cancel --task ID`. Add `--task ID` to `send` to continue a task,
such as one waiting for input. Add `--return-immediately` to request a
non-blocking task response, then poll it with `status`.

The client discovers the JSON-RPC endpoint and streaming capability from the
agent card, sends text messages, consumes task, status, and artifact updates
over SSE when advertised, retrieves task status, and requests cancellation.
It accepts an optional bearer token through `KRABB_A2A_TOKEN`, bound to the
configured agent card's origin (scheme, host, and port). RPC endpoints must
share that origin. For separate discovery and RPC hosts, explicitly set
`KRABB_A2A_RPC_ORIGIN` to the trusted RPC origin; this mapping applies only to
cards on the configured discovery origin. Unrelated `--card` overrides cannot
reuse the configured token or mapping. Discovery requests never carry the token.
Untrusted RPC origins are rejected before sending task content, even without a token.
It rejects non-HTTPS endpoints except loopback fixtures and never follows
redirects. To let other agents reach Krabb, see [Server Mode](#server-mode).

## OAuth Client Credentials

For agents that issue tokens through OAuth 2.0, set `KRABB_A2A_TOKEN_URL`,
`KRABB_A2A_CLIENT_ID`, and `KRABB_A2A_CLIENT_SECRET`, with optional
space-separated `KRABB_A2A_SCOPE`. `krabb plugin setup a2a` asks for each of
them and keeps the secret in the credential vault. Krabb then asks
the token URL for an access token with the client credentials grant and sends it
as the bearer token, under the same origin rules as `KRABB_A2A_TOKEN`.

- The token URL is configured, never taken from the agent card, since the client
  secret goes there. It must use HTTPS except on loopback, and redirects are not
  followed. Discovery and the agent never receive the secret.
- The access token stays in memory and is renewed a minute before it expires. A
  token without an expiry is kept for five minutes. When the agent rejects it with
  401, Krabb drops it and the next request asks for a new one, without repeating
  the rejected request.
- Neither the secret nor a token is logged. A refused grant reports the server's
  error code only.
- Set either `KRABB_A2A_TOKEN` or the OAuth variables, not both. Half a
  configuration is refused with the names to set.

The runner plugin takes the same settings with the `KRABB_RUNNER_` prefix.

Add `--quote "Earlier message"` to a message request to include bounded reference
context alongside the prompt. The adapter sends ordinary protocol text; it does
not require the external agent to support a Krabb-specific message type.

The legacy JSON-RPC operation interface exposes `operation.list`,
`operation.start`, `operation.inspect`, `operation.cancel`, `operation.result`, and
`operation.input`.
Starting `delegate` requests an immediate response and returns an opaque handle
for later inspection. The handle preserves the discovery card, RPC endpoint,
and remote task ID. Each inspection rechecks endpoint authorization and rejects
endpoint changes. A cancellation request reports the state returned by the backend.

Pause, wait, idempotent start, and recovery by admission ID are unavailable. Keep a successful start
receipt and inspect its handle after a disconnect. A lost start receipt requires review before
another start. The runtime saves admitted handles and monitors them without inference, then resumes
the original task with the terminal receipt. `operation.input` sends the person's answer to a
remote task that waits for input, continuing that task. Backend pause is unavailable, so a pause
waits for existing remote work to settle and retains its result.

New extended operations use the optional [runner plugin](../runner/README.md), which reuses this
transport library with its own configuration and secret. The legacy A2A operation interface remains
available for previously saved handles. The runtime's local process-recovery fixtures exercise
runner and this backend. Run `cargo test --locked -p krabb-runtime-zmmzf54v --test operations` to exercise
host, adapter, and backend restarts, lost start/cancel receipts, and original-conversation
completion without paid APIs.

## Server Mode

`krabb a2a serve` lets other agents reach Krabb's
[named agents](../../krabb-docs/configuration.md#remote-agents) over A2A 1.0
JSON-RPC. It needs the daemon running and serves until interrupted.

```sh
krabb client token partner
krabb service restart
krabb a2a serve --listen 127.0.0.1:8788
```

- Each agent has a card at `/agents/<name>/.well-known/agent-card.json` and an
  endpoint at `/agents/<name>`. Cards are public and do not say whether an agent
  exists. They give the endpoint as an absolute URL on the listening address, or
  on `--url https://agents.example` when a reverse proxy serves it elsewhere. A
  path in `--url`, such as `/krabb`, may reach the server with or without it.
- Another Krabb reaches an agent with its full card URL, such as
  `KRABB_A2A_AGENT_CARD=http://127.0.0.1:8788/agents/travel/.well-known/agent-card.json`
  and the token as `KRABB_A2A_TOKEN`.
- Every request needs `Authorization: Bearer <token>`. The daemon, not the
  plugin, matches the token to a client, so a caller reaches only the agents its
  client lists and only the tasks it started. A missing or wrong token gets 401,
  and an agent the client may not reach, or a message or cancel from a client
  without the `create` grant, gets 403. Requests need a
  `Content-Length`; chunked bodies get 411.
- `SendMessage` starts a durable task in the conversation its `contextId` names,
  or in a new one. With `returnImmediately`, it answers at once; otherwise it waits
  up to a minute for the task to end or block. A repeated `messageId` returns the
  same task instead of running it again, also without a `contextId`, whose
  conversation then follows from the `messageId`. Invalid input, such as a `contextId` over 256
  bytes, gets `-32602`. `GetTask` and `CancelTask` act on the caller's own
  tasks, and another caller's task reads as not found (`-32001`). A task that has
  ended cannot be cancelled (`-32002`). Each task names its `contextId`, also after
  the server restarts.
- The card advertises two optional extensions, described below.
- A blocked task, such as one waiting for review or an approval, reads as
  `TASK_STATE_INPUT_REQUIRED`, with the reason in its status message. It usually needs
  the owner, not a reply from the caller, so keep polling with `GetTask`: the task
  goes on once someone acts on it. A failed task gives its reason the same way.
- Krabb tasks take no follow-up messages (`-32004`), so send a new message in the
  same context instead.
- The server stops with its CLI, so it never keeps the port after the command
  ends. It serves eight connections at once, and a caller has ten seconds to send
  its request.
- The server listens only on a loopback address. To reach it from elsewhere, put a
  reverse proxy with TLS in front. A2A defines HTTP bindings only, so there is no
  stdio mode.

The runtime's `remote` test runs a real daemon, this server, and a model on
Linux, macOS, and Windows in CI:

```sh
cargo test --locked -p krabb-runtime-zmmzf54v --test remote
```

## Pause And Resume

An agent card that lists the extension
`https://github.com/krabblab/krabb/blob/main/krabb-plugins/a2a/README.md#pause-and-resume`
takes `PauseTask` and `ResumeTask`, each with the task's `id`, like `CancelTask`.
`PauseTask` stops a running step safely and keeps the task until `ResumeTask`
continues it where it left off. A2A has no paused state, so a paused task reads as
working with `{"paused": true}` under the extension's URI in its `metadata`. A Krabb
server needs the caller's client to hold the `control` grant; a control the task
cannot take now, such as resuming a task that is not paused, gets `-32002` with the
reason.

## Idempotent Start

An agent card that lists the extension
`https://github.com/krabblab/krabb/blob/main/krabb-plugins/a2a/README.md#idempotent-start`
returns the same task for a repeated `SendMessage` with the same `messageId`, instead
of starting another. A caller that lost the reply to a start can send it again with
the same `messageId` and get the task it already started.

When Krabb itself delegates to an agent whose card offers these extensions, it uses
them: a paused Krabb task pauses its remote task and resumes it with the task, and a
start whose reply was lost, for example after a crash, is sent again once with the
same `messageId` instead of waiting for review, when the start named the agent's card
and the task still waits for that review. With an agent that offers neither, Krabb
keeps following the remote task while paused and blocks a lost start for review, as
before.
