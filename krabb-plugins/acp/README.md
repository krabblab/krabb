# ACP

ACP connects Krabb to an external process that implements the stable Agent
Client Protocol v1 over newline-delimited JSON-RPC on stdin and stdout.

Configure `KRABB_ACP_COMMAND` with the executable path. Optional arguments
must be a JSON string array in `KRABB_ACP_ARGS`; the plugin never invokes a
shell. Install the plugin, then run `krabb acp --workspace PATH PROMPT`. Add
`--session ID` to resume a persisted session when the external agent advertises
ACP `loadSession` support.

The adapter initializes ACP, creates or resumes sessions, streams agent text
and tool status updates, and returns the agent's session ID. With `--json`,
stream updates go to stderr and the final JSON result includes the complete
agent answer in `text`. Agents execute their own tools and retain their own
session semantics. External agents must implement ACP v1. Responses must end with
a newline and fit within the 4 MiB frame limit, including that newline. The read
is bounded even when an agent never terminates its output line. Requests Krabb
does not implement get a `-32601` error, and the turn continues.

Add `--quote "Earlier message"` to a message request to include bounded reference
context alongside the prompt. The adapter sends ordinary protocol text; it does
not require the external agent to support a Krabb-specific message type.

## What The Agent Can Ask Krabb

Krabb answers the agent as its ACP client, always inside the selected workspace
and under Krabb's approval mode.

- **Permissions.** `session/request_permission` follows the approval mode: off
  rejects, auto allows, and prompt asks you with the tool's title, kind, and
  full input, or says the agent gave none. JSON and non-interactive runs reject.
  An approval picks the agent's `allow_once` option and never an `allow_always`
  one. A rejection picks `reject_once`, or else `reject_always`, and the request
  is cancelled when the agent offers neither. A question beyond Krabb's approval
  display limit is rejected rather than shown in part.
- **Files.** `fs/read_text_file` and `fs/write_text_file` take absolute paths
  inside the workspace and run through Krabb's confined `file_read` and
  `file_write` tools, so writes ask for approval like any other.
- **Terminals.** `terminal/create` runs the command to completion through
  Krabb's `shell_run` tool. The shell stays disabled unless you enable it, and
  each command asks for approval like any other shell command. A command without
  arguments runs as shell text. With arguments, every part is quoted as one
  word, except a plain program name on Windows, since cmd does not run a quoted
  builtin such as `dir`. On Windows an argument may not contain `"`, `%`, or
  `!`. `cwd` must be a path inside the workspace, and the command stops if
  changing to it fails. A terminal with environment variables is refused, since
  the shell tool cannot set them. `terminal/output`, `terminal/wait_for_exit`,
  `terminal/kill`, and `terminal/release` answer from the finished result.
  Output is stdout followed by stderr, keeping its end within `outputByteLimit`.
  The exit status carries the exit code only, so a command stopped by a signal
  reports neither a code nor a signal. An agent may keep 16 terminals until it
  releases one.

In prompt mode, an agent that asks permission before a write or a terminal
command gets two questions: its own permission request, then Krabb's approval of
the file or shell tool.

## Development And Verification

```sh
cargo test --locked -p krabb-plugin-acp
```

Unit tests cover argument parsing, path confinement, permission choices,
terminal command lines and output limits, streaming, and the ACP lifecycle. CI
also runs a scripted ACP agent through the plugin on Linux, macOS, and Windows,
with a script that plays the host and passes tool calls to the real tools plugin:

```sh
cargo build --locked -p krabb-plugin-acp -p krabb-plugin-tools
KRABB_ACP_PLUGIN="$PWD/target/debug/krabb-plugin-acp" \
KRABB_TOOLS_PLUGIN="$PWD/target/debug/krabb-plugin-tools" \
  python3 krabb-plugins/acp/tests/functional.py
```
