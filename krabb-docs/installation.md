# Installation

Install Krabb, set it up, and send your first message.

## Table Of Contents

- [Before You Start](#before-you-start)
- [Set Up With An Agent](#set-up-with-an-agent)
- [Install](#install)
- [Set Up](#set-up)
- [Say Hello](#say-hello)
- [Check Everything](#check-everything)
- [Next Steps](#next-steps)

## Before You Start

You need:

- Linux, macOS, or Windows, on x86_64 or ARM64. A Raspberry Pi works too, as
  [Single-Board Computers](single-board-computers.md) shows. Linux needs glibc 2.28 or newer:
  Debian 10, Ubuntu 18.10, RHEL 8, Fedora 29, or a later release. A platform is experimental
  until its row in [Compatibility](../COMPATIBILITY.md) is complete.
- A model for Krabb to think with. Pick one now:

| You Have | Choose In Setup | Setup Asks For |
| --- | --- | --- |
| An OpenAI, Anthropic, Gemini, or OpenRouter account | That provider | Its API key |
| A ChatGPT subscription | Codex | A ChatGPT sign-in, with the [Codex CLI](https://developers.openai.com/codex/cli) installed |
| An Ollama Cloud account | Ollama Cloud | Its API key |
| Ollama running on this machine | Ollama Local | Nothing: press Enter at each question |
| llama.cpp, vLLM, LM Studio, or another OpenAI-compatible server | Local Server | Nothing when it runs on its usual port: press Enter at each question |

- Optionally, a chat app to talk in. The terminal needs nothing. For Telegram, Discord,
  Slack, WhatsApp, Signal, or LINE, create the bot or account first, as
  [Channels](providers.md#channels) shows for each one.
- Any software your choices need, since Krabb does not install it: Ollama or another local
  server for local models, the Codex CLI for Codex sign-in, `signal-cli` for Signal, and
  Docker or Podman for sandboxed shell commands.

> [!TIP]
> If you are unsure, take a hosted provider: it needs only a key and runs on any machine. A
> local model keeps conversations at home but needs the memory and CPU in
> [Resources](resources.md).

## Set Up With An Agent

Rather not set it up by hand? Paste this into Claude Code, Codex, or another coding agent
that can run commands. It installs Krabb, runs the steps that need nothing from you, and
leaves each API key and token for you to type in your own terminal, so none of them pass
through the chat. An agent can also fetch the same prompt itself, with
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

To set it up yourself, follow the steps below.

## Install

On Linux or macOS, in a terminal:

```sh
curl -fsSL https://krabb.sh/install.sh | sh
```

On Windows, in PowerShell:

```powershell
irm https://krabb.sh/install.ps1 | iex
```

The installer checks the download, then puts `krabb` and `krabb-daemon` in `~/.local/bin`,
or `%LOCALAPPDATA%\Krabb\bin` on Windows. Check that it worked:

```sh
krabb version
```

> [!NOTE]
> On Linux or macOS, if your shell says `command not found: krabb`, the folder is not on
> your `PATH` yet. Add the line the installer printed to your shell profile, such as
> `~/.zshrc` or `~/.bashrc`, then open a new terminal. On Windows, the installer adds it for
> you.

### Smart App Control

Krabb's Windows build is not code-signed yet, so Windows 11's Smart App Control blocks it,
and the installer stops on a PC where it is on. Use Krabb in WSL with the Linux command
above, or on a PC where Smart App Control is off (Windows Security, App & browser control).

### Package Managers

Each stable release also reaches these package managers. A package manager's Krabb updates
through that manager, so `krabb update` names its command instead of replacing the binaries,
and scheduled updates only report new releases.

| Manager | Install | Update |
| --- | --- | --- |
| Homebrew (macOS, Linux) | `brew tap krabblab/krabb https://github.com/krabblab/krabb`, then `brew install krabblab/krabb/krabb` | `brew upgrade krabb` |
| Scoop (Windows) | `scoop bucket add krabb https://github.com/krabblab/krabb`, then `scoop install krabb/krabb` | `scoop update krabb` |
| winget (Windows) | `winget install Krabblab.Krabb` | `winget upgrade Krabblab.Krabb` |
| AUR (Arch Linux) | `krabb-bin`, or `krabb` to build it, with your AUR helper | Your AUR helper |
| Nix | `nix profile install github:krabblab/krabb` | `nix profile upgrade krabb` |
| Cargo | `cargo install krabb --locked`, or `cargo binstall krabb` for the release build | The same command |
| Debian, Ubuntu | `sudo apt install ./krabb_<version>_<arch>.deb` from the release | The next release's `.deb` |
| Fedora, RHEL, openSUSE | `sudo dnf install ./krabb-<version>-1.<arch>.rpm` from the release | The next release's `.rpm` |

The `.deb` and `.rpm` files are on each release's page on
[GitHub Releases](https://github.com/krabblab/krabb/releases), for `amd64` (`x86_64`) and
`arm64` (`aarch64`). No package sets up a service: run
`krabb service install` after setup, as for any install. The service keeps running the
version it started with until it restarts, so after the manager updates Krabb, run
`krabb service restart`; `krabb status` says when the running daemon is an older build.
Krabb saves a recovery point before it moves your home to a newer layout, and an older
Krabb refuses a home it cannot read instead of changing it. To run Krabb in Docker, Podman, or
Kubernetes instead, see [Containers](containers.md).

### Manual Download

To install without running a script, download the archive for your platform from
[GitHub Releases](https://github.com/krabblab/krabb/releases) and follow
[Manual Download](workflows.md#manual-download). Archives are named
`krabb-v<version>-<target>`, with these targets:

- Linux: `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu` (`.tar.gz`)
- macOS: `x86_64-apple-darwin`, `aarch64-apple-darwin` (`.tar.gz`)
- Windows: `x86_64-pc-windows-msvc`, `aarch64-pc-windows-msvc` (`.zip`)

### Updates And Pinned Installs

Once Krabb is installed, update it with `krabb update`; the installer refuses to install
over it. A clean install starts with [uninstalling](workflows.md#uninstall), which keeps
your home. To install one exact release, as in CI, use its
[pinned installer](workflows.md#pinned-installs).

## Set Up

Run the guided setup:

```sh
krabb init
```

It walks through six steps, each under its own heading on screen. Move through choices with
the arrow keys and press Enter to pick one.

| Step | It Asks | For A First Run |
| --- | --- | --- |
| Home | Nothing. It creates the folder where Krabb keeps its settings, chats, and credentials. | Nothing to choose. |
| Intelligence | Which provider, its key or sign-in, and a model. | The provider you picked [above](#before-you-start). Press Enter to keep the suggested model. |
| Security | How much Krabb may do without asking you. | Keep `restricted`: Krabb only chats. Choose `standard` when you want it to edit files in its workspace and ask before anything else. `hardened`, `standard`, and `loose` then ask about admin rights: keep No. |
| Personality | Whether to give your Krabb a name and a voice, in eight short questions. | Answer them, or skip and run `krabb hatch` later. |
| Conversations | Where you talk to your Krabb. | Terminal, the simplest start. A chat app asks for the bot token or account you created, then whether to change what a role may do: pick Keep these defaults. |
| Service | Whether to keep Krabb running in the background. | Yes. Krabb answers only while it runs. If you skip it, run `krabb init service` later. |

The guide ends by saying your Krabb is ready, or with the one command that fixes what is
missing.

- Press Esc to stop at any time. Run `krabb init` again to continue where you left off.
- Run one step again to change it, such as `krabb init provider`.

## Say Hello

If you chose Terminal, open the chat:

```sh
krabb tui
```

Type a message and press Enter. To send one message and print the reply, without the chat
screen:

```sh
krabb tui --once "Hello"
```

With a chat channel, send your bot a direct message. It answers only the owner you named
during setup. If you skipped that question, the channel stays closed until you
[name its owner](configuration.md#who-can-talk). Groups also need an `allow` entry.

## Check Everything

```sh
krabb status
```

`krabb status` lists each part of Krabb and its state. When a part is not `ready`, it shows
the command to run next. If a reply does not arrive, run the checks below and follow
[Troubleshooting](troubleshooting.md#check-the-installation).

```sh
krabb doctor
```

## Next Steps

| To | Read |
| --- | --- |
| Update, back up, run as a service, or uninstall | [Workflows](workflows.md) |
| Change a setting | [Configuration](configuration.md) |
| Add another provider or channel | [Providers](providers.md) |
| Decide what Krabb may do | [Safety](safety.md) and [Access](access.md) |
| Learn every command | [Commands](commands.md) |
| See where Krabb keeps its data | [Storage](storage.md) |
