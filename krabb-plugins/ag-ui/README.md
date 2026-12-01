# AG-UI Plugin

The AG-UI plugin serves a local HTTP endpoint that accepts AG-UI run input and
streams events as chunked server-sent events. It calls the configured Krabb
model through the host. The listener binds to `127.0.0.1:8787` by default; set
`KRABB_AG_UI_LISTEN` to change it. Every POST requires `Authorization: Bearer <token>`. Set `KRABB_AG_UI_TOKEN`
to a cryptographically random token of at least 32 ASCII characters before
starting Krabb; the plugin refuses to start without it. Keep this token secret.
Browser access is disabled by default. Set `KRABB_AG_UI_ORIGINS` to a
comma-separated list of exact loopback origins, for example
`http://localhost:3000`. Other origins are rejected even with a valid token.
Preflight requests do not need a token; actual requests always do.
Incomplete request headers and bodies time out after 10 seconds, releasing
the connection slot. At most four requests are processed concurrently. Additional
requests receive HTTP 503; the server drains bounded input after sending the response
to avoid resetting the connection before the client can read it.

Run `krabb ag-ui`. The command stays active until interrupted and prints its
bound address. Send a JSON run input to `POST /` with `threadId`, `runId`, and
`messages`. Text and tool events are forwarded as the configured model streams
them. Client tools are returned with `pendingToolCallIds`; the frontend executes
those tools and sends their results in a later run. Client state and context are
passed as untrusted model context, and the state is emitted as `STATE_SNAPSHOT`.
Model failures produce `RUN_ERROR` events.

Disconnecting a run cancels its pending host request; the host restarts the
configured model process to clear its in-flight protocol stream. Human approval
for frontend tools remains the frontend's responsibility. The host still
selects the model and applies its configured policy.

Krabb supports an optional `reply` extension on user messages: an object with `id`,
optional `sender`, and optional `text`. Supplied quoted text is bounded to 4096 UTF-8
bytes; ID-only references resolve from earlier messages in the same run input.
Missing targets are marked unavailable. Standard AG-UI inputs without this extension
remain unchanged. A final answer that differs from its streamed prefix starts a new
assistant message, preserving both the earlier progress and the complete final text.

## Threads And State

The plugin keeps each thread's messages and state between runs, in
`data/plugins/ag-ui/threads` under Krabb's home. A frontend may send the whole
history, as AG-UI usually does, or only its new messages: the plugin adds the
earlier ones and sends the full thread back as `MESSAGES_SNAPSHOT`. Messages
without IDs cannot be matched, so they replace the kept thread.

A run with no new message replays the thread without asking the model, which
lets a frontend reconnect; an unknown thread replays empty. Its
`STATE_SNAPSHOT` is the state the frontend sent, or else the kept one. A run that
omits `state`, or sends an empty one, continues with the thread's last state.

`DELETE /threads/<threadId>`, with the same token, forgets a thread. Anyone with
the token can replay or forget any thread whose ID they know. Each thread is
limited to 1 MiB, dropping its oldest exchanges first, and the 256 most recently
used threads are kept; thread IDs are limited to 128 bytes. Two runs on one
thread at the same time each keep their own result, the later one last.

The model can change the shared state with an `update_state` tool the plugin
answers itself: JSON Patch `add`, `replace`, and `remove` operations, at most 64
per call, all applied or none, within the 128 KiB state limit. Each change
reaches the frontend as a `STATE_DELTA` event with those operations, and the
model then continues with the result, up to four times in one run, unless the
same answer also calls a frontend tool, which the frontend answers first. The
call never reaches the frontend as a tool call, and a frontend tool may not use
its name.

## Development And Verification

```sh
cargo test --locked -p krabb-plugin-ag-ui
```

Unit tests cover authentication, origins, admission, streaming, thread merging
and limits, state patches, and state rounds. CI also drives the endpoint on
Linux, macOS, and Windows with a script that plays the host and a frontend:

```sh
cargo build --locked -p krabb-plugin-ag-ui
KRABB_AG_UI_PLUGIN="$PWD/target/debug/krabb-plugin-ag-ui" \
  python3 krabb-plugins/ag-ui/tests/functional.py
```
