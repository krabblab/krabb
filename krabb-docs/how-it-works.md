# How It Works

What runs on your machine, what Krabb keeps and who owns it, and which rules decide what it
does. Each part links to the guide with the details.

## Table Of Contents

- [The Parts](#the-parts)
- [What Happens To A Message](#what-happens-to-a-message)
- [What Is Yours](#what-is-yours)
- [Which Setting Wins](#which-setting-wins)
- [Limits](#limits)
- [Upgrades](#upgrades)
- [When Something Fails](#when-something-fails)

## The Parts

| Part | What It Does |
| --- | --- |
| The daemon, `krabb-daemon` | Runs in the background and does the work: it keeps your conversations, runs tasks, and starts the plugins. |
| The CLI, `krabb` | Sets Krabb up and manages it. It asks the daemon when a command needs it. |
| Clients, such as the TUI | Show conversations. They talk to the daemon over a connection only this machine can use, protected by a token. |
| Plugins | Add everything else: the model provider, each chat channel, tools, memory, and schedules. Each runs as its own process. |

Krabb itself knows no provider and no channel, so a feature is missing until you install its
plugin. A plugin receives only the secrets it declares. It is still code you trust, so check
where one comes from before you install it. See [Plugins](security.md#plugins).

## What Happens To A Message

1. A channel plugin receives it and hands it to the daemon.
2. The daemon checks who sent it and what that person may do. See [Access](access.md).
3. It adds the conversation so far, and what other conversations are allowed to share. See
   [Visibility And Worktrees](sharing.md).
4. It sends the result to the provider you chose, which can be a model on this machine.
5. When the model asks for a tool, the daemon decides whether it runs, asks you first, or is
   refused. See [Safety](safety.md).
6. It saves the reply before it sends it.

So text leaves your machine in three ways: to a provider that runs elsewhere, through the chat
platform of a channel, and through tools that use the network, such as web search.

## What Is Yours

Everything Krabb keeps is on your machine, in folders your user account owns. Krabb has no
account, no server, and no telemetry.

| Data | Where It Is | In A Backup | Who Else Sees It |
| --- | --- | --- | --- |
| Settings | The config folder | Yes | The provider sees a summary of the ones that apply to the conversation, never a secret. |
| Conversations, tasks, and memory | The data folder | Yes | The provider sees what a request needs. The chat platform sees the messages you exchange on it. |
| Credentials | The data folder, encrypted | Only with `--include-secrets` | Only the plugin that declares each one. |
| The workspace, with your instructions in `KRAB.md` and `KLAW.md` | The data folder, unless you moved it | Yes, while it is in the data folder | The provider sees your instructions, and what a tool reads for a request. |
| Logs | The state folder | No | Nobody, unless you share them. Krabb redacts the credentials it recognizes, but logs can hold message text and names of chats and files. |

- **Your files stay yours.** Krabb never deletes the files you or the agent put in the
  workspace, credentials, or plugins on its own. It does remove attachments that no
  conversation uses any more, its older backups, and what [Retention](storage.md#retention)
  lists.
- **Back up what you moved.** A backup covers the config and data folders. A workspace or
  another folder you keep elsewhere needs its own.
- **Take it with you.** `krabb backup create` copies it into a plain folder that
  `krabb backup restore` reads on another machine. See
  [Backup And Restore](workflows.md#backup-and-restore).
- **Providers and platforms follow their own terms.** Krabb cannot delete what you already
  sent them.

[Storage](storage.md) lists every folder and file.

## Which Setting Wins

For the provider and the model, the first one that is set wins:

1. The command line, such as `--model`
2. Environment variables, such as `KRABB_MODEL`
3. The channel's or client's own section in `config.toml`
4. The top of `config.toml`
5. The built-in default

A conversation with a model of its own keeps it. [Provider And Model Precedence](configuration.md#provider-and-model-precedence) has the
details. Access follows its own order, from one chat's role to the preset for everyone. See
[Precedence](access.md#precedence).

## Limits

Every limit has a value you can look up:

| Limit | Guide |
| --- | --- |
| How much of a conversation each provider receives | [Context](providers.md#context) |
| How much work runs at once, and for how long | [Work Limits](configuration.md#work-limits) |
| The size of images, audio, and files | [Size Limits](media.md#size-limits) |
| How long records, logs, and caches stay | [Retention](storage.md#retention) |
| Memory and processor use | [Resources](resources.md) |

A provider's own limits, such as its rate limit or your plan's quota, come on top.
[Provider Errors](troubleshooting.md#provider-errors) says what each one looks like.

## Upgrades

- **You decide when.** Krabb asks GitHub about every six hours whether a newer release exists,
  sending nothing about you. It installs one on its own only with `updates.krabb = "auto"`,
  and official plugins move with it. With `updates.plugins = "auto"`, plugins also update when
  the daemon starts. See [Update Policy](configuration.md#update-policy).
- **A failed update undoes itself.** Krabb goes back to the previous version, its data, and
  its service. A plugin that no longer loads is only reported, and the new version stays.
- **You can go back.** `krabb update --rollback` restores the version from before the last
  update, with its data. Conversations, tasks, and settings changed since then are lost, so it
  asks first.
- **Your data moves forward with it.** A newer Krabb converts older data and backups. An older
  one refuses newer data without changing it.
- **Replaced commands and settings keep working through the next release.** They say what to
  use instead. See [Deprecations](../DEPRECATIONS.md#policy).

[Updates](workflows.md#updates) has the commands.

## When Something Fails

Start with these two. Neither changes your settings or conversations:

```sh
krabb doctor
krabb status
```

- `krabb doctor` checks the installation and names the next step.
- `krabb status` shows what runs, unfinished tasks, and the latest backup.
- Like most commands, both first settle an update that was interrupted.

[Troubleshooting](troubleshooting.md) covers the common problems one by one.
