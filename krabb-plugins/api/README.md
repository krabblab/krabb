# API

Install the released plugin with:

```sh
curl -fsSL https://raw.githubusercontent.com/krabblab/krabb/main/install.sh | sh -s -- api
```

`krabb api serve` serves Krabb's
[named agents](../../krabb-docs/configuration.md#remote-agents) over plain HTTP:
in Krabb's own shape, and in the OpenAI-compatible shape for services and devices that
only take a base URL and a key. It needs the daemon running and serves until interrupted.

## Setup

Name an agent, give a client a key and that agent, then start the server:

```sh
krabb config set agents.assistant.provider=openai
krabb client token phone
krabb config set 'clients.phone.agents=["assistant"]'
krabb service restart
krabb api serve
```

- `krabb client token <id>` prints the client's key once and keeps only its hash.
  Every request sends it as `Authorization: Bearer <key>`, and Krabb decides which
  client it is, which agents it may reach, and which tasks and conversations are its
  own.
- A client gets no tools or shell unless you turn them on with
  `krabb config set clients.<id>.tools=true`, so by default it can only chat. Its
  [grants](../../krabb-docs/configuration.md#remote-agents) choose between `read`,
  `create`, `control` and `commands`, and with presets configured, its `preset` decides as
  for any client.
- The server listens on `127.0.0.1:8790`. `--listen <address>` picks another, and an
  address other machines can reach also needs `--public`. Put a TLS reverse proxy in
  front of it then, because the plugin speaks plain HTTP.

## Native Routes

| Route | Effect |
| --- | --- |
| `GET /v1/agents` | List the agents this client may reach. |
| `POST /v1/messages` | Send `agent` and `text`, with an optional `context`. |
| `GET /v1/tasks/<task>` | Read a task's state, reply, and any approval it waits on. |
| `DELETE /v1/tasks/<task>` | Cancel a task. |
| `POST /v1/tasks/<task>/approve` | Approve the action a task waits on, sending its `approval` ID. |
| `POST /v1/tasks/<task>/deny` | Deny it, the same way. |
| `POST /v1/tasks/<task>/pause` | Pause a task, with the `control` grant; a running step stops safely first. |
| `POST /v1/tasks/<task>/resume` | Resume a paused task, with the `control` grant. |
| `POST /v1/tasks/<task>/steer` | Send a new `instruction` to a task, with the `control` grant. |
| `POST /v1/commands` | Run a read-only command, such as `/status`, with the `commands` grant. |
| `GET /v1/approvals` | List the actions this client's tasks wait on. |
| `GET /v1/conversations` | List this client's conversations, newest first. |
| `GET /v1/conversations/<conversation>` | Read a conversation's messages. |

A message starts a durable task. By default the request waits for the reply and
answers `200` with it, or `202` with the task otherwise: when it waits on an approval,
is still working after the wait, or ended without a reply. A task that stopped and needs
the owner, such as one whose turn is too long for the model, answers at once with its
`reason`. `"wait": false` answers `202` at once, and `"stream": true` sends
server-sent events: `task`, `state` as it changes, `approval`, then `message` with the
reply and `done`. Messages with the same `context` share one conversation. An
`Idempotency-Key` header makes a retried request replay its task instead of running
twice.

```sh
curl -s http://127.0.0.1:8790/v1/messages \
  -H "Authorization: Bearer $KEY" \
  -d '{"agent": "assistant", "text": "Plan my Saturday.", "context": "weekend"}'
```

`POST /v1/commands` runs one read-only conversation command for a client granted
`commands`: `/status`, `/help`, `/model` or `/model list`, `/plugin`, `/approvals`, and
`/task` or `/task list`. It answers with the reply as `text` and as `reply` data
(`title`, `branches`, `note`), the same reply channels show, so an app can draw it.
Send the same `context` as your messages to ask about that conversation. `/plugin`
and `/model list` show what this Krabb has installed, so grant `commands` only to
clients you trust with that.

```sh
curl -s http://127.0.0.1:8790/v1/commands \
  -H "Authorization: Bearer $KEY" \
  -d '{"agent": "assistant", "text": "/status", "context": "weekend"}'
```

## OpenAI-Compatible Routes

`GET /v1/models` lists the client's agents as models, and `POST /v1/chat/completions`
answers with or without `"stream": true`.

- `model` names the agent. A client that may reach exactly one agent always gets it,
  so a device that sends a fixed model name still works.
- Krabb keeps its own history, so only the last user message is sent: a client that
  resends the whole chat does not duplicate it. The request's system messages are not
  used, because Krabb's personality decides how it answers.
- Each client keeps one conversation per agent. The `user` field or an
  `X-Krabb-Conversation` header names another.
- Text parts of a message are kept; images and audio are not sent.

A device that only takes a base URL and a key, such as a voice assistant with a custom
OpenAI endpoint, needs just these two values:

```text
Base URL: https://krabb.example.com/v1
API key:  the key `krabb client token` printed
```

## Approvals

A client's approval is `off` by default, so its tasks change nothing. Set it to
`prompt` and an action that needs approval waits in the task with its exact action
saved: `GET /v1/tasks/<task>` and `GET /v1/approvals` show it with an `id`, and
`POST /v1/tasks/<task>/approve` or `/deny` with `{"approval": "<id>"}` answers it.
Naming the ID means a late or repeated answer never lands on a different action asked
for since. An OpenAI-compatible reply names the waiting action, its ID, and these
routes instead of an answer, and the reply appears in the conversation once someone
decides. With `prompt`, whoever holds the client's key approves, not the owner; set
`auto` instead only when every action the client's tools allow may simply run.

## Limits

- `KRABB_API_RATE`: requests per minute from one address, 60 by default. Behind a
  reverse proxy every request comes from the proxy's address, so all clients share
  one budget; raise it there, and limit callers at the proxy.
- `KRABB_API_WAIT`: seconds a request waits for a reply, 300 by default; a slower
  task answers with its ID to read later.
- Requests are capped at 16 KiB of headers and 512 KiB of body, and 10 seconds to
  arrive. 64 connections are served at once, of which 16 may wait on a reply, and no
  connection lasts beyond the reply wait plus 40 seconds. Browsers on other sites are
  refused.

Set the limits with `krabb api setup`.
