This optional plugin uses the WhatsApp Cloud API. Install it with:

```sh
curl -fsSL https://krabb.sh/install.sh | sh -s -- whatsapp
```

## Setup

1. Follow [Meta's Cloud API setup guide](https://developers.facebook.com/documentation/business-messaging/whatsapp/get-started)
   to create the app and test number, obtain credentials, and verify your test recipient.
2. Run `krabb whatsapp setup` and enter the values below.
3. Make yourself the owner with your phone number, digits only with the country code, and
   restart Krabb. The webhook listens only once the channel has an owner:

   ```sh
   krabb config set channels.whatsapp.owner=<your number>
   krabb service restart
   ```

4. Complete Meta's webhook setup: forward a public HTTPS callback to Krabb's
   listener, use the same verification token, and subscribe to `messages`.
   Also [subscribe your app to the WhatsApp Business Account (WABA)](https://www.postman.com/meta/whatsapp-business-platform/request/ju40fld/subscribe-app-to-waba-s-webhooks),
   including when using a test number. Verify the subscription with
   [Meta's subscription list](https://www.postman.com/meta/whatsapp-business-platform/request/1950zr8/get-all-subscriptions-for-a-waba).
   Then send the test number a message from your verified recipient and check the reply.

| Setup prompt | Value |
| --- | --- |
| `KRABB_WHATSAPP_TOKEN` | Access token for your Meta app. Temporary test tokens expire. |
| `KRABB_WHATSAPP_APP_SECRET` | Your Meta app secret. |
| `KRABB_WHATSAPP_VERIFY` | A verification string you choose and also enter in Meta. |
| `KRABB_WHATSAPP_PHONE` | **Phone Number ID**, not the display telephone number or WABA ID. |
| `KRABB_WHATSAPP_GRAPH_URL` | Versioned Graph API base from Meta's request example. |
| `KRABB_WHATSAPP_LISTEN` | Press Enter for `127.0.0.1:8787`. |

[Webhooks](../../../krabb-docs/webhooks.md) explains how to give the listener a public
HTTPS address, with a tunnel or a reverse proxy, and what it checks. For ongoing use, keep
a stable callback URL.

If WhatsApp is already running, save the values and restart to release its listener:

```sh
krabb whatsapp setup --no-activate
krabb service restart
```

Update the CLI, daemon, and WhatsApp plugin together to get all six setup prompts.
See [shared setup](../../../krabb-docs/authentication.md#plugin-setup) for encrypted
storage, environment overrides, and matching the service's account and credential paths.
Setup saves these values without service-file edits; existing environment overrides
still take precedence. Other channels, including Telegram, can remain configured.

See [Access](../../../krabb-docs/access.md) for what each sender may do.

## Messages And Media

While a reply is being prepared, the plugin sends WhatsApp's native typing
indicator using the incoming message ID. This also marks that message as read.
WhatsApp keeps the indicator for 25 seconds and cannot clear it, so a visible
pause would look idle; Krabb refreshes it steadily instead of in bursts.
Indicator failures do not prevent the reply.

Inbound text, images, stickers, voice messages, videos, and documents are
normalized; documents are read as described in the
[plugin guide](../../../krabb-handbook/plugins.md). The plugin
can send all four content types, while the current daemon response path sends
generated replies as text. Verified webhook events are stored under
Media storage reserves space before writing: 64 MiB, or
`limits.cache_mebibytes`, 256 files, and a 24-hour
cache lifetime. Failed cleanup rejects the download instead of silently
exceeding the limits; protected session images are preserved.

## Formatting

The handshake advertises `formats: ["markdown"]`. Requests with
`format: "markdown"` are rendered as WhatsApp markup for bold, italic, strikethrough, monospace and quotes; link targets remain visible.
Requests without this field keep their existing text semantics. Unsupported
Markdown structures remain readable text. The runtime preserves source Markdown
for scheduled deliveries and retries.

WhatsApp quoted message IDs resolve from bounded session history, including sent text chunks after restart. HTTP 429 and native throughput or pair-rate rejections retry only the rejected operation, at most twice with waits bounded to six seconds.
Missing reference text is marked unavailable; replies do not change sender permissions.
