---
title: Welcome Krabb
date: 2026-12-17
summary: Three months ago Krabb was an idea. Today it is an agent runtime and OS you can install in one line. Here is what it is, how it got here, and why a crab.
author: airscripts
tags: [release, community]
cover:
  variant: release
  kicker: RELEASE · v0.1
---

Every agent needs somewhere to live. Most of them rent. They run on someone else's cloud,
with someone else's keys, under someone else's idea of what they are allowed to touch.

Krabb is for the agents you would rather keep at home. It moves into your machine, brings its
own shell, and asks before it pinches anything.

Today Krabb gets its first release, a website, a mascot, and this blog. So pull up a rock.
This is the story so far.

## Table Of Contents

- [What Krabb Is](#what-krabb-is)
- [Why We Built It](#why-we-built-it)
- [Three Months, Start to Shell](#three-months-start-to-shell)
- [What Ships in v0.1](#what-ships-in-v01)
- [Meet Pinch](#meet-pinch)
- [Crab Trivia, Krabb Edition](#crab-trivia-krabb-edition)
- [What Is Still Soft](#what-is-still-soft)
- [What Comes Next](#what-comes-next)
- [Get Started](#get-started)
- [Thank You](#thank-you)

## What Krabb Is

Krabb is a self-hosted agent runtime and OS. The runtime hosts your agents, and the OS
governs them: what they may touch, what they share, and what waits for your approval. You
install it on a laptop, a server, or a single-board computer, and your agents live there, on
your terms.

It is built in three layers:

| Layer | What It Does |
| --- | --- |
| Core | A small Rust core that knows no provider, channel, or tool. It holds the turn loop, the policy, and the protocol. |
| Plugins | Everything else. Models, chat channels, tools, memory, and the scheduler are plugins, each in its own process, each declaring what it may do. |
| Runtime | The daemon that holds it together: conversations, saved tasks, approvals, roles, and who may see what, all of it surviving a restart. |

That last layer is the point. One agent can answer a question. A runtime and OS lets agents
live with you: on five chat channels at once, sharing memory and data only where you allow it,
calling other agents, and picking up their work after a reboot.

## Why We Built It

Agents got capable fast. The places they run did not keep pace. Too often, using an agent
means trusting a service you cannot inspect, handing over a key, and hoping the model keeps
to the tools you had in mind.

We wanted the opposite, so we wrote the rules down before writing much code:

- You are in charge. Krabb runs on your machine, with your keys, has no telemetry, and sends
  nothing anywhere you did not configure.
- The core stays small. A capability you did not install does not exist, and Krabb never
  quietly fakes one.
- Rules are enforced, not requested. Approvals, sandboxes, and limits hold in code. Prompts
  guide the model, but they never guard the door alone.
- Everything is bounded. Every request, file, history, and wait has a limit, and every limit
  is documented.
- It stays light. A minimal Krabb with remote inference uses roughly 50–70 MiB of RAM and
  almost no CPU while idle, so a Raspberry Pi is plenty.

## Three Months, Start to Shell

| Date | Milestone |
| --- | --- |
| September 17, 2026 | The idea, and the first commit on the same day. |
| November 21, 2026 | The first release candidate of v0.1. |
| December 17, 2026 | The first release, v0.1, codename Soft Shell. |

In between came the core, the plugin protocol, the providers and channels, the terminal
client, the scheduler, memory, and the sandboxes. Then fourteen release candidates, each one
installed on real machines, broken in new and creative ways, and fixed. Windows got the same
care as Linux and macOS, sandbox and all.

At the time of writing, that adds up to 225 merged pull requests, 188 closed issues, 26
plugins, and about a quarter of a million lines of Rust, tests included. Fourteen release
candidates may sound like a lot. Crabs molt many times before their shell sets, and we took
the hint.

## What Ships in v0.1

| Area | In Soft Shell |
| --- | --- |
| Install | Official installers for Linux, macOS, and Windows, on x86_64 and aarch64, with verified checksums. No Git, no Cargo, no source checkout. |
| Setup | `krabb init` guides you from nothing to a Krabb that answers. |
| Intelligence | Seven providers: OpenAI, Anthropic, Gemini, OpenRouter, Ollama, Codex, and any local OpenAI-compatible server. |
| Channels | Telegram, Discord, Slack, WhatsApp, and Signal, all at once, plus the terminal. |
| Agents | MCP, A2A, ACP, AG-UI, and an HTTP API with OpenAI-compatible routes, in both directions. |
| Capabilities | Tools, a browser, desktop control, memory, structured data, a scheduler, and local speech. |
| Safety | Security presets per role, approvals that hold in code, and shells confined by Landlock, the macOS sandbox, or a Windows AppContainer. |
| Personality | Shaped by asking, or with `krabb hatch`. |

Shell commands start switched off. A security preset for each role, channel, or client
decides what may run unasked, from `restricted` to `unrestricted`. Anything else waits for
your approval, and Always allow saves a rule so Krabb stops asking. Underneath it all sits a
built-in charter that keeps Krabb honest and careful, and no personality can remove it.

## Meet Pinch

Every runtime deserves a sidekick. Ours is Pinch: a wide, steady crab, curious, careful, and
a little cheeky. Pinch lives by one rule:

> **Ask first. Snap after.**

It is the same rule Krabb's approvals follow. That is why, whenever Krabb waits for your
answer, Pinch shows up with a round mouth and a question bubble.

A few things you should know about Pinch:

- It wears the K of the logo on its cheek. The scar is part of the character, so we never
  move it or mirror it. Pinch has never said how it got there.
- Its two big eyes peek over the shell and follow your pointer around the site.
- It has twelve moods, from waving hello to guarding the gate, and one of them, Lost, lives
  on our 404 page.

Say hello on [Pinch's page](/mascot/). It waves back.

## Crab Trivia, Krabb Edition

- Our release names follow a molt. A crab grows by shedding its shell, and the new one is soft
  until it hardens. So v0.1 is Soft Shell, v0.7 is Final Molt, and v1.0 is Hard Shell.
- Krabb's personality hatches. It keeps who it is in `KRAB.md` and how it works in `KLAW.md`,
  and the command that writes both from your own words is `krabb hatch`.
- Pinch has six legs. A real crab has eight, plus two claws. We rounded down for readability.
- When nothing is happening, Krabb uses almost no CPU. Pinch's Idle mood says the same thing
  with closed eyes and a single floating z.
- Plugins keep their protocol on standard output and everything else on standard error.
  Nobody talks with their claws full.

## What Is Still Soft

> [!NOTE]
> It is early. Commands and configuration may change before 1.0. Plugins outside the v0.1
> functional test matrix are experimental. The Windows build is not code-signed, so Smart
> App Control blocks it: use WSL, or a PC where it is off.

## What Comes Next

Each release has one topic and a name from the life of a crab:

| Release | Codename | About |
| --- | --- | --- |
| v0.2 | Steady Claw | Run, update, and recover Krabb with confidence. |
| v0.3 | Keen Eyestalk | Files, images, voice, and video in every conversation. |
| v0.4 | Tiny Pincer | Krabb on small boards and on every hardware it can reach, fast and lean. |
| v0.5 | Many Legs | Many agents working as one team, and with their peers. |
| v0.6 | Wide Carapace | Apps, plugins, and deployments built around Krabb. |
| v0.7 | Final Molt | Freeze the contracts and prove the whole system. |
| v1.0 | Hard Shell | A maintained promise of stability. |

Work on Steady Claw has already begun, with backups, restores, and safer updates. The
[roadmap](https://github.com/krabblab/krabb/blob/main/ROADMAP.md) has the full plan.

## Get Started

Install Krabb, and let `krabb init` take it from there:

```sh
curl -fsSL https://raw.githubusercontent.com/krabblab/krabb/main/install.sh | sh
krabb init
krabb tui
```

```powershell
irm https://raw.githubusercontent.com/krabblab/krabb/main/install.ps1 | iex
krabb init
krabb tui
```

The [docs](/docs/) cover everything after that. And if you like what you see, a star on
[GitHub](https://github.com/krabblab/krabb) helps more people find their way to the beach.

## Thank You

To [OpenClaw](https://openclaw.ai) and [Peter](https://github.com/steipete), for the spark.
To [Simona](https://github.com/pinnetta), who believed first and gave the most. To
[Gabriele](https://github.com/gzigurella), the first stargazer, contributor, user, and
maintainer. To [Mario](https://github.com/mariocandela) and
[Beelzebub](https://github.com/beelzebub-labs), for a year that built the confidence to dream
big. And to every [sponsor](https://github.com/sponsors/airscripts).

Welcome, Krabb. Ask first, snap after. See you at Steady Claw.
