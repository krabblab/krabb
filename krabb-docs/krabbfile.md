# Krabbfile Specification

`Krabbfile` is the versioned, portable description that `krabb export`, `krabb validate`,
and `krabb import` use. The current format is version `0.1`.

The version is required at the top of the file, so a future format can be validated without
guessing which rules apply.

## Table Of Contents

- [Schema](#schema)
- [Validation And Import](#validation-and-import)

## Schema

```toml
version = "0.1"

[config]
approval = "prompt"         # off, prompt (default), or auto

[config.updates]
plugins = "prompt"          # off, check, prompt, or auto

[config.clients.tui]
tools = true               # on by default for the terminal client
shell = false

[config.channels.telegram]
allow = ["-1001234567890"]
mention = "@krabb"
owner = "42"
admin = ["7"]
member = ["9"]
topic = ["12"]
thread = ["topic-12"]
worktree = false
tools = false

[[plugins]]
id = "telegram"
source = "krabb-plugins/channels/telegram"
revision = "local"
version = "0.1.0"
capabilities = ["channel"]
```

The root keys are:

| Key | Type | Meaning |
| --- | --- | --- |
| `version` | string | Krabbfile format version. Version `0.1` is currently supported. |
| `config` | table | The configuration that will become `config.toml`. |
| `plugins` | array of tables | Plugin sources and locked metadata to import. |

Each `plugins` entry contains:

| Key | Type | Meaning |
| --- | --- | --- |
| `id` | string | Lowercase plugin identifier using letters, digits, and hyphens. |
| `source` | string | Local path, Git URL, or archive source. It must not be empty. |
| `revision` | string | Source revision. Use `local` or an empty value for the local or default revision. |
| `version` | string | Expected plugin version from its manifest. |
| `capabilities` | array of strings | Expected normalized capability names from the manifest. |

The `config` table uses the same keys as `config.toml`, including `clients.tui.shell`:

- A legacy top-level `shell` stays readable and applies only to the TUI.
- Each channel policy supports `allow`, `mention`, `owner`, `admin`, `member`, `topic`,
  `thread`, `worktree`, and `tools`.
- The [configuration guide](configuration.md) documents the update and approval modes.

Unknown keys are invalid, and plugin IDs must be unique. The first invalid root,
configuration, or plugin entry is reported, so you can fix it before the next check.

## Validation And Import

Validate a file before you import it. The validator is read-only.

```sh
krabb validate
krabb validate --path ./Krabbfile --json
```

The default path is `./Krabbfile`. Krabbfiles used to be called `Krabfile`, so when there is no
`./Krabbfile`, Krabb reads `./Krabfile` and asks you to rename it. That fallback ends in
0.2.0-rc.3.

Validation checks:

- TOML syntax and the schema
- The supported format version
- Configuration modes
- Plugin identifiers, empty sources, and duplicate plugin IDs

A valid file prints its path and plugin count. An invalid file reports the first error, with
a line and column when the parser provides one.

`krabb import` then:

1. Validates the file.
2. Resolves each plugin source and verifies its metadata.
3. Asks before changing anything. Pass `--yes` to skip the question, and `--force` to
   replace the existing configuration.

> [!NOTE]
> A failed import puts back the previous configuration, plugin lock, and installed plugins.
