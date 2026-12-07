# MCP

Install the released plugin with:

```sh
curl -fsSL https://raw.githubusercontent.com/krabblab/krabb/main/install.sh | sh -s -- mcp
```

## Connecting Servers

Connect a server, and Krabb offers its tools to the model:

```sh
krabb mcp add files --command npx -y @modelcontextprotocol/server-filesystem ~/notes
krabb mcp add docs --url https://docs.example/mcp --token TOKEN
krabb service restart
```

- `krabb mcp add <name>` runs the server once to list its tools, then keeps the
  server and its tools in the plugin's private data folder. A name uses lowercase
  letters, digits, or hyphens. `--command` starts a local program with optional
  arguments, and `--url` reaches a Streamable HTTP server over HTTPS, or HTTP on
  loopback, with an optional bearer `--token`, kept in that private folder. A token
  typed on the command line also stays in your shell history, so clear it there.
  Krabb runs `--command` with the daemon's `PATH`, so give an absolute path when that
  differs from your shell's.
- `krabb mcp list`, `krabb mcp refresh [<name>...]`, and `krabb mcp remove <name>`
  show, rediscover, and disconnect servers. Restart Krabb after a change so the
  model sees it.
- Each tool is offered as `mcp_<server>_<tool>`. Krabb cannot verify what a
  server's tool does, so every call asks for approval unless the approval mode is
  `auto`. A server's description of its tool is untrusted input.
- Only tools Krabb can offer are kept: a tool whose schema uses `anyOf`, `$ref`, or
  a list of types, or whose name another server's tool already takes, is left out.
  A broken registry, or a plugin's invalid tool, never stops Krabb's other tools.
- Bounds: 32 servers, 64 tools each and 128 offered in all, 16 KiB schemas, 1 KiB
  descriptions, and 30 seconds per call. Results keep text and images, up to eight
  items, and an image that is not `image/*` or is over 4 MiB is left out.
- Each call starts a stdio server afresh, and HTTP calls repeat the initialize
  handshake, so no session state carries between calls. Resources, prompts, and
  OAuth are not offered.

## Serving Krabb Agents

`krabb mcp serve` lets MCP clients reach Krabb's
[named agents](../../krabb-docs/configuration.md#remote-agents), the same agents and
tokens the A2A server uses. It needs the daemon running and serves until interrupted.

```sh
krabb client token partner
krabb service restart
krabb mcp serve --listen 127.0.0.1:8789
```

- The server offers the tools its client's
  [grants](../../krabb-docs/configuration.md#remote-agents) allow: `agents_list`,
  `task_read` (`task`), `approvals_list`, `conversations_list`, and
  `conversation_read` (`conversation`) with `read`, and also `agent_send` (`agent`,
  `text`, optional `context`), `task_cancel`, `task_approve`, and `task_deny` (`task`)
  with `create`, `task_pause`, `task_resume`, and `task_steer` (`task`, `instruction`)
  with `control`, and `command_run` (`agent`, `text`, `context`) with `commands`. Krabb
  defines the tools, and
  marks the read-only ones. A message starts a durable task, and messages with the
  same `context` share one conversation. The daemon, not the plugin, matches the
  token to a client, so a caller reaches only the agents its client lists and only
  the tasks it started. A refusal the caller can act on, such as an agent it may not
  reach, comes back as a tool error; an unknown tool or invalid arguments get a
  `-32602` protocol error.
- Over Streamable HTTP, clients POST JSON-RPC to `/mcp` with `Authorization: Bearer
  <token>`. A missing or wrong token gets 401, a browser `Origin` other than a
  loopback one gets 403, an `MCP-Protocol-Version` other than `2025-06-18` gets 400,
  a chunked body gets 411, notifications and client responses get 202, and `GET`
  gets 405. The server answers with JSON, refuses batches, and keeps no session. It
  listens only on a loopback address; put a reverse proxy with TLS in front to reach
  it from elsewhere.
- Over stdio, an MCP client starts `krabb mcp serve --stdio` itself and sets
  `KRABB_MCP_TOKEN` to the client's token. A wrong token stops the server at once.
  Only MCP messages go to standard output, so `--json` is refused there. Lines are
  answered in order, and a line over 512 KiB is left out.
- The server stops with its CLI. It serves eight HTTP connections at once, and a
  caller has ten seconds to send a request.

Check the server with a script that plays the host, over HTTP and stdio:

```sh
KRABB_MCP_PLUGIN="$PWD/target/debug/krabb-plugin-mcp" python3 krabb-plugins/mcp/tests/serving.py
```

## Transport Bridge

The plugin bridges MCP JSON-RPC requests over a short-lived stdio process or
an HTTPS/loopback Streamable HTTP endpoint. Use `stdio` with `approved: true`,
`command`, optional string `args`, and a JSON `request`. Each child negotiates
MCP version `2025-06-18` and receives `notifications/initialized` before the
requested operation. The bridge waits for its matching response before closing
stdin and stopping the child; stdio sessions do not persist across calls.

Use `http` with `url`, `request`, and an optional bearer `token`. HTTP accepts
JSON or bounded SSE responses, returns the matching JSON-RPC response, and
returns `null` for an empty HTTP 202 notification/response acknowledgement.
The caller sends `initialize`, then `notifications/initialized`, then operations.
When a server returns `Mcp-Session-Id`, the bridge adds `session_id` to the returned
JSON-RPC object. Pass that value as the next call's `session_id` parameter on the
same URL with the same authentication. Pass the negotiated `protocol_version`
on subsequent calls; it defaults to `2025-06-18`. Session IDs are caller-managed
and are never automatically reused for another endpoint or identity.

Run the plugin's checks without paid services:

```sh
cargo test --locked -p krabb-plugin-mcp
cargo build --locked -p krabb-plugin-mcp
KRABB_MCP_PLUGIN="$PWD/target/debug/krabb-plugin-mcp" python3 krabb-plugins/mcp/tests/functional.py
```

CI runs the functional check, a scripted stdio and HTTP server, and the server
check on Linux, macOS, and Windows.

HTTP response streams are bounded to 4 MiB, stdio frames to 1 MiB, and transport
calls have a 30-second deadline. Oversized host protocol responses are rejected.
