# Unattended Provisioning

How to set Krabb up from a script, from install to a running service, with no person at the
keyboard. [`krabb-scripts/provision.sh`](../krabb-scripts/provision.sh) is the script, and the
Install drill runs it on every Linux and macOS target, so it keeps working.

## Table Of Contents

- [What It Does](#what-it-does)
- [Running It](#running-it)
- [Steps That Need A Person](#steps-that-need-a-person)
- [Exit Codes And JSON](#exit-codes-and-json)

## What It Does

The script reads no terminal input. It closes standard input first, so any step that would ask
a question fails instead of waiting.

1. **Install.** Runs the release installer.
2. **Home.** `krabb --json init` creates the home with its defaults, and leaves an existing
   home as it is.
3. **Security preset.** `krabb --json config set preset="standard"`, or the preset in
   `KRABB_PRESET`. [Roles and presets](../krabb-docs/configuration.md#roles-and-presets)
   covers what each preset allows.
4. **Provider.** `KRABB_PROVIDER`, such as `openai`, is installed and set up like the plugins
   below, then selected with `krabb --json config set provider="openai"`.
5. **Plugins.** Each plugin in `KRABB_PLUGINS` is installed with
   `krabb --json plugin install <id> --yes`, and set up as described below.
6. **Service.** `krabb --json service install` and `krabb --json service start`.
7. **Health.** `krabb --json doctor` and `krabb --json status`.

> [!IMPORTANT]
> Use a provider with an API key. Without one, Krabb uses Codex, which needs a person to sign
> in.

### Plugin Setup

- A channel's owner comes from `KRABB_OWNER_<ID>`, such as `KRABB_OWNER_TELEGRAM`, through
  `krabb --json config set channels.<id>.owner=…`. Without one the channel stays
  [closed](../krabb-docs/configuration.md#who-can-talk) and answers nobody.
- A plugin with secrets or settings runs `krabb --json <id> setup --from-env --no-activate`,
  which reads each one from the variable of the same name, such as `KRABB_TELEGRAM_TOKEN`.
- When a connection check fails, the script warns and goes on.
- Running the script again saves new values, such as a rotated token, and keeps the rest.

### Roles And Approvals

- Members and admins are saved the same way, such as
  `krabb --json config set channels.telegram.member='["223344556"]'`.
- A role's preset is set with `krabb --json access set <place> <role> <preset> --yes`.
- Approvals that come up later are answered without a chat, with `krabb approval list` and
  `krabb approval approve <id>`.

### Variables

| Variable | Effect |
| --- | --- |
| `KRABB_PROVIDER` | The intelligence provider to install and select. |
| `KRABB_PRESET` | The security preset. Default: `standard`. |
| `KRABB_PLUGINS` | The plugins to install, separated by spaces. |
| `KRABB_OWNER_<ID>` | A channel's owner. |
| `KRABB_PROVISION_INSTALL=0` | Skips the install, when `krabb` is already on `PATH`, such as in an image built with it. |
| `KRABB_PROVISION_SERVICE=0` | Skips the service, such as in a container that runs `krabb-daemon` itself. |
| `KRABB_KEYRING=0` | Keeps the secrets key in a private file, on a machine with no unlocked keyring. |

## Running It

```sh
export KRABB_PROVIDER=openai
export KRABB_OPENAI_KEY="$OPENAI_KEY"
export KRABB_PLUGINS="telegram tools"
export KRABB_OWNER_TELEGRAM=123456789
export KRABB_TELEGRAM_TOKEN="$TELEGRAM_TOKEN"

bash krabb-scripts/provision.sh
```

- The script needs `curl` for the install and `jq` to read Krabb's JSON.
- Secrets are encrypted with a key kept in the OS keyring. On a machine with no unlocked
  keyring, such as a headless Mac or a CI runner, set `KRABB_KEYRING=0`, and
  `service install` keeps the setting for the service.
- On Windows, run the same commands in PowerShell, with `$env:KRABB_TELEGRAM_TOKEN` set. The
  drill covers Linux and macOS.

> [!WARNING]
> Pass secrets only through the script's environment, never as arguments. `setup` takes no
> secret on its command line, and its output and logs never show one.

## Steps That Need A Person

| Step | Why | Unattended Alternative |
| --- | --- | --- |
| Creating a platform bot, such as a Telegram bot or a Discord application | The platform creates bots only through its own account pages. | Create the bot once, keep its token in your secret store, and pass it as the plugin's variable, such as `KRABB_TELEGRAM_TOKEN`. |
| Signing in to Codex | `krabb codex login` signs in to a ChatGPT account in a browser. | Use an API-key provider with `KRABB_PROVIDER=openai` and `KRABB_OPENAI_KEY`, or point `KRABB_CODEX_HOME` at a Codex home that is already signed in. |

## Exit Codes And JSON

| Exit Code | Meaning |
| --- | --- |
| `0` | Success. |
| `2` | A usage error. |
| Any other non-zero code | A failure. |

- With `--json`, each command prints one JSON document: the result on standard output, or an
  error on standard error.
- `setup --from-env` fails with `1`, and names every missing required variable at once.
- `krabb doctor --json` and `krabb status --json` report the home, plugins, preset, roles, and
  service, so a provisioning tool can check them instead of reading text.
