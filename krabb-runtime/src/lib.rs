#![forbid(unsafe_code)]

#[path = "templates/mod.rs"]
mod templates;

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    io::{BufRead, BufReader, IsTerminal, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::{ExitCode, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

use base64::{Engine, engine::general_purpose::STANDARD};
use clap::{ArgAction, Args, CommandFactory, FromArgMatches, Parser, Subcommand, ValueEnum};
use clap_complete::{generate, shells};

use krabb_core::client;

use krabb_core::types::{
    Capability, CommandSpec, Content, Event, Hello, Message, ModelReply, ModelRequest, Protocol,
    Request, Response, Role, ToolContent, ToolResult, ToolSpec,
};

use krabb_file::{append_jsonl as append_jsonl_file, save as save_file};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use tokio::{
    net::TcpListener,
    sync::{Mutex as AsyncMutex, Notify, RwLock, watch},
};

use tracing::{debug, error, info, warn};

mod access;
mod accounting;
mod admission;
mod agent;
mod answer;
pub(crate) mod approval;
mod archive;
mod backup;
mod branch;
mod bridge;
mod briefing;
mod bundle;
mod channel;
mod channels;
mod choice;
mod cli;
mod clients;
mod commands;
mod compaction;
mod completion;
mod composition;
mod concurrency;
mod config;
mod context;
#[cfg(test)]
mod context_tests;
mod credentials;
mod daemon;
mod definition;
mod delivery;
#[cfg(test)]
mod deprecation;
mod diagnostics;
mod digest;
mod dispatch;
mod doctor;
mod external;
mod failure;
mod frame;
#[cfg(any(test, fuzzing))]
#[doc(hidden)]
pub mod fuzzing;
mod generation;
mod hatch;
mod home;
mod inbound;
mod index;
mod inference;
pub(crate) mod ipc;
mod isolation;
mod krabbfile;
mod launch;
mod lifecycle;
mod limits;
mod listing;
mod live;
mod locks;
pub(crate) mod logging;
mod logon;
mod managed;
mod manifest;
mod media;
mod messaging;
mod metadata;
mod migrate;
mod onboard;
mod operations;
mod origin;
mod outbound;
mod output;
mod pdf;
mod permissions;
mod personality;
mod plugins;
mod process;
mod progress;
mod provenance;
mod provider_search;
mod purge;
mod recovery;
#[cfg(test)]
mod reference;
mod registry;
mod releases;
mod remote;
mod removal;
mod requirement;
mod restart;
mod revoke;
mod routing;
mod schedules;
mod sessions;
mod style;
mod tasks;
mod tools;
mod trial;

pub use diagnostics::redact_diagnostic;
pub use pdf::child as pdf_child;

/// Runs the admin commands waiting for the Windows admin task, or the one sudo hands root's macOS
/// helper, and exits when this process started as either; `krabb` calls it first thing in
/// `main`.
pub fn elevation() {
    #[cfg(windows)]
    access::elevation::serve_if_asked();

    #[cfg(target_os = "macos")]
    access::sudo::serve_if_asked();
}

/// Keeps other processes of the account from passing as the daemon, which the admin task trusts
/// to start the tools plugin; the daemon calls it as it starts.
pub fn shield() -> std::io::Result<()> {
    #[cfg(windows)]
    return krabb_process::caller::shield();

    #[cfg(not(windows))]
    Ok(())
}

use agent::*;
use answer::*;
use archive::*;
use bridge::*;
use briefing::*;
use cli::*;
use commands::*;
use completion::*;
use daemon::*;
use dispatch::*;
use doctor::*;
use external::*;
use home::*;
use inbound::*;
use krabbfile::*;
use launch::*;
use listing::*;
use locks::*;
use outbound::*;
use plugins::*;
use restart::*;
use schedules::{command::*, execution::*};
use service::*;
use sessions::*;
use sources::*;
use status::*;
use tools::*;
use trial::health;
use updates::command::*;

pub(crate) use admission::{allowed, channel_shell_allowed, schedule_allowed, tools_allowed};
#[cfg(test)]
pub(crate) use admission::{mentions, same_id};
pub(crate) use briefing::{context_at, turn_messages};
#[cfg(test)]
pub(crate) use briefing::{documentation_url, runtime_context};
pub(crate) use commands::command_label;
#[cfg(test)]
pub(crate) use completion::{
    completion_command, completion_name_from, generate_completion, help_text_with_plugins,
};

#[cfg(test)]
pub(crate) use config::setting_value;
pub(crate) use config::{clear_setting, config_command, save_setting};

pub(crate) use diagnostics::{
    acts, conclude, diagnostic, format_cli_error, sentence, toml_position,
};

#[cfg(all(test, unix))]
pub(crate) use generation::generate_at;

pub(crate) use generation::{
    ask_at, capture_model_selection, control_at, model_at, model_plugin_at, model_plugin_available,
    session_model,
};

pub(crate) use isolation::{
    check_checkout, isolate, isolate_at, workspace_failure, worktree_command,
};

pub(crate) use metadata::{
    list_at, load_config_at, load_config_text, load_lock_at, load_metadata, read_bounded,
    read_manifest, read_manifest_checked, save_lock_at, secure,
};

pub(crate) use output::{command_output, command_output_limited, git_command};
#[cfg(test)]
pub(crate) use output::{read_output, staging_size};
#[cfg(test)]
pub(crate) use purge::purge_state_at;
pub(crate) use purge::{purge_offline_state, sessions_at};
pub(crate) use registry::{tool_registry, validate_registered_args, validate_tool_spec};
pub(crate) use removal::{ensure_no_orphaned_plugin_state, last_plugin_state, remove_guarded};
#[cfg(test)]
pub(crate) use removal::{remove, remove_at};
#[cfg(test)]
pub(crate) use restart::service_for;
pub(crate) use restart::{home_service, restart_service, serves, service_managed};

mod autoupdate;
mod schema;
mod search;
mod selection;
mod service;
mod settings;
mod setup;
mod shares;
mod sharing;
mod slash;
mod sources;
pub(crate) mod state;
mod status;
mod storage;
mod system;
pub(crate) mod terminal;
mod turns;
mod typing;
mod updates;
mod upgrade;
mod worktree;
use process::Process;

const NAME: &str = "krabb";
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The commit this build came from, which release and head builds pass in when they compile.
/// It stays out of `VERSION`, which updates and plugins compare as plain SemVer.
const COMMIT: Option<&str> = option_env!("KRABB_COMMIT");

/// This build's commit, when it was given one that names a commit.
fn commit() -> Option<&'static str> {
    COMMIT.and_then(krabb_text::commit::valid)
}

/// This build's version with its short commit, as `krabb version` and `krabb-daemon --version`
/// print it.
pub fn version_label() -> &'static str {
    static LABEL: std::sync::OnceLock<String> = std::sync::OnceLock::new();

    LABEL.get_or_init(|| krabb_text::commit::labeled(VERSION, commit()))
}

const RUNTIME_COMMAND_OWNER: &str = "__runtime.";

const BANNER: &str = concat!(
    "\n",
    "██╗  ██╗██████╗  █████╗ ██████╗ ██████╗ \n",
    "██║ ██╔╝██╔══██╗██╔══██╗██╔══██╗██╔══██╗\n",
    "█████╔╝ ██████╔╝███████║██████╔╝██████╔╝\n",
    "██╔═██╗ ██╔══██╗██╔══██║██╔══██╗██╔══██╗\n",
    "██║  ██╗██║  ██║██║  ██║██████╔╝██████╔╝\n",
    "╚═╝  ╚═╝╚═╝  ╚═╝╚═╝  ╚═╝╚═════╝ ╚═════╝ ",
);

const BANNER_COLUMNS: u16 = 41;

pub(crate) fn banner(columns: u16) -> &'static str {
    if columns < BANNER_COLUMNS { "\nKrabb" } else { BANNER }
}

pub(crate) fn hex_digest(bytes: impl AsRef<[u8]>) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";

    let bytes = bytes.as_ref();
    let mut encoded = String::with_capacity(bytes.len() * 2);

    for byte in bytes {
        encoded.push(HEX[(byte >> 4) as usize] as char);
        encoded.push(HEX[(byte & 0x0f) as usize] as char);
    }

    encoded
}

const CLI_LIST_PAGE_SIZE: usize = 5;

const SCHEDULE_HISTORY_PAGE_SIZE: usize = 5;
const SCHEDULE_HISTORY_LINE_LIMIT: usize = 64 * 1024;

const TOOL_CALLS: usize = 16;
/// Tool calls in a row that may name no tool or carry wrong arguments before the turn stops.
const TOOL_MISTAKES: usize = 3;
// Bound complete approval displays, including captured schedule context and channel text.
const APPROVAL_ARGUMENT_LIMIT: usize = 512;
const APPROVAL_SCHEDULE_LIMIT: usize = 1_024;
// TUI file writes show a bounded preview; the full text stays in the pending approval.
const APPROVAL_PREVIEW_LIMIT: usize = 1_200;
// Room for the omission marker, one third of the lines budget for the end, and clipped lines.
const PREVIEW_MARKER_BYTES: usize = 40;
const PREVIEW_TAIL_SHARE: usize = 3;
const PREVIEW_LINE_BYTES: usize = 240;
// One character escapes to at most six JSON bytes, as in `\u001b`.
const PREVIEW_ESCAPE_BYTES: usize = 6;
const APPROVAL_TEXT_LIMIT: usize = 2_000;
const TURN_LIMIT: std::time::Duration = krabb_core::plugin::TURN_LIMIT;
const ARCHIVE_LIMIT: u64 = 64 * 1024 * 1024;
const ARCHIVE_EXPANDED: u64 = 256 * 1024 * 1024;
const ARCHIVE_FILES: usize = 10_000;
const DOWNLOAD_CONNECT: u64 = 10;
const DOWNLOAD_TIME: u64 = 120;
/// The largest attachment that a setting may allow, so what was saved stays readable after a change.
/// Encoded, it has to fit a protocol frame with room for the rest.
const MEDIA_LIMIT: u64 = 5 * 1024 * 1024;
const IMAGE_LIMIT: usize = 4 * 1024 * 1024;
const IMAGE_TOTAL_LIMIT: usize = 4 * 1024 * 1024;
/// The budget left below which an image is left out instead of shrunk to fit.
const SHRINK_FLOOR: usize = 256 * 1024;
/// Images one turn may shrink to fit, newest first, as each costs a decode and encodes.
const SHRINKS: usize = 4;
const FILE_LIMIT: u64 = 64 * 1024;
const TEXT_LIMIT: usize = krabb_core::types::TEXT_LIMIT;
const META_LIMIT: usize = 4 * 1024;
const CONTENT_LIMIT: usize = krabb_core::types::CONTENT_LIMIT;
const CONTEXT_LIMIT: usize = 8 * 1024;
const TOOL_ARGS_LIMIT: usize = 64 * 1024;
const TOOL_CONTENT_LIMIT: usize = 2 * 1024 * 1024;
const MANIFEST_LIMIT: u64 = 1024 * 1024;
const LOCK_LIMIT: u64 = 8 * 1024 * 1024;
const COMMAND_TIME: Duration = Duration::from_secs(120);
const SCHEDULER_CALL_TIME: Duration = Duration::from_secs(10);
/// How long each phase of a shutdown, the channel workers, the host's own tasks, and the plugin
/// stops, may wait before its work is ended.
const SHUTDOWN_LIMIT: Duration = Duration::from_secs(6);
/// How long an ended host task gets to unwind; four of them extend their phase to 10 seconds.
const ABORT_WAIT: Duration = Duration::from_secs(1);
/// When a stopping daemon ends its process whatever still runs: after the 22 seconds all phases
/// may take, and before the 30 seconds a Windows logon task stop waits before it kills it.
const SHUTDOWN_BACKSTOP: Duration = Duration::from_secs(24);
const SCHEDULER_RESTART_FAILURES: u32 = 3;
type WorkspaceLocks = Arc<AsyncMutex<HashMap<PathBuf, Arc<AsyncMutex<()>>>>>;
const COMMAND_OUTPUT: usize = 2 * 1024 * 1024;
/// Tools the host owns; plugins may not register these names.
const HOST_TOOLS: [&str; 14] = [
    routing::NAME,
    progress::NAME,
    tasks::CONTROLS[0],
    tasks::CONTROLS[1],
    tasks::CONTROLS[2],
    tasks::CONTROLS[3],
    tasks::CONTROLS[4],
    tasks::CONTROLS[5],
    tasks::CONTROLS[6],
    tasks::CHECKPOINT,
    tasks::input::NAME,
    slash::TOOL,
    settings::TOOL,
    personality::TOOL,
];

const ACK_ATTEMPTS: u32 = 3;
const TOOL_CALL_PROTOCOL_MINOR: u16 = 1;
type PluginError = Box<dyn std::error::Error + Send + Sync>;

pub(crate) struct Stop {
    signal: watch::Sender<bool>,
}

#[derive(Clone)]
pub(crate) struct Cancellation {
    signal: watch::Sender<bool>,
    acknowledged: watch::Sender<bool>,
}

impl Cancellation {
    fn new() -> Self {
        let (signal, _) = watch::channel(false);
        let (acknowledged, _) = watch::channel(false);
        Self { signal, acknowledged }
    }

    fn request(&self) {
        self.signal.send_replace(true);
    }

    fn requested(&self) -> bool {
        *self.signal.borrow()
    }

    fn acknowledge(&self) {
        self.acknowledged.send_replace(true);
    }

    async fn cancelled(&self) {
        let mut signal = self.signal.subscribe();

        if !*signal.borrow() {
            let _ = signal.changed().await;
        }
    }

    async fn wait(&self) {
        let mut acknowledged = self.acknowledged.subscribe();

        if !*acknowledged.borrow() {
            let _ = acknowledged.changed().await;
        }
    }
}

#[derive(Clone)]
pub(crate) struct Plugins {
    config: Arc<Config>,
    selection: Arc<Mutex<Option<selection::Policy>>>,
    /// The `[plugins]` table after a reload, which replaces the one in `config`.
    composition: Arc<Mutex<Option<composition::Table>>>,
    /// The scheduler a schedule loop serves, so its tasks finish where they were claimed.
    owner: Option<Arc<str>>,
    items: Arc<RwLock<BTreeMap<String, Arc<Live>>>>,
    detached: Arc<RwLock<BTreeSet<String>>>,
    /// Why each plugin that the daemon could not start failed, redacted and bounded.
    failures: Arc<RwLock<BTreeMap<String, StartFailure>>>,
    loading: Arc<AsyncMutex<()>>,
    /// A revision bumped whenever a plugin is added, removed, or recomposed. A waiter subscribes
    /// before it looks at the plugins, so a change in between still wakes it.
    changed: Arc<watch::Sender<u64>>,
    lifecycle: Arc<RwLock<()>>,
    tasks: Arc<tasks::Signals>,
    workspaces: WorkspaceLocks,
    clients: Arc<clients::Registry>,
    inference: Arc<inference::History>,
    operations: Arc<Mutex<Option<operations::Catalog>>>,
}

#[derive(Clone, Debug, Default)]
struct ToolRegistry {
    specs: Vec<ToolSpec>,
    owners: BTreeMap<String, String>,
    operations: BTreeMap<String, operations::Offer>,
    cleanup: process::Cleanup,
    route: Arc<routing::State>,
    source: Option<sharing::Principal>,
    grant: Option<access::Grant>,
    execution: state::SessionKind,
    run: Option<krabb_core::task::Run>,
    restart: Arc<std::sync::atomic::AtomicBool>,
    /// Whether this turn changed the personality. The files keep one backup, so a second
    /// change in the same turn would overwrite the version `/hatch undo` restores.
    personality: Arc<std::sync::atomic::AtomicBool>,
    /// Whether the provider runs this turn's tools inside its own call, which holds the provider
    /// until the call returns, so a tool cannot ask it for anything more.
    held: bool,
    /// Whether the step is at a limit, so only its checkpoint is left.
    ending: bool,
    /// When the turn ends at the latest. With it, waiting for an approval costs the tool none of
    /// its own time; without it, the tool's deadline also ends the wait.
    until: Option<tokio::time::Instant>,
    /// The personality change asked for while the provider was held, made once its call returns.
    deferred: Arc<Mutex<Option<personality::Deferred>>>,
    /// The workspace a task step locks at its first mutating tool.
    workspace: Workspace,
}

/// The lock a task step takes on its workspace at its first mutating tool and keeps until the
/// step ends. Steps that only read and answer never wait for each other, while steps that change
/// files still run one at a time in each workspace.
#[derive(Clone, Debug, Default)]
struct Workspace {
    target: Option<(WorkspaceLocks, PathBuf)>,
    held: Arc<AsyncMutex<Option<tokio::sync::OwnedMutexGuard<()>>>>,
}

impl Workspace {
    fn new(locks: WorkspaceLocks, path: PathBuf) -> Self {
        Self { target: Some((locks, path)), held: Arc::default() }
    }

    async fn hold(&self) {
        let Some((locks, path)) = &self.target else { return };

        let mut held = self.held.lock().await;

        if held.is_none() {
            *held = Some(lock_workspace(locks, path.clone()).await);
        }
    }

    fn holds(&self) -> bool {
        self.held.try_lock().map_or(true, |held| held.is_some())
    }

    async fn release(&self) {
        *self.held.lock().await = None;
    }
}

impl ToolRegistry {
    /// How far this turn's data reaches. A registry no turn set up stays within its own
    /// conversation under a preset, so a missed path cannot widen what a role sees.
    fn reach(&self, config: &Config) -> sharing::Visibility {
        match self.grant {
            Some(grant) => grant.reach(),
            None if access::legacy(config) => sharing::Visibility::Integration,
            None => sharing::Visibility::Chat,
        }
    }

    /// How far this turn's file tools and shell reach. A registry no turn set up keeps to the
    /// workspace under a preset.
    fn files(&self, config: &Config) -> Option<&'static str> {
        match self.grant {
            Some(grant) => access::files::reach(&grant),
            None if access::legacy(config) => Some("host"),
            None => Some("workspace"),
        }
    }
}

/// A host tool name that a plugin tried to register.
fn reserved_tool(registry: &ToolRegistry) -> Option<&'static str> {
    HOST_TOOLS.into_iter().find(|name| registry.owners.contains_key(*name))
}

impl Default for Plugins {
    fn default() -> Self {
        Self {
            config: Arc::new(Config::default()),
            selection: Arc::new(Mutex::new(None)),
            composition: Arc::new(Mutex::new(None)),
            owner: None,
            items: Arc::new(RwLock::new(BTreeMap::new())),
            detached: Arc::new(RwLock::new(BTreeSet::new())),
            failures: Arc::new(RwLock::new(BTreeMap::new())),
            loading: Arc::new(AsyncMutex::new(())),
            changed: Arc::new(watch::channel(0).0),
            lifecycle: Arc::new(RwLock::new(())),
            tasks: Arc::new(tasks::Signals::default()),
            workspaces: Arc::new(AsyncMutex::new(HashMap::new())),
            clients: Arc::new(clients::Registry::default()),
            inference: Arc::new(inference::History::default()),
            operations: Arc::default(),
        }
    }
}

impl Plugins {
    fn channel_selection(
        &self,
        channel: &str,
        provider: &str,
        model: &str,
    ) -> Result<(String, String), PluginError> {
        Ok(self.selection.lock().map_err(|_| "Selection lock is poisoned.")?.as_ref().map_or_else(
            || (provider.to_owned(), model.to_owned()),
            |policy| policy.channel(channel),
        ))
    }
}

/// A plugin's advertised identity over a process slot that survives restarts and updates.
pub(crate) struct Live {
    hello: Hello,
    approvals: bool,
    typing: Option<typing::Indicator>,
    process: Arc<AsyncMutex<Option<Process>>>,
    turns: Arc<turns::Turns>,
    /// How many times this slot's process restarted in place, which a waiter can watch.
    restart_generation: Arc<watch::Sender<u64>>,
}

impl Stop {
    fn new() -> Self {
        let (signal, _) = watch::channel(false);
        Self { signal }
    }

    fn signal(&self) {
        self.signal.send_replace(true);
    }

    fn is_signaled(&self) -> bool {
        *self.signal.borrow()
    }

    async fn notified(&self) {
        let mut signal = self.signal.subscribe();

        if *signal.borrow() {
            return;
        }

        let _ = signal.changed().await;
    }
}

struct DaemonLock {
    _file: std::fs::File,
    _legacy: Option<Box<DaemonLock>>,
}

impl Drop for DaemonLock {
    fn drop(&mut self) {
        let _ = self._file.unlock();
    }
}

impl Drop for SourceRoot {
    fn drop(&mut self) {
        if let Some(path) = &self.temp {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

#[derive(Debug, Args)]
struct Name {
    #[arg(value_name = "ID", help = "Delivery ID, as `krabb delivery list` shows it.")]
    id: String,
    #[arg(short, long, help = "Skip the confirmation prompt.")]
    yes: bool,
}

#[derive(Debug, Args)]
struct PluginUninstall {
    #[arg(required = true, value_name = "ID", help = "Plugin IDs to uninstall.")]
    ids: Vec<String>,
    #[arg(short, long, help = "Skip the confirmation prompt.")]
    yes: bool,
    #[arg(
        long,
        help = "Purge session/delivery state when removing the last provider or channel plugin."
    )]
    force: bool,
}

struct PluginRemove {
    id: String,
    yes: bool,
}

#[derive(Debug, Args)]
struct Id {
    #[arg(value_name = "ID", help = "Plugin ID, such as codex or telegram.")]
    id: String,
}

#[derive(Debug, Args)]
struct Ask {
    #[arg(long, help = "Provider to use instead of the configured one.")]
    provider: Option<String>,
    #[arg(long, help = "Model to use instead of the configured one.")]
    model: Option<String>,
    #[arg(long, help = "A message to quote as context for the prompt.")]
    quote: Option<String>,
    #[arg(required = true, trailing_var_arg = true, help = "The prompt to send.")]
    prompt: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
#[serde(deny_unknown_fields)]
pub(crate) struct Config {
    provider: Option<String>,
    model: Option<String>,
    name: String,
    #[serde(default)]
    shell: bool,
    approval: String,
    tools: bool,
    progress: progress::Updates,
    /// Where the person is, for schedules unless they set their own.
    #[serde(skip_serializing_if = "Option::is_none")]
    timezone: Option<String>,
    #[serde(default)]
    updates: UpdatesConfig,
    #[serde(skip_serializing_if = "Option::is_none")]
    preset: Option<access::Preset>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    roles: BTreeMap<access::Role, access::RoleSetting>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    rules: Vec<access::rules::Rule>,
    #[serde(default, skip_serializing_if = "PersonalityConfig::is_default")]
    personality: PersonalityConfig,
    #[serde(default)]
    schedules: SchedulesConfig,
    inference: inference::Config,
    #[serde(default)]
    operations: operations::Config,
    #[serde(default, skip_serializing_if = "concurrency::Config::is_default")]
    concurrency: concurrency::Config,
    #[serde(default, skip_serializing_if = "limits::Config::is_default")]
    limits: limits::Config,
    #[serde(default, skip_serializing_if = "limits::Prompts::is_default")]
    prompts: limits::Prompts,
    #[serde(default)]
    channels: BTreeMap<String, ChannelConfig>,
    #[serde(default)]
    visibility: Vec<sharing::Rule>,
    #[serde(default)]
    clients: BTreeMap<String, ClientConfig>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    agents: BTreeMap<String, remote::Agent>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    plugins: composition::Table,
    #[serde(default, skip_serializing_if = "backup::Retention::is_default")]
    backups: backup::Retention,
    #[serde(default, skip_serializing_if = "SecretsConfig::is_default")]
    secrets: SecretsConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            provider: None,
            model: None,
            name: "Krabb".into(),
            shell: false,
            approval: "prompt".into(),
            tools: false,
            progress: progress::Updates::default(),
            timezone: None,
            updates: UpdatesConfig::default(),
            preset: None,
            roles: BTreeMap::new(),
            rules: Vec::new(),
            personality: PersonalityConfig::default(),
            schedules: SchedulesConfig::default(),
            inference: inference::Config::default(),
            operations: operations::Config::default(),
            concurrency: concurrency::Config::default(),
            limits: limits::Config::default(),
            prompts: limits::Prompts::default(),
            channels: BTreeMap::new(),
            visibility: Vec::new(),
            clients: BTreeMap::new(),
            agents: BTreeMap::new(),
            plugins: BTreeMap::new(),
            backups: backup::Retention::default(),
            secrets: SecretsConfig::default(),
        }
    }
}

/// Software updates: how plugins update when the daemon starts, and how Krabb itself updates
/// on a schedule.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
struct UpdatesConfig {
    plugins: String,
    /// `off`, `check`, or `auto`, which installs in the window.
    krabb: String,
    /// The daily span of local time scheduled updates start in.
    window: String,
    /// The window's timezone, when it differs from the person's.
    #[serde(skip_serializing_if = "Option::is_none")]
    timezone: Option<String>,
    /// A release line scheduled updates stay on, such as `0.2`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pin: Option<String>,
    /// Minutes an update waits for replies and task steps in flight.
    wait: u64,
    /// The one place outcomes go besides status, doctor, and logs: a channel ID or `tui`.
    #[serde(skip_serializing_if = "Option::is_none")]
    notify: Option<String>,
}

impl Default for UpdatesConfig {
    fn default() -> Self {
        Self {
            plugins: "prompt".into(),
            krabb: "check".into(),
            window: "03:00-05:00".into(),
            timezone: None,
            pin: None,
            wait: 10,
            notify: None,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
struct PersonalityConfig {
    /// The lowest role that may change the personality from a chat once roles are configured.
    #[serde(skip_serializing_if = "Option::is_none")]
    role: Option<access::Role>,
}

impl PersonalityConfig {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
struct SecretsConfig {
    /// Secret variables plugins may declare alongside another plugin, or `*` for any.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    shared: Vec<String>,
}

impl SecretsConfig {
    fn is_default(&self) -> bool {
        self.shared.is_empty()
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
#[serde(deny_unknown_fields)]
struct SchedulesConfig {
    /// Overrides the top-level timezone for schedules only.
    #[serde(skip_serializing_if = "Option::is_none")]
    timezone: Option<String>,
    #[serde(default = "skip_missed")]
    missed: String,
}

impl Default for SchedulesConfig {
    fn default() -> Self {
        Self { timezone: None, missed: skip_missed() }
    }
}

fn skip_missed() -> String {
    "skip".into()
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ClientConfig {
    provider: Option<String>,
    model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tools: Option<bool>,
    shell: Option<bool>,
    /// Whether the provider's own web search may run here; unset follows the preset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    search: Option<bool>,
    #[serde(default = "default_tui_theme")]
    theme: bool,
    #[serde(default)]
    worktree: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    visibility: Option<Vec<sharing::Rule>>,
    #[serde(default)]
    approval: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    progress: Option<progress::Updates>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preset: Option<access::Preset>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    roles: BTreeMap<access::Role, access::RoleSetting>,
    /// The named agents a remote client may reach.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    agents: Vec<String>,
    /// The hash of a remote client's bearer token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    token: Option<String>,
    /// What a remote client may do with its agents; both grants when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    grants: Option<Vec<remote::Grant>>,
    /// The most conversations a remote client keeps; ten when unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    conversations: Option<usize>,
    /// What a remote client does when a new conversation would pass that limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    overflow: Option<remote::Overflow>,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            provider: None,
            model: None,
            tools: None,
            shell: None,
            search: None,
            theme: true,
            worktree: false,
            visibility: None,
            approval: None,
            progress: None,
            preset: None,
            roles: BTreeMap::new(),
            agents: Vec::new(),
            token: None,
            grants: None,
            conversations: None,
            overflow: None,
        }
    }
}

fn default_tui_theme() -> bool {
    true
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ApprovalMode {
    Off,
    Prompt,
    Auto,
}

impl ApprovalMode {
    const fn enabled(self) -> bool {
        !matches!(self, Self::Off)
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ChannelConfig {
    provider: Option<String>,
    model: Option<String>,
    /// The group chats Krabb answers in. An empty list differs from none: it opens the channel's
    /// direct messages to everybody when no person is named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    allow: Option<Vec<String>>,
    mention: Option<String>,
    owner: Option<String>,
    #[serde(default)]
    admin: Vec<String>,
    #[serde(default)]
    member: Vec<String>,
    #[serde(default)]
    topic: Vec<String>,
    #[serde(default)]
    thread: Vec<String>,
    #[serde(default)]
    worktree: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    visibility: Option<Vec<sharing::Rule>>,
    #[serde(default)]
    approval: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    progress: Option<progress::Updates>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tools: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    shell: Option<bool>,
    /// Whether the provider's own web search may run here; unset follows the preset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    search: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preset: Option<access::Preset>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    roles: BTreeMap<access::Role, access::RoleSetting>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Manifest {
    id: String,
    version: String,
    protocol: Protocol,
    capabilities: Vec<String>,
    #[serde(default)]
    permissions: Vec<String>,
    /// Names of secret environment variables, never credential values.
    #[serde(default, rename = "secrets")]
    variables: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    settings: Vec<setup::Setting>,
    /// Labels, explanations, and value kinds for secrets and settings, keyed by name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    setup: BTreeMap<String, setup::Prompt>,
    /// Whether the plugin answers `check` to test its saved credentials during setup.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    check: bool,
    /// Whether a channel plugin shows `approval` prompts and reports their `callback`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    approvals: bool,
    /// How long a channel's typing indicator lasts and whether the channel can clear it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    typing: Option<typing::Indicator>,
    #[serde(default)]
    commands: Vec<CommandSpec>,
    /// The schema of the plugin's saved state and the older ones it migrates when it starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    state: Option<updates::state::State>,
    /// External programs the plugin runs, which Krabb cannot install for it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    requires: Vec<requirement::Requirement>,
    /// The oldest Krabb version this plugin version works with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    krabb: Option<String>,
    /// The commit this plugin was built from, which release and head builds record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    commit: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct Lock {
    plugins: BTreeMap<String, Entry>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Entry {
    source: String,
    #[serde(default)]
    revision: String,
    #[serde(default)]
    pinned: bool,
    #[serde(default)]
    default: bool,
    #[serde(default)]
    hash: String,
    version: String,
    protocol: Protocol,
    capabilities: Vec<String>,
    #[serde(default)]
    permissions: Vec<String>,
    /// Names of secret environment variables, never credential values.
    #[serde(default, rename = "secrets")]
    variables: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    settings: Vec<setup::Setting>,
    #[serde(default)]
    linked: bool,
    #[serde(default)]
    commands: Vec<CommandSpec>,
    /// The state contract of the installed version, absent for versions that declared none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    state: Option<updates::state::State>,
}

struct Update {
    destination: PathBuf,
    backup: Option<PathBuf>,
    linked: bool,
}

/// Reports invalid arguments as clap does, or as one JSON document when `--json` was passed.
fn usage_error(error: clap::Error, json: bool) -> ExitCode {
    use clap::error::ErrorKind;

    // Every help screen goes through the one renderer that styles the top-level help, so
    // descriptions read alike on each command.
    if error.kind() == ErrorKind::DisplayHelp {
        print_help(&error.render(), false);
        return ExitCode::SUCCESS;
    }

    // A command run without its subcommand shows its help as clap does, on stderr and as a
    // usage error, styled like the rest; with --json it stays one error document.
    if !json && error.kind() == ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand {
        print_help(&error.render(), true);
        return ExitCode::from(2);
    }

    if !json || error.kind() == ErrorKind::DisplayVersion {
        error.exit();
    }

    let message = error.render().to_string();
    let message = message.trim().trim_start_matches("error: ");

    eprintln!("{}", serde_json::json!({"error": message}));
    ExitCode::from(2)
}

pub async fn cli() -> ExitCode {
    let mut args = std::env::args().skip(1).collect::<Vec<_>>();

    if root_help_requested(&args) {
        return match print_help_with_plugins(&home()) {
            Ok(()) => ExitCode::SUCCESS,

            Err(error) => {
                eprintln!("{}", diagnostic(sentence(error.to_string())));
                ExitCode::FAILURE
            }
        };
    }

    if args.first().is_some_and(|name| name == krabb_core::client::TUI)
        && args.get(1).is_some_and(|argument| argument == "--help" || argument == "-h")
    {
        println!(
            "{}",
            style_cli_help(&external_command_help(
                "tui",
                "Open the Krabb terminal interface.",
                false,
            ))
        );
        return ExitCode::SUCCESS;
    }

    if args.first().is_some_and(|name| name == "memory")
        && args.get(1).is_some_and(|argument| argument == "--help" || argument == "-h")
    {
        args[1] = "help".into();
    }

    if args.first().is_some_and(|name| name == "data")
        && args.get(1).is_some_and(|argument| argument == "--help" || argument == "-h")
    {
        args[1] = "help".into();
    }

    let json =
        args.iter().take_while(|argument| *argument != "--").any(|argument| argument == "--json");

    let matches =
        match cli_command().try_get_matches_from(std::iter::once(NAME.to_owned()).chain(args)) {
            Ok(matches) => matches,
            Err(error) => return usage_error(error, json),
        };

    let mut cli = Cli::from_arg_matches(&matches).unwrap_or_else(|error| error.exit());

    if let Command::Service { command: ServiceCommand::Install(install) } = &cli.command
        && install.system
    {
        krabb_file::use_system();
    }

    system::detect();

    if krabb_file::system() && access::superuser() {
        krabb_file::skip_file_logs();
        system::begin();
    }

    if let Some(code) = system::as_account(&cli.command) {
        return code;
    }

    let runtime_command_args = match &cli.command {
        Command::Memory(command_args) | Command::Tui(command_args) => {
            Some((command_args.args.as_slice(), true))
        }

        Command::Data(command_args) => Some((command_args.args.as_slice(), false)),

        Command::External(args)
            if setup::requested(args.get(1..).unwrap_or_default())
                || args.first().is_some_and(|name| {
                    matches!(name.as_str(), "session" | "delivery" | "schedule")
                }) =>
        {
            Some((args.as_slice(), true))
        }

        _ => None,
    };

    if let Some((args, skip_first)) = runtime_command_args {
        for argument in args.iter().skip(usize::from(skip_first)) {
            match argument.as_str() {
                "--json" => cli.json = true,
                "--debug" => cli.debug = true,
                "--verbose" => cli.verbose = true,

                _ => {}
            }
        }
    }

    let log_path = init_logging_with_command_log(cli.verbose, cli.debug, cli.json);

    if let Some(path) = log_path {
        main_with_log(cli, Some(path)).await
    } else {
        main_with(cli).await
    }
}

fn root_help_requested(args: &[String]) -> bool {
    if args.is_empty() {
        return true;
    }

    let mut command_seen = false;

    for (index, argument) in args.iter().enumerate() {
        match argument.as_str() {
            "--json" | "--debug" | "--verbose" => {}

            "-h" | "-H" | "--help" if !command_seen => return true,

            "help"
                if !command_seen
                    && args[index + 1..].iter().all(|argument| {
                        matches!(argument.as_str(), "--json" | "--debug" | "--verbose")
                    }) =>
            {
                return true;
            }

            _ => command_seen = true,
        }
    }

    false
}

pub async fn daemon() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    logging::initialize(logging::Mode::Daemon);
    serve().await
}

/// Runs the sandbox helper and exits when this process started as one, which on Windows is how
/// a confined command starts; elsewhere it does nothing.
pub fn confined() {
    #[cfg(windows)]
    krabb_process::confined();
}

/// The per-user logon task's entry: runs the daemon with the variables saved at ENVIRONMENT.
#[cfg(windows)]
pub async fn logon_task(
    environment: std::path::PathBuf,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    logon::task(environment).await
}

#[cfg(windows)]
pub fn service_dispatch() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    logging::initialize(logging::Mode::Daemon);
    krabb_process::service::dispatch("Krabb", service_main)?;
    Ok(())
}

#[cfg(windows)]
fn service_main() {
    let stop = Arc::new(Stop::new());
    let signal = Arc::clone(&stop);
    let service = match krabb_process::service::Service::register("Krabb", move || signal.signal())
    {
        Ok(service) => service,

        Err(error) => {
            error!(error = %diagnostic(error.to_string()), "Service registration failed.");
            return;
        }
    };

    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        tokio::runtime::Builder::new_multi_thread().enable_all().build()?.block_on(async {
            let root = home();

            // A service that ends without reporting its stop counts as failed, and its
            // recovery would start it again while an update replaces its binaries.
            daemon::backstop(Arc::clone(&stop), move || {
                let _ = service.stopped(false);
            });

            let daemon = serve_controlled(&root, stop, || service.running());
            tokio::pin!(daemon);
            let mut heartbeat = tokio::time::interval(Duration::from_secs(1));

            loop {
                tokio::select! {
                    result = &mut daemon => break result,
                    _ = heartbeat.tick() => service.heartbeat()?,
                }
            }
        })
    }));

    let failed = !matches!(&outcome, Ok(Ok(())));

    if let Ok(Err(error)) = outcome {
        error!(error = %diagnostic(error.to_string()), "Service failed.");
    }

    if let Err(error) = service.stopped(failed) {
        error!(error = %diagnostic(error.to_string()), "Service status failed.");
    }
}

pub fn init_logging(verbose: bool, debug_mode: bool, json: bool) {
    let verbosity = if debug_mode {
        logging::Verbosity::Debug
    } else if verbose {
        logging::Verbosity::Verbose
    } else {
        logging::Verbosity::Quiet
    };

    logging::initialize(logging::Mode::Command { verbosity, json });
}

fn init_logging_with_command_log(verbose: bool, debug_mode: bool, json: bool) -> Option<PathBuf> {
    let verbosity = if debug_mode {
        logging::Verbosity::Debug
    } else if verbose {
        logging::Verbosity::Verbose
    } else {
        logging::Verbosity::Quiet
    };

    logging::initialize_with_command_log(logging::Mode::Command { verbosity, json })
}

async fn main_with(cli: Cli) -> ExitCode {
    main_with_log(cli, None).await
}

async fn main_with_log(cli: Cli, log_path: Option<PathBuf>) -> ExitCode {
    let json = cli.json;
    let debug = cli.debug;
    let verbose = cli.verbose;
    let command = command_label(&cli.command);
    let started = Instant::now();

    if verbose || debug {
        info!(command, "Command started.");

        if verbose && !json {
            eprintln!("Running {command}…");
        }
    }

    match run(cli).await {
        Ok(()) => {
            if verbose || debug {
                let elapsed_ms = started.elapsed().as_millis();
                info!(command, elapsed_ms, "Command completed.");

                if verbose && !json {
                    eprintln!("Finished {command} in {elapsed_ms} ms.");
                }
            }

            if let Some(path) = log_path {
                info!(command, path = %path.display(), "Command log written.");

                if !json {
                    eprintln!("Command log written to {}.", path.display());
                }
            }

            ExitCode::SUCCESS
        }

        Err(error) => {
            if json {
                let message = diagnostic(sentence(error.to_string()));

                if debug {
                    error!(command, elapsed_ms = started.elapsed().as_millis(), "Command failed.");

                    let details =
                        format!("{error:?}").split_whitespace().collect::<Vec<_>>().join(" ");

                    debug!(
                        command,
                        error = %diagnostic(details),
                        elapsed_ms = started.elapsed().as_millis(),
                        "Command failure details."
                    );
                } else if verbose {
                    let causes = error_causes(error.as_ref()).join(": ");

                    if causes.is_empty() {
                        error!(
                            command,
                            error = %message,
                            elapsed_ms = started.elapsed().as_millis(),
                            "Command failed."
                        );
                    } else {
                        error!(
                            command,
                            error = %message,
                            causes = %diagnostic(&causes),
                            elapsed_ms = started.elapsed().as_millis(),
                            "Command failed."
                        );
                    }
                } else {
                    error!(command, error = %message, "Command failed.");
                }

                eprintln!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({"error": message}))
                        .expect("serializing a JSON error cannot fail")
                );
            } else {
                let message = sentence(error.to_string());
                let causes = error_causes(error.as_ref());
                let display = if verbose && !causes.is_empty() {
                    format!("{message}\n{}", causes.join("\n"))
                } else {
                    message.clone()
                };

                let next = failure::next_step(error.as_ref());
                let display = if debug { display } else { conclude(display, next) };

                eprintln!("{}", format_cli_error(&diagnostic(&display)));

                if debug {
                    error!(command, elapsed_ms = started.elapsed().as_millis(), "Command failed.");
                    let details =
                        format!("{error:?}").split_whitespace().collect::<Vec<_>>().join(" ");
                    debug!(
                        command,
                        error = %diagnostic(details),
                        elapsed_ms = started.elapsed().as_millis(),
                        "Command failure details."
                    );
                } else if verbose {
                    let details = causes.join(": ");

                    if !details.is_empty() {
                        error!(
                            command,
                            causes = %diagnostic(&details),
                            elapsed_ms = started.elapsed().as_millis(),
                            "Command failed."
                        );
                    } else {
                        error!(
                            command,
                            elapsed_ms = started.elapsed().as_millis(),
                            "Command failed."
                        );
                    }
                } else {
                    error!(command, error = %diagnostic(&message), "Command failed.");
                }
            }

            if let Some(path) = log_path {
                info!(command, path = %path.display(), "Command log written.");

                if !json {
                    eprintln!("Command log written to {}.", path.display());
                }
            }

            ExitCode::FAILURE
        }
    }
}

fn error_causes(error: &(dyn std::error::Error + 'static)) -> Vec<String> {
    let mut causes = Vec::new();
    let mut source = error.source();

    while let Some(cause) = source {
        causes.push(cause.to_string());
        source = cause.source();
    }

    causes
}

async fn run(cli: Cli) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let json = cli.json;

    // Unit tests run commands against the developer's own home and service, which recovery
    // must never restore or start; recovery itself is tested on temporary homes.
    if recovers(&cli.command) && !cfg!(test) {
        let root = home();

        upgrade::before_command(&root, &home_service(&root), json).await?;
    }

    if !settles_imports(&cli.command) && !cfg!(test) {
        krabbfile::before_command(&home(), json);
    }

    if moves(&cli.command) && !cfg!(test) {
        migrate::automatic(json)?;
    }

    if schema_gated(&cli.command) {
        schema::check(&home())?;
    }

    match cli.command {
        Command::Init(args) => onboard::run(args, json).await?,
        Command::Hatch(args) => hatch::run(args, &home(), json).await?,

        Command::Doctor(DoctorArgs { bundle: Some(path), .. }) => {
            let written = bundle::write(&home(), &path).await?;

            if json {
                println!("{}", serde_json::to_string_pretty(&written)?);
            } else {
                println!(
                    "Wrote the diagnostic bundle to {} ({} bytes). It holds no conversations, \
                     files, or credentials; read it before you share it.",
                    path.display(),
                    written["bytes"]
                );
            }
        }

        Command::Doctor(args) => doctor(args.fix, json).await?,
        Command::Config(args) => config_command(args.command, &home(), json).await?,
        Command::Access { command } => access::command::run(command, &home(), json)?,
        Command::Approval { command } => access::rules::run(command, &home(), json).await?,
        Command::Worktree { command } => worktree::run(command, &home(), json).await?,
        Command::Client { command } => remote::command::run(command, &home(), json).await?,

        Command::Workspace { path, owner } => {
            storage::assign(&home(), &workspace_root(), &path, &owner, json)?
        }

        Command::Status(output) => status_command(output.json || json).await?,
        Command::Version(output) => version(output.json || json),
        Command::Completion { shell } => completion(shell)?,
        Command::Plugin { command } => plugin(command, json).await?,
        Command::Ask(args) => ask_at(args, &home()).await?,

        Command::Schedule(args) => {
            let values = args.command.map(ScheduleCommand::into_values).unwrap_or_default();
            schedule_command(&values, &home(), json).await?;
        }

        Command::Memory(args) => {
            external_command(std::iter::once("memory".to_owned()).chain(args.args).collect(), json)
                .await?;
        }

        Command::Tui(args) => {
            external_command(std::iter::once("tui".to_owned()).chain(args.args).collect(), json)
                .await?;
        }

        Command::Data(args) => {
            external_command(std::iter::once("data".to_owned()).chain(args.args).collect(), json)
                .await?;
        }

        Command::Service { command } => service(command, json)?,
        Command::Export(args) => export_krabbfile(args, json)?,
        Command::Validate(args) => validate_krabbfile(args, json)?,
        Command::Import(args) => Box::pin(import_krabbfile(args, json)).await?,

        Command::Update(options) => {
            let updated = upgrade::run(options, &home(), json).await;

            // Whatever the outcome, files the update left owned by root go back to the account.
            match (updated, system::give_back()) {
                (Err(error), Err(owner)) => return Err(format!("{error}\n{owner}").into()),
                (Err(error), Ok(())) | (Ok(()), Err(error)) => return Err(error),

                (Ok(()), Ok(())) => {}
            }
        }

        Command::Migrate(args) => migrate::run(args, json).await?,
        Command::Backup { command } => backup::run(command, json).await?,
        Command::External(args) => external_command(args, json).await?,
    }

    Ok(())
}

fn version(json: bool) {
    // A broken channel record still shows the version; `krabb update` explains the record.
    let record = channel::current().ok();
    let name = record.as_ref().map(|record| record.channel.as_str());
    // Scripts read the branch a source build follows, as before the channels were renamed.
    let branch = record.as_ref().and_then(|record| record.channel.branch());
    let repository = record.as_ref().and_then(|record| record.repository.as_deref());

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "name": NAME,
                "version": VERSION,
                "commit": commit(),
                "channel": name,
                "branch": branch,
                "repository": repository,
            }))
            .expect("serializing version JSON cannot fail")
        );

        return;
    }

    let label = version_label();

    match (name, repository) {
        (Some(name), Some(repository)) => println!("{NAME} {label} on {name} from {repository}"),
        (Some(name), None) => println!("{NAME} {label} on {name}"),
        (None, _) => println!("{NAME} {label}"),
    }
}

/// Renews a progressing generation in bounded steps up to its admitted ceiling.
#[derive(Clone, Copy, Debug)]
struct Renewing {
    base: u64,
    total: u64,
    ceiling: u64,
    granted: u32,
    seen: usize,
    check: u64,
}

impl Renewing {
    const LIMIT: u32 = 3;

    fn new(total: u64, ceiling: u64) -> Self {
        Self {
            base: total,
            total,
            ceiling,
            granted: 0,
            seen: 0,
            check: total.saturating_mul(4) / 5,
        }
    }

    fn due(&self) -> Duration {
        Duration::from_millis(self.check)
    }

    fn exhausted(&self) -> bool {
        self.granted >= Self::LIMIT || self.total >= self.ceiling
    }

    /// Schedules another check before the deadline; false when none remains.
    fn defer(&mut self) -> bool {
        self.check = self.check.saturating_add((self.total / 20).max(1));
        self.check < self.total
    }

    /// Returns the next extension, or zero without progress since the last check.
    fn next(&self, progress: usize) -> u64 {
        if progress <= self.seen || self.granted >= Self::LIMIT {
            return 0;
        }

        (self.base / 2).max(1).min(self.ceiling.saturating_sub(self.total))
    }

    fn grant(&mut self, extra: u64, progress: usize) {
        self.total = self.total.saturating_add(extra);
        self.granted += 1;
        self.seen = progress;
        self.check = self.total.saturating_mul(4) / 5;
    }
}

#[cfg(test)]
mod renewal {
    use super::Renewing;

    #[test]
    fn a_late_first_note_keeps_renewal_until_progress_or_the_deadline() {
        let mut state = Renewing::new(1_000, 2_000);

        assert_eq!(state.due().as_millis(), 800);
        assert_eq!(state.next(0), 0);
        assert!(!state.exhausted());
        assert!(state.defer());
        assert_eq!(state.due().as_millis(), 850);

        let extra = state.next(1);

        assert_eq!(extra, 500);

        state.grant(extra, 1);

        assert_eq!((state.total, state.due().as_millis()), (1_500, 1_200));
        assert_eq!(state.next(1), 0);

        while state.defer() {}

        assert!(state.due().as_millis() >= 1_500);

        state.grant(state.next(2), 2);

        assert_eq!(state.total, 2_000);
        assert!(state.exhausted());
        assert_eq!(state.next(3), 0);
    }
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |value| value.as_nanos() as u64)
}

fn unix_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |value| value.as_secs())
}

fn redact(value: &[u8]) -> String {
    krabb_log::redact_bytes(value)
}

fn link_binary(source: &Path, destination: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(source, destination)
    }

    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file(source, destination)
            .or_else(|_| std::fs::copy(source, destination).map(|_| ()))
    }
}

#[cfg(test)]
mod tests;
