# Discord

Install the released plugin with:

```sh
curl -fsSL https://krabb.sh/install.sh | sh -s -- discord
```

## Setup

Create and install a bot using [Discord's getting started guide](https://docs.discord.com/developers/quick-start/getting-started).
Enable the [Message Content intent](https://docs.discord.com/developers/events/gateway#privileged-intents)
for text conversations, then run:

```sh
krabb discord setup
```

Enter the bot token at `KRABB_DISCORD_TOKEN`. The bot stays offline and answers nobody until
the configuration says who may write. Make yourself its owner with
[your own ID](../../../krabb-docs/configuration.md#your-own-id), restart Krabb, then send the
bot a direct message to test the reply:

```sh
krabb config set channels.discord.owner=<your ID>
krabb service restart
```

Guild channels and threads also need Krabb's
[channel allowlist](../../../krabb-docs/configuration.md#channel-policy).

See [shared setup](../../../krabb-docs/authentication.md#plugin-setup) for encrypted
storage, daemon activation, environment overrides, and service configuration.
The legacy `discord` keyring entry remains supported with `KRABB_KEYRING=1`.

See [Access](../../../krabb-docs/access.md) for what each sender may do.

## Commands

On its first poll the plugin registers Krabb's shared commands as Discord application
commands; Discord can take a while to show new commands in clients. Each command
takes optional `arguments`, answers privately with a short receipt, and replies in the
conversation. Typed commands such as `/status` also work. See
[Conversation Commands](../../../krabb-docs/commands.md#conversation-commands).

## Messages And Media

While a reply is being prepared, the plugin uses Discord's native typing
indicator in the destination DM, channel, or thread. Typing comes in bursts
with pauses of twelve to eighteen seconds, longer than Discord's ten-second
indicator. Indicator failures do not prevent the reply.

The plugin receives `MESSAGE_CREATE` events through the Gateway, answers
heartbeats, ignores bot authors, normalizes text and attachments, and sends replies through the REST
API. Gateway session state is persisted under `KRABB_HOME` and advances only
after the host acknowledges an accepted event. Outgoing text is split at
Discord's message limit; `edit` updates the first existing message and sends
any remaining chunks to the same channel or thread. The host sends separate progress
for tool work and slow turns, shows typing until completion, and delivers
final answers as fresh messages so completion can trigger a notification. Progress
failures do not block final delivery.
`KRABB_DISCORD_GATEWAY_URL` and `KRABB_DISCORD_INTENTS` are optional
overrides for local integration tests.

Image, voice-message audio, and file attachments, plus stickers and link-preview
images such as GIF picker results, are downloaded through opaque references into
the private `KRABB_MEDIA` cache; files are read as described in the
[plugin guide](../../../krabb-handbook/plugins.md). Preview images come through
Discord's image proxy and are fetched without the bot token. The plugin
expires files after 24 hours and evicts oldest files before storage to keep the
cache within 64 MiB, or `limits.cache_mebibytes`, and 256 files. Cleanup failures reject storage; the protected
session image directory is preserved. The plugin
supports attachment uploads, but the current daemon sends generated replies as
text. Direct messages work once the channel is configured; guild channels and threads also
require the channel allowlist.
A missing heartbeat acknowledgement closes the Gateway connection so the next
poll reconnects. A nonresumable session rejection clears the old session before
identifying again. Gateway connection establishment has a ten-second deadline.

## Formatting

The handshake advertises `formats: ["markdown"]`. Requests with
`format: "markdown"` are rendered as Discord Markdown, escaping literal punctuation, retaining links and code fences, and disabling generated mentions.
Requests without this field keep their existing text semantics. Unsupported
Markdown structures remain readable text. The runtime preserves source Markdown
for scheduled deliveries and retries.

Explicit HTTP 429 message rejections are retried at most twice using Discord's
`retry_after` delay (or `Retry-After` header), up to five seconds per wait. Only
the rejected operation is retried; delivered chunks and uncertain requests are
not replayed automatically.

Discord replies preserve quoted bot or user text; references outside the current channel are marked unavailable.
Missing reference text is marked unavailable; replies do not change sender permissions.
