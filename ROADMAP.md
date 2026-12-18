# Roadmap

Krabb is an agent runtime and OS for native and external agents. Its default
experience is one Orchestrator that owns outcomes and coordinates work for the
requester. Users can run additional Orchestrators and connect them as peers.
Channels and clients provide access to authorized agents; they do not define an
agent's identity, intelligence provider, or ownership of state.

This is a delivery plan, not a claim that the described features already ship.
Versions express dependency and product priority; milestone due dates are targets
that keep releases in order, not promises. Ship useful increments within each
milestone. The first public release, v0.1, must be useful without a source checkout:
install official binaries, configure a single Krabbling, and interact through a
channel or client. Each later release keeps one topic: operations, media,
embedded devices, agents, the ecosystem, and stabilization. A release ships when
all its parts meet their acceptance; parts may land earlier as increments. v0.7 is
the planned final release series before v1.0.

## Table Of Contents

- [Product Contract](#product-contract)
- [Release Policy](#release-policy)
- [Engineering Gates](#engineering-gates)
- [v0.1 | Soft Shell](#v01--soft-shell)
- [v0.2 | Steady Claw](#v02--steady-claw)
- [v0.3 | Keen Eyestalk](#v03--keen-eyestalk)
- [v0.4 | Tiny Pincer](#v04--tiny-pincer)
- [v0.5 | Many Legs](#v05--many-legs)
- [v0.6 | Wide Carapace](#v06--wide-carapace)
- [v0.7 | Final Molt](#v07--final-molt)
- [v1.0 | Hard Shell](#v10--hard-shell)

## Product Contract

- Make simplicity a requirement across every release: use clear language,
  predictable commands, sensible defaults, and the fewest necessary steps.
  Reveal advanced options when needed; do not require users to understand internal
  architecture for everyday tasks. Keep permissions, consequences, and recovery
  visible even when the workflow is automatic.
- Use one agent abstraction with the roles Orchestrator, Executor, and
  Subexecutor. The delegation hierarchy is Orchestrator -> Executor ->
  Subexecutor. Subexecutors return bounded results to their Executor; further
  subdivision returns to that Executor instead of creating another role level.
- An Orchestrator owns objectives, plans, coordination, result verification,
  progress reporting, and escalation. It can work directly without spawning
  agents. Executors own delegated work; Subexecutors handle smaller tasks.
- Orchestrators connect as peers, never as subordinate Orchestrators. Requests
  between peers do not transfer ownership of their teams. Keep delegation
  relationships separate from the graph of connections and visibility grants.
- Give every agent its own stable identity, instructions, provider/model
  selection, context, memory, workspace, configuration, and granted capabilities.
  Support independent native agents and explicitly connected external agents.
- Default to one Orchestrator and lazy creation of optional workers. Do not
  require a team, container engine, cloud provider, or remote control service.
  Keep direct interaction with any authorized agent possible through interfaces.
- Avoid an arbitrary architectural agent-count ceiling. Enforce explicit limits
  on active work, queues, storage, provider usage, and delegated budgets. Idle
  agent definitions must not require resident models or plugin processes.
- Give humans one accountable contact, coherent progress, and consolidated
  results. Escalate decisions that require their authority or missing information;
  do not make humans relay messages or repeatedly reconstruct team context.
- Keep the core provider-neutral and capability-free. Shared contracts belong
  in core, orchestration and durable host state in runtime, and external I/O,
  media engines, intelligence, channels, and UI behavior in their integrations.

## Release Policy

- All v0.x releases are unstable and may change commands, configuration, data
  layout, APIs, and plugin contracts. State breaking changes and migration effects
  clearly; instability is not permission to lose data or silently weaken policy.
- Make every supported upgrade a managed operation: the user executes the upgrade,
  or previously authorized automatic updates do it. Do not require manual file
  moves, configuration rewrites, service reinstallation, or database repair as
  the normal upgrade procedure.
- Version persistent schemas separately from application and protocol versions.
  Maintain ordered migrations from the first supported installation format,
  including skipped releases. Validate the complete migration path before changes;
  identify unsupported paths before touching the installation.
- Ship `krabb-migrations` with v0.1 and invoke it through the installer or updater,
  including upgrades from recognized development homes. Establish recovery
  machinery before adopting the new agent layout.
  Preserve identity, sessions, artifacts, credentials, grants, and plugin state.
- Publish compatible host, plugin, and client version ranges. Negotiate protocol
  support and reject incompatible operations explicitly. A breaking v0.x change
  may require coordinated component updates; never silently speak a different API.
- Retain a validated recovery point until an upgrade is accepted. Distinguish
  rollback during upgrade from downgrading after new user writes: the latter needs
  a tested reverse migration or an explicit restore with its data-loss consequences.
- Define supported upgrade origins, operating-system versions, architectures,
  release channels, and maintenance periods. Keep pre-release channels opt-in.
  Preserve existing grants during migration; new authority needs separate consent.

## Engineering Gates

These requirements apply to every milestone; later hardening releases do not
postpone baseline security, durability, efficiency, or portability.

- Keep small, cohesive modules, typed boundaries and errors, bounded asynchronous
  work, cancellation, and explicit ownership. Record consequential design choices
  and test their contracts. Extract shared behavior without speculative frameworks.
- Choose the simplest design that meets the actual requirements. Reuse established
  contracts and shared behavior; add abstractions, dependencies, configuration, or
  resident processes only when their benefit justifies their complexity and cost.
- Run formatting, spacing, Clippy, tests, rustdoc, guidance validation, and security
  checks. Keep the full local coverage gates at or above their configured 80%
  baseline; coverage complements behavioral verification and never replaces it.
- Test protocol framing, malformed plugins, capability negotiation, isolation,
  approvals, concurrency, crashes, retries, updates, and rollback with deterministic
  fixtures. Automated tests must not call paid provider APIs.
- Add fault injection and property-based or fuzz testing at parsers, protocols,
  migrations, and state transitions. Reproduce failures before repairing them;
  do not mask flakes or reduce gates to make a release pass.
- Build and exercise Linux, macOS, and Windows on x86_64 and aarch64. Distinguish
  build support, emulated tests, native tests, and verified functional support.
  Publish feature-specific limitations instead of claiming universal parity.
- Maintain resource baselines from v0.2: idle and peak memory, CPU, startup and
  response overhead, queue latency, storage growth, and recovery time. Separate
  Krabb overhead from local inference and optional media engines. Set regression
  budgets on fixed workloads and hardware before accepting optimizations.
- Keep secrets out of logs, artifacts, and exports by default. Keep shell opt-in,
  tool access confined, and authorization enforced by the host. Process plugins
  are fault boundaries, not a claim of OS sandboxing for untrusted native code.
- Maintain a threat model and local, redacted operational evidence without
  telemetry. Protect actor identity across interface boundaries and treat model,
  document, tool, and remote-agent output as untrusted input, never new authority.
- Gate external changes with operation IDs and durable receipts where possible.
  After uncertain mutation or lost acknowledgement, reconcile or report uncertainty;
  do not replay mutating work or promise universal exactly-once external effects.
- Keep implementation documentation and the release ledger accurate. Record real
  functional successes in the existing compatibility and component checkboxes;
  passing builds or unit tests alone do not qualify.

## v0.1 | Soft Shell

A working single-agent Krabbling on Linux, macOS, and Windows.

- Deliver the CLI and daemon as versioned GitHub Release artifacts, and official
  plugins as independently versioned, digest-addressed registry artifacts listed
  in the plugin index, for supported targets. Validate the existing packaging and checksum
  verification end to end; users must not need Git, Cargo, or a repository clone.
  Provide copyable Unix and PowerShell installation commands and manual downloads.
- Make `krabb plugin install <id>` resolve the newest protocol-compatible indexed
  plugin version from any working directory. Record the installed version, origin, digest, and
  approved grants; use that origin for updates. Keep source installs and `--link`
  explicit development options rather than prerequisites for ordinary users.
- Resolve default installs against published versions, not unreleased code on the
  main branch. Support explicit versions, check host/plugin compatibility
  before replacement, and explain unavailable artifacts or unsupported targets
  without silently compiling from source.
- Introduce `krabb-migrations` as the shared, versioned migration machinery shipped
  with the host, not an optional plugin or a separate user installation. Keep
  upgrade orchestration in runtime and component-specific state transformations
  with their owners behind explicit migration contracts.
- Provide `krabb update` as the single entrypoint for updating the CLI, daemon,
  and installed plugins to a compatible release set. Preview versions, migrations,
  permission changes, and expected interruption before approval. Download, verify,
  and stage all required components before disrupting the working installation;
  abort the transaction if any required component cannot be prepared.
- Make `krabb update` handle breaking configuration, home-layout,
  and persisted-state changes automatically. Provide an ordered migration registry,
  schema versions, exclusive upgrade ownership, and a durable journal. Support
  skipped releases through validated paths; reject unknown or newer schemas before
  mutation rather than guessing their format.
- Preflight compatibility, disk space, permissions, and required component
  migrations; safely quiesce writes and create a validated recovery point before
  changes. Use resumable or safely repeatable steps, update affected service
  definitions, and verify startup before committing. Recover compatible code and
  state together after interruption or failure, without replaying external actions.
  Users should not need to edit internal files or reinstall services to upgrade.
- Activate the prepared release set in a controlled sequence, restarting affected
  plugins and the service where required, then check readiness before declaring
  success. Preserve previously stopped services and detached plugins. Handle
  executable replacement on every supported OS, including Windows, and retain
  recovery tooling that works when the new daemon cannot start.
- Automatically restore the last working compatible binaries, configuration, and
  state if activation or health checks fail. Provide `krabb update --rollback` for
  explicit recovery and show the retained recovery point in update status. Prevent
  concurrent upgrades and preserve recovery material until successful validation.
  After new user writes, require a compatible reverse migration or explain and
  confirm any data loss before restoring an older snapshot; never silently discard
  conversations or resurrect removed credentials and grants.
- Provide one complete first-run path in the README: install, initialize, select
  and configure a provider/model, connect a channel or open the TUI, and exchange
  the first message. Explain local versus remote inference, required credentials,
  optional dependencies, and which plugins remain experimental.
- Make routine operation usable from the first release: discoverable help,
  actionable health and configuration errors, visible installation/update progress,
  service start/stop/restart, and documented manual upgrades and uninstallation.
  Preserve configuration and credentials during upgrades. Keep failed replacements
  recoverable. Advanced distribution and scheduled updates follow in v0.2.
- Remove a plugin's saved credentials, tokens, and authorization grants on
  uninstall, including its entries in Krabb-managed secret stores and keyrings.
  Stop its access before cleanup; report incomplete cleanup and make it retryable.
  Preserve unrelated plugins' credentials and retain non-secret user data unless
  deletion is requested. Distinguish uninstall from temporary detach or update.
  Explain that external environment variables, provider-side key revocation, and
  existing backups need separate handling; restoration must not silently reactivate
  removed credentials or grants.
- Make setup resumable and safe to repeat without overwriting a working
  configuration. Validate selections before saving, mask credentials, allow empty
  keys where supported, and provide an explicit connection test. Show the effective
  provider/model and configuration scope; explain when a change takes effect and
  whether a restart is needed.
- Give every setup field a readable label, a short explanation of its purpose,
  required/optional status, and an appropriate default or example. Explain where
  to obtain credentials and distinguish local hosts from cloud endpoints. Present
  environment-variable names as secondary technical details, not the main prompt.
  Declare this metadata with each plugin and render it through the shared setup
  flow so providers, channels, and clients use consistent interaction patterns.
- Show whether a saved value exists without revealing secrets. Offer explicit
  keep/change/clear choices, with Enter preserving existing values during repeat
  setup. Explain blank-value behavior for first-time setup; use choices and typed
  validation where practical, retain valid answers after errors, and summarize
  changes and their activation outcome without exposing credentials.
- Make `status` and `doctor` distinguish installed, configured, running, and ready.
  Report unavailable dependencies and failed activation honestly, with a specific
  next action and redacted diagnostics. Never report full health solely because
  configuration parses or plugin binaries exist.
- Give long operations visible progress, bounded waits, and safe cancellation.
  Preserve user input and conversation history across recoverable failures, show
  queued/running/failed turn state, and emit one actionable failure notification
  instead of repeated apologies or automatic retries of uncertain mutations.
- Preview disruptive changes and their recovery path once, then carry out the
  approved operation without repetitive prompts. Provide predictable exit codes,
  noninteractive behavior, and accessible plain-text output. Expose data locations,
  backup/restore instructions, and privacy-safe troubleshooting from the first-run
  guide so recovery does not require reading source code.
- Audit and align all user-facing CLI and TUI output, using the existing plugin
  output as the reference for spacing, indentation, hierarchy, and concise results.
  Apply consistent terminology, labels, ordering, pagination, prompts, empty states,
  warnings, errors, and next actions across setup, configuration, sessions, services,
  updates, diagnostics, and plugin operations.
- Share presentation conventions and reusable formatting where appropriate while
  respecting CLI output and interactive TUI layouts. Keep progress from colliding
  with prompts or final results, handle narrow terminals and long values, preserve
  copyable commands and paths, and support readable output without color. Keep
  redirected output free of terminal controls and machine-readable output free of
  decorative text; keep internal diagnostics out of normal user-facing results.
- Share slash-command definitions, dispatch, authorization, help, and results
  across supported channels and clients through adapters. Include `/help`,
  `/status`, `/model`, and `/session` for inspection, selection, new conversations,
  and cancellation. Expose `/workspace`, `/approvals`, `/schedule`, `/memory`,
  `/data`, and `/plugin` where the installed capabilities and caller grants allow.
- Handle slash commands deterministically without an intelligence turn. Bind
  operations to the authenticated sender and intended conversation; channel users
  must not inherit local CLI/TUI operator authority. Require confirmation for
  destructive actions and reject unauthorized requests without changing state.
- Register native command menus where supported and provide text-command handling
  otherwise. Keep command names and semantics consistent, support platform-specific
  addressing and argument formats, and show actionable usage for invalid commands.
  Verify command routing, cancellation during a turn, permission boundaries, and
  help visibility across channel/client adapters.
- Complete the [compatibility checklist](COMPATIBILITY.md): initialization and
  health checks, daemon start/stop/restart with persistence, a real intelligence
  turn, a channel round trip, a client interaction, and plugin installation.
- Keep the useful minimum to the daemon, one configured intelligence provider,
  and one channel or client. Verify both remote and local inference paths without
  requiring every provider or optional component in a basic installation.
- Scope component acceptance to the [v0.1 functional matrix](FUNCTIONAL.md).
- Support all six targets: x86_64 and aarch64 on each of Linux, macOS, and
  Windows. Build, package, and test every target in CI.
- Keep one row per operating system (Linux, macOS, Windows) and one per
  architecture (x86_64, aarch64) in the basic compatibility matrix. Require the
  basic functional flow on each system and each architecture; a successful build
  alone is insufficient.
- Run detailed component functionality once per component, independently of the
  platform matrix. Add focused target-specific checks for native dependencies,
  service management, process containment, paths, permissions, and packaging rather
  than repeating every provider/plugin scenario on all six targets.
- Keep unsupported or unverified targets explicitly experimental until their basic
  checks pass. Never infer an ARM64 result from x86_64, or mark unchecked results
  complete to meet a release date. Preserve the recorded successful checks.

Acceptance: on a clean machine without Git or Rust, a new user can install the
published host and selected plugins, configure a Krabbling, exchange a message,
use slash commands, operate the service, and follow the documented upgrade path.
The single-agent flow works across all three operating systems and every
architecture advertised as supported, with the basic and component matrices
reflecting actual functional results. Test interrupted downloads, invalid checksums,
incompatible artifacts, and failed activation without losing the working setup.
Exercise migrations from every supported origin, including skipped releases and
interruption at each phase. Verify `krabb update` handles the host, installed plugins,
and service together; failed readiness restores a usable installation, and explicit
rollback works without the new daemon. Test setup with a user unfamiliar with
environment-variable names, including repeat setup and credential clearing.
Verify plugin uninstall removes managed credentials
and grants, preserves unrelated state, and reports cleanup failures accurately.
Review representative CLI/TUI success, empty, partial-failure, and error screens
for consistent presentation, including narrow terminals, no-color mode, redirected
output, and JSON output where supported.
Delegation and the draft integrations listed above are outside the v0.1 boundary.

## v0.2 | Steady Claw

Run, update, and recover Krabb with confidence.

### Durability

Deepen single-agent recovery and the v0.1 migration machinery, and establish
operational and resource baselines before structural changes.

- Resolve known high and medium reliability findings; strengthen queue ownership,
  cancellation, persistence, plugin recovery, and delivery reconciliation. Keep
  repeated failures bounded and avoid duplicate failure replies or restart loops.
- Keep fast, thoughtful, and background request classes. Minimal host continuation
  and optional runner extended operations share durability and one host registry;
  neither depends on scheduler triggers.
- Publish measured host control-acknowledgement latency (proposed p95 within one
  second) and foreground/background wait under a documented reference load and
  hardware. Run opt-in local-model cold-start, pressure, and long wall-clock soak
  benchmarks outside CI before claiming end-to-end responsiveness.
- Extend durable foreground and background work with natural-language pause,
  resume, cancellation, and steering in the originating conversation. Preserve
  durable task identity across reconnections without cross-chat task interaction.
  Existing context-sharing visibility does not grant task-control authority.
- Replace fixed request cutoffs with measured provider/model allowances and separate
  inference, operation, waiting, cleanup, and user spending limits. Support slow
  local inference and operations that outlive a turn without retrying uncertain
  effects or requiring the scheduler.
- Verify task controls under busy inference, duplicate commands, stale workers,
  permission changes, day-long downtime, and delivery backpressure. Measure control
  responsiveness and fairness; protect paused work and reconcile external receipts.
- Extend `krabb-migrations` fault coverage and recovery diagnostics for increasingly
  complex state changes. Exercise disk exhaustion, partial writes, process
  termination, and recovery failures across host and plugin migration boundaries.
- Add consistent backup, verification, restore, and retention workflows for host
  and plugin state. Separate configuration export from a complete backup; define
  quiescing or snapshot contracts and explicit handling of encrypted credentials
  and keyring material. Prove restoration on a fresh installation.
- Extend baseline readiness and truthful loaded-plugin status with bounded
  diagnostic bundles, task/delivery correlation IDs, and actionable errors. Report
  failed activation and unavailable providers without claiming full health.
- Reconcile TUI offline session changes on daemon reconnect without overwriting
  concurrent history. Stabilize scheduler restart recovery with deterministic
  readiness synchronization and suitable instrumented-runner deadlines.
- Establish reproducible resource measurements and baseline interruption/soak
  workloads. Keep native provider search capability-aware and permissioned;
  unsupported search must not trigger an implicit substitute service.
- Remove ownership catalog entries together with the attachments they describe.

Acceptance: recover an interrupted migration and restore a complete installation;
crash/retry tests show no silent state loss or automatic replay of uncertain actions.

### Distribution

Extend the v0.1 coordinated update and rollback workflow with stronger release
provenance, distribution options, and opt-in scheduled upgrades.

- Sign the release checksums and the v0.1 plugin index, which already provides
  immutable versions, verified digests, and protocol compatibility metadata. Add
  trusted signing identities, key rotation, dependency inventories, and build
  provenance; plan reproducible build verification.
- Extend official artifact resolution and lockfiles to coordinated component
  upgrades. Preserve explicit source/link development and private-install workflows.
  Do not overwrite managed development installations.
- Extend the v0.1 host-owned upgrade transaction: resolve compatible components,
  download and verify, preflight, drain or checkpoint work safely, snapshot,
  migrate, promote, restart only where needed, health-check, and commit or recover.
- Extend the existing platform service and recovery integration to additional
  distribution mechanisms. Restore compatible code and data together; do not
  advertise zero interruption where a host restart is required.
- Show update availability, scope, progress, restart needs, and failures in CLI,
  status, and the host API. Preserve configuration, credentials, and durable work.
  Treat expanded permissions or unavailable migration paths as explicit blockers.
- Publish reproducible OCI images and documented Docker/Podman operation, mounted
  secrets, persistent volumes, health checks, graceful shutdown, and rootless
  defaults. Keep optional plugins out of the base image unless explicitly selected.
- Ship a Docker Compose file and a Kubernetes Helm chart for one daemon per home:
  persistent storage, mounted secrets, probes, and no second replica on one home.

- Publish packages for Homebrew, Winget, Scoop, Debian, RPM, AUR, and Nix, and
  rootless multi-architecture container images, each verified against signed
  releases.

#### Scheduled Updates

- Keep automatic updates disabled until the operator opts in. Configure release
  channel, version pinning, included components, local time, IANA timezone,
  maintenance window, and a maximum wait for active work.
- Check trusted metadata periodically with backoff and jitter. Cache checks and
  expose availability without requiring a daemon restart or busy polling.
- Specify daylight-saving, asleep/offline, and missed-window behavior; default to
  the next permitted window. Allow pause, snooze, update-now, and disabling the
  schedule. Avoid replaying multiple missed upgrade attempts after reconnect.
- Execute the same verified migration transaction as manual upgrades. Coordinate
  host and plugin updates under one lock; keep in-flight external mutations safe,
  defer when draining is unsafe, and stop retry loops after failed activation.
- Require separate approval for newly requested authority; update opt-in does not
  authorize broader filesystem, credential, or network access. Report deferred
  updates and recovery outcomes locally and through configured interfaces.
- Define ownership when a package manager, container deployment, or app store
  controls installation. Use that supported update mechanism rather than rewriting
  externally managed files; clients and the daemon may have different schedules.

Acceptance: clean-host install and skipped-version upgrade work on supported
platforms; scheduled updates respect their window, preserve work, and recover from
bad downloads, incompatible plugins, migration interruption, and failed startup.

### Experience

Refine the first-release experience for a broader audience, with a useful default
Orchestrator and consistent everyday operation and recovery guidance.

- Refine onboarding and recovery using feedback from v0.1 installations. Improve
  guidance for provider/model selection, channel linking, and TUI use; distinguish
  missing configuration, unsupported capabilities, quota errors, and unavailable
  services across the expanded feature set.
- Improve `doctor`, `status`, help, shell completion, progress, and noninteractive
  JSON output. Extend the shared v0.1 command registry and channel/client adapters
  to new features without separate authorization or slash-command implementations.
- Present objectives, conversations, pending decisions, tasks, and artifacts
  coherently. Keep direct agent access available without making the user coordinate
  specialists. Provide inspectable activity without exposing private reasoning.
- Verify Unicode messages and filenames, multilingual input, IANA timezones,
  keyboard navigation, screen-reader output, and locale-independent stored values.
  Prepare localization and right-to-left layouts; document actual language coverage.
- Document architecture, configuration precedence, provider limits, data ownership,
  backup/restore, upgrade policy, permissions, and troubleshooting. Add deterministic
  onboarding and command-output tests and clean-machine acceptance walkthroughs.
- Search conversation history across visible sessions from the TUI and CLI.
- Publish a project website with an install guide, a documentation site built
  from krabb-docs and krabb-handbook, and a blog for release notes and technical posts.
- Audit hardcoded behavior and make it configurable where useful. Keep security
  and resource limits enforced in code, adjustable only within validated ranges.

Acceptance: a new user can install, configure, converse, inspect health, back up,
and upgrade a Krabbling without reading source code or editing internal state.

## v0.3 | Keen Eyestalk

Files, images, voice, and video in every conversation.

### Recorded Media

Exchange text, files, images, audio, and recorded video across supported interfaces.
Ship file exchange and images first, then voice and video as independently usable
increments. Keep every processing engine optional and suitable for local or remote use.

- Declare input and output support separately for each selected model and endpoint,
  including formats and limits. Re-evaluate support when model selection changes;
  understanding an image or audio clip does not imply generating that medium.
- Reuse normalized media/artifact contracts, authenticated transfer, bounded
  processing, cancellation, retention, cleanup, and delivery receipts. Preserve
  source attachments and identify derived content, subject to retention policy.
- Prefer native inputs when supported. Reuse platform transcripts where available
  and appropriate; use alternative transcription, parsing, or conversion only when
  configured. Report unsupported media without silent provider switching or uploads.
- Extend channel/client adapters for uploads, downloads, captions, previews or
  playback, and platform limits. Distinguish native media delivery from a generic
  file attachment, with a clear alternative when the interface cannot render it.

#### Files And Images

- Read native document inputs or use explicit parsers for PDF, office documents,
  spreadsheets, and text. Bound decompression and parsing; report encrypted,
  malformed, unsupported, or partly interpreted documents with their limitations.
- Generate and edit downloadable shell scripts, source files, JSON, CSV, Markdown,
  and other text artifacts. Use tools/libraries for PDF, spreadsheets, and binary
  outputs. Creating or sending executable content must not execute it.
- Support native vision and optional image generation/editing. Keep file names,
  MIME types, versions, ownership, and provenance; deliver actual artifacts rather
  than only code blocks or inaccessible host paths.

#### Voice And Video

- Accept voice notes and audio through native audio models or optional local/remote
  STT. Retain Whisper as an STT implementation and provide guided setup without
  requiring hand-written wrappers for supported engines.
- Add local/remote TTS and native audio output. Offer text, voice, both, or
  follow-input replies, with voice and language selection independent of the
  conversational model. Deliver voice notes or audio files as supported.
- Support native video understanding and explicit alternatives using frames,
  timestamps, and transcripts. Explain that extracted material loses information
  and must not be presented as full native video comprehension.
- Add optional image/video generation and editing backends with durable job state,
  progress, cancellation, result retrieval, and expiry. Handle uncertain remote
  completion without automatically repeating paid generation.
- Verify media input on live Signal and Discord accounts, Windows terminals, and
  desktop clipboards, beyond simulated tests.

Acceptance: receive, interpret, create, and deliver representative files and media
on supported routes; test mixed turns, model switches, limits, interrupted jobs,
and missing capabilities with deterministic fixtures and separate functional checks.

### Realtime

Extend recorded media to live voice and optional live video where both the
provider and interface support it, while preserving the lightweight base setup.

- Add optional streaming audio input/output, turn detection, playback, interruption,
  and echo handling. Preserve transcripts and task continuity according to policy;
  stop speech independently from cancelling unrelated agent work.
- Add explicitly enabled camera/screen streams and supported live video inputs.
  Negotiate codecs, sample rates, frame rates, bandwidth, and provider capabilities;
  unsupported combinations fail clearly rather than silently recording elsewhere.
- Bound session duration, concurrency, buffering, latency, and cost. Handle network
  changes, reconnects, provider failure, device loss, and client suspension without
  duplicated speech, orphan sessions, or accidentally continuing capture.
- Use visible capture indicators and explicit microphone/camera permissions.
  Define recording retention and deletion; default to retaining no raw live recording
  beyond the processing needs unless the operator enables recording.

Acceptance: a supported live session can be interrupted, disconnected, resumed,
and stopped with bounded resources, clear capture state, and no unintended actions.

## v0.4 | Tiny Pincer

Krabb on small boards and on every hardware it can reach, fast and lean.

### Devices

Run Krabb well on small devices, such as a Raspberry Pi, a Jetson, or an ARM mini PC,
with local models and speech sized for them, so private assistants work without a big
server.

- Add a fast System 1 model that classifies each request as fast, thoughtful, or
  background, and names the tool families it may need. The host enforces the
  classification's effects in code, it never grants more than the role's preset, and
  an unset, unavailable, or slow System 1 falls back to today's routing by the main
  model.
- Let System 1 answer fast requests itself and hand thoughtful and background work to
  a System 2 model, which defaults to the main model, with the conversation and short
  notes quoted as data. Set both per channel, client, or role, let the user ask for
  System 2 explicitly, and apply memory, visibility, roles, presets, and approvals to
  both alike.
- Add an `embedded` profile in `krabb init` with small defaults: a quantized local
  System 1, an optional local or remote System 2, Whisper tiny or base for speech, and
  a plugin set and limits for low memory. Say when a model cannot fit the device and
  suggest a smaller one or remote inference.
- Measure Krabb's idle and active memory, CPU, disk, and startup on 2 GB and 4 GB
  ARM64 devices and keep them within documented budgets. Keep storage bounded and safe
  for SD cards, publish Linux aarch64 and armv7 builds or document armv7 as unsupported,
  and write an embedded guide for boards, models, offline use, updates, and power loss.
- Verify every release on real 2 GB and 4 GB ARM64 hardware: install, init with the
  embedded profile, a local System 1 answer, a System 2 handoff, a voice message through
  local Whisper, a restart after power loss, and an update with rollback. Record the
  resource numbers against the budgets, and tick the embedded compatibility row only
  after verified success.

### Everywhere

Run Krabb on every hardware it can reasonably reach, as fast and small as possible,
with the same features everywhere.

- Build and test more targets: armv6, armv7, i686, RISC-V, PowerPC, s390x,
  LoongArch, musl, FreeBSD, OpenBSD, NetBSD, OpenWrt routers, and Android. Publish a
  target only after it runs, and list its limits in the compatibility table.
- Run on old and small machines: 32-bit Windows and Linux, old kernels and C
  libraries, and 256 MB of RAM with a remote model.
- Shrink and speed up: smaller binaries, less idle memory, fewer wakeups, faster
  startup, lighter dependencies, and an optional single binary with built-in
  plugins. Keep a saving only when the baseline measures it and every feature still
  works.

## v0.5 | Many Legs

Many agents working as one team, and with their peers.

### Identity

Make one Orchestrator the simplest instance of the same architecture that will
support many agents. Establish identity and authority before adding team automation.

- Adopt one versioned home layout containing host infrastructure and
  `agents/<id>/` for every local agent, including the default Orchestrator. Separate
  host configuration, connections, caches, and immutable packages from agent-owned
  state. Replace implicit global-home access with explicit agent runtime contexts.
- Migrate existing homes through `krabb-migrations`, preserving all state and source
  paths needed by plugins. Avoid permanent single-agent versus multi-agent layouts
  or a special root agent. Keep one supervised daemon as the straightforward default.
- Define stable agent IDs, roles, lifecycle, ownership, and native versus external
  registrations. Assign agent ownership to sessions, tasks, memory, schedules,
  artifacts, credentials, plugin instances, and audit events.
- Provide an optional Skills plugin for discovering, inspecting, and loading
  reusable skill packages. Each package contains versioned instructions with
  optional reference files and scripts; a package does not require its own plugin
  process. Support a documented `SKILL.md` format, explicit per-agent assignment,
  local discovery, enabling, and removal.
- Keep skill discovery and content access in the plugin, normalized contracts in
  core, and authorization, instruction precedence, and context budgets in runtime.
  Load detailed content only when needed; agents without the Skills plugin remain
  usable and incur no skill indexing or background processing costs.
- Treat skill installation and execution separately: reading instructions must
  not execute bundled scripts or grant authority. Run any requested script through
  existing tool policy and approvals. Confine referenced paths, record provenance,
  and preserve the selected skill version for active tasks across updates.
- Separate authenticated actors from channels and clients. Define directional
  grants for discovery, status, task submission, messaging, artifact access,
  configuration, lifecycle, and delegation. Visibility never grants control or
  implicit access to conversations, memory, instructions, files, or secrets.
- Scope grants to selected agents, teams, tasks, or role levels, including explicit
  rules for future descendants. Default to no transitive access through connections.
  Define revocation effects on pending and running operations; revocation cannot
  retract information already delivered to another actor.
- Introduce a versioned host API for agents, conversations, tasks, artifacts,
  approvals, configuration, and events. Keep protocol transports in host adapters
  or plugins. Give authenticated requests a target agent and traceable origin.
- Preserve convenient CLI defaults for one Orchestrator; add explicit agent
  selection and management. Define configuration precedence across host, agent,
  interface, session, and request. A route selects an agent; a model switch does
  not create a different agent or silently reset its ownership and history.
- Separate channel connection instances from destinations. Route one bot/account
  to authorized agents without duplicate polling. Reuse immutable plugin binaries
  while isolating configuration, secrets, mutable state, and lifecycle per instance;
  share processes only with an explicit and tested isolation contract.

Acceptance: two agents can use different providers and isolated state through one
interface; cross-agent access fails without grants, and migrated single-agent use
remains simple with no mandatory extra resident workers.

### Control Plane

Run and govern many agents from one place.

- Supervise every agent's lifecycle from one control plane: start, stop, suspend,
  resume, wake on events, and stop everything at once. Set quotas per agent and
  share work fairly across agents.
- Run several Orchestrators on one host, connect them as peers, and hand objectives
  between them. Define teams in the Krabbfile.
- Show who can see and control whom, and share artifacts and memory only through
  explicit grants. Isolate each agent's tools and workspace by default.
- Snapshot, clone, and move agents; roll out instruction changes with rollback;
  trace one objective across every agent; account costs per agent and team.

### Orchestration

Let one Orchestrator coordinate Executors and Subexecutors while retaining
responsibility for the outcome and minimizing human coordination effort.

- Graduate the draft Browser, Computer, and MCP integrations with explicit
  permissions, bounded execution, cancellation, recovery, and functional checks.
  Document platform dependencies and actual isolation boundaries before including
  them in the release's supported component matrix.
- Develop both MCP roles in the existing plugin: a client for consuming external
  servers' tools, resources, and prompts, and a server for exposing explicitly
  authorized Krabb operations to external clients. Normalize both directions at
  the plugin boundary and enforce identity, agent scope, and grants in the host.
  Neither direction grants implicit access to the other or unrestricted proxying.
- Grow the remote catalog that MCP and A2A share, each operation behind a grant:
  task lists, waits, input, steering, pause and resume; conversations and
  attachments; task update streams with resumable cursors; and schedules that run
  only after owner approval. Never expose raw tools, memory, stores, approvals, or
  configuration to remote clients.
- Prefer MCP client connections for application integrations when a compatible
  server exposes the required operations. Provide guided connection setup,
  authentication and credential renewal, capability discovery, health reporting,
  and revocation. A connection exposes only what its server implements and the
  account permits; add a dedicated app plugin only for a concrete unmet need.
  Integrate supported events with the shared task system rather than assuming
  every MCP server supplies notifications or durable background jobs.
- Provide sandboxed script and calculation execution through the Tools plugin
  and optional execution backends. Keep sandbox lifecycle and resource enforcement
  host-owned, with explicit filesystem, network, credential, CPU, memory, output,
  and time limits. Support cancellation and descendant cleanup, return artifacts
  through shared contracts, and report actual platform isolation guarantees.
  Reject unavailable required isolation instead of silently running unrestricted.
- Add durable objectives and tasks distinct from sessions, with acceptance criteria,
  owners, dependencies, deadlines, progress, artifacts, and completion evidence.
  Define queued, running, waiting, completed, failed, cancelled, and uncertain states.
- Persist pause, clarification, approval, and resume state without holding an
  inference call open. Let authorized users steer running work at safe boundaries,
  with explicit handling of queued input, changed objectives, and completed effects.
  Revalidate grants and stale approvals on resume; survive client or daemon restarts
  without repeating completed mutations. Expose the same controls across interfaces.
- Define structured task-result contracts with schemas, status, evidence, artifact
  references, and explicit partial or failed outcomes. Validate results before a
  dependent task consumes them; schema validity does not prove factual correctness.
  Use provider-native structured output where available and bounded validation or
  repair otherwise, without replaying side effects or silently accepting bad data.
- Support Orchestrator -> Executor -> Subexecutor delegation with independent
  provider/model and capability choices. Enforce creation, delegation, and lifecycle
  permissions in the host; a model's request cannot grant itself authority.
- Make temporary versus persistent agent lifetime explicit. Bound worker creation,
  wake/suspend behavior, retention, and cleanup. Keep immutable artifacts and task
  receipts available according to policy after a temporary worker is retired.
- Allocate bounded task budgets for time, steps, tokens, estimated cost, concurrency,
  storage, and fan-out. Charge descendants against shared budgets so subdivision
  cannot multiply authority or resources. Reconcile actual provider usage where
  available; clearly mark estimates and prevent work beyond reserved limits.
- Implement durable mailboxes, task correlation, deduplication, bounded queues,
  fair scheduling, backpressure, worker leases, and stale-worker fencing. Define
  retries, cancellation, dependency failure, and recovery without replaying mutations.
- Share only task-relevant context and granted artifacts. Track memory and summary
  provenance, allow correction and deletion, preserve decision history, and test
  recall after compaction and provider/model changes. Do not share memory implicitly.
- Discover tools through one permission-filtered capability registry for native
  plugins and MCP connections. Expose compact descriptions first and load relevant
  schemas on demand within the model's context budget. Invalidate stale metadata,
  recheck grants at execution, preserve stable tool identities, and allow explicit
  selection so search does not make an authorized tool permanently undiscoverable.
- Support opt-in model/provider failover using explicitly configured alternatives.
  Match required capabilities, context limits, data-sharing permissions, and cost
  budgets before switching; report the effective provider and account for every
  attempt. Bound retries, preserve task state, and handle partial output explicitly.
  Never fail over to bypass a policy refusal, replay uncertain tools, or transfer
  provider-specific continuation state to an incompatible provider.
- Allow explicit skill invocation and bounded task-based selection from an agent's
  enabled skills. Explain which skills were selected, check required capabilities,
  and report unmet prerequisites without silently substituting tools or services.
  Delegation carries only authorized skill references and task-relevant context.
- Add permissioned knowledge sources with scoped retrieval, source citations,
  freshness and deletion handling, and bounded indexing. Separate retrieved
  evidence from instructions; let users inspect and correct persistent memories.
  Build on the existing memory and storage contracts rather than a parallel store.
- Route schedules and authenticated external events into the same durable task
  system. Reuse deduplication, admission limits, cancellation, and audit records;
  provide pause controls and prevent events or agent replies from creating loops.
- Evaluate skills and delegated task outcomes with repeatable fixtures and explicit
  success criteria before broadening autonomy. Support proposing reusable skills
  from successful work, but require review before enabling persistent changes to
  instructions, skills, or permissions. Keep runtime correctness checks independent
  of model quality and paid live-provider evaluations optional.
- Have Orchestrators consolidate progress, verify results against acceptance
  criteria, resolve conflicts, and escalate only required decisions. Support
  explicit delegation to an authorized decision-maker instead of requiring a human
  for every approval; never auto-approve by interpreting a model's agreement.
- Expose task graphs, agent health, resource consumption, and intervention controls
  through the shared API. Cancelling delegated work must not stop an independent
  agent's unrelated tasks. Test overlapping objectives and shared-agent workloads.
- Lease shared resources that only one agent can use at a time, such as a desktop
  session, a browser profile, a device, or a folder, through one generic mechanism.
  Wait in the scheduler for a busy resource, expire abandoned leases, and avoid
  deadlocks; give an agent its own isolated copy of a shared folder, such as a Git
  worktree, and report conflicts when its changes come back.
- Keep shared memory consistent as many agents write to it: versions, authority,
  expiry, conflict flags, deduplication, an optional review queue, and corrections
  that reach the summaries built on a record.
- Let the owner approve an objective once within explicit allowed and forbidden
  actions, spending and time limits, and an expiry. Ask only outside those bounds,
  never lift the fixed rules, and never let delegation widen the grant.
- Record every unit of consumption once, with the agent, task, and objective it
  served, and whether it was measured, estimated, or unknown. Roll delegated work up
  without double counting, and never show an estimate or a subscription as a charge.
- Share each provider account's concurrency and rate limits across all agents that
  use it: back off together on throttling, queue fairly, and show saturation.
- Evaluate every authorization through one documented order of fixed rules, presets,
  and grants, in which a deny wins, and explain which rule decided it.

Acceptance: an Orchestrator completes a multi-step objective with Executors and
Subexecutors using different providers, survives a worker/daemon restart, respects
budgets and permissions, and returns one verifiable result with bounded escalation.
Demonstrate durable pause/steer/resume, validated task results, selective tool loading
with a small context window, and configured provider failover without duplicate
effects. Verify sandbox limits and both MCP directions with scoped identities;
an app connection must not expose unrelated Krabb state or authority.

### Federation

Connect Orchestrators as peers and let native or external agents request work
through explicit authority, without assuming control of remote runtimes.

- Provide authenticated inbound and outbound agent interfaces, including appropriate
  A2A/ACP adapters. Publish capabilities and supported operations; map external task,
  session, artifact, and error semantics without claiming unsupported guarantees.
- Register remote identities and endpoints with explicit trust, credential scopes,
  pairing, rotation, revocation, and connection health. Separate discovery from
  authentication and authorization; advertised capabilities are not permissions.
- Grant visibility of an Orchestrator, selected Executors, and Subexecutors by role,
  team, task, or explicit selection. Grant direct messaging, task submission,
  inspection, artifact access, and administration separately. Apply inherited or
  future-descendant rules only when explicitly configured; connections are directional.
- Preserve peer independence: A connecting to B does not gain B's access to C or
  ownership of B's team. Allow B to accept an outcome and coordinate its own work,
  returning only authorized progress and results.
- Carry authenticated origin, task IDs, trace/correlation IDs, deadlines, and scoped
  grants across hops. Prevent delegation loops and permission amplification with
  explicit hop/work budgets, deduplication, and revocation checks.
- Support disconnect/reconnect, durable status queries, artifact transfer, bounded
  retries, and partial failure. Cancellation of remote work is a request until
  acknowledged; distinguish unavailable, rejected, expired, and uncertain outcomes.
- Keep remote execution and charging under the remote authority. Apply local
  admission and spending limits where enforceable and expose limits of external
  accounting. Do not copy remote secrets or assume remote agents share local storage.
- Let independently started sessions of external agents, such as Claude Code, Codex,
  or Gemini CLI, register with Krabb, read only the context their grants allow, and
  write decisions and outcomes back with provenance, deduplication, and offline
  recovery, while keeping their own interfaces.
- Carry each piece of content's origin and trust level through delegation, memory,
  and summaries, so untrusted content never gains authority. Test adversarial
  injections in CI and document that prompt injection is reduced, not eliminated.

Acceptance: two independent Orchestrators and an external agent exchange durable
work, expose only granted descendants/data, and recover from disconnection without
leaking authority, duplicating effects, or losing task identity.

## v0.6 | Wide Carapace

Apps, plugins, and deployments built around Krabb.

### Clients

Deliver first-party web and desktop applications alongside the TUI, all using
the same daemon-owned agent, task, approval, and artifact state.

- Harden the v0.5 client API for authenticated remote use: encrypted transport,
  device/session credentials, pairing, revocation, bounded subscriptions, resumable
  event cursors, and explicit protocol compatibility. Avoid public unauthenticated
  listeners; distinguish remote access from local IPC and bind privileges narrowly.
- Provide a browser client for remote hosts and desktop applications for supported
  Windows, macOS, and Linux targets. Support connecting to one or multiple homes;
  make daemon provisioning optional and explicit rather than hidden in each UI.
- Share product semantics for conversations, agent selection, objectives, team
  visibility, task progress, approvals, media, files, budgets, health, and settings.
  Prefer reusable contracts and UI components where useful without forcing a
  framework that compromises platform accessibility or resource budgets.
- Keep execution and canonical state in the daemon. Reconcile reconnects and
  multi-device edits with version checks; preserve drafts and avoid duplicate
  submissions. Clearly distinguish offline drafts from accepted tasks.
- Support keyboard and assistive technology, responsive layouts, localization,
  notifications, safe attachment rendering, and approved file transfer. Protect web
  origins, browser sessions, and desktop bridges; never expose host credentials to UI.
- Add category-specific `krabb clients`, `krabb intelligence`, and `krabb channels`
  workflows on shared lifecycle infrastructure, retaining existing command aliases
  through migration. Separate client app installation, server integration, and pairing.
- Define workflows that combine fixed steps, such as a tool call or a sandboxed
  script, with agent steps: sequential and parallel steps, dependencies, typed
  branches, events, approvals, and per-step retries and timeouts, running as durable
  tasks rather than on a separate engine.
- Show each task's steps with bounded, redacted inputs and outputs. Replay a failure
  from recorded provider and tool responses without calling providers or repeating
  side effects, branch new work from a checkpoint, and offer dry runs.
- Offer an optional exporter for OpenTelemetry and Prometheus-compatible metrics to
  the owner's own observability stack. Keep it off by default, send nothing to the
  project, and export no message content unless the owner turns it on.
- Publish one versioned event stream with stable IDs, correlation, and resumable
  cursors, with at-least-once delivery and bounded handling of slow subscribers.
- Accept idempotency keys on every mutating host API operation, report each
  operation's state after a disconnect, and refuse changes made against stale versions.

Acceptance: the same authorized work can be started in TUI and observed or resumed
in web/desktop clients without a second runtime, duplicate actions, or state divergence.

#### Mobile

Provide Android and iOS clients that make the Orchestrator accessible away from
the workstation without requiring the phone to host the AOS daemon.

- Reuse the client API and device grants for secure pairing, revocation, multiple
  installations, conversations, task oversight, approvals, and scoped administration.
- Support camera/microphone capture, media playback, attachments, share sheets,
  file pickers, deep links, accessibility, localization, and intermittent networks.
  Show exactly which installation and agent will receive a shared item.
- Handle background suspension, battery constraints, draft recovery, resumable
  transfer, and duplicate-safe submission. Do not rely on an always-running phone
  process or promise offline model execution without a separately enabled engine.
- Make push notification infrastructure optional and explicit. Use minimal payloads
  without task contents or secrets; retrieve protected details after authentication.
  Ensure reconnect can recover state even without push delivery.
- Respect OS permission, signing, distribution, and app-update mechanisms. Keep
  mobile release cadence compatible with daemon upgrades and supported older clients.

Acceptance: a phone can submit an objective, disconnect, receive or recover progress,
review a decision, and retrieve an artifact without losing or duplicating work.

### Components

Make clients, intelligence providers, channels, and optional capabilities easy
to extend and release independently using established contracts and packaging.

- Publish shared manifests, SDK/contracts, conformance fixtures, capability schemas,
  and a minimal Hello Krabb starter. Support non-Rust implementations over the
  protocol and test malformed or incompatible implementations at the host boundary.
- Publish the protocol as versioned, machine-readable schemas, and build official
  plugin SDKs for Rust, Go, Python, and TypeScript on them, with idiomatic APIs and
  shared conformance fixtures in CI. Add CLI commands to scaffold, run locally, and
  check a plugin, and a guide to choosing between plugins, agent protocols, the host
  API, and workflows.
- Import instruction files, memories, and history summaries from other agents' local
  files with a preview, consent, provenance, secret filtering, and deduplication, and
  export Krabb's own knowledge in a portable format.
- Extend v0.2 artifact metadata into an official/community catalog with pinned
  sources, immutable versions, digests, compatibility ranges, maintainers, permission
  declarations, provenance, and clear trust/review status. Support private catalogs
  and direct installs without requiring inclusion in a public registry.
- Extend the v0.1 independent plugin versions, published from the plugin index on
  manifest version bumps, to clients and third-party components. A plugin release
  must not publish a kernel release. Coordinate upgrades only where compatibility
  or migration dependencies require it; preserve agent-scoped state and grants.
- Generate catalog views and copyable installation commands from the same metadata.
  Document authoring, testing, publication, review, removal, and compromised-package
  response. Signature validity does not itself establish code trust.
- Extend catalog and provenance support to skill packages, with version pinning,
  dependency checks, reviewable updates, and removal. Reuse artifact verification
  and grant handling; installing a skill must not silently install or authorize
  executable dependencies.
- Complete composable repository organization: `krabb-clients/`,
  `krabb-intelligence/`, and `krabb-channels/`, leaving optional capabilities in
  `krabb-plugins/`. Add concrete apps as implemented rather than empty scaffolding;
  migrate build, discovery, documentation, and release paths together.
- Reuse installation, supervision, integrity, rollback, and permission machinery
  across categories. Support multi-capability components; categories must not be
  inferred solely from directory names or cause duplicate runtime implementations.
- Add Matrix and Email channel plugins that follow the channel plugin playbook.
- Grow a Krabbverse gallery where owners publish and import Krabbfile setups.
  Strip secrets before publishing, preview requested capabilities before import,
  and let maintainers review or remove reported setups.

Acceptance: an independently released third-party component passes conformance,
installs from a verified artifact, declares its authority, and updates or rolls back
without breaking unrelated agents or requiring a kernel release.

### Deployment

Scale deployment choices from a small personal host to isolated agent instances
and multiple machines, without making distributed infrastructure mandatory.

- Offer shared-daemon, dedicated-daemon, and container-per-agent execution. Define
  process, filesystem, network, credential, CPU, memory, and storage boundaries;
  distinguish workspace isolation from a sandbox for hostile code.
- Add explicit placement, admission, worker registration, draining, and recovery
  across hosts. Bound distributed queues; use leases/fencing and durable ownership
  to prevent split-brain task execution. Define behavior during partitions rather
  than assuming every host or provider is always reachable.
- Pair the owner's other devices as execution nodes with their own identities.
  Advertise capabilities such as a GPU or local folders without granting them, place
  tasks by requirement or affinity, and keep their tasks safe while a node is offline.
- Match tasks to eligible agents by stated requirements, filtered deterministically
  by grants, health, load, and budget, and explain when no agent fits.
- Apply a Krabbfile as desired state: preview the changes, apply idempotently, report
  drift, roll back a failed apply, and keep secrets as references.
- Support consistent backup/export and verified restore or relocation of an agent,
  including identity, configuration, grants, history, and artifacts. Rebind platform
  credentials explicitly where portability is unavailable; prevent two active owners.
- Document disaster recovery, rolling compatibility windows, maintenance, capacity,
  network topology, and external storage choices. Keep cluster services optional and
  avoid claiming high availability until failover and consistency are verified.

- Deepen deployments: a published Helm chart, Kustomize, an operator, Terraform
  modules for AWS, Azure, GCP, DigitalOcean, Hetzner, and Oracle, and Ansible,
  cloud-init, Nomad, and one-click deploys.

Acceptance: a declared deployment topology survives node loss and maintenance
within its documented guarantees; restoring an agent preserves identity and state
without enabling simultaneous conflicting owners or replaying uncertain actions.

## v0.7 | Final Molt

Freeze the contracts and prove the whole system.

### Efficiency

Use accumulated measurements to establish supported resource envelopes and
remove confirmed bottlenecks across the complete AOS.

- Publish reproducible idle, active, burst, long-history, media, team, and recovery
  workloads. Measure RSS/PSS where available, peak use, CPU/wakeups, latency,
  throughput, I/O, storage growth, network use, and mobile battery effects.
- Separate the minimal remote-provider Orchestrator from local inference, optional
  plugins, media workers, and clients. Establish minimum supported configurations
  from evidence instead of promising operation on arbitrary hardware.
- Profile thread/runtime sizing, allocations, buffering, serialization, polling,
  duplicate process overhead, caching, and model residency. Retain optimizations
  only when measurements improve without weakening isolation or correctness.
- Add lazy activation, idle suspension, bounded caches, retention, and safe garbage
  collection. Reclaim only unreferenced artifacts/state; preserve task recovery and
  shared-package ownership across agent creation, deletion, and upgrade.
- Validate fair admission, per-agent budgets, pressure handling, and bounded resource
  use under overload. Report queuing and rejection clearly; do not silently drop work
  or allow one agent to exhaust the host. Extend architecture support only with
  reproducible builds and functional evidence, including actual native hardware.

Acceptance: published resource and latency budgets hold across representative
platforms and sustained workloads, with explicit limits and regression gates.

### Validation

- Publish the v1.0 scope, supported platform/architecture matrix, resource envelopes,
  component compatibility ranges, upgrade origins, and maintenance policy. Separate
  stable capabilities from explicitly experimental extensions.
- Freeze agent/task/artifact semantics, authorization rules, client/plugin APIs,
  configuration, persisted schemas, CLI/JSON behavior, and documented migration
  guarantees. Remove or migrate obsolete interfaces before the stability promise.
- Exercise every supported historical upgrade path, including skipped versions and
  scheduled updates. Run restore drills, interrupted migrations, failed promotion,
  key rotation, mixed compatible clients/plugins, and recovery on clean hosts.
- Run sustained and adversarial workloads across routing, teams, federation, media,
  UI reconnects, provider outages, disk pressure, revoked access, and process/node
  loss. Require agreed duration and resource/latency bounds with no silent data loss.
- Complete security and architecture reviews, dependency/license audits, provenance
  checks, threat-model coverage, and remediation of blocking findings. Verify the
  advertised isolation boundaries instead of inferring safety from process separation.
- Evaluate task completion, result verification, context retention, escalation
  frequency, duplicated work, and recovery using deterministic fixtures and opt-in
  live evaluations. Track model-dependent quality separately from runtime correctness.
- Validate onboarding, accessibility, localization, documentation, support procedures,
  and clean install/uninstall with representative users. Keep release-candidate
  changes focused on defects; reopen affected gates after any contract change.

Acceptance: release candidates satisfy the v1.0 criteria with reproducible evidence;
unmet gates delay v1.0 rather than being hidden by a version bump.

## v1.0 | Hard Shell

A maintained promise of stability.

v1.0 is a maintained stability contract, not a claim of perfection or support for
every model, device, or external service. Declare the supported boundary and make
all behavior within it predictable, inspectable, and recoverable.

- One default Orchestrator remains useful and lightweight without optional workers.
  Multiple Orchestrators, Executors, and Subexecutors retain isolated state,
  independent intelligence choices, bounded work, and explicit permissions.
- Connected native and external agents exchange durable tasks and authorized
  artifacts; visibility, control, delegation, and ownership remain distinct.
- Supported clients and channels share canonical daemon state and provide a
  coherent text, file, and media experience, with accurate capability limitations.
- Manual and opted-in scheduled upgrades perform supported migrations without
  routine user repair. Tested recovery preserves compatible code and data; backups
  can restore service independently of a working upgraded daemon.
- Interruptions do not silently lose accepted work, amplify permissions, or replay
  uncertain mutations. Irrecoverable or ambiguous external outcomes are visible.
- Resource, latency, availability, portability, and security claims are backed by
  published tests and explicit operating limits. Optional engines remain optional.
- Public APIs, protocols, configuration, and commands have documented compatibility
  and deprecation policies; data migration and recovery promises remain enforceable.
