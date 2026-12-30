# Providers

Providers are plugins selected by capability, not compiled into the core. A provider
normalizes its API responses into Krabb protocol types, and keeps vendor-specific fields
inside its own process.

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

| Plugin | Service | Credential Route |
| --- | --- | --- |
| `codex` | Codex app-server | ChatGPT sign-in through the Codex CLI, with `krabb codex login`. |
| `openai` | OpenAI API | `KRABB_OPENAI_KEY`. Optional: `KRABB_OPENAI_MODEL`, `KRABB_OPENAI_BASE_URL`. |
| `anthropic` | Anthropic Messages | `KRABB_ANTHROPIC_KEY` or encrypted credentials. Optional: `KRABB_ANTHROPIC_BASE_URL`. |
| `gemini` | Gemini Developer API | `KRABB_GEMINI_KEY` or encrypted credentials. |
| `ollama` | Ollama local or cloud API | `KRABB_OLLAMA_HOST`, `KRABB_OLLAMA_API_KEY`, or encrypted credentials. |
| `openrouter` | OpenAI-compatible routed models | `KRABB_OPENROUTER_KEY`, `KRABB_OPENROUTER_MODEL`, or encrypted credentials. |
| `local` | Any OpenAI-compatible server, such as llama.cpp, vLLM, or LM Studio | `KRABB_LOCAL_URL` (`auto` finds a running server). Optional: `KRABB_LOCAL_KEY`. |

### Default Models

An omitted model first inherits the host's
[argument, environment, and TOML defaults](configuration.md#provider-and-model-precedence).

- `default`, the legacy `unset` value, and blank values resolve inside the selected adapter.
- Explicit model names take precedence.
- OpenAI and OpenRouter also honor `KRABB_OPENAI_MODEL` and `KRABB_OPENROUTER_MODEL` before
  their built-in defaults.

These small, efficient defaults were verified against official catalogs on **2026-11-05**:

| Plugin or Route | Default | Official Source |
| --- | --- | --- |
| OpenAI | `gpt-6-luna` | [Model documentation](https://developers.openai.com/api/docs/models/gpt-6-luna) |
| Codex | `gpt-6-luna` | [Codex models](https://learn.chatgpt.com/docs/models) |
| Anthropic | `claude-haiku-5-5` | [Haiku overview](https://platform.claude.com/docs/en/models/haiku-5-5/overview) |
| Gemini | `gemini-3.5-flash-lite` | [Flash-Lite documentation](https://aistudio.google.com/docs/models/gemini-3.5-flash-lite) |
| OpenRouter | `deepseek/deepseek-v4.1-flash` | [OpenRouter model](https://openrouter.ai/deepseek/deepseek-v4.1-flash) |
| Ollama local, other hosts | `qwen3.5:4b` | [Local model](https://ollama.com/library/qwen3.5:4b) |
| Ollama Cloud (`https://ollama.com`) | `deepseek-v4.1-flash` | [Live cloud catalog](https://ollama.com/api/tags) |
| Local server | The first model the server lists. | The server's `/v1/models` |

#### About These Models

- Qwen 3.5 4B is the selected small local Qwen model, and must already be installed. Qwen
  3.6 and 3.8 have larger local tags, and the checked Ollama cloud catalog does not list
  Qwen 3.8 27B.
- DeepSeek V4.1 Flash is the selected efficient cloud model, verified in both
  [Ollama's catalog](https://ollama.com/api/tags) and
  [OpenRouter's catalog](https://openrouter.ai/deepseek/deepseek-v4.1-flash).
- These Qwen and DeepSeek models support images and tools.
- Cloud API names leave out the CLI's `-cloud` suffix.
- Ollama Cloud needs an account and API key. A local daemon proxying cloud models needs an
  explicit cloud model name.

> [!NOTE]
> Krabb never pulls models automatically.

#### How Defaults Are Pinned

- Defaults are pinned in plugin releases, never discovered or upgraded at request time.
- An unavailable default produces an error, never a fallback to a larger or older model.
- Review the catalogs when updating these pins.
- Existing explicit session model choices stay unchanged. Saved `unset` sessions use these
  adapter defaults.
- Codex sign-in pins Luna instead of inheriting the account's model default.

### Choosing From A List

Setup, `/settings` in the TUI, and `/model list` in every channel show the models your account or
server offers. `krabb <provider> models` prints them, such as `krabb anthropic models`.

- Anthropic, OpenAI, and Ollama list the newest models first. On your own Ollama server, those are
  the ones that you pulled or changed last. OpenRouter lists the most popular first, and the other
  lists keep the order of their provider.
- To search a long list, send `/model list <part>`, or type a part of a name in setup or the TUI.
- Anthropic marks the models it will retire as deprecated.
- OpenRouter shows the models that answer with text and can use tools.
- OpenAI and Gemini do not say which of their models hold a conversation, so names with a word such as
  `image`, `tts`, or `embedding` are left out. With your own `KRABB_OPENAI_BASE_URL`, nothing is.
- A model that is not in the list can still be typed.

### Output Limits

| Route | Limits |
| --- | --- |
| Luna Chat Completions | Reasoning off, which tool calling requires. Completion tokens capped at 4096, or `limits.reply_tokens`. |
| Ollama | Thinking off unless you override it in setup. The selected default models cap generation at 4096 tokens, or `limits.reply_tokens`. |
| OpenRouter's DeepSeek default | Reasoning off. Output capped at 4096 tokens, or `limits.reply_tokens`. |
| Anthropic | Keeps its 4096-token output limit, or `limits.reply_tokens`. |

Ollama's
[thinking and context controls](../krabb-plugins/intelligence/ollama/README.md#thinking-and-context)
also apply to explicit model choices.

> [!NOTE]
> These choices reduce incidental usage. They are not an aggregate spending limit.

#### Gemini History

- Gemini's default stays on the current Flash-Lite, even for old transcripts.
- Historical tool calls missing thought signatures are rendered as text context, without
  replaying tools or downgrading the model.
- An explicit Gemini 2.x choice keeps the legacy transcript compatibility path.

### OpenAI And Codex

| Plugin | Uses |
| --- | --- |
| `openai` | OpenAI API credentials, independently of Codex. |
| `codex` | The installed Codex CLI app-server and its ChatGPT sign-in, so it needs the Codex CLI. It also keeps an optional compatible API key route. |

- To use an OpenAI API key, choose the OpenAI provider.
- `krabb init` offers the Codex sign-in right after installing Codex. Authenticate with
  `krabb codex login` or `krabb codex login --device`.
- The Codex adapter validates app-server responses, and fails closed if required operations
  are incompatible.

### How Model Plugins Behave

- They accept normalized messages and return a bounded `ModelReply`.
- They validate provider status codes, response bodies, tool calls, and stream events before
  returning them to the host.
- A rejected malformed or missing-resource request includes the provider's JSON error
  message, first line only, clipped to 200 characters. Other rejected bodies are not echoed.

#### Tools And Streaming

- OpenAI and OpenRouter send the full tool catalog the host supplies.
- The runtime allows up to 16 tool invocations per turn, counted once each across model
  steps.
- OpenAI, OpenRouter, Anthropic, and Ollama coalesce text by size or a short timer, and send
  at most 256 text notifications per request.
- The final reply keeps all generated text within the response size limit, text received
  after notifications stop included.
- Ollama streams complete at their terminal marker, without waiting for the transport to
  close. Trailing data cannot change or invalidate the completed reply, even in the same
  transport chunk as the marker.
- OpenRouter resolves implicit choices with `KRABB_OPENROUTER_MODEL`, then its built-in
  DeepSeek V4.1 Flash default. Explicit model names take precedence.

#### History

- All five non-Codex model adapters keep structured tool history.
- Gemini streams SSE responses too. Blocked or empty responses are errors.
- Streaming adapters reject a premature connection close, rather than returning partial tool
  calls as a successful generation.
- Native tool history uses the existing protocol. Legacy text-only history stays readable,
  without inventing provider call IDs for old text markers.
- If a previous turn ended without recording a tool result, the next request marks its
  execution status as unknown. It never replays the tool or reports success.

#### Images

| Route | Image Format |
| --- | --- |
| Codex-compatible chat completions | Image URL content parts. |
| Anthropic | Base64 or HTTPS image blocks. |
| Ollama | Base64 image data. |
| Codex app-server | Inline data URLs. |

- Telegram images are inlined only after the host confines and bounds their cached files.
- Model plugins advertise image support in their handshake, and the host rejects image turns
  when the selected adapter does not.
- The selected model must still support vision. Krabb never silently substitutes another
  model.
- Historical downloaded images expire from the cache after 24 hours. Images committed to a
  session are kept in its protected media area.
- Codex sign-in forwards normalized screenshot results as app-server image items, with the
  complete response bounded by the protocol frame limit.
- Gemini keeps inline screenshot pixels alongside function responses and legacy tool
  history.

## Context

All six intelligence plugins share the same host context preparation. Before a request,
Krabb:

1. Reserves output space.
2. Summarizes older conversation turns, and reuses that summary.
3. Tries provider-native compaction when advertised, then portable summarization when that
   is unavailable or rejected.
4. Removes older complete turns only when the summarized request still exceeds its budget.

System instructions, tool definitions, and the current user and tool exchange always stay
intact. If those alone exceed the budget, the turn fails with guidance to shorten the input,
turn off unused tools, or increase the context.

### Where It Applies

- Channels, the TUI, CLI requests, scheduled turns, and model calls from agent and client
  bridges.
- Daemon sessions save summaries separately from their bounded raw transcript, and viewing
  history never replaces it with the summary.
- Resetting a session clears its summary.
- Summaries keep useful continuity but can leave out details. They are also refreshed before
  the kept history fills up.

| Provider | Context Budget | Compaction |
| --- | --- | --- |
| Anthropic | Model metadata. | Native when advertised, portable as fallback. |
| Gemini | Model metadata. | Portable summary. |
| Ollama | An explicit setting, otherwise the running model's allocation, with 4096 as fallback. | Portable summary. |
| OpenAI, Codex | The documented model-family catalog, with an explicit override. | Portable summary. Codex sign-in also has its own harness context management. |
| OpenRouter | Model metadata and native-search endpoint limits. | Portable summary. |
| Local server | An explicit setting, otherwise the length the server reports, with 4096 as fallback. | Portable summary. |

### Settings

OpenAI and Codex setup accept:

| Setting | Effect |
| --- | --- |
| `KRABB_OPENAI_CONTEXT_LENGTH`, `KRABB_CODEX_CONTEXT_LENGTH` | `auto` uses the catalog, or enter a token count greater than one for a compatible deployment. |

- Unknown model families use 4096 until overridden.
- OpenAI's own web search accepts at most 128,000 tokens of context. Where a conversation may
  search, that is the window of every model that can, also with a longer one set. Where search is
  off, the window of the model applies, or the one you set. This includes background tasks and
  channels whose [role](access.md) may not search.
- Turning search on in a long conversation summarizes its older turns to fit, so the next reply can
  take longer. The history itself stays complete.
- Codex gives its models 272,000 tokens by default, so `auto` stays within that there. A longer
  one needs `model_context_window` in the configuration of Codex, too.
- A longer context costs more, because every request sends it again. OpenAI also charges twice the
  price for input of [GPT-6](https://developers.openai.com/api/docs/models/gpt-6-luna) beyond
  272,000 tokens. To keep it short with search off, set `KRABB_OPENAI_CONTEXT_LENGTH` or
  `KRABB_CODEX_CONTEXT_LENGTH`, such as to `128000`.
- `/status` shows the window that applied to the last reply, and about how much of it is in use.
- Ollama's `auto` never increases the server allocation, and an explicit setting sends
  `options.num_ctx`. See its
  [setup guide](../krabb-plugins/intelligence/ollama/README.md#thinking-and-context).

### How Budgeting Works

- Budgeting uses a conservative text estimate, with allowances for templates, tool schemas,
  and images, not each model's exact tokenizer.
- API adapters reserve up to 4096 output tokens, or `limits.reply_tokens`, at most half a small context. Reasoning uses
  this space too.
- Codex sign-in delegates generation limits to its harness.
- Summarization is bounded to 16 batches within the turn deadline, with tools and search off.
- Model metadata and summary caches are bounded, and metadata refreshes after five minutes.

### Long Histories

- Long histories compact a bounded prefix first. Any remaining overflow is truncated from the
  oldest unprocessed turns, keeping the summary when it fits.
- A single entry larger than the whole compaction allowance uses bounded summarization input,
  and its remaining detail can be lost.
- Exceeding the history workload no longer rejects the whole turn before automatic
  compaction.
- Explicit manual compaction still rejects multi-message workloads above that allowance,
  rather than claiming to summarize unseen messages. Later turns can compact them
  incrementally.
- Local context-limit rejections produce one failure reply, without restarting the provider
  or requeuing the message.

> [!IMPORTANT]
> Compaction adds model work only when needed, and can incur provider usage charges. A model
> that cannot produce a summary fails the turn, rather than silently discarding history.

## Search

Native web search runs only when the model declares it and the conversation's access allows
it.

| Who | Search by Default |
| --- | --- |
| Owners, admins, and every role on `standard` or wider | Yes. |
| Narrower presets, such as the `hardened` and `restricted` defaults of members and guests | Only with `search = true`. |

- Set `search = true` for a role, such as `[roles.member] search = true`, or for everyone in a
  channel or client section, where `search = false` turns it off.
- A role's own setting decides before its section's.
- The model decides whether a request needs search. A link in an answer alone does not prove
  a search ran.
- Krabb keeps source links in replies and tells the model whether search is on. When it is off,
  the model knows why, and your Krabb says so with the fix: another model with `/model`, or the
  narrowest setting that allows it and whom else that opens search to.
- A provider plugin that does not describe its models leaves Krabb unable to tell. Krabb then
  says only that, not that search is missing.

> [!NOTE]
> Krabb never installs or substitutes a separate search service when native search is
> unavailable or not allowed, and tells the model not to look for another one by itself. A search
> tool you install, such as an MCP server, still works.

| Provider | Native Search |
| --- | --- |
| OpenAI | Responses `web_search`, for supported model families. |
| Codex sign-in | Live web search through the Codex app-server. |
| Anthropic | Web search, when model metadata advertises support. |
| Gemini | Google Search grounding. Gemini 3 can combine it with function tools. |
| OpenRouter | Only endpoints that advertise native search, with routing fallback off. |
| Ollama | No native chat search, and no fallback service. |
| Local server | No native chat search, and no fallback service. |

- Gemini 2 supports grounding only when no function tools are supplied, which is rare in a
  conversation. Krabb then says that search is off. Choose Gemini 3 to have both.
- OpenRouter's default web plugin is off, to prevent its third-party search fallback.
- A compatible OpenAI API endpoint must implement Responses and native search for a model
  advertised as supporting them.
- Provider account access, regional restrictions, and search charges still apply.

Provider guides: [OpenAI search](https://developers.openai.com/api/docs/guides/tools-web-search),
[Anthropic search](https://platform.claude.com/docs/en/agents-and-tools/tool-use/web-search-tool),
[Gemini grounding](https://ai.google.dev/gemini-api/docs/generate-content/google-search),
and [OpenRouter server tools](https://openrouter.ai/docs/guides/features/server-tools/web-search).

### Search Safety

- Provider search never becomes a local shell or filesystem call.
- Signed provider continuations stay opaque, and are replayed only for their originating
  provider and model.
- Anthropic paused searches are buffered until complete. Other adapters can stream visible
  text.
- Summary requests turn search off.
- The optional Krabb `web_fetch` tool stays available for exact HTTPS URLs when channel tools
  are on.

## Channels

| Plugin | Transport | Required Secret |
| --- | --- | --- |
| `telegram` | Bot API long polling | `KRABB_TELEGRAM_TOKEN` |
| `discord` | Gateway receive and REST send | `KRABB_DISCORD_TOKEN` |
| `whatsapp` | Cloud API webhook receive and Graph API send | `KRABB_WHATSAPP_TOKEN`, `KRABB_WHATSAPP_APP_SECRET`, `KRABB_WHATSAPP_VERIFY` |
| `signal` | Managed signal-cli receive and send | `KRABB_SIGNAL_ACCOUNT` |
| `slack` | Web API polling and Socket Mode credentials | `KRABB_SLACK_BOT_TOKEN`, `KRABB_SLACK_APP_TOKEN` |
| `line` | Messaging API webhook receive, reply and push send | `KRABB_LINE_TOKEN`, `KRABB_LINE_SECRET` |

Channel plugins own polling cursors, provider limits, message chunking and edits, and
attachment normalization. They never decide whether a sender is authorized: that decision
belongs to the daemon policy.

### Formatting

Channel turns use portable Markdown. Channel plugins advertise the input formats they accept
in their handshake, and render supported formatting at the platform boundary.

| Channel | Rendering |
| --- | --- |
| Telegram | Native message entities. |
| Signal | signal-cli text styles. |
| Slack | Structured rich-text blocks. |
| Discord, WhatsApp | Their own markup. |
| LINE | Plain text, since LINE shows no formatting. |
| Plugins without Markdown support | A plain-text fallback. |

- Emphasis, links, code, lists, headings, and quotes keep their supported presentation, and
  unsupported structures stay readable text.
- Signal and WhatsApp show link targets as visible URLs.
- Formatting applies to sends, streamed edits, scheduled messages, and delivery retries.
- The original Markdown stays in transcripts and the outbox.
- Rich-text chunks keep styles valid and obey platform limits. Streaming drafts update only
  the first chunk, and overflow is sent once during final delivery.
- TUI and CLI formatting are unchanged.

## Platform Setup

Each channel guide covers installation and Krabb setup, and links to the platform's own
documentation for accounts, apps, permissions, and tokens.

| Channel | Krabb Guide | External Setup |
| --- | --- | --- |
| Telegram | [Setup](../krabb-plugins/channels/telegram/README.md#setup) | [Telegram bot tutorial](https://core.telegram.org/bots/tutorial) |
| Discord | [Setup](../krabb-plugins/channels/discord/README.md#setup) | [Discord getting started](https://docs.discord.com/developers/quick-start/getting-started) |
| WhatsApp | [Setup](../krabb-plugins/channels/whatsapp/README.md#setup) | [Meta Cloud API](https://developers.facebook.com/documentation/business-messaging/whatsapp/get-started) |
| Signal | [Setup](../krabb-plugins/channels/signal/README.md#setup) | [signal-cli installation and account setup](https://github.com/AsamK/signal-cli#usage) |
| Slack | [Setup](../krabb-plugins/channels/slack/README.md#setup) | [Slack Socket Mode](https://docs.slack.dev/apis/events-api/using-socket-mode/) |
| LINE | [Setup](../krabb-plugins/channels/line/README.md#setup) | [LINE Messaging API](https://developers.line.biz/en/docs/messaging-api/getting-started/) |

1. Run `krabb <id> setup` as the same OS user as the daemon. It saves the declared secrets
   and settings in encrypted storage, and asks for activation.
2. Follow the channel guide for any external prerequisites.
3. Name yourself the channel's [owner](configuration.md#who-can-talk), send a direct message,
   and check the reply.
4. For group conversations, configure [channel policy](configuration.md#channel-policy).

Existing channels run alongside new ones.

- `krabb plugin setup <id>` is the full command.
- Every plugin that declares secrets or settings supports setup, intelligence plugins
  included, such as `krabb openai setup` for an API key.
- Codex has no key, and signs in with `krabb codex login` instead.

[Shared setup](authentication.md#plugin-setup) covers service paths, environment overrides,
and activation.

### Prerequisites Setup Does Not Handle

| Channel | Needs |
| --- | --- |
| Signal | An independently installed `signal-cli` with a registered or linked account. |
| Slack | Its external app configured. |
| WhatsApp, LINE | A public HTTPS address for the webhook, as [Webhooks](webhooks.md) explains. |

> [!NOTE]
> The daemon currently sends generated Discord and WhatsApp replies as text, even though their
> adapters support media uploads.

## Deployment Validation

Setup configures credentials, but a successful setup or handshake does not prove that an
external account, model, or channel is ready.

- Local fixture tests cover protocol behavior and failure recovery.
- Record successful real installation checks in the
  [functional test matrix](../FUNCTIONAL.md), and basic platform checks in
  [Compatibility](../COMPATIBILITY.md). Only tick the existing checkboxes, without adding
  status prose or notes.

Before enabling an integration for regular use:

1. **Configure.** Install the plugin, run `krabb <id> setup`, and set the model or channel
   explicitly. Use `krabb doctor` for local health. Confirm the account's model access, app
   permissions, and channel allowlist.
2. **Test turns.** With a test account, complete a text turn, a two-step tool turn, and an
   image turn when the model supports images. Check that repeated calls to the same tool get
   their own results, and that streaming reaches completion.
3. **Test the channel.** Verify receive and reply, long messages, thread routing, and
   permitted media. Try an unauthorized sender, and confirm no agent turn starts.
4. **Test recovery.** Restart the daemon with an inbound event awaiting acknowledgement, and
   check recovery and delivery state. Disconnect and reconnect the integration, and make sure
   it resumes without replaying a mutating tool or losing accepted messages.
5. **Test under load.** Run it under representative load, and monitor errors, latency,
   memory, disk, and queue depth. Record the model or service version, platform, duration,
   load, and outcome, and choose acceptance limits that fit the deployment.

> [!NOTE]
> Automated tests use synthetic credentials and loopback HTTP, WebSocket, or process fixtures,
> and never contact live providers. Live acceptance is an operator-run step that may incur
> provider charges. A passing local suite is not a live-service or cross-platform production
> certification.

## Selection

- `krabb plugin list` and `krabb doctor` show the installed providers.
- All loaded channel plugins receive messages concurrently.
- Set `provider` and `model` under `[channels.<id>]` to route different channels to different
  intelligence plugins. See [channel configuration](configuration.md#channel-policy).
- The global provider and model remain the fallback, and TUI sessions can choose their
  provider independently.
- Requests to distinct provider processes can run concurrently. Requests to the same process
  are serialized.

## Other Capabilities

| Capability | Plugins | What It Provides |
| --- | --- | --- |
| `tool` | Tools, Browser, Computer | Filesystem and Git operations, approved shell access, browser automation, and desktop control. |
| `mcp`, `resource`, `tool` | MCP | Tools of connected MCP servers, offered to the model under Krabb's approvals. |
| `memory` | Memory | Scoped agent memory records, with search and management commands. |
| `scheduler` | Scheduler | Persistent scheduled agent tasks and controlled execution. |
| `store` | SQLite | Agent-accessible structured data, key-value values, leases, durable queue records, and event deduplication. |
| `speech` | Whisper | Voice transcription through a local Whisper-compatible executable. |
| `client` | TUI | A terminal interface connected to the daemon. |

Model plugins also advertise the `vision` capability when they accept image inputs, and the
host checks it before dispatching an image turn.

## Agent Interoperability

| Plugin | Does |
| --- | --- |
| `acp` | Starts a configured local executable that implements ACP. |
| `a2a` | Discovers and calls a remote A2A agent. |
| `ag-ui` | Serves a loopback run endpoint with run, text, frontend tool-call, state snapshot, and error events. |

- [OpenClaw](openclaw.md) shows a tested example with another agent, over all three protocols
  it shares with Krabb.
- These protocols connect compatible agents, and imply no compatibility with unrelated
  agent-specific interfaces. Each plugin's README lists its supported features and limits.
- ACP and A2A coalesce updates after the first 255 notifications, keeping one final
  notification for the remaining text.
- ACP filesystem calls go through Krabb's tools plugin, with the selected workspace confined
  to `KRABB_ROOT` and writes subject to the approval mode.
- The daemon reports a missing or incompatible capability, rather than silently substituting
  another provider.

| To | Run |
| --- | --- |
| Choose a model for a session | `krabb session model <id> <model>` |
| Make a one-shot request, once a model plugin is installed | `krabb ask [--provider <id>] [--model <model>] <prompt...>` |

Omitted flags inherit the configured defaults, with the precedence above.
