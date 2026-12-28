# Telegram

The Telegram plugin receives messages with long polling and sends replies
through the Bot API. Install it with:

```sh
curl -fsSL https://krabb.sh/install.sh | sh -s -- telegram
```

- [Setup](#setup)
- [Messages And Media](#messages-and-media)
- [Replies](#replies)

## Setup

Create a bot and obtain its token using the
[Telegram bot tutorial](https://core.telegram.org/bots/tutorial), then run:

```sh
krabb telegram setup
```

Enter the bot token at `KRABB_TELEGRAM_TOKEN`. Telegram uses long polling, so
no public webhook is needed. During an active response, the runtime requests
one-second server polls so progress and control receipts can share the
connection.

The bot answers nobody until the configuration says who may write. Make yourself its owner
with your numeric user ID, restart Krabb, then send the bot a direct message to test the
reply:

```sh
krabb config set channels.telegram.owner=<your ID>
krabb service restart
```

See [shared setup](../../../krabb-docs/authentication.md#plugin-setup) for encrypted
storage, daemon activation, environment overrides, and service configuration;
see [channel policy](../../../krabb-docs/configuration.md#channel-policy) for group access;
see [Access](../../../krabb-docs/access.md) for what each sender may do.
The legacy `telegram` keyring entry remains supported with `KRABB_KEYRING=1`.

## Commands

On its first poll the plugin registers Krabb's shared commands with Telegram's
command menu. In groups, `/status@your_bot` reaches only the bot it names. See
[Conversation Commands](../../../krabb-docs/commands.md#conversation-commands).

## Messages And Media

The plugin normalizes private and group messages, topics, text, photos, GIFs,
stickers, documents, and voice notes. Media downloads preserve raw bytes in the confined
cache; only textual Bot API responses are decoded as UTF-8.

- Images: PNG, JPEG, GIF, or WebP; up to 4 MiB total per turn. The selected
  model must support image input.
- GIFs and stickers: GIF files and static stickers are sent as images; MP4
  GIFs and animated stickers send Telegram's preview frame. Video is not read.
- Documents: images, PDF text, and UTF-8 text or code files. Text beyond 64 KiB
  per file is cut off, and scanned PDFs without a text layer are skipped.
- Voice and audio files: up to 4 MiB, or `limits.attachment_mebibytes`, and require the optional speech plugin.
  Raw audio is removed after transcription.
- Videos and video notes are reported to Krabb without being downloaded.

Media is downloaded into `KRABB_MEDIA`, or `KRABB_HOME/data/media` by default.
Cached files older than 24 hours are removed; oldest files are also evicted before
downloads are stored to keep the cache within 64 MiB, or `limits.cache_mebibytes`, and
256 files. Storage is
rejected if cache cleanup fails. Durable session images are kept
in the session's protected media area.

## Replies

The handshake advertises `formats: ["markdown"]`. Markdown sends and edits render
as plain text plus Telegram message entities, retaining bold, italic, strikethrough,
links, inline code, preformatted code, and quotes. No parse mode is needed. Entity
ranges use UTF-16 units and are clipped and rebased when messages split. Requests
without `format: "markdown"` retain their existing plain-text semantics. Streaming
`draft` requests render only the first chunk; final delivery sends overflow once.
An explicit Telegram “message is not modified” response counts as an unchanged
edit, allowing final overflow delivery to continue without replaying the edit.

Outgoing text is split at Telegram's message limit. An `edit` updates the first
message and sends any remaining chunks in the same topic.
While working, Krabb sends a best-effort typing indicator to the same chat and
topic in bursts with pauses of seven to thirteen seconds, longer than Telegram's
five-second indicator, until the turn ends. Tool work and slow turns receive a
separate progress message. Completed answers arrive as fresh messages, split at the
message limit, so completion can trigger a notification. Typing or progress failures
do not block the final answer.

Explicit rate-limit rejections with `retry_after` of at most five seconds are
retried at most twice, for the current API operation only. Longer delays and
ambiguous transport failures are reported to the host without automatic replay.
Malformed success responses fail instead of acknowledging delivery. Error
messages include the status/code and retry delay, not arbitrary upstream text.
See [deployment validation](../../../krabb-docs/providers.md#deployment-validation).

Telegram replies preserve reply identity, sender and the selected quote, text or caption.
Missing reference text is marked unavailable; replies do not change sender permissions.
