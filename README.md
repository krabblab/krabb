# Krabb

[![Main](https://github.com/krabblab/krabb/actions/workflows/main.yml/badge.svg)](https://github.com/krabblab/krabb/actions/workflows/main.yml)
[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-1E2327.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-2024-FF6F2C.svg)](https://www.rust-lang.org/)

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

## Quick Start

Install Krabb on Linux or macOS, then set it up:

```sh
curl -fsSL https://krabb.sh/install.sh | sh
krabb init
```

[Get Started](#get-started) covers Windows, manual downloads, and each setup step.

## Table Of Contents

- [Quick Start](#quick-start)
- [Get Started](#get-started)
- [Capabilities](#capabilities)
- [Resources](#resources)
- [Documentation](#documentation)
- [Development](#development)
- [Acknowledgements](#acknowledgements)
- [Support And License](#support-and-license)

## Get Started

Krabb builds for Linux, macOS, and Windows on x86_64 and aarch64. A platform is
experimental until its row in [COMPATIBILITY.md](COMPATIBILITY.md) is complete.

Install the CLI and daemon on Linux or macOS:

```sh
curl -fsSL https://krabb.sh/install.sh | sh
```

<p align="center">
  <img src="krabb-assets/readme/krabb-install.svg" width="880" alt="A terminal where the install script installs krabb and krabb-daemon, then krabb --help prints the Krabb banner">
</p>

On Windows, in PowerShell:

```powershell
irm https://krabb.sh/install.ps1 | iex
```

> [!NOTE]
> Krabb's Windows build is not code-signed, so Windows 11's Smart App Control blocks it, and
> the installer stops on a PC where it is on. Use Krabb in WSL with the Linux installer
> above, or on a PC where Smart App Control is off (Windows Security, App & browser control).

The installer puts `krabb` and `krabb-daemon` in `~/.local/bin`, or
`%LOCALAPPDATA%\Krabb\bin` on Windows, where it is also added to your `PATH`. If your
shell then reports `command not found: krabb`, add the line the installer printed to
your shell profile, such as `~/.zshrc`, and open a new terminal. Once Krabb is installed,
update it with `krabb update`; the installer refuses to install over it, and a clean
install starts with [uninstalling](krabb-docs/workflows.md#uninstall), which keeps your
home. To install one exact release, as in CI, use its [pinned installer](krabb-docs/workflows.md#pinned-installs).

To install without running a script, download the archive for your platform from
[GitHub Releases](https://github.com/krabblab/krabb/releases) and follow
[Manual Download](krabb-docs/workflows.md#manual-download). Archives are named
`krabb-core-v<version>-<target>`, with these targets:

- Linux: `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu` (`.tar.gz`)
- macOS: `x86_64-apple-darwin`, `aarch64-apple-darwin` (`.tar.gz`)
- Windows: `x86_64-pc-windows-msvc`, `aarch64-pc-windows-msvc` (`.zip`)

Then set it up:

```sh
krabb init
```

<p align="center">
  <img src="krabb-assets/readme/krabb-init.svg" width="880" alt="A terminal where krabb init walks through its six steps: the home, a provider, a security preset, a name, Telegram, and the background service">
</p>

`krabb init` guides you through six steps: the home, an intelligence provider, a
security preset, a personality, where you talk to your Krabb, and the background
service. Run only the steps you need, such as `krabb init provider`, and run it again
any time to continue or change one. `krabb status` lists each plugin's state and the
next command to run.

If you chose Terminal during `krabb init`, send your first message once the service
is running:

```sh
krabb tui
```

`krabb tui --once "Hello"` sends one message and prints the reply. With a channel
such as Telegram, send your bot a direct message; groups first need an `allow`
entry in the [channel policy](krabb-docs/configuration.md#channel-policy).

Remote inference sends your conversation to a hosted provider and needs an account
with a key or sign-in. Local inference runs a model on a server you control, with Ollama
or any OpenAI-compatible engine, such as llama.cpp, vLLM, or LM Studio. It keeps
conversations off hosted services and needs the memory and CPU described in the
[resource guide](krabb-docs/resources.md).

| Provider | Inference | What setup asks for |
| --- | --- | --- |
| OpenAI, Anthropic, Gemini, OpenRouter | Remote | The provider's API key |
| Codex | Remote | `krabb codex login` with the Codex CLI installed |
| Ollama | Local or remote | The local server address, such as `http://127.0.0.1:11434`; an API key for Ollama Cloud |
| Local Server | Local | Nothing when a server runs on its usual port; otherwise its address |

Telegram and Discord need a bot token, Slack needs bot and app tokens, Signal
needs a registered or linked `signal-cli` account, and WhatsApp needs Meta Cloud
API credentials and a public HTTPS callback; the
[channel setup guides](krabb-docs/providers.md#channels) cover each platform.
Some plugins need software Krabb does not install: local inference needs Ollama or another
local server, Codex sign-in needs the Codex CLI, Signal needs `signal-cli`, and sandboxed
shell tools need Docker or Podman.

Krabb acts under host policy, not on the model's word: shell commands are off by default,
a security preset decides what each role may run unasked, and with the default presets
anything else waits for your approval. File access stays inside the workspace, and shell
commands can run in a Docker or Podman sandbox. The [safety guide](krabb-docs/safety.md)
explains each limit.

The [installation guide](krabb-docs/installation.md) walks through each setup step, and
[Workflows](krabb-docs/workflows.md) covers backups and upgrades. To remove Krabb, run the
[uninstall script](krabb-docs/workflows.md#uninstall); it keeps your data unless you
purge it. [Storage](krabb-docs/storage.md) lists where
Krabb keeps its data, and [Troubleshooting](krabb-docs/troubleshooting.md) helps
when a reply does not arrive.

## Capabilities

| Capability | Description | Plugins |
| --- | --- | --- |
| Intelligence | Connects Krabb to the models it thinks with. | OpenAI, Anthropic, Gemini, OpenRouter, Codex, Ollama, Local Server |
| Channels | Connects Krabb to chat channels for receiving and sending messages. | Telegram, Discord, WhatsApp, Signal, Slack |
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
request; CI then runs the full checks on every target:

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

## Support And License

Run `krabb doctor` for local diagnostics. Read [support](SUPPORT.md) before
reporting an issue and [security](SECURITY.md) before reporting a vulnerability.
Krabb's code is licensed under [Apache-2.0](LICENSE). The Krabb name and brand assets are
trademarks: forks are welcome under a name of their own, as the
[trademark policy](TRADEMARK.md) explains. Official Krabb comes from this repository, its
releases, and its installers.
