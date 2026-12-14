# AGENTS.md

## Scope

- Path: krabb-plugins/channels/line
- Parent: krabb-plugins
- Inheritance: additive

## Mission And Repository Map

Provide the LINE Messaging API channel through the shared local webhook listener,
with reply and push messages for text, and normalized images, audio, video, files,
and stickers.

## Non-Negotiables

- Verify every webhook's `x-line-signature` before an event is stored.
- Read only declared `KRABB_LINE_*` secrets and keep API URLs bounded.
- Never repeat a push: send each with its retry key, and use a reply token once.
- Confine downloaded media and never call LINE services in automated tests.

## Quick Start

```bash
cargo test --locked -p krabb-plugin-line
cargo build --locked -p krabb-plugin-line
```

## Implementation Conventions

Keep LINE wire payloads local, normalize webhook events before the host boundary,
and send plain text, since LINE shows no formatting.

## Testing And Validation

Use local webhook and HTTP fixtures for signatures, sources, reply and push
batches, retries, media downloads, malformed events, and API failures.

## Free Region

Keep LINE-specific webhook and Messaging API behavior here and update its README
when public media support changes.

## Further Context

See the parent plugin guidance and [README.md](README.md).

---

> Generated and maintained by [Agentskill](https://github.com/airscripts/agentskill).
> Do not touch this file. It is automatically managed by Agentskill.
