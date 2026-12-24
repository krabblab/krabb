This optional plugin uses the LINE Messaging API. Install it with:

```sh
curl -fsSL https://krabb.sh/install.sh | sh -s -- line
```

## Setup

1. Follow [LINE's Messaging API guide](https://developers.line.biz/en/docs/messaging-api/getting-started/)
   to create a LINE Official Account and enable the Messaging API for it.
2. In the [LINE Developers Console](https://developers.line.biz/console/), open the channel
   and issue a long-lived channel access token under **Messaging API**. Copy the channel
   secret from **Basic settings**.
3. Run `krabb line setup` and enter the values below.
4. Make yourself the owner with **Your user ID** from the end of **Basic settings**, and
   restart Krabb. The webhook listens only once the configuration names the channel:

   ```sh
   krabb config set 'channels.line.owner="<your ID>"'
   krabb service restart
   ```

5. Give the listener a public HTTPS address, as [Webhooks](../../../krabb-docs/webhooks.md)
   explains. Under **Messaging API**, set it as the webhook URL, turn on **Use webhook**,
   and press **Verify**.
6. In the [LINE Official Account Manager](https://manager.line.biz/), turn off auto-reply
   and greeting messages, so only Krabb answers.
7. Add the account as a friend, send it a message, and check the reply.

| Setup prompt | Value |
| --- | --- |
| `KRABB_LINE_TOKEN` | The long-lived channel access token. |
| `KRABB_LINE_SECRET` | The channel secret, which signs each webhook request. |
| `KRABB_LINE_LISTEN` | Press Enter for `127.0.0.1:8791`. |

To use Krabb in groups, allow the account to join them under **Messaging API**, then add an
`allow` entry in [channel policy](../../../krabb-docs/configuration.md#channel-policy).

## Replies And The Monthly Quota

LINE has two ways to send, and only one of them is free:

- **Replies** answer a message for free, but only shortly after it arrives. Krabb replies
  this way when its answer is ready within about 50 seconds.
- **Push messages** count against your account's monthly message quota. Krabb pushes an
  answer that takes longer, and anything it starts itself, such as scheduled runs and late
  task results.

The free quota depends on your plan and region; see
[LINE's message types](https://developers.line.biz/en/docs/messaging-api/sending-messages/)
and the usage under **Insights** in the Official Account Manager. When the quota runs out, LINE
refuses push messages, and Krabb reports the failed delivery.

## What It Supports

- Private chats, groups, and multi-person chats.
- Text, images, voice messages, audio, and files. Videos are noted but not read yet, and
  stickers arrive as their keywords, since LINE gives bots no sticker image.
- Text replies, with Markdown shown as plain text.
- The loading animation while Krabb works, in private chats only, since LINE shows it nowhere
  else.
