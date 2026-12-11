# Installation

Install Krabb, set it up, and send your first message.

## Table Of Contents

- [Before You Start](#before-you-start)
- [Install](#install)
- [Set Up](#set-up)
- [Say Hello](#say-hello)
- [Check Everything](#check-everything)
- [Next Steps](#next-steps)

## Before You Start

You need:

- Linux, macOS, or Windows, on x86_64 or ARM64. A Raspberry Pi works too, as
  [Single-Board Computers](single-board-computers.md) shows.
- A model for Krabb to think with. Pick one now:

| You Have | Choose In Setup | Setup Asks For |
| --- | --- | --- |
| An OpenAI, Anthropic, Gemini, or OpenRouter account | That provider | Its API key |
| A ChatGPT subscription | Codex | A ChatGPT sign-in, with the [Codex CLI](https://developers.openai.com/codex/cli) installed |
| An Ollama Cloud account | Ollama Cloud | Its API key |
| Ollama running on this machine | Ollama Local | Nothing: press Enter at each question |
| llama.cpp, vLLM, LM Studio, or another OpenAI-compatible server | Local Server | Nothing when it runs on its usual port: press Enter at each question |

- Optionally, a chat app to talk in. The terminal needs nothing. For Telegram, Discord,
  Slack, WhatsApp, or Signal, create the bot or account first, as
  [Channels](providers.md#channels) shows for each one.

> [!TIP]
> If you are unsure, take a hosted provider: it needs only a key and runs on any machine. A
> local model keeps conversations at home but needs the memory and CPU in
> [Resources](resources.md).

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

> [!NOTE]
> Krabb's Windows build is not code-signed, so Windows 11's Smart App Control blocks it, and
> the installer stops on a PC where it is on. Use Krabb in WSL with the Linux command above,
> or on a PC where Smart App Control is off (Windows Security, App & browser control).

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

With a chat channel, send your bot a direct message. Groups first need an `allow` entry in
the [channel policy](configuration.md#who-can-talk).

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
