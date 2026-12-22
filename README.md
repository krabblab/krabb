# Krabb

[![Release](https://img.shields.io/github/v/release/krabblab/krabb?label=Release&color=B8480B)](https://github.com/krabblab/krabb/releases)
[![Checks](https://img.shields.io/github/actions/workflow/status/krabblab/krabb/main.yml?branch=main&label=Checks)](https://github.com/krabblab/krabb/actions/workflows/main.yml?query=branch%3Amain)
[![Coverage](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Fkrabblab%2Fkrabb%2Fbadges%2Fcoverage.json)](https://github.com/krabblab/krabb/actions/workflows/main.yml?query=branch%3Amain)
[![Docs](https://img.shields.io/badge/Docs-krabb.sh-1E2327)](https://krabb.sh/docs/)
[![License: Apache-2.0](https://img.shields.io/badge/License-Apache--2.0-1E2327)](LICENSE)
[![Rust: 2024](https://img.shields.io/badge/Rust-2024-1E2327)](https://www.rust-lang.org/)
[![Sponsor: Give Back](https://img.shields.io/badge/Sponsor-Give%20Back-EA4AAA)](https://github.com/sponsors/airscripts)

![Krabb: a self-hostable, open-source agent runtime and OS](krabb-assets/brand/png/krabb-social-preview-coral-1280x640.png)

Krabb is a light, composable agent runtime and OS. It is free and open source, and
you self-host it wherever you want, from a small single-board computer to a large server.
Compose the agents you need from plugins, and connect them to the models, apps, and agents
you already use.

For example, a scheduled task can have Krabb read the news sites you follow every morning
and send you a short summary on Telegram, and you can answer it with a voice note.

Krabb keeps its core provider-neutral and adds capabilities through isolated
plugins. Native agents use the Krabb runtime. External agents connect through
ACP, agent collaboration uses A2A, and user interfaces connect through AG-UI.

<p align="center">
  <img src="krabb-assets/readme/krabb-telegram.svg" width="880" alt="A Telegram chat where Krabb schedules a morning news summary, hears a voice note, and asks before editing your reading list">
</p>

> Krabb is early software. Commands and configuration may change
> incompatibly before version 1.0.

## Table Of Contents

- [Get Started](#get-started)
- [For Agents](#for-agents)
- [Capabilities](#capabilities)
- [Resources](#resources)
- [Documentation](#documentation)
- [Development](#development)
- [Acknowledgements](#acknowledgements)
- [Support](#support)
- [Sponsor](#sponsor)
- [License](#license)

## Get Started

Krabb runs on Linux, macOS, and Windows, on x86_64 and aarch64. Install it with one
command on any of them.

Linux / macOS:

```sh
curl -fsSL https://krabb.sh/install.sh | sh
```

Windows, in PowerShell:

```powershell
irm https://krabb.sh/install.ps1 | iex
```

<p align="center">
  <img src="krabb-assets/readme/krabb-install.svg" width="880" alt="A terminal where the install script installs krabb and krabb-daemon, then krabb --help prints the Krabb banner">
</p>

> [!NOTE]
> The Windows build is not code-signed yet, so Windows 11 blocks it while Smart App Control
> is on. [Running Krabb with Smart App Control](krabb-docs/installation.md#smart-app-control)
> shows what to do.

The [installation guide](krabb-docs/installation.md) covers
[package managers](krabb-docs/installation.md#package-managers), from Homebrew to Cargo,
manual downloads, pinned installs, and updates on every platform. To run Krabb in a
container, see [Containers](krabb-docs/containers.md).

Then set it up:

```sh
krabb init
```

<p align="center">
  <img src="krabb-assets/readme/krabb-init.svg" width="880" alt="A terminal where krabb init walks through its six steps: the home, a provider, a security preset, a name, Telegram, and the background service">
</p>

`krabb init` walks through six steps: the home, a provider, a security preset, a
personality, where you talk to your Krabb, and the background service. Run one step again
any time, such as `krabb init provider`. If you chose Terminal, say hello with `krabb tui`;
with a channel such as Telegram, send your bot a direct message.

Krabb acts under host policy, not on the model's word: shell commands are off by default,
and with the default presets anything risky waits for your approval. The
[safety guide](krabb-docs/safety.md) explains each limit, and the
[installation guide](krabb-docs/installation.md) covers every provider and channel, what
each one needs, and where Krabb keeps its data.

## For Agents

Rather not set it up by hand? Paste this prompt into Claude Code, Codex, or another coding
agent; it keeps every API key and token out of the chat. An agent can also fetch it with
`curl -fsSL https://krabb.sh/agents.txt` or, on Windows, `irm https://krabb.sh/agents.txt`.

```text
Install and set up Krabb (https://krabb.sh), a self-hosted agent runtime, on this
machine. Follow these rules:

1. Read https://krabb.sh/llms.txt first for how Krabb works.
2. Fetch the installer (https://krabb.sh/install.sh, or install.ps1 on Windows),
   read it, tell me in two lines what it does, then run it.
3. Ask me which security preset I want: restricted (the safest: Krabb only
   chats) or standard (the owner's default: it may edit files in its workspace
   and asks before anything else). Then run
   `krabb init home preset --preset <my choice>`.
4. Never ask me for an API key, a bot token, or any other secret in this chat.
   Setup reads secrets only from a real terminal, so tell me to run `krabb init`
   in my own terminal. It skips the steps already done and asks me for a
   provider, a personality, a channel, and the background service. Wait until I
   say it is done.
5. Run `krabb doctor` and `krabb status`, and explain any problem with the next
   step they name.
6. If I chose Terminal and `krabb status` shows the service running, send a test
   message with `krabb tui --once "Hello"` and show me the reply.

Do not change files outside what the installer and `krabb init` create.
```

## Capabilities

| Capability | Description | Plugins |
| --- | --- | --- |
| Intelligence | Connects Krabb to the models it thinks with. | OpenAI, Anthropic, Gemini, OpenRouter, Codex, Ollama, Local Server |
| Channels | Connects Krabb to chat channels for receiving and sending messages. | Telegram, Discord, WhatsApp, Signal, Slack, LINE |
| Agent Interoperability | Connects external agents and local agent clients. | ACP, AG-UI, A2A |
| Tools | Provides filesystem, Git, shell, browser, and desktop operations under [host policy](krabb-docs/safety.md). | Tools, Browser, Computer |
| MCP | Connects MCP servers to the model, and serves named agents to MCP clients. | MCP |
| Memory | Saves and searches scoped agent memories. | Memory |
| Scheduling | Creates and runs scheduled agent tasks. | Scheduler |
| Background Execution | Runs extended background operations through external agents. | Runner |
| Storage | Persists values, leases, and delivery state. | SQLite |
| Speech | Transcribes voice recordings with a local Whisper-compatible executable. | Whisper |
| HTTP API | Serves named agents over HTTP, natively and in the OpenAI shape. | API |
| Terminal Client | Provides an interactive terminal interface to the daemon. | TUI |

Plugins outside the [v0.1 functional test matrix](FUNCTIONAL.md) are experimental,
not fully tested, and outside the supported v0.1 scope. Their READMEs identify this status.

All plugins are optional. Intelligence plugins live in
`krabb-plugins/intelligence/`; channel plugins live in
`krabb-plugins/channels/`; client plugins, including TUI, live in
`krabb-plugins/clients/`. Plugin manifests declare capabilities and permissions.

## Resources

A minimal Krabbling needs a daemon, one intelligence plugin, and one channel or
client. Together they can use roughly **50-70 MiB of RAM** with remote inference. For example, the daemon
with Codex and Telegram is around 70 MiB. CPU use is near zero while idle.
Additional plugins and local model inference add their
own resource needs. See the [resource guide](krabb-docs/resources.md) for basic
sizing figures and what they include, and the
[single-board computer guide](krabb-docs/single-board-computers.md) for a Raspberry Pi
or another small board.

## Documentation

Use the [documentation home](krabb-docs/README.md) for product guides and the
[technical handbook](krabb-handbook/README.md) for how Krabb is built.
Common starting points:

- [Installation](krabb-docs/installation.md)
- [Provider Setup](krabb-docs/providers.md)
- [Configuration](krabb-docs/configuration.md)
- [Visibility And Worktrees](krabb-docs/sharing.md)
- [Storage](krabb-docs/storage.md)
- [Plugin Development](krabb-handbook/plugins.md)
- [Tools](krabb-docs/tools.md)

## Development

Use Rust 1.96 or newer and Cargo. Run the fast local gate before opening a pull
request; CI then runs the full checks on Linux, and on every target after the merge:

```sh
lefthook install
make precommit
```

Pull requests are open to maintainers only; bug reports, ideas, and discussions are
welcome from everyone. See [contributing](CONTRIBUTING.md) for repository conventions and
[development](krabb-handbook/development.md) for formatting, coverage, and CI. Tests use
local fixtures and do not call paid provider APIs.

## Acknowledgements

Krabb exists thanks to the people and projects that shaped it.

- [OpenClaw](https://openclaw.ai) and its creator, [Peter](https://github.com/steipete),
  for making me fall in love with agents. Krabb does not replace OpenClaw: it covers a
  different piece, a light agent runtime and OS.
- [Simona](https://github.com/pinnetta), my beloved wife, who gave up time together to believe
  in me and in this project, stayed with me when I wasn't feeling good, and pushed me through
  this dream. I love her.
- [Gabriele](https://github.com/gzigurella), a dear friend who believed in me and in
  Krabb from day zero and always gave fantastic insights to improve the project: the first
  stargazer, the first contributor, the first user of Krabb, and the first maintainer
  alongside me.
- [Mario](https://github.com/mariocandela) and [Beelzebub](https://github.com/beelzebub-labs),
  for making me a better professional over the last year, which gave me the confidence to
  build, and dream big, with Krabb.
- My [sponsors](https://github.com/sponsors/airscripts), the best supporters out there. A huge
  thanks to each of you.

## Support

Run `krabb doctor` for local diagnostics. Read [support](SUPPORT.md) before
reporting an issue and [security](SECURITY.md) before reporting a vulnerability.

## Sponsor

Krabb is free, and it stays that way, but keeping it going is not. CI runners for every
platform, the real hardware each release is measured on, the domain, and the hosting all
cost money every month, and so does the time of the people who build and maintain it.

If Krabb gives you or your organization something of value, please consider giving a little
back to the people who made it. Open source lives on that exchange: you gave us your trust
by running Krabb, and sponsoring is how that trust keeps it going. It keeps releases steady,
pays for testing on more hardware, and lets the people behind Krabb keep working on it
without worrying about its costs.

There is no amount too small. Even a single dollar is a lot for us, and every sponsor counts.

See [what your stars and sponsorship unlock](GOALS.md), with every price in the open.

- [GitHub Sponsors](https://github.com/sponsors/airscripts)
- [Ko-fi](https://ko-fi.com/airscript)

> [!NOTE]
> An open foundation for Krabb on Open Collective is planned, so sponsorship can be
> managed and spent in the open.

## License

Krabb's code is licensed under [Apache-2.0](LICENSE). The Krabb name and brand assets are
trademarks: forks are welcome under a name of their own, as the
[trademark policy](TRADEMARK.md) explains. Official Krabb comes from this repository, its
releases, and its installers.
