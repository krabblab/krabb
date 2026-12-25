# Hardcoded Behavior

What Krabb decides in code instead of in `config.toml`, and whether each choice should become
a setting. It is a review for [issue 262](https://github.com/krabblab/krabb/issues/262), not a
promise: a setting exists only once [Configuration](../krabb-docs/configuration.md) names it.

## Table Of Contents

- [How To Read It](#how-to-read-it)
- [Candidates](#candidates)
- [Conversations And Turns](#conversations-and-turns)
- [Tasks And Schedules](#tasks-and-schedules)
- [Approval And Access](#approval-and-access)
- [Models And Context](#models-and-context)
- [Messages And Progress](#messages-and-progress)
- [Files, Media, And Storage](#files-media-and-storage)
- [Updates, Plugins, And Service](#updates-plugins-and-service)
- [Tools, Browser, And Computer](#tools-browser-and-computer)
- [Memory, Database, And Scheduler](#memory-database-and-scheduler)
- [Channels](#channels)
- [Servers And Remote Agents](#servers-and-remote-agents)
- [TUI](#tui)
- [Prompts And Messages](#prompts-and-messages)
- [Paths And Addresses](#paths-and-addresses)

## How To Read It

| Class | Meaning |
| --- | --- |
| **Setting** | Taste or a site's needs decide it, and no value is unsafe. |
| **Bounded** | A setting is useful, but code keeps enforcing a range. |
| **Fixed** | It protects Krabb, follows an outside limit, or nobody would gain from changing it. |

- A group shares one row when its values protect the same thing.
- The Code column names the constant, so `grep` finds it. A path without a crate is in
  `krabb-runtime/src`, and one that starts with a plugin's name is in `krabb-plugins`.
- System interface numbers, format versions, and drawing details such as frame intervals are
  left out, since they are not choices a person could make.
- A security or resource limit that becomes a setting stays checked in code. Its range is
  validated when `config.toml` is read, and a value outside it is refused.

## Candidates

The rows below marked **Setting** or **Bounded**, in the order they would help most.

| Candidate | Now | Suggested Range | Who Asks For It |
| --- | --- | --- | --- |
| Tool steps and tokens in one reply | 8 steps, 128,000 tokens | 1 to 32 steps, with tokens to match | Owners whose agent stops partway through longer work. |
| Length and time of a model reply | 4,096 tokens, 120 seconds on most routes | 256 to 32,768 tokens, 30 seconds to 1 hour | Owners of slow models, and anyone whose long answers are cut. |
| Shell command time | 120 seconds | 5 seconds to 4 minutes in a reply, 9 in a task | Builds and test suites. More needs a longer tool bound too. |
| Approval lifetime | 5 minutes | 1 to 60 minutes | People who are not beside their phone. |
| Browser sessions and idle time | 2, 10 minutes | 1 to 8, 1 to 60 minutes | Homes with several people, and small boards. |
| Computer session idle time | 10 minutes | 1 to 60 minutes | The same. |
| Attachment size | 4 MiB | 1 to 5 MiB, and more only once files travel outside the protocol frame | Photos and voice notes from recent phones. |
| Media cache per channel | 64 MiB, 256 files, 24 hours | 16 MiB to 1 GiB | Small disks, and busy groups. |
| Kept logs | 30 days, 64 MiB | 1 to 365 days, 1 MiB to 1 GiB | Small disks, and people who keep records. |
| Saved messages in a conversation | 1,000 | 100 to 10,000 | Long-running conversations. |
| Task attempts before it blocks | 3 | 1 to 10 | Unreliable providers and connections. |
| Progress timing | 30, 60, and 180 seconds | 10 seconds to 1 hour | People who find updates too frequent or too rare. |
| Charter and task prompts | Built in | Text added after them | Owners who want a different working style. |

## Conversations And Turns

| Behavior | Now | Class | Why | Code |
| --- | --- | --- | --- | --- |
| Steps with tools in one reply | 8 | Bounded | Longer work needs more, and without a bound a confused model never stops. | `lib.rs` `TOOL_STEPS` |
| Tool calls in one step | 16 | Fixed | The provider plugins share the same bound. | `lib.rs` `TOOL_CALLS` |
| Tools in one agent turn | 300 seconds | Fixed | Clients, channels, and plugins size their own waits from it. Longer work is a task, and `inference.max_seconds` bounds learned waits for the model. | `krabb-core/src/plugin.rs` `TURN_LIMIT` |
| Saved messages in a conversation | 1,000 | Bounded | Disk use against history. Compaction already follows the model's window. | `krabb-core/src/session.rs` `MESSAGE_HISTORY_LIMIT` |
| Kept conversations and deliveries | 100 | Bounded | Large groups may want more. The whole file stays under its byte limit. | `state.rs` `LIMIT` |
| Kept schedule conversations | 1,000 | Fixed | One for each schedule the scheduler holds. | `state.rs` `WORK_SESSION_LIMIT` |
| Session file | 32 MiB | Fixed | It is read into memory at each start. | `state.rs` `BYTE_LIMIT` |
| Remembered deliveries, against duplicates | 10,000 | Fixed | Forgetting one early answers a message twice. | `state.rs` `SEEN_LIMIT` |
| Finished runs of schedules | 1,000, for 30 days | Bounded | Audits may want more, and small disks less. | `state/runs.rs` `RUN_LIMIT` |
| Text in one message | 256 KiB, 64 items | Fixed | Part of the plugin protocol. | `krabb-core/src/types.rs` `TEXT_LIMIT`, `CONTENT_LIMIT` |
| One protocol frame | 8 MiB | Fixed | Part of the plugin protocol. | `krabb-core/src/jsonl.rs` `MAX` |
| Channels running at once | 64 | Fixed | One loop for each channel plugin, far above any real use. | `channels.rs` `WORKERS` |
| Connected clients | 64, and 16 for controls | Fixed | Protects the daemon. Controls must stay reachable while work is busy. | `ipc.rs` `CLIENTS`, `CONTROL_CONNECTIONS` |

## Tasks And Schedules

| Behavior | Now | Class | Why | Code |
| --- | --- | --- | --- | --- |
| Saved tasks | 64 | Bounded | Busy homes reach it. Each is held in memory and saved with every step. | `state/tasks.rs` `LIMIT` |
| Failed attempts before a task blocks | 3 | Bounded | Depends on how reliable the provider is. | `state/tasks/retry.rs` `ATTEMPTS` |
| Longest wait between attempts | 1 hour | Fixed | Doubles from seconds, and follows a provider's own answer when it gives one. | `state/tasks/retry.rs` |
| Task instructions and checkpoint | 64 KiB, 32 KiB | Fixed | Both are sent to the model at each step. | `krabb-core/src/task.rs` `INSTRUCTION_LIMIT`, `state/tasks.rs` `CHECKPOINT_LIMIT` |
| One background step | 10 minutes | Fixed | `inference.max_seconds` and learned waits already move it. | `routing.rs` `STEP_LIMIT` |
| One `/task extend` | 24 hours | Fixed | `inference.task_ceiling_seconds` bounds the total. | `tasks/control.rs` `EXTENSION_MINUTES` |
| Checks of a remote operation | 5 seconds, up to 5 minutes | Fixed | Kind to the other side, and quick enough for a person. | `state/tasks/operation.rs` `POLL_SECONDS`, `POLL_LIMIT` |
| Failed checks after a cancel | 12 | Fixed | About half an hour, and nobody waits for the result. | `state/tasks/operation.rs` `CANCELLED_CHECKS` |
| Destinations of one schedule | 16 | Fixed | Prevents one schedule from flooding every chat. | `krabb-core/src/schedule.rs` `DESTINATION_LIMIT` |
| Log of one schedule | 256 KiB | Fixed | Keeps `krabb schedule history` quick. | `schedules/execution.rs` `SCHEDULE_HISTORY_LIMIT` |

## Approval And Access

| Behavior | Now | Class | Why | Code |
| --- | --- | --- | --- | --- |
| Life of an approval | 5 minutes | Bounded | A longer life helps people away from their phone, and leaves a signed code valid for longer. The turn's tool bound, the TUI, and the plugin protocol wait must follow it. | `approval.rs` `LIFE` |
| Approvals waiting at once | 32 | Fixed | Prevents a flood of questions. | `approval.rs` `LIMIT` |
| Length of the shown action | 512 bytes of arguments, 1,024 for schedules | Fixed | A longer request is refused, since a person must see all they approve. | `lib.rs` `APPROVAL_ARGUMENT_LIMIT`, `APPROVAL_SCHEDULE_LIMIT` |
| Saved approval rules | 256 | Fixed | Keeps matching cheap and `config.toml` readable. | `access/rules.rs` `LIMIT` |
| Confirmation of a command | 2 minutes | Fixed | A code must not outlive the moment it was asked for. | `slash.rs` `CONFIRM` |
| Programs `packages` may run as administrator | apt, dnf, pacman, zypper | Fixed | A security boundary. | `access/sudo.rs` `PACKAGES` |
| One elevated Windows command | 150 seconds, and 30 to start | Fixed | A security boundary. It must stay above the time of a shell command. | `krabb-libs/process/src/elevation.rs` `LIMIT`, `FRESH` |
| Names in `secrets.shared` | 64 | Fixed | Far above any real list. | `shares.rs` `LIMIT` |
| Shortest backup passphrase | 8 characters | Fixed | A security floor. | `backup.rs` `PASSPHRASE` |
| Rounds that protect a backup's secrets | 600,000 | Fixed | The OWASP floor for this function. | `backup/seal.rs` `ROUNDS` |

## Models And Context

| Behavior | Now | Class | Why | Code |
| --- | --- | --- | --- | --- |
| Default models | One for each provider | Setting, exists | `model` and each provider's variable replace them. | `intelligence/*/src/model.rs` |
| Tokens in one turn, all steps together | 128,000 | Bounded | Stops a runaway turn. More tool steps need more, so it must move with them. | `lib.rs` `TOKEN_LIMIT` |
| One model request | 120 seconds, Codex 115, Ollama 300, local 600 | Bounded | Slow models and long replies need more, and `inference.max_seconds` does not raise it. | `intelligence/*/src/main.rs`, `intelligence/codex/src/codex.rs` `TURN_TIMEOUT` |
| Longest model reply | 4,096 tokens on most routes | Bounded | Long answers are cut, and longer ones cost more. | `intelligence/*/src/model.rs`, `intelligence/anthropic/src/context.rs` |
| Context of a local server that reports none | 4,096 tokens | Setting, exists | `KRABB_LOCAL_CONTEXT_LENGTH` and `KRABB_OLLAMA_CONTEXT_LENGTH`. | `intelligence/local/src/server.rs` `FALLBACK_CONTEXT` |
| Turns kept whole when compacting | 2 | Fixed | The person must still see what they last asked. | `ipc.rs` `COMPACT_RETAIN_TURNS` |
| Wait for a short reply | 60 seconds at first | Fixed | Learned waits replace it once a model was timed. | `routing.rs` `FAST_LIMIT` |
| Retries of a failed model call | 5, and 1 after a timeout | Fixed | More only delays the error, and providers count each one. | `failure.rs` `RETRY_LIMIT`, `TIMEOUT_LIMIT` |
| Longest wait a provider may ask for in a reply | 30 seconds | Fixed | Beyond it, saying so is better than silence. | `failure.rs` `WAIT_LIMIT` |
| Images in one turn | 4 MiB each and together | Fixed | They share one protocol frame. | `lib.rs` `IMAGE_LIMIT`, `IMAGE_TOTAL_LIMIT` |
| Instruction files | 8 KiB of context | Bounded | Large windows have room for more, and small ones do not. | `lib.rs` `CONTEXT_LIMIT` |

## Messages And Progress

| Behavior | Now | Class | Why | Code |
| --- | --- | --- | --- | --- |
| Progress updates in one turn | 5 | Fixed | Prevents a flood. `progress` changes the pace or turns them off, never the cap. | `progress.rs` `CAP` |
| Silence before an update | 30 seconds, then 60 | Bounded | The three modes may be too coarse. | `progress.rs` `THOUGHTFUL_FIRST`, `THOUGHTFUL_NEXT` |
| Silence before a task's update | 3 minutes, never under 2 | Bounded | The same. The floor prevents a flood. | `progress.rs` `TASK_FIRST`, `TASK_FLOOR` |
| Typing indicator timing | Half a second, then natural pauses | Fixed | Each platform's own indicator decides what is possible. | `typing.rs` |
| Attempts to confirm a received message | 3 | Fixed | The channel plugin restarts between them. | `lib.rs` `ACK_ATTEMPTS` |
| Rows in one listing | 5 in a terminal, 20 in a chat | Fixed | Terminal lists have pages. A chat list stops at 20. | `lib.rs` `CLI_LIST_PAGE_SIZE`, `slash.rs` `LIST` |
| Length of a command's reply | 1,900 characters | Fixed | Discord's limit is the smallest. | `slash.rs` `PART` |

## Files, Media, And Storage

| Behavior | Now | Class | Why | Code |
| --- | --- | --- | --- | --- |
| Largest attachment | 4 MiB | Bounded | Recent phones make larger photos. It must stay under half a protocol frame once encoded, so a higher limit needs another way to pass files. | `lib.rs` `MEDIA_LIMIT` |
| Attached text file | 64 KiB | Fixed | It goes into the model's context whole. | `lib.rs` `FILE_LIMIT` |
| Saved media | 64 MiB, 1,024 files | Bounded | Depends on the disk. | `media.rs` `BYTE_LIMIT`, `FILE_LIMIT` |
| Reading a PDF | 30 seconds, 1 GiB of memory | Fixed | A PDF comes from outside, so its reader is confined. | `pdf.rs` `TIME`, `MEMORY` |
| Credentials file | 1 MiB | Fixed | Far above any real one. | `credentials.rs` `LIMIT` |
| Diagnostic bundle | 10 MiB | Fixed | GitHub and most mail servers accept it. | `bundle.rs` `LIMIT` |
| Kept logs | 30 days, 64 MiB and 1,000 files a folder | Bounded | Small disks want less, and audits want more. | `storage.rs` |
| Kept cache | 30 days, 256 MiB, 1,000 files | Bounded | Depends on the disk. | `storage.rs` |
| Kept backups | 7 | Setting, exists | `backups.keep`. | `backup.rs` |

## Updates, Plugins, And Service

| Behavior | Now | Class | Why | Code |
| --- | --- | --- | --- | --- |
| Time between release checks | 6 hours, give or take 30 minutes | Fixed | `updates.krabb = "off"` stops them, and a shorter time only loads the server. | `autoupdate.rs` `EVERY`, `JITTER` |
| Wait after a failed check | 15 minutes, up to a day | Fixed | The same. | `autoupdate.rs` `BACKOFF`, `BACKOFF_LIMIT` |
| Wait for the new version to start | 60 seconds | Bounded | Slow boards with many plugins may need longer, and until then the old version is down. | `upgrade.rs` `READY` |
| Recovery points kept | 1 | Fixed | A second one would not be safe to return to after newer state was written. | `upgrade/snapshot.rs` |
| Size of a plugin archive | 64 MiB, 256 MiB unpacked, 10,000 files | Fixed | Protects the disk from a hostile archive. | `lib.rs` `ARCHIVE_LIMIT`, `ARCHIVE_EXPANDED`, `ARCHIVE_FILES` |
| Time of one download | 120 seconds | Bounded | A slow connection may not finish the largest archive in time. | `lib.rs` `DOWNLOAD_TIME` |
| Start check of a plugin | 30 seconds | Fixed | A healthy plugin answers in under a second. | `trial.rs` `LIMIT` |
| Extra plugins for one capability | 8 | Fixed | Each merged read asks every one. | `composition.rs` `ALSO_LIMIT` |
| Shutdown | 6 seconds a phase, 24 in all | Fixed | Windows ends a task after 30. | `lib.rs` `SHUTDOWN_LIMIT`, `SHUTDOWN_BACKSTOP` |

## Tools, Browser, And Computer

| Behavior | Now | Class | Why | Code |
| --- | --- | --- | --- | --- |
| One shell command | 120 seconds | Bounded | Builds and tests take longer. The range must stay inside the turn or step it runs in. | `tools/src/main.rs` `COMMAND_LIMIT` |
| Container for shell commands | 1 GiB of memory, 2 CPUs, 128 processes, 64 MiB of `/tmp` | Bounded | Builds need more. | `tools/src/shell.rs` |
| Output of a command | 2 MiB | Fixed | Bounded by the protocol frame. The model sees less. | `tools/src/main.rs` `OUTPUT_LIMIT` |
| One search | 10 seconds, 10,000 files, 256 MiB, 64 levels | Fixed | A search that needs more needs a narrower folder. | `tools/src/main.rs` `SEARCH_TIME`, `SEARCH_FILES`, `SEARCH_BYTES`, `SEARCH_DEPTH` |
| Reading a web page | 15 seconds, 2 MiB, 3 redirects | Fixed | Protects against pages that never end. | `tools/src/main.rs` `FETCH_TIME`, `FETCH_BODY_LIMIT`, `FETCH_REDIRECT_LIMIT` |
| Text kept of a web page | 48 KiB | Bounded | Large windows have room for more. | `tools/src/main.rs` `FETCH_TEXT_LIMIT` |
| Browser sessions at once | 2 | Bounded | Each one runs a browser, so memory decides. | `browser/src/main.rs` `SESSION_LIMIT` |
| Idle browser and computer sessions | 10 minutes | Bounded | Memory against starting again. | `browser/src/main.rs` `SESSION_IDLE`, `computer/src/main.rs` `SESSION_IDLE` |
| Screen of the isolated display | 1280 by 720 | Setting | Some applications need more room. Larger pictures cost more tokens. | `computer/src/main.rs` `SCREEN` |
| One transcription | 120 seconds | Bounded | Slow boards and long voice notes. | `whisper/src/main.rs` `COMMAND_LIMIT` |

## Memory, Database, And Scheduler

| Behavior | Now | Class | Why | Code |
| --- | --- | --- | --- | --- |
| Saved memories | 1,000, 256 KiB each, 32 MiB in all | Fixed | All are held in memory. More needs another store, not another number. | `memory/src/main.rs` `LIMIT`, `VALUE_LIMIT`, `BYTE_LIMIT` |
| Memories listed in each request | 32 | Bounded | Small windows want fewer. | `memory/src/main.rs` `INDEX_LIMIT` |
| Database size | 32 MiB, 10,000 records a table, 100 tables a database | Bounded | People who keep real data there reach it. | `sqlite/src/main.rs` `DB_LIMIT`, `sqlite/src/tables.rs` |
| Saved schedules | 1,000 | Fixed | Far above any real use. | `scheduler/src/main.rs` `LIMIT` |

## Channels

| Behavior | Now | Class | Why | Code |
| --- | --- | --- | --- | --- |
| Media cache of each channel | 64 MiB, 256 files | Bounded | Depends on the disk and the groups. One setting should serve every channel. | `channels/*/src` `MEDIA_CACHE_LIMIT`, `MEDIA_CACHE_FILES`; `channels/line/src/media.rs` `CACHE_LIMIT` |
| Life of cached media | 24 hours | Bounded | The same. | `channels/signal/src/main.rs` `MEDIA_TTL` |
| Messages waiting for the daemon | 4,096, or 256 for Discord and webhooks | Fixed | Protects memory while the daemon is down. | `channels/slack/src/main.rs` `INBOX_LIMIT`, `krabb-libs/webhook/src/inbox.rs` `QUEUE_LIMIT` |
| Slack history check | Every 60 seconds, 15 messages | Fixed | Slack's own limits for new applications. | `channels/slack/src/main.rs` `HISTORY_INTERVAL`, `HISTORY_LIMIT` |
| Length of one LINE message | 2,500 characters, 5 in a batch | Fixed | LINE accepts 5 messages in one request. | `channels/line/src/outbound.rs` `TEXT_LIMIT`, `BATCH` |

## Servers And Remote Agents

| Behavior | Now | Class | Why | Code |
| --- | --- | --- | --- | --- |
| Requests a minute to the API | 60 for each address | Setting, exists | `KRABB_API_RATE`. | `api/src/limit.rs` |
| Wait for an API reply | 300 seconds | Setting, exists | `KRABB_API_WAIT`. | `api/src/serve.rs` `WAIT` |
| Connections at once | 64 to the API, 8 to MCP and A2A | Bounded | A busy integration can reach 8. | `api/src/serve.rs`, `mcp/src/serve.rs`, `a2a/src/server.rs` `CONNECTIONS` |
| Size and time of a request | 128 to 512 KiB, 10 seconds | Fixed | Protects against requests that never end. | `api/src/http.rs` `BODY_LIMIT`, `mcp/src/serve.rs` `REQUEST_LIMIT` |
| MCP servers and their tools | 32 servers, 64 tools each, 128 offered | Bounded | Each offered tool costs tokens in every request, and some models refuse more than 128. | `mcp/src/servers.rs` `SERVER_LIMIT`, `TOOL_LIMIT`, `OFFERED_LIMIT` |
| Wait for an MCP server | 30 seconds | Bounded | Some tools do slow work. | `mcp/src/main.rs` `DEADLINE` |
| Wait for an A2A or ACP agent | 120 seconds | Fixed | Longer work is an operation, which has no such limit. | `a2a/src/lib.rs`, `acp/src/main.rs` `RPC_TIMEOUT` |
| Conversations of a remote client | 10 | Setting, exists | `conversations` in the client's section. | `remote.rs` `CONVERSATIONS` |
| Agents in one configuration | 64 | Fixed | Far above any real use. | `remote.rs` `AGENT_LIMIT` |

## TUI

| Behavior | Now | Class | Why | Code |
| --- | --- | --- | --- | --- |
| Colors | Krabb's theme | Setting, exists | `clients.tui.theme`. | `clients/tui/src/ui.rs` |
| Typewriter effect | On, 16 milliseconds a step | Setting, exists | The TUI saves whether it is on. Its speed follows the reply. | `clients/tui/src/ui.rs` `TYPEWRITER_INTERVAL` |
| Lines that show work in progress | Built-in sentences | Setting | Purely taste. Plain text also helps a screen reader. | `clients/tui/src/ui/generation.rs` `GENERATION_MESSAGES` |
| Open tabs | 10 | Fixed | One for each number key. | `clients/tui/src/ui/tabs.rs` `LIMIT` |
| Attachments in one message | 8, 4 MiB each | Fixed | Follows the message limits above. | `clients/tui/src/attachments.rs` `MAX`, `LIMIT` |
| Remembered inputs | 100 | Fixed | Enough to go back a day, and it is saved in plain text. | `clients/tui/src/data.rs` `HISTORY_LIMIT` |
| Attempts to reconnect | 6 | Fixed | After them the window says how to come back. | `clients/tui/src/ui/reconnect.rs` `ATTEMPTS` |

## Prompts And Messages

| Text | Class | Why | Code |
| --- | --- | --- | --- |
| Personality, `KRAB.md` and `KLAW.md` | Setting, exists | Each home holds its own copy, which `/hatch` or an editor changes. | `templates/KRAB.md`, `templates/KLAW.md` |
| Charter: safety, honesty, and how tools are used | Bounded | An owner may add to it. Its safety rules must stay, since other text can come from outside. | `templates/CHARTER.md` |
| How a background task works and reports | Bounded | The same. | `tasks/worker.rs` `TASK_PROMPT` |
| How a conversation is summarized | Fixed | A poor summary silently loses what a person said. | `compaction/summary.rs` `INSTRUCTIONS` |
| Sentence around a quoted message | Fixed | It marks the quote as data, a guard against injected instructions. | `krabb-core/src/reply.rs` `PREFIX` |
| Errors, confirmations, and help | Fixed | Translation would be its own feature, with every text in one catalog, not a setting for each. | Every crate |

## Paths And Addresses

| Behavior | Now | Class | Why | Code |
| --- | --- | --- | --- | --- |
| Home, workspace, media, and database | See [Paths](../krabb-docs/configuration.md#paths) | Setting, exists | `KRABB_HOME`, `KRABB_ROOT`, `KRABB_MEDIA`, `KRABB_DB`. | `home.rs` |
| Names of files inside the home | `data/`, `logs/`, `updates/` | Fixed | Migrations, backups, and recovery depend on them. | `krabb-libs/file/src/layout.rs` |
| System folders and the service account | `/var/lib/krabb-updates`, `krabb` | Fixed | Root acts on them, so nothing else may choose them. | `system.rs` `UPDATES`, `ACCOUNT` |
| Addresses the servers listen on | `127.0.0.1`, ports 8787 to 8791 | Setting, exists | Each server has a listen option or variable. | `api/src/serve.rs`, `mcp/src/serve.rs`, `a2a/src/server.rs` `DEFAULT_LISTEN` |
| Releases and plugin index | GitHub and its registry | Setting, exists | `KRABB_RELEASE_BASE` for one release and `KRABB_PLUGIN_INDEX`. Only this handbook documents them. | `releases.rs` `BASE`, `index.rs` `INDEX` |
| Who may sign a release or the plugin index, and Sigstore's keys | Krabb's own workflows, and the root in this build | Fixed | They decide which program replaces Krabb, and which plugins run. Newer keys come from Sigstore, and only when its root vouches for them. They are fetched for an unknown key only, so an old Krabb goes on trusting a key that Sigstore withdrew later. `KRABB_UNVERIFIED=1` skips the check for a `file://` release, for tests. | `releases/origin.rs`, `index/seal.rs`, `krabb-libs/proof` |
| Addresses of LINE and Telegram | The official ones | Fixed | A token sent elsewhere is a token lost. | `channels/line/src/main.rs` `API`, `channels/telegram/src/main.rs` |
