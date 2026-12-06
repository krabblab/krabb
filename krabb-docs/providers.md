# Providers

Providers are plugins selected by capability, not compiled into the core. A
provider must normalize its API responses into Krabb protocol types and keep
vendor-specific fields inside the plugin process.

## Table Of Contents

- [Models](#models)
- [Context](#context)
- [Search](#search)
- [Channels](#channels)
- [Platform Setup](#platform-setup)
- [Deployment Validation](#deployment-validation)
- [Selection](#selection)
- [Other Capabilities](#other-capabilities)
- [Agent Interoperability](#agent-interoperability)

## Models

| Plugin | Service | Credential route |
| --- | --- | --- |
| `codex` | Codex app-server | ChatGPT sign-in through the Codex CLI with `krabb codex login` |
| `openai` | OpenAI API | `KRABB_OPENAI_KEY`; optional `KRABB_OPENAI_MODEL` and `KRABB_OPENAI_BASE_URL` |
| `anthropic` | Anthropic Messages | `KRABB_ANTHROPIC_KEY` or encrypted credentials; optional `KRABB_ANTHROPIC_BASE_URL` |
| `gemini` | Gemini Developer API | `KRABB_GEMINI_KEY` or encrypted credentials |
| `ollama` | Ollama local or cloud API | `KRABB_OLLAMA_HOST`, `KRABB_OLLAMA_API_KEY`, or encrypted credentials |
| `openrouter` | OpenAI-compatible routed models | `KRABB_OPENROUTER_KEY`, `KRABB_OPENROUTER_MODEL`, or encrypted credentials |
| `local` | Any OpenAI-compatible server, such as llama.cpp, vLLM, or LM Studio | `KRABB_LOCAL_URL` (`auto` finds a running server); optional `KRABB_LOCAL_KEY` |

### Default models

An omitted model first inherits the host's
[argument, environment, and TOML defaults](configuration.md#provider-and-model-precedence).
`default`, the legacy `unset` value, and blank values resolve inside the selected
adapter. Explicit model names take precedence. OpenAI and
OpenRouter also honor their existing `KRABB_OPENAI_MODEL` and
`KRABB_OPENROUTER_MODEL` overrides before the built-in defaults.

These small/efficient defaults were verified against official catalogs on **2026-11-05**:

| Plugin / route | Default | Official source |
| --- | --- | --- |
| OpenAI | `gpt-6-luna` | [Model documentation](https://developers.openai.com/api/docs/models/gpt-6-luna) |
| Codex | `gpt-6-luna` | [Codex models](https://learn.chatgpt.com/docs/models) |
| Anthropic | `claude-haiku-5-5` | [Haiku overview](https://platform.claude.com/docs/en/models/haiku-5-5/overview) |
| Gemini | `gemini-3.5-flash-lite` | [Flash-Lite documentation](https://aistudio.google.com/docs/models/gemini-3.5-flash-lite) |
| OpenRouter | `deepseek/deepseek-v4.1-flash` | [OpenRouter model](https://openrouter.ai/deepseek/deepseek-v4.1-flash) |
| Ollama local / other hosts | `qwen3.5:4b` | [Local model](https://ollama.com/library/qwen3.5:4b) |
| Ollama Cloud (`https://ollama.com`) | `deepseek-v4.1-flash` | [Live cloud catalog](https://ollama.com/api/tags) |
| Local server | The first model the server lists | The server's `/v1/models` |

Qwen 3.5 4B is the selected small local Qwen model and must already be installed.
Qwen 3.6/3.8 have larger local tags; the checked Ollama cloud catalog does not list
Qwen 3.8 27B. DeepSeek V4.1 Flash is the selected efficient cloud model, verified
in both [Ollama's catalog](https://ollama.com/api/tags) and
[OpenRouter's catalog](https://openrouter.ai/deepseek/deepseek-v4.1-flash).
These Qwen and DeepSeek models support images and tools. Cloud API names omit
the CLI's `-cloud` suffix. Ollama Cloud requires an account and API key; a local
daemon proxying cloud models needs an explicit cloud model name. Krabb never pulls
models automatically.

Defaults are pinned in plugin releases, not discovered or upgraded at request time.
Unavailable defaults produce an error rather than falling back to a larger or older
model. Review the catalogs when updating these pins. Existing explicit session model
selections remain unchanged; saved `unset` sessions use these adapter defaults.
Codex sign-in now pins Luna instead of inheriting the account's model default.

Luna Chat Completions requests disable reasoning (required for tool calling) and cap
completion tokens at 4096. Ollama disables thinking unless explicitly overridden
through setup; its selected default models cap generation at 4096 tokens. Ollama's
[thinking and context controls](../krabb-plugins/intelligence/ollama/README.md#thinking-and-context)
also apply to explicit model selections. OpenRouter's DeepSeek default disables reasoning
and caps output at 4096 tokens. Anthropic retains its 4096-token output limit.
These choices reduce incidental usage; they are not an aggregate spending limit.
Gemini's default stays on the current Flash-Lite even for old transcripts. Historical
tool calls missing thought signatures are rendered as text context, without replaying
tools or downgrading the model. Explicit Gemini 2.x selection retains the legacy
transcript compatibility path.

The OpenAI API plugin is independent from Codex and uses OpenAI API credentials.
Codex preserves the Codex app-server integration and optional compatible API
key route. Model plugins accept normalized messages and return a bounded `ModelReply`.
They validate provider status codes, response bodies, tool calls, and stream
events before returning them to the host. A rejected malformed or missing-resource
request includes the provider's JSON error message, first line only and clipped to
200 characters; other rejected bodies are not echoed. The Codex plugin delegates to
the installed Codex CLI app-server and its ChatGPT sign-in, so it needs the Codex CLI;
to use an OpenAI API key, choose the OpenAI provider instead. `krabb init` offers the
sign-in right after installing Codex.
The adapter validates app-server responses and fails closed if required
operations are incompatible. Run `krabb codex login` or
`krabb codex login --device` to authenticate.

OpenAI and OpenRouter send the full tool catalog supplied by the host. The
runtime permits up to 16 tool invocations per turn, counted once each across
model steps. OpenAI, OpenRouter, Anthropic, and Ollama
coalesce text by size or a short timer and send at most 256 text notifications
per request. The final reply retains all generated text within
the response size limit, including text received after notifications stop.
Ollama streams complete at their terminal marker without waiting
for transport closure. Trailing data cannot change the completed reply or invalidate
it, including when it shares a transport chunk with the marker.
OpenRouter resolves implicit selections using `KRABB_OPENROUTER_MODEL`, then its
built-in DeepSeek V4.1 Flash default. Explicit model names take precedence.

Telegram images are inlined only after the host confines and bounds their
cached files. Codex-compatible chat completions use image URL content parts;
Anthropic uses base64 or HTTPS image blocks; Ollama receives base64 image data;
and Codex app-server receives inline data URLs. Model plugins advertise image
request support during their handshake, and the host rejects image turns when
the selected adapter does not advertise it. The selected model must still
support vision; Krabb does not silently substitute another model. Historical
downloaded images expire from the cache after 24 hours, while images committed
to a session are retained in its protected media area.

Codex sign-in forwards normalized screenshot results as app-server image items,
with the complete response bounded by the protocol frame limit. Gemini preserves
inline screenshot pixels alongside function responses and legacy tool history.

## Context

All six intelligence plugins use the same host context preparation. Before a
request, Krabb reserves output space, summarizes older conversation turns, and
reuses that summary. It tries provider-native compaction when advertised, then
portable summarization if unavailable or rejected. Only when the summarized
request still exceeds its budget does Krabb remove older complete turns. System
instructions, tool definitions, and the current user/tool exchange remain intact.
If those alone exceed the budget, the turn fails with guidance to shorten the
input, disable unused tools, or increase the context.

This applies to channels, TUI, CLI requests, scheduled turns, and model calls from
agent/client bridges. Daemon sessions persist summaries separately from their
bounded raw transcript; viewing history does not replace it with the summary.
Resetting a session clears its summary. Summaries retain useful continuity but
can omit details. They are also refreshed before the retained history fills up.

| Provider | Context budget | Compaction |
| --- | --- | --- |
| Anthropic | Model metadata | Native when advertised; portable fallback |
| Gemini | Model metadata | Portable summary |
| Ollama | Explicit setting, otherwise running model allocation; 4096 fallback | Portable summary |
| OpenAI / Codex | Documented model-family catalog, with an explicit override | Portable summary; Codex sign-in also has its own harness context management |
| OpenRouter | Model metadata and native-search endpoint limits | Portable summary |
| Local server | Explicit setting, otherwise the length the server reports; 4096 fallback | Portable summary |

OpenAI and Codex setup accept `KRABB_OPENAI_CONTEXT_LENGTH` and
`KRABB_CODEX_CONTEXT_LENGTH`: `auto` uses the catalog, or enter a token count
greater than one for a compatible deployment. Unknown model families use 4096
until overridden. Hosted OpenAI search limits the usable context to 128000 tokens.
Ollama's `auto` never increases the server allocation; an explicit setting sends
`options.num_ctx`. See its [setup guide](../krabb-plugins/intelligence/ollama/README.md#thinking-and-context).

Budgeting uses a conservative text estimate with allowances for templates, tool
schemas, and images, not each model's exact tokenizer. API adapters reserve up to
4096 output tokens, at most half a small context; reasoning consumes this space
as well. Codex sign-in delegates generation limits to its harness. Summarization
is bounded to 16 batches within the turn deadline and disables tools and search.
Long histories compact a bounded prefix first; any remaining overflow is truncated
from the oldest unprocessed turns while retaining the summary when it fits. A single
entry larger than the entire compaction allowance uses bounded summarization input;
its remaining detail can be lost. Exceeding the history workload no longer rejects
the whole turn before automatic compaction. Explicit manual compaction still rejects
multi-message workloads above that allowance rather than claiming to summarize unseen
messages; subsequent turns can compact them incrementally. Local context-limit rejections produce one failure
reply and do not restart the provider or requeue the message.
It adds model work only when needed and can incur provider usage charges. A model
that cannot produce a summary fails the turn instead of silently discarding history.
Model metadata and summary caches are bounded; metadata refreshes after five minutes.

## Search

Native web search runs only when the model declares it and the conversation's access
allows it. Owners, admins, and every role on a `standard` preset or wider may search by
default; narrower presets, such as the `hardened` and `restricted` defaults of members and
guests, need `search = true`, either for that role, such as `[roles.member] search =
true`, or for everyone in a channel or client section, where `search = false` turns it off.
A role's own setting decides before its section's. The model decides whether a request
needs it; a link in an answer alone does not prove a search ran. Krabb preserves source
links in replies, tells the model whether search is allowed, and never installs or
substitutes a separate search service when native search is unavailable or not allowed.

| Provider | Native search behavior |
| --- | --- |
| OpenAI | Responses `web_search` for supported model families |
| Codex sign-in | Live web search through Codex app-server |
| Anthropic | Web search when model metadata advertises support |
| Gemini | Google Search grounding; Gemini 3 can combine it with function tools |
| OpenRouter | Only endpoints advertising native search, with routing fallback disabled |
| Ollama | No native chat search; no fallback service |
| Local server | No native chat search; no fallback service |

Gemini 2 supports grounding when no function tools are supplied; it cannot combine
both in one request. OpenRouter's default web plugin is disabled to prevent its
third-party search fallback. A compatible OpenAI API endpoint must implement
Responses and native search for a model advertised as supporting them. Provider
account access, regional restrictions, and search charges still apply. See the
[OpenAI search guide](https://developers.openai.com/api/docs/guides/tools-web-search),
[Anthropic search guide](https://platform.claude.com/docs/en/agents-and-tools/tool-use/web-search-tool),
[Gemini grounding guide](https://ai.google.dev/gemini-api/docs/generate-content/google-search),
and [OpenRouter server tools](https://openrouter.ai/docs/guides/features/server-tools/web-search).

Provider search never becomes a local shell or filesystem call. Signed provider
continuations stay opaque and are replayed only for their originating provider
and model. Anthropic paused searches are buffered until complete; other adapters
can stream visible text. Summary requests disable search. The optional Krabb
`web_fetch` tool remains available for exact HTTPS URLs when channel tools are enabled.

## Channels

| Plugin | Transport | Required secret |
| --- | --- | --- |
| `telegram` | Bot API long polling | `KRABB_TELEGRAM_TOKEN` |
| `discord` | Gateway receive and REST send | `KRABB_DISCORD_TOKEN` |
| `whatsapp` | Cloud API webhook receive and Graph API send | `KRABB_WHATSAPP_TOKEN`, `KRABB_WHATSAPP_APP_SECRET`, `KRABB_WHATSAPP_VERIFY` |
| `signal` | Managed signal-cli receive and send | `KRABB_SIGNAL_ACCOUNT` |
| `slack` | Web API polling and Socket Mode credentials | `KRABB_SLACK_BOT_TOKEN`, `KRABB_SLACK_APP_TOKEN` |

Channel plugins own polling cursors, provider limits, message chunking and
edits, and attachment normalization. They never decide whether a sender is
Channel turns use portable Markdown. Channel plugins advertise accepted input
formats in their handshake and render supported formatting at the platform boundary.
Telegram uses native message entities, Signal uses signal-cli text styles, Slack
uses structured rich-text blocks, and Discord and WhatsApp receive their own markup.
Emphasis, links, code, lists, headings, and quotes retain their supported presentation;
unsupported structures remain readable text. Signal and WhatsApp expose link targets
as visible URLs. Plugins without Markdown support receive a plain-text fallback.

Formatting applies to sends, streamed edits, scheduled messages, and delivery retries.
The original Markdown stays in transcripts and the outbox. Rich-text chunks keep
styles valid and obey platform limits; streaming drafts update only the first chunk,
with overflow sent once during final delivery. TUI and CLI formatting remain unchanged.

## Platform Setup

Use the channel guide for installation and Krabb setup. Each guide links to the
platform's own documentation for creating accounts, apps, permissions, and tokens.

| Channel | Krabb guide | External setup |
| --- | --- | --- |
| Telegram | [Setup](../krabb-plugins/channels/telegram/README.md#setup) | [Telegram bot tutorial](https://core.telegram.org/bots/tutorial) |
| Discord | [Setup](../krabb-plugins/channels/discord/README.md#setup) | [Discord getting started](https://docs.discord.com/developers/quick-start/getting-started) |
| WhatsApp | [Setup](../krabb-plugins/channels/whatsapp/README.md#setup) | [Meta Cloud API](https://developers.facebook.com/documentation/business-messaging/whatsapp/get-started) |
| Signal | [Setup](../krabb-plugins/channels/signal/README.md#setup) | [signal-cli installation and account setup](https://github.com/AsamK/signal-cli#usage) |
| Slack | [Setup](../krabb-plugins/channels/slack/README.md#setup) | [Slack Socket Mode](https://docs.slack.dev/apis/events-api/using-socket-mode/) |

After installation, run `krabb <id> setup` as the same OS user as the daemon.
Setup saves the declared secrets and settings in encrypted storage and requests
activation. Follow the channel guide for any external prerequisites, then send
a direct message and check the reply. Existing channels run alongside new ones.
For group conversations, configure [channel policy](configuration.md#channel-policy).

`krabb plugin setup <id>` is the full command. All plugins declaring secrets or
settings support setup, including intelligence plugins such as `krabb openai setup` for an
API key. Codex has no key and signs in with `krabb codex login` instead.
See [shared setup](authentication.md#plugin-setup) for service paths, environment
overrides, and activation details.

## Deployment Validation

Setup configures credentials; a successful setup or handshake does not prove
that an external account, model, or channel is ready. Local fixture tests
cover protocol behavior and failure recovery. Record successful real installation
checks in the [functional test matrix](../FUNCTIONAL.md) and basic platform checks
in [Compatibility](../COMPATIBILITY.md). Only tick the existing checkboxes; do not
add status prose or notes.

Before enabling an integration for regular use:

1. Install the plugin, run `krabb <id> setup`, and configure the model or channel
   explicitly. Use `krabb doctor` to inspect local health. Confirm the account's
   model access, app permissions, and channel allowlist.
2. With a test account, complete a text turn, a two-step tool turn, and an image
   turn when the selected model supports images. Check that repeated calls to
   the same tool receive their own results and that streaming reaches completion.
3. For a channel, verify receive/reply, long messages, thread routing, and permitted
   media. Try an unauthorized sender and confirm no agent turn is started.
4. Restart the daemon with an inbound event awaiting acknowledgement. Check
   recovery and delivery state. Disconnect and reconnect the integration; ensure
   it resumes without replaying a mutating tool or losing accepted messages.
5. Run it under representative load and monitor errors, latency, memory, disk,
   and queue depth. Record the model/service version, platform, duration, load,
   and outcome; choose acceptance limits appropriate to the deployment.

Automated tests use synthetic credentials and loopback HTTP/WebSocket or process
fixtures. They never contact live providers. Live acceptance is an operator-run
step and may incur provider charges. A passing local suite is not a live-service
or cross-platform production certification.

All five non-Codex model adapters retain structured tool history. Gemini now
streams SSE responses as well; blocked or empty responses are errors. Streaming
adapters reject premature connection closure instead of returning partial tool
calls as a successful generation. Native tool history uses the existing protocol;
legacy text-only history remains readable without inventing provider call IDs
for old text markers.
If a previous turn ended without recording a tool result, the next request marks
its execution status as unknown. It does not replay the tool or report success.

The daemon currently sends generated Discord and WhatsApp replies as text even
though their adapters support media uploads. Signal requires an independently
installed `signal-cli` with a registered or linked account; Slack needs its external app configured;
WhatsApp needs a public HTTPS webhook proxy. These are deployment prerequisites,
not actions performed by `setup`.

## Selection

Use `krabb plugin list` and `krabb doctor` to inspect installed providers.
All loaded channel plugins receive messages concurrently. Set `provider` and
`model` under `[channels.<id>]` to route different channels to different intelligence
plugins; see [channel configuration](configuration.md#channel-policy).
The global provider/model remains the fallback, and TUI sessions can choose their
provider independently. Requests to distinct provider processes can run concurrently;
requests to the same process are serialized.

## Other Capabilities

| Capability | Plugins | What it provides |
| --- | --- | --- |
| `tool` | Tools, Browser, Computer | Filesystem and Git operations, approved shell access, browser automation, and desktop control. |
| `mcp`, `resource`, `tool` | MCP | Tools of connected MCP servers, offered to the model under Krabb's approvals. |
| `memory` | Memory | Scoped agent memory records with search and management commands. |
| `scheduler` | Scheduler | Persistent scheduled agent tasks and controlled execution. |
| `store` | SQLite | Agent-accessible structured data, key/value values, leases, durable queue records, and event deduplication. |
| `speech` | Whisper | Voice transcription through a local Whisper-compatible executable. |
| `client` | TUI | A terminal interface connected to the daemon. |

Model plugins also advertise the `vision` capability when they accept image
inputs. The host checks that capability before dispatching an image turn.

## Agent Interoperability

The `acp` plugin starts a configured local executable that implements ACP. The
`a2a` plugin discovers and calls a remote A2A agent. The `ag-ui` plugin serves
a loopback run endpoint with run, text, frontend tool-call, state snapshot, and
error events. These protocols connect compatible agents; they do not imply
compatibility with unrelated agent-specific interfaces. See each plugin README
for supported features and limits. ACP and A2A coalesce updates after the first
255 notifications, reserving one final notification for the remaining text.
ACP filesystem calls are routed through Krabb's tools plugin with the selected
workspace confined to `KRABB_ROOT` and writes subject to the approval mode.
The daemon reports a missing or incompatible capability instead of silently
substituting another provider. Select a model for a session with
`krabb session model <id> <model>`. When a model plugin is installed, use
`krabb ask [--provider <id>] [--model <model>] <prompt...>` for a one-shot request.
Omitted flags inherit the configured defaults using the precedence described above.
