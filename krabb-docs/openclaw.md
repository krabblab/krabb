# OpenClaw

Krabb and [OpenClaw](https://openclaw.ai) run beside each other on one machine and reach each
other over open protocols. Neither needs a plugin made for the other.

## What Works

| Direction | Protocol | What You Get |
| --- | --- | --- |
| OpenClaw to Krabb | [MCP](#give-krabb-to-openclaw-as-tools) | OpenClaw's model starts tasks with a Krabb agent and reads their results. |
| OpenClaw to Krabb | [A2A](#connect-both-over-a2a) | OpenClaw sends a message to a Krabb agent, as to any contact. |
| Krabb to OpenClaw | [A2A](#connect-both-over-a2a) | Krabb sends a task to OpenClaw and prints the answer. |
| Krabb to OpenClaw | [ACP](#ask-openclaw-from-krabb) | Krabb runs a prompt in an OpenClaw session. |
| Krabb to OpenClaw | [MCP](#give-openclaws-conversations-to-krabb) | Krabb's model reads the conversations of OpenClaw's channels, and can write in them. |

This was tested with OpenClaw 2026.10.34 on Linux, with both daemons on one machine and a
stand-in for the model. Other versions and systems may differ.

> [!NOTE]
> Each keeps its own model, channels, memory, and settings. Give a chat bot or a phone number
> to only one of them, since two programs would answer the same messages.

## Before You Start

Install the plugins for the protocols you want:

```sh
krabb plugin install mcp a2a acp
```

OpenClaw reaches Krabb as a [remote client](configuration.md#remote-agents) with a token of its
own. Name an agent with a [provider](providers.md) you have set up, allow it for that client,
and create the token:

```sh
krabb config set agents.helper.provider=openai
krabb config set 'clients.openclaw.agents=["helper"]'
krabb client token openclaw
krabb service restart
```

The token is printed once, and creating it again replaces it. Paste it into a variable for the
steps below, so it stays out of your shell history:

```sh
read -rs KRABB_TOKEN
```

> [!IMPORTANT]
> The client gets no tools or shell until you turn them on, so the agent only answers. Leave
> them off: anyone who can write to OpenClaw may get its model to ask Krabb for something.

## Give Krabb To OpenClaw As Tools

Stop OpenClaw's gateway, add Krabb as a server, and start the gateway again:

```sh
openclaw gateway stop
openclaw mcp add krabb --command krabb --arg mcp --arg serve --arg --stdio \
  --env KRABB_MCP_TOKEN="$KRABB_TOKEN"
openclaw gateway start
```

- OpenClaw checks the connection and lists Krabb's tools. Krabb's daemon has to run for that.
- OpenClaw refuses to add a server while its gateway runs.
- OpenClaw keeps the token in its own configuration.
- Give the whole path of `krabb` when OpenClaw runs as a service with another `PATH`.
- `agent_send` starts a task and returns its ID at once, and `task_read` returns the answer.
- OpenClaw may offer these tools to its model through its own tool search rather than
  directly.

To share one server between several clients, keep `krabb mcp serve` running in another terminal,
and add its address instead:

```sh
openclaw gateway stop
openclaw mcp add krabb --url http://127.0.0.1:8789/mcp --transport streamable-http \
  --header "Authorization=Bearer $KRABB_TOKEN"
openclaw gateway start
```

If OpenClaw has a server named `krabb` already, remove it first with `openclaw mcp unset krabb`.

## Connect Both Over A2A

Start Krabb's server, which runs until you interrupt it, in a terminal of its own:

```sh
krabb a2a serve
```

Then add Krabb as a peer to your settings in `~/.openclaw/openclaw.json`, and restart OpenClaw's
gateway:

```json
{
  "channels": {
    "a2a": {
      "enabled": true,
      "peers": {
        "krabb": {
          "token": "A_LONG_RANDOM_SECRET",
          "url": "http://127.0.0.1:8788/agents/helper",
          "outboundToken": "THE_TOKEN_FROM_KRABB"
        }
      }
    }
  }
}
```

| Setting | Meaning |
| --- | --- |
| `token` | What Krabb sends to OpenClaw. Make one up, such as with `openssl rand -hex 32`. |
| `url` | The Krabb agent that gets the messages. |
| `outboundToken` | What OpenClaw sends to Krabb: the token from [Before You Start](#before-you-start). |

OpenClaw can now write to Krabb:

```sh
openclaw message send --channel a2a --target krabb --message "Plan my Saturday."
```

That command only sends. The answer is in the task and the conversation at Krabb, which
`krabb session list` shows.

For the other direction, give Krabb the `token` from above, which it asks for and keeps
encrypted, and tell it where OpenClaw is:

```sh
krabb plugin setup a2a
export KRABB_A2A_AGENT_CARD=http://127.0.0.1:18789/.well-known/agent-card.json
krabb a2a send "What is on my list today?"
```

## Ask OpenClaw From Krabb

Name OpenClaw as the agent that the `acp` plugin starts:

```sh
export KRABB_ACP_COMMAND=openclaw
export KRABB_ACP_ARGS='["acp"]'
krabb acp --workspace ~/.local/share/krabb/workspace "Summarize the open questions."
```

- OpenClaw's gateway has to run, and its login has to be in OpenClaw's own configuration. Krabb
  does not hand `OPENCLAW_GATEWAY_TOKEN` on.
- The folder must be Krabb's [workspace](storage.md#folders) or one inside it. The example uses
  the usual one on Linux.
- OpenClaw works in that folder with its own tools under its own rules, not Krabb's. Approvals
  it passes on follow Krabb's approval mode.

## Give OpenClaw's Conversations To Krabb

```sh
krabb mcp add openclaw --command openclaw mcp serve
krabb service restart
```

Where tools are on, such as in the TUI, Krabb's model then gets OpenClaw's tools as
`mcp_openclaw_<tool>`. The login works as for [ACP](#ask-openclaw-from-krabb).

| Tool | Does |
| --- | --- |
| `conversations_list`, `messages_read` | Read what people wrote to OpenClaw. |
| `messages_send` | Writes to them, on OpenClaw's channels. |
| `permissions_respond` | Answers what OpenClaw asks its owner to approve. |

> [!WARNING]
> Those messages are written by other people, and reach Krabb's model as tool results. Keep the
> approval mode on `prompt`, and read each call before you allow it.

## Loops

Do not let the two answer each other without a person in between. Two agents that each reply
to every message never stop, and both use up model tokens.
