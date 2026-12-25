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
| Krabb to OpenClaw | [MCP](#give-openclaws-conversations-to-krabb) | Krabb's model reads the conversations of OpenClaw's channels. |

Each row was tested with OpenClaw 2026.10.34 on Linux, with both daemons on one machine and
a stand-in for the model. Other versions and systems may differ.

> [!NOTE]
> Each keeps its own model, channels, memory, and settings. Give a chat bot or a phone number
> to only one of them, since two programs would answer the same messages.

## Before You Start

OpenClaw reaches Krabb as a [remote client](configuration.md#remote-agents) with a token of its
own. Name an agent, allow it for that client, and create the token:

```sh
krabb config set agents.helper.provider=openai
krabb config set 'clients.openclaw.agents=["helper"]'
krabb client token openclaw
krabb service restart
```

- The token is printed once. The examples below call it `$KRABB_TOKEN`.
- The client gets no tools or shell until you turn them on, so by default the agent only
  answers. [Remote Agents](configuration.md#remote-agents) lists what a client may do.

## Give Krabb To OpenClaw As Tools

Install the `mcp` plugin in Krabb, stop OpenClaw's gateway, and add Krabb as a server:

```sh
openclaw gateway stop
openclaw mcp add krabb --command krabb --arg mcp --arg serve --arg --stdio \
  --env KRABB_MCP_TOKEN="$KRABB_TOKEN"
openclaw gateway start
```

- OpenClaw checks the connection and lists Krabb's tools. Krabb's daemon has to run for that.
- OpenClaw refused to add a server while its gateway ran, so stop it first.
- Give the whole path of `krabb` when OpenClaw runs as a service with another `PATH`.
- `agent_send` starts a task and returns its ID at once, and `task_read` returns the answer.
- OpenClaw may offer these tools to its model through its own tool search rather than
  directly.

To share one server between several clients, run `krabb mcp serve` and add its address:

```sh
openclaw mcp add krabb --url http://127.0.0.1:8789/mcp --transport streamable-http \
  --header "Authorization=Bearer $KRABB_TOKEN"
```

## Connect Both Over A2A

Install the `a2a` plugin in Krabb and start its server:

```sh
krabb a2a serve
```

Then name Krabb as a peer in `~/.openclaw/openclaw.json`, and restart OpenClaw's gateway:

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
| `outboundToken` | What OpenClaw sends to Krabb, from `krabb client token openclaw`. |

OpenClaw can now write to Krabb:

```sh
openclaw message send --channel a2a --target krabb --message "Plan my Saturday."
```

That command only sends. The answer is in the task and the conversation at Krabb, which
`krabb session list` shows.

For the other direction, tell Krabb where OpenClaw is and give it the `token` from above:

```sh
export KRABB_A2A_AGENT_CARD=http://127.0.0.1:18789/.well-known/agent-card.json
export KRABB_A2A_TOKEN=A_LONG_RANDOM_SECRET
krabb a2a send "What is on my list today?"
```

`krabb plugin setup a2a` asks for the token and keeps it encrypted, so only the address is left
to set.

## Ask OpenClaw From Krabb

Install the `acp` plugin, and name OpenClaw as the agent it starts:

```sh
export KRABB_ACP_COMMAND=openclaw
export KRABB_ACP_ARGS='["acp"]'
krabb acp --workspace ~/.local/share/krabb/workspace "Summarize the open questions."
```

- OpenClaw's gateway has to run.
- The folder must be Krabb's [workspace](storage.md#folders) or one inside it. The example uses
  the usual one on Linux.
- OpenClaw uses its own tools under its own rules, not Krabb's tools and approvals. Approvals
  it passes on follow Krabb's approval mode.

## Give OpenClaw's Conversations To Krabb

```sh
krabb mcp add openclaw --command openclaw mcp serve
krabb service restart
```

Krabb's model then gets OpenClaw's tools as `mcp_openclaw_<tool>`, such as
`mcp_openclaw_conversations_list`. Each call asks for your approval, unless the approval mode
is `auto`.

> [!WARNING]
> Messages from those conversations are written by other people, and reach Krabb's model as
> tool results. Keep approvals on.

## Loops

Do not let the two answer each other without a person in between. Two agents that each reply
to every message never stop, and both use up model tokens.
