---
title: 'Krabb v0.1: Soft Shell'
date: 2026-12-05
summary: The first public release. Installers for six targets, a plugin for every capability, and approvals that hold in code.
author: airscripts
tags: [release]
cover:
  variant: release
  kicker: RELEASE · v0.1.0
---

Krabb is out. Soft Shell is a working single-agent Krabb on Linux, macOS, and Windows,
installed with one command. No Git, no Cargo, no source checkout.

## Why Krabb

Agents should run where you decide, with the keys you hold. Krabb is a small Rust core that
knows no provider, channel, or tool. Everything else is a plugin you install on purpose.

A minimal Krabb with remote inference uses roughly 50–70 MiB of RAM and almost no CPU while
idle, so a Raspberry Pi is plenty. It has no telemetry, and it sends nothing anywhere you did
not configure.

## What Ships

- Official installers for Linux, macOS, and Windows, on x86_64 and aarch64, with checksums
  verified.
- `krabb init`, five guided steps from nothing to a Krabb that answers.
- Seven intelligence providers, from OpenAI and Anthropic to Ollama and any local server.
- Five channels: Telegram, Discord, WhatsApp, Signal, and Slack.
- An HTTP API with OpenAI-compatible routes, so any service or device can call your Krabb.
- A TUI with tabs, approvals, highlighted code, and mouse support.
- A personality you shape by asking, or with `krabb hatch`.

```sh
curl -fsSL https://raw.githubusercontent.com/krabblab/krabb/main/install.sh | sh
krabb init
krabb tui
```

## Safe by Default

Shell commands start off. A security preset for each role, channel, or client decides what
runs unasked, from restricted to unrestricted. Everything else waits for your approval, and
Always allow saves a rule so Krabb stops asking.

A built-in charter keeps Krabb honest and careful. No personality can remove it.

## What Is Still Soft

> [!NOTE]
> It is early. Commands and configuration may change before 1.0. Plugins outside the v0.1
> functional test matrix are experimental. The Windows build is not code-signed, so Smart
> App Control blocks it: use WSL, or a PC where it is off.

## What Comes Next

v0.2, Steady Claw, is about running, updating, and recovering Krabb with confidence.
Backups, restores, and safer plugin updates are already landing on main. The
[roadmap](https://github.com/krabblab/krabb/blob/main/ROADMAP.md) has the full plan.

## Thank You

To [OpenClaw](https://openclaw.ai) and [Peter](https://github.com/steipete), for the spark.
To [Simona](https://github.com/pinnetta), who believed first and gave the most. To
[Gabriele](https://github.com/gzigurella), the first stargazer, contributor, user, and
maintainer. To [Mario](https://github.com/mariocandela) and
[Beelzebub](https://github.com/beelzebub-labs), for a year that built the confidence to dream
big. And to every [sponsor](https://github.com/sponsors/airscripts).
