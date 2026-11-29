# Unattended Provisioning

This guide sets Krabb up from a script, from install to a running service, with no person
at the keyboard. [`krabb-scripts/provision.sh`](../krabb-scripts/provision.sh) is the
script; the Install drill runs it on every Linux and macOS target, so it keeps working.

## Table Of Contents

- [What It Does](#what-it-does)
- [Running It](#running-it)
- [Steps That Need A Person](#steps-that-need-a-person)
- [Exit Codes And JSON](#exit-codes-and-json)

## What It Does

The script reads no terminal input: it closes standard input first, so any step that would
ask a question fails instead of waiting.

1. **Install.** Runs the release installer. Set `KRABB_PROVISION_INSTALL=0` when `krabb`
   is already on `PATH`, for example in an image built with it.
2. **Home.** `krabb --json init` creates the home with its defaults; on an existing home it
   leaves it as it is.
3. **Security preset.** `krabb --json config set preset="standard"`, or the preset in
   `KRABB_PRESET`. See
   [roles and presets](../krabb-docs/configuration.md#roles-and-presets) for what each
   preset allows.
4. **Plugins.** For each plugin in `KRABB_PLUGINS`, `krabb --json plugin install <id>
   --yes`. A channel's owner comes from `KRABB_OWNER_<ID>`, such as
   `KRABB_OWNER_TELEGRAM`, through `krabb --json config set channels.<id>.owner=…`. A
   plugin that needs setup runs `krabb --json <id> setup --from-env --no-activate`, which
   reads each of its secrets and settings from the variable of the same name, such as
   `KRABB_TELEGRAM_TOKEN`.
5. **Service.** `krabb --json service install` and `krabb --json service start`. Set
   `KRABB_PROVISION_SERVICE=0` to skip them, for example in a container that runs
   `krabb-daemon` itself.
6. **Health.** `krabb --json doctor` and `krabb --json status`.

Roles beyond the owner, such as members of a group, are saved the same way with
`krabb --json access set <place> <role> <preset> --yes` or `config set`. Approvals that
come up later are answered without a chat with `krabb approval list` and
`krabb approval approve <id>`.

## Running It

```sh
export KRABB_PLUGINS="telegram tools"
export KRABB_OWNER_TELEGRAM=123456789
export KRABB_TELEGRAM_TOKEN="$TELEGRAM_TOKEN"

bash krabb-scripts/provision.sh
```

Pass secrets through the environment of the script only, never as arguments: `setup` takes
no secret on its command line, and its output and logs never show one. The script needs
`curl` for the install and `jq` to read Krabb's JSON. On Windows, run the same commands in
PowerShell with `$env:KRABB_TELEGRAM_TOKEN` set; the drill covers Linux and macOS.

## Steps That Need A Person

| Step | Why | Unattended alternative |
| --- | --- | --- |
| Creating a platform bot, such as a Telegram bot or a Discord application | The platform creates bots only through its own account pages | Create the bot once, keep its token in your secret store, and pass it as the plugin's variable, such as `KRABB_TELEGRAM_TOKEN` |
| Signing in to Codex | `krabb codex login` signs in to a ChatGPT account in a browser | Use an API-key provider, such as `krabb openai setup --from-env` with `KRABB_OPENAI_API_KEY`, or point `KRABB_CODEX_HOME` at a Codex home that is already signed in |

## Exit Codes And JSON

Every command the script runs exits with `0` on success and `1` on failure, and with
`--json` prints one JSON document, an error included. `setup --from-env` fails with `1`
and names every missing required variable at once. `krabb doctor --json` and
`krabb status --json` report the home, plugins, preset, roles, and service, so a
provisioning tool can check them instead of reading text.
