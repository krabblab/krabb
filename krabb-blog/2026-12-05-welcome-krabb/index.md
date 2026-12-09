---
title: Welcome Krabb
date: 2026-12-05
summary: The story of Krabb, an agent runtime you own. What it is, how it went from one commit to v0.1 Soft Shell in 79 days, and why a crab.
author: airscripts
tags: [release, community]
cover:
  variant: release
  kicker: HELLO · v0.1.0
  pinch: celebrating
---

Every agent needs somewhere to live. Most of them rent: someone else's cloud, someone
else's keys, someone else's rules about what they may touch.

Krabb is the other option. It moves into your machine, brings its own shell, and asks before
it pinches anything.

Today it has a name, a mascot, a first release, and this blog. Pull up a rock. Here is the
whole story.

## Table Of Contents

- [What Krabb Is](#what-krabb-is)
- [Why We Built It](#why-we-built-it)
- [From One Commit to Soft Shell](#from-one-commit-to-soft-shell)
- [What Ships in v0.1](#what-ships-in-v01)
- [Meet Pinch](#meet-pinch)
- [Crab Trivia, Krabb Edition](#crab-trivia-krabb-edition)
- [What Is Still Soft](#what-is-still-soft)
- [What Comes Next](#what-comes-next)
- [Get Started](#get-started)
- [Thank You](#thank-you)

## What Krabb Is

Krabb is a self-hosted agent runtime: a small operating system for your agents. You install
it on a laptop, a server, or a single-board computer, and it runs your agents there, on your
terms.

| Layer | What It Does |
| --- | --- |
| **Core** | A small Rust core that knows no provider, channel, or tool. It holds the turn loop, the policy, and the protocol. |
| **Plugins** | Everything else. Models, chat channels, tools, memory, and the scheduler are plugins, each in its own process, declaring its permissions, installed only when you ask. |
| **Runtime** | The daemon that keeps it all together: conversations, saved tasks, approvals, roles, and who may see what, all durable across restarts. |

A single agent answers questions. A runtime is what lets agents live with you: on five chat
channels at once, sharing memory and data only where you grant it, calling outside agents,
and picking work back up after a reboot.

## Why We Built It

Agents got capable fast. The places they run did not keep up. Too often, an agent means a
hosted service you cannot inspect, a key you hand over, and a tool list you hope the model
respects.

We wanted the opposite, and wrote it down as rules before writing much code:

- **You are in charge.** Krabb runs on your machine, with your keys. It has no telemetry and
  sends nothing anywhere you did not configure.
- **Small core, optional plugins.** A capability you did not install does not exist. Krabb
  never quietly fakes one.
- **Enforced, not requested.** Approvals, sandboxes, and limits hold in code. Prompts guide
  the model, they never guard the door alone.
- **Bounded.** Every request, file, history, and wait has a limit, and every limit is
  documented with its value.
- **Light.** A minimal Krabb with remote inference uses roughly 50–70 MiB of RAM and almost
  no CPU while idle. A Raspberry Pi is plenty.

## From One Commit to Soft Shell

| When | What Happened |
| --- | --- |
| **2026-09-17** | The first commit: the project foundation, its automation, and the agent foundation, all on day one. |
| **Autumn** | The core, the plugin protocol, the first providers and channels, then the TUI, the scheduler, memory, and the sandboxes. |
| **2026-11-21** | `v0.1.0-rc.1`, the first release candidate. |
| **Two weeks** | Fourteen release candidates. Each one was installed, broken, and fixed on real machines, Windows included. |
| **2026-12-05** | `v0.1.0`, codename **Soft Shell**. |

Seventy-nine days from an empty repository to a release you can install with one command.
By the time of writing, that is 225 merged pull requests, 188 closed issues, 26 plugins, and
about a quarter of a million lines of Rust, tests included.

> [!NOTE]
> Fourteen release candidates sounds like a lot. Crabs molt many times before their shell
> sets. We are just being thorough.

## What Ships in v0.1

| Area | In Soft Shell |
| --- | --- |
| **Install** | Official installers for Linux, macOS, and Windows, on x86_64 and aarch64, with verified checksums. No Git, no Cargo, no source checkout. |
| **Setup** | `krabb init` takes you from nothing to a Krabb that answers, in guided steps. |
| **Intelligence** | Seven providers: OpenAI, Anthropic, Gemini, OpenRouter, Ollama, Codex, and any local OpenAI-compatible server. |
| **Channels** | Telegram, Discord, Slack, WhatsApp, and Signal, all at once, plus the terminal. |
| **Agents** | MCP, A2A, ACP, AG-UI, and an HTTP API with OpenAI-compatible routes, in both directions. |
| **Capabilities** | Tools, a browser, desktop control, memory, structured data, a scheduler, and local speech. |
| **Safety** | Security presets per role, approvals that hold in code, and shells confined by Landlock, the macOS sandbox, or a Windows AppContainer. |
| **Personality** | Shaped by asking, or with `krabb hatch`. |

Shell commands start off. A security preset for each role, channel, or client decides what
runs unasked, from `restricted` to `unrestricted`. Everything else waits for your approval,
and **Always allow** saves a rule so Krabb stops asking. A built-in charter keeps Krabb
honest and careful, and no personality can remove it.

## Meet Pinch

Every runtime deserves a sidekick. Ours is **Pinch**: a wide, steady crab, curious, careful,
and a little cheeky.

Pinch lives by one rule:

> **Ask first. Snap after.**

It is the same rule Krabb's approvals follow, which is why Pinch's Asking mood, a round mouth
and a question bubble, is the face of waiting for your answer.

- **The scar.** Pinch wears the K of the logo on its cheek. It is part of the character, so
  never move it, mirror it, or ask how it happened. Pinch will not say.
- **The eyes.** Two big eyes peek over the shell and follow your pointer around the site.
- **The moods.** Twelve of them, from Hello and Happy to Guarding, Reading, and Lost, which
  you will meet on our 404 page.

Say hello on [Pinch's page](/mascot/). It waves back.

## Crab Trivia, Krabb Edition

- **Codenames molt too.** A crab grows by shedding its shell, and the new one is soft until
  it hardens. So v0.1 is **Soft Shell**, v0.7 is **Final Molt**, and v1.0 is **Hard Shell**.
- **Its personality hatches.** Krabb keeps who it is in `KRAB.md` and how it works in
  `KLAW.md`. The command that writes them from your own words is, naturally, `krabb hatch`.
- **Pinch has six legs.** A real crab has eight walking legs and two claws. We rounded down
  for readability.
- **Idle means asleep.** When nothing is happening, Krabb uses almost no CPU. Pinch's Idle
  mood is the same idea: eyes closed, one floating z.
- **Plugins mind their manners.** A plugin's standard output carries protocol messages only,
  and everything else goes to standard error. No talking with your claws full.

## What Is Still Soft

> [!NOTE]
> It is early. Commands and configuration may change before 1.0. Plugins outside the v0.1
> functional test matrix are experimental. The Windows build is not code-signed, so Smart
> App Control blocks it: use WSL, or a PC where it is off.

## What Comes Next

Each release has one topic and a crab-shaped name:

| Release | Codename | About |
| --- | --- | --- |
| **v0.2** | Steady Claw | Run, update, and recover Krabb with confidence. |
| **v0.3** | Keen Eyestalk | Files, images, voice, and video in every conversation. |
| **v0.4** | Tiny Pincer | Krabb on small boards and on every hardware it can reach, fast and lean. |
| **v0.5** | Many Legs | Many agents working as one team, and with their peers. |
| **v0.6** | Wide Carapace | Apps, plugins, and deployments built around Krabb. |
| **v0.7** | Final Molt | Freeze the contracts and prove the whole system. |
| **v1.0** | Hard Shell | A maintained promise of stability. |

Backups, restores, and safer updates for Steady Claw are already landing. The
[roadmap](https://github.com/krabblab/krabb/blob/main/ROADMAP.md) has the full plan.

## Get Started

Install Krabb, then let `krabb init` walk you through the rest:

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

The [docs](/docs/) cover everything after that, and a [GitHub](https://github.com/krabblab/krabb)
star helps more people find their way to the beach.

## Thank You

To [OpenClaw](https://openclaw.ai) and [Peter](https://github.com/steipete), for the spark.
To [Simona](https://github.com/pinnetta), who believed first and gave the most. To
[Gabriele](https://github.com/gzigurella), the first stargazer, contributor, user, and
maintainer. To [Mario](https://github.com/mariocandela) and
[Beelzebub](https://github.com/beelzebub-labs), for a year that built the confidence to dream
big. And to every [sponsor](https://github.com/sponsors/airscripts).

Welcome, Krabb. Ask first, snap after, and see you at Steady Claw.
