# Webhooks

WhatsApp and LINE deliver messages by calling an HTTPS address you give them.
Their plugins listen on a local address and need a public HTTPS address that forwards to it.

## What The Listener Does

Every webhook channel uses the same listener:

- It listens once the configuration names the channel, such as with its `owner`. Until then
  the channel is [closed](configuration.md#who-can-talk).
- It listens on a local address: `127.0.0.1:8787` for WhatsApp and `127.0.0.1:8791` for
  LINE by default.
- It reads at most 16 KiB of headers and a bounded body, and gives each request 10 seconds.
- It checks each request's signature with the channel's secret. Unsigned or badly signed
  requests get 400 and are logged by their reason, never their content.
- It answers the provider's verification handshake, such as Meta's verification token.
  LINE's **Verify** button sends a signed request with no messages, which gets 200.
- It saves verified messages before it answers 200, so a crash never loses one. Krabb
  removes each one after it has it.
- It drops a message it already received, so a provider's retry never repeats a reply.
- When too many messages wait, it answers 503, and the provider tries again later.

A plain browser visit to the address gets 400, since it carries no signature or handshake.
That alone does not mean the listener is broken.

## Expose It

Keep the listener on `127.0.0.1`, and let one of these carry HTTPS to it. Each gives you a
public `https://` address to enter in the provider's webhook settings.

### A Tunnel

A tunnel needs no open port or certificate, and works behind a home router.

- [Cloudflare Quick Tunnels](https://developers.cloudflare.com/tunnel/get-started/quick-tunnels/)
  give a temporary address for trying a channel: `cloudflared tunnel --url http://127.0.0.1:8787`.
  The address changes each time, so use a named tunnel for ongoing use.
- [Tailscale Funnel](https://tailscale.com/kb/1223/funnel) gives a stable address on your
  tailnet's domain: `tailscale funnel 8787`.

### A Reverse Proxy

On a server with a domain, a reverse proxy that already serves HTTPS can forward one path.
With [Caddy](https://caddyserver.com/docs/caddyfile/directives/reverse_proxy), which gets
the certificate for you:

```text
krabb.example.com {
    reverse_proxy /whatsapp* 127.0.0.1:8787
    reverse_proxy /line* 127.0.0.1:8791
}
```

With nginx and a certificate you manage:

```text
location /whatsapp {
    proxy_pass http://127.0.0.1:8787;
    client_max_body_size 4m;
}
```

Forward the request unchanged: the signature covers the exact body.

## Change The Address

Each channel's setup asks for its listen address: `KRABB_WHATSAPP_LISTEN` or
`KRABB_LINE_LISTEN`. Use
another port when one is taken, and restart the channel so it listens there.
