# MCP

> **Experimental:** This plugin is not fully tested and is outside the supported
> v0.1 scope. See the [functional test matrix](../../FUNCTIONAL.md) for the
> components included in v0.1.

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

CI runs the functional check, a scripted stdio and HTTP server, on Linux, macOS,
and Windows.

HTTP response streams are bounded to 4 MiB, stdio frames to 1 MiB, and transport
calls have a 30-second deadline. Oversized host protocol responses are rejected.
