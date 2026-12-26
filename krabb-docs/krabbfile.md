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
| `config` | table | The settings of `config.toml`. An import replaces the ones here. |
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

The default path is `./Krabbfile`. If only an older `./Krabfile` exists, Krabb reads it and
asks you to rename it, until 0.3.0.

Validation checks:

- TOML syntax and the schema
- The supported format version
- Configuration modes
- Plugin identifiers, empty sources, and duplicate plugin IDs

A valid file prints its path and plugin count. An invalid file reports the first error, with
a line and column when the parser provides one.

`krabb import` then:

1. Validates the file.
2. Shows every setting, plugin, and approval it would change, with the value before and after.
3. Asks before changing anything. Pass `--yes` to skip the question. A home that already has a
   configuration also needs `--force`, and without it the import stops after the list.
4. Writes the configuration, then installs each plugin that is missing or differs, and verifies
   its metadata.
5. Restarts a running Krabb, so it uses the new configuration, and waits until it answers.

> [!NOTE]
> A failed import, one after which Krabb does not start included, puts back the previous
> configuration, plugin lock, and installed plugins. What somebody else changed in the meantime
> stays, such as an approval saved while plugins were installed.

When the import itself is cut off, such as by a closed terminal or a power loss, `krabb status`,
`krabb doctor`, and every other command name it, and none of them changes anything. You choose:

- **Import the Krabbfile again.** Krabb first undoes the import that was cut off, or keeps it when
  only the restart was missing, and then imports as usual. It restarts Krabb even when nothing is
  left to change, since a running Krabb may still go by the earlier settings.
- **`krabb doctor --fix`** puts back what was there before the import. Restart Krabb afterwards.

Both leave alone and name what changed since the cut: settings, approvals, and a plugin that was
installed, updated, or uninstalled. A setting that only fits what the import made, such as the
`owner` of a channel it added, cannot stay. Krabb names it, and keeps the settings with it in
`updates/import-settings-1.toml` in the home. When `config.toml` can no longer be read, all of it
goes there, and Krabb asks again for each approval. When the record of the import cannot be read, nothing is
undone. What it had saved is then moved to `updates/import-unreadable-1` in the home, so it is not
in the way, and you can delete it once you have checked your settings and plugins. No update runs
during an import.

Importing a file that describes this Krabb as it is, such as its own fresh export, changes
nothing, needs neither `--force` nor an answer, and does not restart Krabb. A plugin counts as
the same when its source, version, and revision are. To install a new build of the same version
from a folder, use `krabb plugin update`.

### What Stays

An import replaces what a Krabbfile describes and keeps what belongs to this home. A setting,
channel, client, or role the file does not name goes, so nobody keeps an access the file took
away. `krabb import` lists everything by name before it asks, and `--json` reports the same.

| In This Home | After An Import |
| --- | --- |
| Settings, channels, clients, agents, and roles | Are the ones in the Krabbfile. What it leaves out is removed, and a setting goes back to its default. |
| Plugins | The ones in the Krabbfile are installed. Any other stays installed and is named, since uninstalling also deletes its credentials. A channel plugin without its section is [closed](configuration.md#who-can-talk). |
| Credentials | Stay. A Krabbfile never holds them. |
| Client tokens | Stay while the Krabbfile names the client, even when it holds another token for it. A token whose client gets other access is named. A client that is gone loses its token. |
| Saved approvals | Stay as long as they still fit. The ones the Krabbfile adds are named with what they allow. |

An approval is forgotten, and named, when what it was given for changes or goes:

- Its channel, group chat, client, or agent is gone, or its channel is closed.
- The people, roles, presets, tools, shell, worktree, or approval mode of its channel or client
  are different afterwards.
- A plugin that provides tools comes from another source. A new version from the same source
  keeps the approvals.
- A new plugin provides tools while the `tools` plugin is not installed.

An approval covers one exact shell command, or writing one file or folder, in one conversation. It
never covers another tool. Those two tools belong to the `tools` plugin, and no other plugin can
take their names while it is installed. That is why a new plugin beside it keeps the approvals:
Krabb asks for each of the new tools as before.

An approval or token that is gone does not come back when a later import uses the name again.
An approval in the Krabbfile follows the same rule. For a conversation this home already has,
what changes here decides, so the copy in an export never brings a forgotten approval back. For a
new one, the access has to end up the same as in the Krabbfile. Until then it is left out and
named, and a later import can bring it. Krabb asks again for each forgotten one, and remembers the
latest 500, so importing the same file again does not bring it back. The same goes for an approval
that you remove yourself. Allow it again when Krabb
asks, or with `krabb approval allow`.

A capability whose chosen plugin is neither installed nor in the Krabbfile is named too, since
nothing provides it until you install that plugin.

Before it asks, the import also names each channel that accepts no messages afterwards, each one
that answers in groups only, and each one it opens to everybody. A Krabbfile exported before
0.2.0 has `allow = []` in every channel that lists no groups, which
[opens it to everybody](configuration.md#who-can-talk) when it names no person.
