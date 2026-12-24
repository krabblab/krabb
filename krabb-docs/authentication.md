# Authentication

Krabb makes two separate authentication decisions: whether a plugin can reach its provider,
and whether a channel sender can use a capability.

## Table Of Contents

- [Provider Credentials](#provider-credentials)
- [Plugin Setup](#plugin-setup)
- [Codex Compatibility](#codex-compatibility)
- [Channel Trust](#channel-trust)
- [Service Credentials](#service-credentials)

## Provider Credentials

Use `krabb <id> setup` for persistent credentials. A non-empty plugin environment variable,
such as `KRABB_TELEGRAM_TOKEN`, always overrides the stored value.

### How They Are Stored

Krabb encrypts credentials in `credentials.json` in its data folder (see
[Storage](storage.md#folders)). A new store gets a cryptographically random 256-bit key:

| Where the Key Lives | When |
| --- | --- |
| The OS keyring | By default, when one is available. |
| A separate, protected `credentials.key` file | Otherwise. |

On Windows, a new key file is sealed with DPAPI, for the signed-in account under a logon
task or for the machine under a Windows Service, so a copy taken elsewhere cannot be read.
A key from an earlier release stays as it is.

No passphrase needs to be invented, typed, or saved in shell history.

| Setting | Effect |
| --- | --- |
| `KRABB_CREDENTIALS` | Choose a different encrypted credentials file. |
| `KRABB_CREDENTIALS_KEY` | Choose a different fallback key file. Default: `credentials.key` in Krabb's home. |
| `KRABB_KEYRING=auto` (default) | Prefer the keyring for a new store, otherwise the protected key file. |
| `KRABB_KEYRING=1` | Require keyring storage during setup or service credential capture. |
| `KRABB_KEYRING=0` | Use a protected key file during setup or service credential capture. |

### How The Key Is Used

- An existing store remembers where its key lives. A temporary keyring failure never
  silently switches credentials.
- Running setup with an explicit `0` or `1` can move a readable store to that key backend.
- The daemon must reach the same keyring or key file.
- On a headless server without a usable keyring, the encrypted file works without an
  interactive unlock after a restart.
- Each Krabb process reads the key from the keyring once and keeps it in memory, so a
  command asks for keyring access at most once.

> [!TIP]
> On macOS, choose **Always Allow** when the keychain asks. `krabb` and the background
> service each ask once, and again after an update replaces them. Set `KRABB_KEYRING=0`
> before `krabb init` to keep the key in the protected file instead.

### Keep Them Safe

- Keep both files private and outside version control.
- Moving only the credentials file does not move its key.
- Place the key separately when that helps.

> [!WARNING]
> Back up the fallback key securely: losing it makes the encrypted credentials
> unrecoverable. Encryption protects a copied credentials file, but someone who obtains both
> files, or controls the running account, can still recover the secrets. Krabb does not
> claim protection against a complete host compromise.

### Legacy Files

- Legacy protected plaintext JSON files stay readable.
- The next setup migrates their contents to encryption and keeps unrelated keys.
- Old key files and keyring entries are kept for other stores and backups.
- Credential values are never written to manifests, logs, transcripts, or plugin locks.

## Plugin Setup

Use `setup` for a token or API key you already have, and the plugin's own command for an
interactive account sign-in.

| You Want To… | Run After Installing the Plugin | What Happens |
| --- | --- | --- |
| Configure a channel | `krabb <id> setup` | Follow the [channel guide](providers.md#platform-setup) for required values and external setup. |
| Enter a Telegram bot token | `krabb telegram setup` | Krabb asks for it and saves it securely. |
| Enter an Anthropic API key | `krabb anthropic setup` | The same secure setup. |
| Sign in to a personal Codex account | `krabb codex login` | The plugin runs its account sign-in. |

`krabb plugin setup <id>` is the full form of `krabb <id> setup`. Both configure the
plugin's declared secrets and settings, and neither runs custom login flows. Plugins without
declared secrets or settings get no setup shortcut. When you write a plugin, see
[the plugin author guide](../krabb-handbook/plugins.md#credentials-and-sign-in).

### The Questions

Setup works before the plugin is active. It asks for every declared secret, optional ones
included, then for the declared settings. Each question shows the field's label, whether it
is required, what it is for, where to get it, and an example when the plugin provides them.

- Secret input is hidden. Setting input shows as you type.
- Prompts never show stored values.
- Multiline and oversized values are rejected.

| At a Question | Effect |
| --- | --- |
| Type a value | Saves it, after checking its type, such as a URL, number, or `host:port`. |
| Enter, with a saved value | Keeps the saved value. |
| Enter, with a default | Uses the displayed default. |
| Enter, on an optional secret | Skips it. |
| `-` | Clears the saved value, so the default or nothing applies. Required fields refuse it. |
| Escape or Ctrl-C | Cancels without saving anything. |

- Invalid input explains what is expected and asks again, keeping earlier answers. After
  three invalid attempts, setup stops without saving.
- Error messages never repeat what you typed.
- After saving, setup lists each field as set, changed, kept, cleared, or not set, without
  showing values.
- Cleared and skipped secrets are left out of the plugin's environment. Plugins that need
  authentication still need valid credentials to work.
- Environment overrides still take precedence, and must be removed separately.

### Without A Terminal

`--from-env` reads each declared secret and setting from the environment variable of the
same name, such as `KRABB_TELEGRAM_TOKEN`, instead of asking:

```sh
KRABB_TELEGRAM_TOKEN="$TOKEN" krabb telegram setup --from-env --json
```

- Values pass the same checks as typed answers and are saved the same way.
- An unset variable keeps the saved value or the default, and `-` clears as when typed.
- When a required value has neither, setup fails with exit code 1 and names every missing
  variable.
- Values are never taken as arguments, printed, or logged, and `--json` reports only which
  names changed.

> [!NOTE]
> Interactive setup needs a terminal, even with `--json`. Tokens cannot be passed as
> arguments or piped input.

### Connection Tests

Telegram, Discord, Slack, WhatsApp, Signal, LINE, OpenAI, Anthropic, Gemini, OpenRouter, Ollama,
and Codex then test the connection with the saved values, and report
`Connection test passed.`

| Plugin | What the Test Checks |
| --- | --- |
| Ollama | Its host answers, and for Ollama Cloud, its API key works. |
| Codex | The Codex CLI is signed in. |
| Signal | `signal-cli` lists the account. |
| WhatsApp | The Graph API accepts the token for the phone number ID. |
| LINE | The Messaging API accepts the channel access token. |

- A failed test explains what was rejected, and the values stay saved so you can rerun
  setup.
- The test sends no messages and runs for at most 20 seconds.
- Plugins without a test say so.

Rerun the test later, without setup questions, with `krabb plugin check <id>`. It exits with
status 1 when the test fails. With `--json`, standard output has the plugin `id`, a `status`
of `passed`, `failed`, or `skipped`, and a redacted `detail` for a failure. A failure also
writes the usual error document to standard error.

### Plugin-Specific Questions

| Plugin | Also Asks For |
| --- | --- |
| WhatsApp | The phone number ID, the versioned Graph API URL, and the listener address (default `127.0.0.1:8787`). |
| LINE | The listener address (default `127.0.0.1:8791`). |
| Ollama | The API key and host (default `https://ollama.com`, or `http://127.0.0.1:11434` for a local server), then thinking mode (default `false`) and context length (default `auto`). |
| OpenAI and Codex | A context budget: `auto` uses the documented model-family catalog, or enter a token count greater than one for your deployment. |

[Ollama controls](../krabb-plugins/intelligence/ollama/README.md#thinking-and-context)
covers the supported values and a local smoke-test configuration, and
[shared context preparation](providers.md#context) covers the context budget.

These settings are saved in the same encrypted store and supplied when the daemon starts or
reloads the plugin, without service-file changes.

### Saving And Activation

- Setup replaces the secrets and settings you entered and keeps the others, using locked,
  crash-safe encrypted writes.
- Its output says whether the encryption key is in the keyring or a file.
- Unusable files, missing keys, and decryption errors are rejected.
- Setup then asks the running daemon to load or reload the plugin. Use `--no-activate` to
  only save.
- Additional channels and providers activate alongside existing ones. Older daemons need a
  restart.
- JSON results report `saved` and `active` separately, because a successful save does not
  guarantee activation.

If activation stays pending, start or restart the runtime with the same credential file,
access to its key, and no overriding setup environment variables. Run `krabb doctor` for
readiness checks.

> [!IMPORTANT]
> Run setup as the same OS user as the service, with the same `KRABB_HOME`,
> `KRABB_CREDENTIALS`, and `KRABB_CREDENTIALS_KEY` when you customized them. Non-empty
> environment values override saved values, so remove stale service overrides if you want
> setup to control those settings.

For a WhatsApp listener that is already running, save without activating, then restart the
service, so the old process releases its port before the replacement starts:

```sh
krabb whatsapp setup --no-activate
krabb service restart
```

Setup does not validate credentials with the platform: activation starts normal operation.
Follow the [channel guide](providers.md#platform-setup) for external account and app
configuration, configure a working model, and review
[channel policy](configuration.md#channel-policy) before you test messages.

## Codex Compatibility

For personal ChatGPT sign-in, the Codex plugin runs the installed Codex CLI's app-server and
delegates authentication and token refresh to it.

1. Install a compatible Codex CLI with the
   [official Codex CLI setup guide](https://developers.codex.com/codex/cli/).
2. Sign in.

   ```sh
   krabb codex --help
   krabb codex login
   ```

| To | Run |
| --- | --- |
| Sign in on a headless host | `krabb codex login --device` |
| Check the sign-in | `krabb codex status` |
| Sign out | `krabb codex logout` |
| See login options | `krabb codex login --help` |
| List the models the account can use | `krabb codex models` |

- The default Codex home is the user's standard `.codex` folder. Set `KRABB_CODEX_HOME` to
  use another profile.
- Krabb never reads, saves, or passes Codex OAuth tokens to the Codex HTTP client.
- Krabb does not pin a Codex CLI release. It checks that the CLI starts and validates each
  required app-server response.
- If a Codex update changes the protocol or a required operation, Krabb fails closed with an
  error.
- Only the Codex provider needs the Codex CLI.

> [!TIP]
> For unattended shared deployments, use the OpenAI provider with an API key.

## Channel Trust

| Conversation | Default |
| --- | --- |
| Any, on a channel whose section does not say who may write, or is missing | Refused, until you [name its owner](configuration.md#who-can-talk). |
| Direct messages | Accepted from the people the channel names, or from everybody when it names nobody and has `allow = []`. With listed groups and nobody named, ignored. Tools still need a trusted policy and daemon approval. |
| Group chats | Must appear in the channel's `allow` list. |

Optional owner, admin, member, topic, thread, and mention filters narrow the allowlist.

> [!WARNING]
> Configure `tools = true` only for senders who may access the workspace.

## Service Credentials

`krabb service install` writes the declared provider variables into an encrypted service
credential file, with the same keyring preference as setup. The service definition records
the credential path and the custom fallback key path.

- Service installation also recognizes an existing default credentials file.
- Use `KRABB_KEYRING=0` when the service account cannot reach a keyring.
- Set `KRABB_CREDENTIALS_KEY` during installation and setup for a custom fallback key
  location.

| To | Run |
| --- | --- |
| Inspect the generated definition | `krabb service status` |
| Remove it when rotating credentials | `krabb service uninstall -y` |

### Rotating A Service's Credentials

1. Point `KRABB_CREDENTIALS` at the service's own credential file when you run setup.
   Changing another file does not rotate the service's credentials.
2. Remove overriding secret variables from the service environment.
3. Restart the service when needed.

> [!IMPORTANT]
> A service running under a different account may not reach your login keyring. Configure
> its credential store under the service account, or use the encrypted-file backend. Do not
> assume a desktop login unlocks a system service.
