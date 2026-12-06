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
mod agent;
mod answer;
pub(crate) mod approval;
mod archive;
mod backup;
mod bridge;
mod bundle;
mod channel;
mod channels;
mod choice;
mod cli;
mod clients;
mod compaction;
mod composition;
mod context;
#[cfg(test)]
mod context_tests;
mod credentials;
mod daemon;
mod definition;
mod delivery;
#[cfg(test)]
mod deprecation;
mod digest;
mod dispatch;
mod doctor;
mod edge;
mod external;
mod failure;
mod frame;
mod hatch;
mod home;
mod inbound;
mod index;
mod inference;
pub(crate) mod ipc;
mod krabfile;
mod launch;
mod lifecycle;
mod listing;
mod locks;
pub(crate) mod logging;
mod logon;
mod media;
mod messaging;
mod migrate;
mod onboard;
mod operations;
mod origin;
mod outbound;
mod pdf;
mod permissions;
mod personality;
mod plugins;
mod process;
mod progress;
mod recovery;
mod releases;
mod remote;
mod requirement;
mod revoke;
mod routing;
mod schedules;
mod sessions;
mod style;
mod tasks;
mod tools;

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
use cli::*;
use daemon::*;
use dispatch::*;
use doctor::*;
use external::*;
use home::*;
use inbound::*;
use krabfile::*;
use launch::*;
use listing::*;
use locks::*;
use outbound::*;
use plugins::*;
use schedules::{command::*, execution::*};
use service::*;
use sessions::*;
use sources::*;
use status::*;
use tools::*;
use updates::command::*;
mod schema;
mod selection;
mod service;
mod settings;
mod setup;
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

const TOOL_STEPS: usize = 8;

const CLI_LIST_PAGE_SIZE: usize = 5;
const SCHEDULE_HISTORY_PAGE_SIZE: usize = 5;
const SCHEDULE_HISTORY_LINE_LIMIT: usize = 64 * 1024;

const TOOL_CALLS: usize = 16;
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
const TOKEN_LIMIT: u64 = 128_000;
const ARCHIVE_LIMIT: u64 = 64 * 1024 * 1024;
const ARCHIVE_EXPANDED: u64 = 256 * 1024 * 1024;
const ARCHIVE_FILES: usize = 10_000;
const DOWNLOAD_CONNECT: u64 = 10;
const DOWNLOAD_TIME: u64 = 120;
const MEDIA_LIMIT: u64 = 4 * 1024 * 1024;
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
const SCHEDULE_CONCURRENCY: usize = 4;
const SCHEDULE_CALL_RANGE: u64 = 1 << 20;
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
    /// The personality change asked for while the provider was held, made once its call returns.
    deferred: Arc<Mutex<Option<personality::Deferred>>>,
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

struct CancelPluginCall {
    process: Arc<AsyncMutex<Option<Process>>>,
    id: u64,
    armed: bool,
}

impl CancelPluginCall {
    fn new(process: Arc<AsyncMutex<Option<Process>>>, id: u64) -> Self {
        Self { process, id, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for CancelPluginCall {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }

        let process = Arc::clone(&self.process);
        let id = self.id;

        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                if let Some(plugin) = process.lock().await.as_mut() {
                    let request = Request::Note {
                        jsonrpc: "2.0".into(),
                        method: "cancel".into(),
                        params: serde_json::json!({"id": id}),
                    };

                    let _ = plugin.notify(request).await;
                }
            });
        }
    }
}

impl Live {
    /// Calls the plugin within LIMIT, counted from when the call is sent rather than while it
    /// waits behind another caller. A call that runs out restarts the plugin under the lock it
    /// already holds, so its late answer is never read as the reply to a later call.
    pub(crate) async fn call_within(
        &self,
        request: Request,
        limit: std::time::Duration,
    ) -> Option<krabb_core::Result<Response>> {
        let mut cancel =
            request.id().map(|id| CancelPluginCall::new(Arc::clone(&self.process), id));

        let mut slot = self.process.lock().await;

        let Some(process) = slot.as_mut() else {
            return Some(Err(krabb_core::Error::Protocol("Plugin is stopped.".into())));
        };

        let request = messaging::prepare(request, &process.hello.formats);
        let outcome = tokio::time::timeout(limit, process.call(request)).await;

        // A restart drops whatever the call left behind, so a cancel note would be moot.
        if let Some(cancel) = cancel.as_mut() {
            cancel.disarm();
        }

        match outcome {
            Ok(result) => Some(result),

            Err(_) => {
                if process.restart().await.is_ok() {
                    self.restarted();
                }

                None
            }
        }
    }

    fn new(process: impl Into<Process>) -> Self {
        let process = process.into();

        Self {
            hello: process.hello.clone(),
            approvals: process.approvals,
            typing: process.typing,
            process: Arc::new(AsyncMutex::new(Some(process))),
            turns: Arc::default(),
            restart_generation: Arc::new(watch::channel(0).0),
        }
    }

    /// The same slot under a new version, so callers holding this one reach the new process.
    fn successor(&self, hello: Hello, approvals: bool, typing: Option<typing::Indicator>) -> Self {
        Self {
            hello,
            approvals,
            typing,
            process: Arc::clone(&self.process),
            turns: Arc::clone(&self.turns),
            restart_generation: Arc::clone(&self.restart_generation),
        }
    }

    fn supports(&self, capability: Capability) -> bool {
        self.hello.capabilities.contains(&capability)
    }

    fn restart_generation(&self) -> u64 {
        *self.restart_generation.borrow()
    }

    /// Records an in-place restart and wakes whoever watches for one.
    fn restarted(&self) {
        self.restart_generation.send_modify(|generation| *generation = generation.wrapping_add(1));
    }

    /// A subscription that wakes on the next in-place restart.
    fn restarts(&self) -> watch::Receiver<u64> {
        self.restart_generation.subscribe()
    }

    async fn call(&self, request: Request) -> krabb_core::Result<Response> {
        let cancel = request.id().map(|id| CancelPluginCall::new(Arc::clone(&self.process), id));

        let result = {
            let mut slot = self.process.lock().await;
            let process = slot
                .as_mut()
                .ok_or_else(|| krabb_core::Error::Protocol("Plugin is stopped.".into()))?;

            // The running version's formats apply, since an update may have replaced it.
            let request = messaging::prepare(request, &process.hello.formats);

            process.call(request).await
        };

        if let Some(mut cancel) = cancel {
            cancel.disarm();
        }

        result
    }

    async fn restart(&self) -> krabb_core::Result<()> {
        self.process
            .lock()
            .await
            .as_mut()
            .ok_or_else(|| krabb_core::Error::Protocol("Plugin is stopped.".into()))?
            .restart()
            .await?;

        self.restarted();
        Ok(())
    }

    async fn stop(&self) -> krabb_core::Result<()> {
        if let Some(process) = self.process.lock().await.take() {
            process.stop().await
        } else {
            Ok(())
        }
    }
}

impl Plugins {
    async fn get(&self, id: &str) -> Option<Arc<Live>> {
        self.items.read().await.get(id).cloned()
    }

    async fn insert(&self, plugin: Live) -> Option<Arc<Live>> {
        let old = self.items.write().await.insert(plugin.hello.id.clone(), Arc::new(plugin));

        self.touch();
        old
    }

    async fn remove(&self, id: &str) -> Option<Arc<Live>> {
        let plugin = self.items.write().await.remove(id);

        if plugin.is_some() {
            self.touch();
        }

        plugin
    }

    /// Wakes every waiter that subscribed before this change.
    fn touch(&self) {
        self.changed.send_modify(|revision| *revision = revision.wrapping_add(1));
    }

    /// A subscription that wakes on the next change, taken before looking at the plugins.
    fn changes(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    async fn find(&self, capability: Capability) -> Option<(String, Arc<Live>)> {
        if capability.composition() == krabb_core::Composition::Primary {
            return self.primary(capability).await;
        }

        self.items
            .read()
            .await
            .iter()
            .find(|(_, plugin)| plugin.hello.capabilities.contains(&capability))
            .map(|(id, plugin)| (id.clone(), Arc::clone(plugin)))
    }

    async fn all(&self) -> Vec<(String, Arc<Live>)> {
        self.items
            .read()
            .await
            .iter()
            .map(|(id, plugin)| (id.clone(), Arc::clone(plugin)))
            .collect()
    }
}

async fn tool_registry(
    plugins: &Plugins,
    enabled: bool,
    shell_enabled: bool,
) -> Result<ToolRegistry, Box<dyn std::error::Error + Send + Sync>> {
    let mut registry = ToolRegistry::default();

    if !enabled {
        return Ok(registry);
    }

    // The built-in tools plugin registers first, so no other plugin can take its tool names.
    let mut listed = plugins.all().await;

    listed.sort_by_key(|(plugin_id, _)| plugin_id != "tools");

    for (plugin_id, plugin) in listed {
        if !plugin.supports(Capability::Tool) {
            continue;
        }

        let process = Arc::clone(&plugin.process).lock_owned().await;
        let response = tokio::time::timeout(
            Duration::from_secs(2),
            registry
                .cleanup
                .call_locked(process, Request::call(1, "tools/list", serde_json::json!({}))),
        )
        .await;

        registry.cleanup.finish().await?;

        let builtin = plugin_id == "tools";

        let definitions = match response {
            Ok(Ok(response)) if response.error.is_none() => {
                let result = match response.result {
                    Some(result) => result,
                    None if builtin => return Err("Tool listing returned no result.".into()),

                    None => {
                        warn!(plugin = %plugin_id, "A plugin's tool listing had no result.");
                        continue;
                    }
                };

                match serde_json::from_value::<Vec<ToolSpec>>(result["tools"].clone()) {
                    Ok(definitions) => definitions,
                    Err(error) if builtin => return Err(error.into()),

                    Err(error) => {
                        warn!(plugin = %plugin_id, %error, "A plugin's tool listing was invalid.");
                        continue;
                    }
                }
            }

            Ok(Ok(response))
                if builtin && response.error.as_ref().is_some_and(|error| error.code == -32601) =>
            {
                tools(shell_enabled)
            }

            Ok(Ok(_)) if builtin => tools(shell_enabled),
            Ok(Err(_)) | Err(_) if builtin => tools(shell_enabled),

            // Another plugin's failure leaves its tools out of this turn, never the whole turn.
            Ok(Ok(_)) | Ok(Err(_)) | Err(_) => {
                warn!(plugin = %plugin_id, "A plugin's tools could not be listed, so this turn skips them.");
                continue;
            }
        };

        if builtin && definitions.len() > 128 {
            return Err(format!("Plugin {plugin_id} listed too many tools.").into());
        }

        for definition in definitions.into_iter().take(128) {
            let checked = validate_tool_spec(&definition);
            let taken = registry.owners.contains_key(&definition.name)
                || HOST_TOOLS.contains(&definition.name.as_str());

            if builtin {
                checked?;

                if taken {
                    return Err(
                        format!("Multiple plugins registered tool `{}`.", definition.name).into()
                    );
                }
            } else if checked.is_err() || taken {
                warn!(plugin = %plugin_id, tool = %definition.name, "A plugin's tool was invalid or \
                    taken, so this turn skips it.");
                continue;
            }

            registry.owners.insert(definition.name.clone(), plugin_id.clone());
            registry.specs.push(definition);
        }
    }

    Ok(registry)
}

fn validate_tool_spec(spec: &ToolSpec) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    spec.validate().map_err(Into::into)
}

fn validate_registered_args(
    registry: &ToolRegistry,
    name: &str,
    args: &Value,
) -> Result<(), String> {
    let Some(schema) =
        registry.specs.iter().find(|spec| spec.name == name).map(|spec| &spec.schema)
    else {
        return Ok(());
    };

    let mut model_args = args.clone();

    approval::purpose::take(&registry.specs, name, &mut model_args);

    if let Value::Object(values) = &mut model_args {
        values.remove("approve");
    }

    validate_schema_value(schema, &model_args, 0)
}

fn validate_schema_value(schema: &Value, value: &Value, depth: usize) -> Result<(), String> {
    if depth > 8 {
        return Err("Tool arguments exceed the schema depth limit.".into());
    }

    if let Some(expected) = schema.get("const")
        && value != expected
    {
        return Err("Tool arguments do not match the declared constant.".into());
    }

    if let Some(choices) = schema.get("enum")
        && !choices.as_array().is_some_and(|choices| choices.contains(value))
    {
        return Err("Tool arguments do not match an allowed value.".into());
    }

    let kind = schema["type"].as_str().ok_or("Tool schema must declare a type.")?;
    let valid = match kind {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "integer" => value.as_i64().is_some() || value.as_u64().is_some(),
        "number" => value.is_number(),
        "boolean" => value.is_boolean(),
        _ => false,
    };

    if !valid {
        return Err(format!("Tool argument must be {kind}."));
    }

    if let Some(object) = value.as_object() {
        let properties = schema["properties"].as_object();

        if let Some(required) = schema["required"].as_array() {
            for required in required.iter().filter_map(Value::as_str) {
                if !object.contains_key(required) {
                    return Err(format!("Tool argument `{required}` is required."));
                }
            }
        }

        if schema["additionalProperties"] == false
            && properties
                .is_some_and(|properties| object.keys().any(|key| !properties.contains_key(key)))
        {
            return Err("Tool arguments contain an undeclared property.".into());
        }

        if let Some(properties) = properties {
            for (key, value) in object {
                if let Some(property) = properties.get(key) {
                    validate_schema_value(property, value, depth + 1)?;
                }
            }
        }
    }

    if let Some(array) = value.as_array() {
        if let Some(items) = schema.get("items") {
            for item in array {
                validate_schema_value(items, item, depth + 1)?;
            }
        }

        if schema["minItems"].as_u64().is_some_and(|minimum| (array.len() as u64) < minimum)
            || schema["maxItems"].as_u64().is_some_and(|maximum| (array.len() as u64) > maximum)
        {
            return Err("Tool array argument is outside its allowed size.".into());
        }
    }

    if let Some(string) = value.as_str() {
        let length = string.chars().count() as u64;

        if schema["minLength"].as_u64().is_some_and(|minimum| length < minimum)
            || schema["maxLength"].as_u64().is_some_and(|maximum| length > maximum)
        {
            return Err("Tool text argument is outside its allowed length.".into());
        }
    }

    if let Some(number) = value.as_f64()
        && (schema["minimum"].as_f64().is_some_and(|minimum| number < minimum)
            || schema["maximum"].as_f64().is_some_and(|maximum| number > maximum))
    {
        return Err("Tool numeric argument is outside its allowed range.".into());
    }

    Ok(())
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

fn sentence(value: impl Into<String>) -> String {
    let mut value = value.into().trim().to_owned();

    while let Some(message) = value.strip_prefix("Denied: ") {
        value = message.trim().to_owned();
    }

    if value.is_empty() {
        return "Unknown error.".into();
    }

    if let Some(first) = value.chars().next() {
        let mut title = first.to_uppercase().collect::<String>();
        title.push_str(&value[first.len_utf8()..]);
        value = title;
    }

    if !matches!(value.chars().last(), Some('.' | '!' | '?')) {
        value.push('.');
    }

    value
}

/// Whether a line of a failure tells the user what to run or where to go next.
fn acts(line: &str) -> bool {
    line.contains('`') || line.contains("https://")
}

/// A failure that names no next action of its own ends with the generic one.
fn conclude(message: String) -> String {
    if message.lines().last().is_some_and(acts) {
        return message;
    }

    // Right after `krabb`, the flag works for plugin commands too, which take their own options.
    format!("{message}\nRun the command again as `krabb --debug <command>` for details.")
}

fn format_cli_error(message: &str) -> String {
    if message.trim().is_empty() {
        return "The command could not be completed.".into();
    }

    terminal::printable(&message.lines().map(str::trim_start).collect::<Vec<_>>().join("\n"))
}

fn toml_position(input: &str, offset: usize) -> (usize, usize) {
    let bytes = input.as_bytes();
    let offset = offset.min(bytes.len());
    let line = bytes[..offset].iter().filter(|byte| **byte == b'\n').count() + 1;
    let column = bytes[..offset]
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(offset, |position| offset.saturating_sub(position + 1))
        + 1;

    (line, column)
}

fn diagnostic(value: impl AsRef<str>) -> String {
    redact_diagnostic(value)
}

pub fn redact_diagnostic(value: impl AsRef<str>) -> String {
    krabb_log::redact_diagnostic(value)
}

fn git_command() -> std::process::Command {
    let mut command = std::process::Command::new("git");

    for variable in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    ] {
        command.env_remove(variable);
    }

    command
}

fn command_output(command: &mut std::process::Command) -> std::io::Result<std::process::Output> {
    command_output_limited(command, None, u64::MAX)
}

fn command_output_limited(
    command: &mut std::process::Command,
    root: Option<&Path>,
    limit: u64,
) -> std::io::Result<std::process::Output> {
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn()?;
    let stdout = child.stdout.take().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::BrokenPipe, "Process has no stdout.")
    })?;

    let stderr = child.stderr.take().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::BrokenPipe, "Process has no stderr.")
    })?;

    let (output_tx, output_rx) = std::sync::mpsc::channel();
    let (error_tx, error_rx) = std::sync::mpsc::channel();
    let _output_thread = thread::spawn(move || {
        let _ = output_tx.send(read_output(stdout));
    });

    let _error_thread = thread::spawn(move || {
        let _ = error_tx.send(read_output(stderr));
    });

    let deadline = Instant::now() + COMMAND_TIME;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }

        if let Some(root) = root {
            let size = match staging_size(root) {
                Ok(size) => size,

                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(error);
                }
            };

            if size > limit {
                let _ = child.kill();
                let _ = child.wait();
                return Err(std::io::Error::new(
                    std::io::ErrorKind::FileTooLarge,
                    "Process staging exceeds the size limit.",
                ));
            }
        }

        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "Process exceeded the execution time limit.",
            ));
        }

        thread::sleep(Duration::from_millis(25));
    };

    if let Some(root) = root
        && staging_size(root)? > limit
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::FileTooLarge,
            "Process staging exceeds the size limit.",
        ));
    }

    let stdout = output_rx.recv_timeout(Duration::from_secs(1)).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::TimedOut, "Process output did not close.")
    })??;

    let stderr = error_rx.recv_timeout(Duration::from_secs(1)).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::TimedOut, "Process error output did not close.")
    })??;

    Ok(std::process::Output { status, stdout, stderr })
}

/// Bytes under ROOT: a directory a process fills, or the single file it writes, which is 0 until
/// the process creates it.
fn staging_size(root: &Path) -> std::io::Result<u64> {
    match std::fs::symlink_metadata(root) {
        Ok(metadata) if !metadata.is_dir() => return Ok(metadata.len()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error),

        Ok(_) => {}
    }

    let mut size = 0_u64;

    for entry in std::fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
        let metadata = match std::fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };

        size = size.saturating_add(if metadata.is_dir() {
            match staging_size(&path) {
                Ok(size) => size,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0,
                Err(error) => return Err(error),
            }
        } else {
            metadata.len()
        });
    }

    Ok(size)
}

fn read_output(input: impl Read) -> std::io::Result<Vec<u8>> {
    let mut output = Vec::new();
    input.take((COMMAND_OUTPUT + 1) as u64).read_to_end(&mut output)?;

    if output.len() > COMMAND_OUTPUT {
        return Err(std::io::Error::new(
            std::io::ErrorKind::FileTooLarge,
            "Process output exceeds the size limit.",
        ));
    }

    Ok(output)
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
    #[arg(value_name = "ID", help = "Plugin ID, such as codex or telegram.")]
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
    update: String,
    #[serde(default)]
    shell: bool,
    approval: String,
    tools: bool,
    updates: progress::Updates,
    #[serde(skip_serializing_if = "Option::is_none")]
    preset: Option<access::Preset>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    roles: BTreeMap<access::Role, access::RoleSetting>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    rules: Vec<access::rules::Rule>,
    #[serde(default)]
    scheduler: SchedulerConfig,
    inference: inference::Config,
    #[serde(default)]
    operations: operations::Config,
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
}

impl Default for Config {
    fn default() -> Self {
        Self {
            provider: None,
            model: None,
            name: "Krabb".into(),
            update: "prompt".into(),
            shell: false,
            approval: "prompt".into(),
            tools: false,
            updates: progress::Updates::default(),
            preset: None,
            roles: BTreeMap::new(),
            rules: Vec::new(),
            scheduler: SchedulerConfig::default(),
            inference: inference::Config::default(),
            operations: operations::Config::default(),
            channels: BTreeMap::new(),
            visibility: Vec::new(),
            clients: BTreeMap::new(),
            agents: BTreeMap::new(),
            plugins: BTreeMap::new(),
            backups: backup::Retention::default(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
#[serde(deny_unknown_fields)]
struct SchedulerConfig {
    timezone: Option<String>,
    #[serde(default = "skip_missed")]
    missed: String,
}

impl Default for SchedulerConfig {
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
    updates: Option<progress::Updates>,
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
            updates: None,
            preset: None,
            roles: BTreeMap::new(),
            agents: Vec::new(),
            token: None,
            grants: None,
        }
    }
}

fn default_tui_theme() -> bool {
    true
}

impl Config {
    fn tui_shell(&self) -> bool {
        self.client_shell(client::TUI)
    }

    fn client_tools(&self, id: &str) -> bool {
        let setting = self.clients.get(id).and_then(|client| client.tools);

        if self.remote_client(id) {
            return setting.unwrap_or(false);
        }

        access::client(self, setting, id == client::TUI)
    }

    fn client_shell(&self, id: &str) -> bool {
        let setting = self.clients.get(id).and_then(|client| client.shell);

        // A remote caller gets tools or the shell only when the owner turns them on for it.
        if self.remote_client(id) {
            return setting.unwrap_or(false);
        }

        access::client(self, setting, self.shell)
    }

    fn remote_client(&self, id: &str) -> bool {
        self.clients.get(id).is_some_and(|client| client.token.is_some())
    }

    fn validate(&self) -> Result<(), String> {
        if self.rules.len() > access::rules::LIMIT {
            return Err(format!("Keep at most {} rules.", access::rules::LIMIT));
        }

        if let Some(rule) = self.rules.iter().find(|rule| !rule.valid()) {
            return Err(format!(
                "Rule {} must be shell_run with a command or file_write with a path.",
                rule.id
            ));
        }

        context::validate(self)?;
        self.inference.validate()?;
        self.operations.validate()?;
        selection::validate(self.provider.as_deref(), self.model.as_deref())?;
        composition::validate(&self.plugins)?;

        for (id, channel) in &self.channels {
            if !valid(id) {
                return Err(
                    "Channel IDs must contain lowercase letters, digits, or hyphens.".into()
                );
            }

            if client::known(id) {
                return Err(format!("Channel ID `{id}` is reserved for a built-in client."));
            }

            selection::validate(channel.provider.as_deref(), channel.model.as_deref())?;
        }

        for client in self.clients.values() {
            selection::validate(client.provider.as_deref(), client.model.as_deref())?;
        }

        if self.clients.keys().any(|id| !valid(id)) {
            return Err("Client IDs must contain lowercase letters, digits, or hyphens.".into());
        }

        remote::validate(&self.agents, &self.clients)?;

        if self.name.trim().is_empty()
            || self.name.len() > 64
            || self.name.chars().any(char::is_control)
        {
            return Err("The Krabb name must contain 1–64 visible characters.".into());
        }

        match self.update.as_str() {
            "off" | "check" | "prompt" | "auto" => Ok(()),
            value => Err(format!("Unsupported update mode: {value}.")),
        }?;

        match self.approval.as_str() {
            "off" | "prompt" | "auto" => Ok(()),
            value => Err(format!("Unsupported approval mode: {value}.")),
        }?;

        if let Some(timezone) = &self.scheduler.timezone {
            jiff::tz::TimeZone::get(timezone)
                .map_err(|_| format!("Scheduler timezone is invalid: {timezone}."))?;
        }

        match self.scheduler.missed.as_str() {
            "skip" | "coalesce" => Ok(()),
            value => Err(format!("Unsupported scheduler missed-run policy: {value}.")),
        }
    }

    fn approval_mode(&self) -> ApprovalMode {
        match self.approval.as_str() {
            "prompt" => ApprovalMode::Prompt,
            "auto" => ApprovalMode::Auto,
            _ => ApprovalMode::Off,
        }
    }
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
    #[serde(default)]
    allow: Vec<String>,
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
    updates: Option<progress::Updates>,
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

impl Manifest {
    /// Why this Krabb is too old for the plugin, when the manifest needs a newer one. Call it
    /// after `validate`, which refuses a malformed `krabb` value.
    fn needs_newer_krabb(&self) -> Option<String> {
        let krabb = self.krabb.as_deref().filter(|krabb| !index::Host::CURRENT.at_least(krabb))?;

        Some(index::needs_krabb(&self.id, &self.version, krabb))
    }

    fn validate(&self) -> Result<(), String> {
        if !valid(&self.id) {
            return Err("Plugin IDs must contain lowercase letters, digits, or hyphens.".into());
        }

        if self.version.trim().is_empty() || self.version.chars().any(char::is_control) {
            return Err("Plugin versions must be visible text.".into());
        }

        if !Protocol::CURRENT.compatible(self.protocol) {
            return Err("Plugin protocol is not compatible with this daemon.".into());
        }

        if self.commit.as_deref().is_some_and(|commit| krabb_text::commit::valid(commit).is_none())
        {
            return Err("The commit key must name a Git commit by its hexadecimal digits.".into());
        }

        if self.krabb.as_deref().is_some_and(|krabb| !releases::valid_version(krabb)) {
            return Err("The krabb key must name a Krabb version, such as 0.1.0.".into());
        }

        if let Some(state) = &self.state {
            state.validate()?;
        }

        if let Some(typing) = &self.typing {
            if !self.capabilities.iter().any(|capability| capability == "channel") {
                return Err("Only channel plugins declare a typing indicator.".into());
            }

            typing.validate()?;
        }

        let mut capabilities = self.capabilities.clone();
        capabilities.sort();
        capabilities.dedup();

        if capabilities.len() != self.capabilities.len()
            || self.capabilities.iter().any(|capability| {
                !(serde_json::from_value::<Capability>(Value::String(capability.clone())).is_ok()
                    || self.id == "timer" && capability == "timer")
            })
        {
            return Err("Plugin capabilities must be known and unique.".into());
        }

        let known_permissions =
            ["network", "process", "filesystem", "memory", "scheduler", "terminal", "audio"];

        if self
            .permissions
            .iter()
            .any(|permission| !known_permissions.contains(&permission.as_str()))
        {
            return Err("Plugin permissions must be known.".into());
        }

        let mut commands =
            self.commands.iter().map(|command| command.name.clone()).collect::<Vec<_>>();
        commands.sort();
        commands.dedup();

        if commands.len() != self.commands.len()
            || self.commands.iter().any(|command| {
                !valid(&command.name)
                    || command.description.trim().is_empty()
                    || command.description.chars().any(char::is_control)
            })
        {
            return Err("Plugin commands must be named uniquely and described.".into());
        }

        let mut variables = self.variables.clone();
        variables.extend(self.settings.iter().map(|setting| setting.name.clone()));
        variables.sort();
        variables.dedup();

        if variables.len() != self.variables.len() + self.settings.len()
            || variables.iter().any(|name| {
                name.is_empty()
                    || !name.starts_with("KRABB_")
                    || !name.bytes().all(|byte| {
                        byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_'
                    })
            })
        {
            return Err(
                "Plugin secrets and settings must be unique KRABB_ environment variable names."
                    .into(),
            );
        }

        for setting in &self.settings {
            if let Some(default) = &setting.default {
                setup::validate(default)?;
            }
        }

        let defaults = self
            .settings
            .iter()
            .map(|setting| (setting.name.clone(), setting.default.clone()))
            .collect::<Vec<_>>();

        setup::validate_prompts(&self.setup, &variables, &defaults)?;
        requirement::validate(&self.requires, &variables)?;

        Ok(())
    }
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

                let display = if debug { display } else { conclude(display) };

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

fn command_label(command: &Command) -> &'static str {
    match command {
        Command::Init(_) => "init",
        Command::Hatch(_) => "hatch",
        Command::Doctor(_) => "doctor",
        Command::Config(_) => "config",
        Command::Access { .. } => "access",
        Command::Approval { .. } => "approval",
        Command::Worktree { .. } => "worktree",
        Command::Client { .. } => "client",
        Command::Workspace { .. } => "workspace",
        Command::Status(_) => "status",
        Command::Version(_) => "version",
        Command::Completion { .. } => "completion",
        Command::Plugin { .. } => "plugin",
        Command::Ask(_) => "ask",
        Command::Schedule(_) => "schedule",
        Command::Memory(_) => "memory",
        Command::Tui(_) => "tui",
        Command::Data(_) => "data",
        Command::Service { .. } => "service",
        Command::Export(_) => "export",
        Command::Validate(_) => "validate",
        Command::Import(_) => "import",
        Command::Update(_) => "update",
        Command::Migrate(_) => "migrate",
        Command::Backup { .. } => "backup",
        Command::External(args) => match args.first().map(String::as_str) {
            Some("session") => "session",
            Some("delivery") => "delivery",
            Some("schedule") => "schedule",
            Some("data") => "data",
            _ => "external",
        },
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

        Command::Doctor(args) => doctor(args.fix, json)?,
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
        Command::Export(args) => export_krabfile(args, json)?,
        Command::Validate(args) => validate_krabfile(args, json)?,
        Command::Import(args) => import_krabfile(args, json)?,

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

/// `update` settles an interrupted update itself, and version or completion output must not
/// wait on one.
fn recovers(command: &Command) -> bool {
    !matches!(
        command,
        Command::Version(_) | Command::Completion { .. } | Command::Update(_) | Command::Migrate(_)
    )
}

/// Whether COMMAND first moves a home from before 0.1.0-rc.7.
///
/// Service commands are left alone, since the uninstaller runs `service uninstall` against the
/// folder it is about to purge, and so is a rollback, which goes back to the old layout. Reading
/// the version, completing shells, and moving by hand need no move either.
fn moves(command: &Command) -> bool {
    !matches!(
        command,
        Command::Version(_)
            | Command::Completion { .. }
            | Command::Migrate(_)
            | Command::Service { .. }
    ) && !matches!(command, Command::Update(options) if options.rollback)
}

fn schema_gated(command: &Command) -> bool {
    !matches!(
        command,
        Command::Version(_)
            | Command::Completion { .. }
            | Command::Service { .. }
            | Command::Update(_)
            | Command::Init(InitArgs { force: true, .. })
    )
}

fn completion(shell: CompletionShell) -> std::io::Result<()> {
    let mut command = completion_command();

    let mut output = std::io::BufWriter::new(std::io::stdout().lock());
    let name = completion_name();

    generate_completion(shell, &mut command, name, &mut output);
    output.flush()
}

fn completion_command() -> clap::Command {
    let mut command = Cli::command();

    for name in ["schedule", "memory", "tui", "data"] {
        command = command.mut_subcommand(name, |subcommand| subcommand.hide(false));
    }

    command
}

fn generate_completion(
    shell: CompletionShell,
    command: &mut clap::Command,
    name: &str,
    output: &mut dyn Write,
) {
    match shell {
        CompletionShell::Bash => generate(shells::Bash, command, name, output),
        CompletionShell::Fish => generate(shells::Fish, command, name, output),
        CompletionShell::PowerShell => generate(shells::PowerShell, command, name, output),
        CompletionShell::Zsh => generate(shells::Zsh, command, name, output),
    }
}

fn completion_name() -> &'static str {
    completion_name_from(std::env::args_os().next().as_deref())
}

fn completion_name_from(argv0: Option<&std::ffi::OsStr>) -> &'static str {
    let Some(value) = argv0.and_then(|value| value.to_str()) else {
        return NAME;
    };

    let name = value.rsplit(['/', '\\']).next().unwrap_or(value);
    let name = match name.rsplit_once('.') {
        Some((stem, extension)) if extension.eq_ignore_ascii_case("exe") => stem,
        _ => name,
    };

    if name.eq_ignore_ascii_case("krabb") { "krabb" } else { NAME }
}

fn print_help_with_plugins(root: &Path) -> Result<(), PluginError> {
    print!("{}", style_cli_help(&help_text_with_plugins(root)?));
    Ok(())
}

/// The CLI with the help banner only on a terminal, so logs and scripts get only the help text.
fn cli_command() -> clap::Command {
    let command = Cli::command().version(version_label());

    if std::io::stdout().is_terminal() {
        command.before_help(banner(terminal::columns()))
    } else {
        command.before_help(None::<&str>)
    }
}

fn help_text_with_plugins(root: &Path) -> Result<String, PluginError> {
    let mut command = cli_command();
    let mut help = command.render_help().to_string();

    let commands = available_commands(root)?;

    let (conditional, plugins): (BTreeMap<_, _>, BTreeMap<_, _>) =
        commands.into_iter().partition(|(name, owners)| {
            native_command(name)
                && owners.iter().all(|(owner, _)| owner.starts_with(RUNTIME_COMMAND_OWNER))
        });

    let conditional_help = command_help_section("Conditional Commands", &conditional);
    let plugin_help = command_help_section("Plugin Commands", &plugins);

    if let Some(index) = help.find("\nOptions:") {
        help.insert_str(index, &format!("{conditional_help}{plugin_help}"));
    } else {
        help.push_str(&conditional_help);
        help.push_str(&plugin_help);
    }

    Ok(help)
}

fn command_help_section(
    title: &str,
    commands: &BTreeMap<String, Vec<(String, CommandSpec)>>,
) -> String {
    let mut help = format!("\n{title}:\n");

    if commands.is_empty() {
        help.push_str("  (none available)\n");
    } else {
        let width = commands.keys().map(String::len).max().unwrap_or_default();

        for (name, owners) in commands {
            let descriptions = owners
                .iter()
                .map(|(_, command)| command.description.as_str())
                .collect::<BTreeSet<_>>();

            let description = if descriptions.len() == 1 {
                descriptions.first().copied().unwrap_or_default()
            } else {
                "conflicting registrations"
            };

            help.push_str(&format!("  {name:<width$}  {description}\n"));
        }
    }

    help
}

async fn ask_at(ask: Ask, root: &Path) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let text = generate_at(ask, root, "cli").await?;

    println!("{}", terminal::printable(&text));
    Ok(())
}

fn model_plugin_at(root: &Path, requested: &str) -> Result<String, PluginError> {
    let lock = load_lock_at(root)?;

    let available = lock
        .plugins
        .iter()
        .filter(|(id, entry)| model_plugin_available(id, entry, root))
        .map(|(id, _)| id.as_str())
        .collect::<Vec<_>>();

    if available.is_empty() {
        return Err(concat!(
            "No intelligence provider is installed and ready. ",
            "Install one with `krabb plugin install <id>` before running `krabb ask`."
        )
        .into());
    }

    if !available.contains(&requested) {
        return Err(format!(
            "Intelligence provider {requested} is unavailable. Ready providers: {}.",
            available.join(", ")
        )
        .into());
    }

    Ok(requested.to_owned())
}

fn model_plugin_available(id: &str, entry: &Entry, root: &Path) -> bool {
    entry.capabilities.iter().any(|capability| capability == "model")
        && binary_at(id, root).is_some()
}

fn session_model(model: Option<String>, root: &Path) -> Result<String, PluginError> {
    let config = load_config_at(root)?;

    config.validate()?;

    Ok(selection::client(&config, "cli", (None, model.as_deref())).1)
}

fn capture_model_selection(
    context: &mut serde_json::Value,
    provider: Option<String>,
    model: Option<String>,
) {
    if let Some(provider) = provider {
        context["provider"] = serde_json::json!(provider);
    }

    if let Some(model) = model.filter(|model| !model.trim().is_empty()) {
        context["model"] = serde_json::json!(model);
    }
}

async fn generate_at(
    ask: Ask,
    root: &Path,
    session: &str,
) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
    let config = load_config_at(root)?;
    config.validate()?;
    let (provider, model) =
        selection::client(&config, "cli", (ask.provider.as_deref(), ask.model.as_deref()));
    let plugin = model_plugin_at(root, &provider)?;
    let prompt = ask.prompt.join(" ");
    let mut message = Message {
        id: "user".into(),
        session: session.into(),
        role: Role::User,
        sender: Some(session.into()),
        content: vec![Content::Text { text: prompt }],
    };

    if let Some(text) = ask.quote {
        let reply = krabb_core::reply::Reply::quoted(text).unwrap();
        message.content = quote(std::mem::take(&mut message.content), &reply);
    }

    let mut messages = vec![charter("cli")];

    messages.extend(context_at("cli", &root.join("data/system")));
    messages.push(message);

    if let Err(error) = append_installed_memory_context(root, &mut messages, "global").await {
        warn!(
            error = %diagnostic(sentence(error.to_string())),
            "Memory context unavailable for one-shot request, continuing without it."
        );
    }

    Ok(model_at(plugin, model, root, messages).await?.text)
}

async fn append_installed_memory_context(
    root: &Path,
    messages: &mut Vec<Message>,
    scope: &str,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let lock = load_lock_at(root)?;
    let config = load_config_at(root)?;
    let members = composition::installed(&Capability::Memory, &config.plugins, &lock);

    if members.all().next().is_none() {
        return Ok(());
    }

    config
        .validate()
        .map_err(|error| -> Box<dyn std::error::Error + Send + Sync> { error.into() })?;

    let plugins = Plugins { config: Arc::new(config.clone()), ..Plugins::default() };

    for id in members.all() {
        let loaded = load_plugin(root, id, Some(Capability::Memory), false, &config, &plugins);

        // The primary must answer, while an additional plugin that fails to start only
        // leaves its own entries out.
        if let Err(error) = loaded.await {
            if members.primary == Some(id) {
                return Err(error);
            }

            warn!(plugin = %id, error = %diagnostic(sentence(error.to_string())), "An additional memory plugin did not start.");
        }
    }

    let mut call = 1;
    append_memory_context(&plugins, messages, scope, &mut call).await;

    for (_, plugin) in plugins.all().await {
        plugin.stop().await?;
    }

    Ok(())
}

async fn model_at(
    plugin: String,
    model: String,
    root: &Path,
    messages: Vec<Message>,
) -> Result<ModelReply, Box<dyn std::error::Error + Send + Sync>> {
    let path = binary_at(&plugin, root)
        .ok_or_else(|| format!("Plugin binary was not found: {plugin}."))?;

    let config = load_config_at(root)?;

    config
        .validate()
        .map_err(|error| -> Box<dyn std::error::Error + Send + Sync> { error.into() })?;

    let mut process = launch(root, path, &plugin, Some(Capability::Model), false, &config).await?;
    let result = async {
        let workspace = workspace_root_at(root);
        let protocol = process.hello.protocol;
        let request = if process.hello.capabilities.contains(&Capability::Context) {
            context_request(2, &model, &messages, &[], Some(&workspace))?
        } else {
            model_request(2, &model, &messages, &[], Some(&workspace), protocol)?
        };

        let response = process.call(request).await?;
        let value = response.result.ok_or_else(|| {
            response
                .error
                .map_or_else(|| "Empty model response.".to_string(), |error| error.message)
        })?;

        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(serde_json::from_value(value)?)
    }
    .await;

    let stopped = process.stop().await;

    match result {
        Err(error) => Err(error),

        Ok(reply) => {
            stopped?;
            Ok(reply)
        }
    }
}

async fn control_at(
    method: &str,
    params: serde_json::Value,
    root: &Path,
) -> Result<Option<serde_json::Value>, Box<dyn std::error::Error + Send + Sync>> {
    match ipc::call(root, method, params).await {
        Ok(value) => Ok(Some(value)),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound
                    | std::io::ErrorKind::ConnectionRefused
                    | std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::UnexpectedEof
                    | std::io::ErrorKind::TimedOut
            ) =>
        {
            Ok(None)
        }

        Err(error) => Err(error.into()),
    }
}

/// Saves one configuration value without disturbing the rest of the file, and rejects a
/// result the host could not load.
/// Reads a `config set` value as TOML, and a plain word such as `prompt` as text, so the
/// command reads as naturally as the configuration file without shell quoting.
fn setting_value(raw: &str) -> Result<toml_edit::Value, toml_edit::TomlError> {
    let raw = raw.trim();
    let word = !raw.is_empty()
        && raw
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "-_.".contains(character));

    match raw.parse::<toml_edit::Value>() {
        Err(_) if word => Ok(toml_edit::Value::from(raw)),
        parsed => parsed,
    }
}

fn save_setting(root: &Path, key: &str, value: toml_edit::Value) -> Result<Config, PluginError> {
    let path = crate::home::at(root, "config.toml");
    let text = load_config_text(root)?.ok_or("Configuration was not found.")?;
    let parts = key.split('.').collect::<Vec<_>>();

    if parts.is_empty()
        || parts.iter().any(|part| {
            part.is_empty()
                || !part.bytes().all(|byte| {
                    byte.is_ascii_lowercase()
                        || byte.is_ascii_digit()
                        || byte == b'_'
                        || byte == b'-'
                })
        })
    {
        return Err("Configuration key is invalid.".into());
    }

    let mut document = text.parse::<toml_edit::DocumentMut>()?;
    let mut table = document.as_table_mut();

    for part in &parts[..parts.len() - 1] {
        if !table.contains_key(part) {
            table[*part] = toml_edit::Item::Table(toml_edit::Table::new());
        }

        table = table[*part]
            .as_table_mut()
            .ok_or_else(|| format!("{part} is not a configuration table."))?;
    }

    table[parts[parts.len() - 1]] = toml_edit::Item::Value(value);

    let rendered = document.to_string();
    let config: Config = toml::from_str(&rendered)?;
    config.validate().map_err(|error| -> PluginError { error.into() })?;
    secure(&path, rendered.as_bytes())?;
    info!(key, "Configuration value saved.");

    Ok(config)
}

async fn config_command(
    command: ConfigCommand,
    root: &Path,
    json: bool,
) -> Result<(), PluginError> {
    let text = load_config_text(root)?.ok_or("Configuration was not found.")?;

    match command {
        ConfigCommand::Get(args) => {
            let config: toml::Value = toml::from_str(&text)?;
            let value = args.key.as_deref().map_or(Some(&config), |key| {
                key.split('.').try_fold(&config, |value, part| value.get(part))
            });

            let Some(value) = value else {
                return Err("Configuration key was not found.".into());
            };

            if json {
                println!("{}", serde_json::to_string_pretty(value)?);
            } else if let Some(key) = args.key {
                println!("{key} = {}", value);
            } else {
                print!("{}", toml::to_string_pretty(&config)?);
            }
        }

        ConfigCommand::Set(args) => {
            let (key, raw_value) = args
                .assignment
                .split_once('=')
                .ok_or("Use KEY=VALUE, for example clients.tui.tools=true.")?;

            let key = match key.trim() {
                "clients.tui" => "clients.tui.tools",
                key => key,
            };

            let value = setting_value(raw_value)?;
            let config = save_setting(root, key, value)?;

            let selection = selection::reloadable(key);
            let hot = key == "clients.tui.tools" || selection;
            let next_launch = key == "clients.tui.theme";
            let applied = if selection {
                control_at("config.selection.reload", serde_json::json!({}), root).await?.is_some()
            } else if hot {
                control_at(
                    "config.client.set",
                    serde_json::json!({
                        "client": "tui",
                        "tools": config.client_tools(client::TUI),
                    }),
                    root,
                )
                .await?
                .is_some()
            } else {
                false
            };

            let restarted = if !hot && !next_launch && args.force {
                restart_daemon(root).await?
            } else {
                false
            };

            let effect = if applied {
                "applied"
            } else if restarted {
                "applied_after_restart"
            } else if hot {
                "apply_on_daemon_start"
            } else if next_launch {
                "apply_on_next_tui_launch"
            } else {
                "restart_required"
            };

            debug!(key, effect, "Configuration activation status determined.");

            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "key": key,
                        "value": raw_value,
                        "saved": true,
                        "applied": applied,
                        "restarted": restarted,
                        "restart_required": !hot && !next_launch && !restarted,
                    }))?
                );
            } else if applied {
                println!("Updated {key}, and the running daemon will use it for new turns.");
            } else if restarted {
                println!("Updated {key}, and the daemon was restarted to apply it.");
            } else if hot {
                println!("Updated {key}, which will apply when the daemon starts.");
            } else if next_launch {
                println!("Updated {key}, which will apply the next time you run `krabb tui`.");
            } else {
                println!("Updated {key}.");
                println!("Restart the daemon to apply this setting.");
            }
        }
    }

    Ok(())
}

/// Whether the active installed service runs the daemon of ROOT rather than another home.
fn service_managed(root: &Path) -> Result<bool, PluginError> {
    let service = service_path();

    Ok(service.is_file()
        && serves(&service, root)
        && service_manager_state()? == ServiceState::Active)
}

/// The service definition for ROOT's daemon. A service that runs another home, such as a
/// second install beside this one, belongs to that home, so ROOT sees no service and its
/// updates and recovery never stop or start it.
fn home_service(root: &Path) -> PathBuf {
    service_for(service_path(), root)
}

fn service_for(service: PathBuf, root: &Path) -> PathBuf {
    if service.is_file() && !serves(&service, root) { PathBuf::new() } else { service }
}

/// Whether the service definition at SERVICE sets `KRABB_HOME` to ROOT.
fn serves(service: &Path, root: &Path) -> bool {
    let same = |home: &str| std::fs::canonicalize(home).ok() == std::fs::canonicalize(root).ok();

    definition::environment(service).is_some_and(|environment| {
        environment.iter().any(|(name, value)| name == "KRABB_HOME" && same(value))
    })
}

/// Restarts the daemon through its service manager, which starts the new process even when
/// the caller is the daemon itself. Returns false when no active service manages it.
fn restart_service(root: &Path) -> Result<bool, PluginError> {
    // A system daemon runs as its own account, which may not control the system manager.
    if !service_managed(root)? || krabb_file::system() {
        return Ok(false);
    }

    #[cfg(target_os = "linux")]
    let result = std::process::Command::new("systemctl")
        .args(["--user", "restart", "krabb.service"])
        .status()?;

    #[cfg(target_os = "macos")]
    let result = {
        let uid = std::process::Command::new("id").arg("-u").output()?;
        let uid = String::from_utf8_lossy(&uid.stdout).trim().to_owned();
        std::process::Command::new("launchctl")
            .args(["kickstart", "-k", &format!("gui/{uid}/{MACOS_SERVICE_LABEL}")])
            .status()?
    };

    #[cfg(target_os = "windows")]
    {
        service_action_with(&service_path(), ServiceAction::Restart, ServiceReport::Silent)?;
    }

    #[cfg(not(target_os = "windows"))]
    if !result.success() {
        return Err("Could not restart the Krabb service.".into());
    }

    Ok(true)
}

async fn restart_daemon(root: &Path) -> Result<bool, PluginError> {
    if restart_service(root)? {
        return Ok(true);
    }

    if control_at("shutdown", serde_json::json!({}), root).await?.is_none() {
        return Ok(false);
    }

    let mut stopped = false;

    for _ in 0..100 {
        if control_at("status", serde_json::json!({}), root).await?.is_none() {
            stopped = true;
            break;
        }

        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    if !stopped {
        return Err("The daemon did not stop, refusing to start a second instance.".into());
    }

    // The system manager starts a system daemon again by itself, a few seconds later.
    let attempts = if krabb_file::system() {
        300
    } else {
        let executable = daemon_executable()?;
        let mut daemon = std::process::Command::new(executable);

        daemon
            .envs(crate::home::child_variables(root))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut daemon, krabb_process::DETACHED);

        daemon.spawn()?;

        100
    };

    for _ in 0..attempts {
        if control_at("status", serde_json::json!({}), root).await?.is_some() {
            return Ok(true);
        }

        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    Err("Daemon did not become ready after restart.".into())
}

fn sessions_at(root: &Path) -> Result<state::Store, Box<dyn std::error::Error + Send + Sync>> {
    let mut store = state::Store::load(root.join("data/sessions/index.json"))?;
    store.media_root = Some(media_root_at(root));
    Ok(store)
}

#[cfg(test)]
async fn purge_state_at(
    root: &Path,
    sessions: bool,
    deliveries: bool,
) -> Result<serde_json::Value, Box<dyn std::error::Error + Send + Sync>> {
    let request = serde_json::json!({
        "sessions": sessions,
        "deliveries": deliveries,
        "yes": true,
    });

    if let Some(result) = control_at("state.purge", request, root).await? {
        return Ok(result);
    }

    let _lock = offline_lock(root)?;
    purge_offline_state(root, sessions, deliveries)
}

fn purge_offline_state(
    root: &Path,
    sessions: bool,
    deliveries: bool,
) -> Result<Value, PluginError> {
    let (session_ids, delivery_count) = sessions_at(root)?.purge(sessions, deliveries)?;
    let mut pending_worktrees = Vec::new();

    for id in &session_ids {
        if let Err(error) = state::remove_worktree(root, id) {
            pending_worktrees.push(serde_json::json!({
                "id": id,
                "error": sentence(error.to_string()),
            }));
        }
    }

    Ok(serde_json::json!({
        "sessions": session_ids.len(),
        "deliveries": delivery_count,
        "pending_worktrees": pending_worktrees,
    }))
}

fn turn_messages(session: &str, home_root: &Path, history: Vec<Message>) -> Vec<Message> {
    let mut messages = vec![charter(session), runtime_context(session)];

    messages.extend(context_at(session, &home_root.join("data/system")));
    messages.extend(history);
    messages
}

/// Krabb's built-in charter. It is compiled in, so personalizing KRAB.md or KLAW.md cannot
/// remove it; host policy still enforces every permission in code.
fn charter(session: &str) -> Message {
    Message {
        id: format!("{}charter", state::SYSTEM_CONTEXT),
        session: session.into(),
        role: Role::System,
        sender: None,
        content: vec![Content::Text { text: templates::CHARTER.into() }],
    }
}

/// Describes the running host from its own constants, so the model can explain Krabb accurately.
fn runtime_context(session: &str) -> Message {
    let commands = krabb_core::slash::SPECS
        .iter()
        .map(|spec| format!("/{}", spec.name))
        .collect::<Vec<_>>()
        .join(", ");

    let text = format!(
        "How Krabb works, for answering questions about yourself. Krabb {VERSION} is a \
         self-hosted agent: a host process connects chat channels and clients to model and tool \
         plugins.\n\
         - Each conversation stores up to {} messages. Tool calls and results count as messages, \
         and the oldest are dropped beyond that.\n\
         - When the model's context fills up, older turns are replaced by a summary in what you \
         see, while the stored history stays intact. Users can also send /compact. Models with \
         no known context window see a /compact summary or the opening request, plus the \
         latest {} messages.\n\
         - Users personalize your name, personality, tone, and writing style with `krabb \
         hatch` or by sending /hatch with the change; your model rewrites KRAB.md and \
         KLAW.md from their words.\n\
         - Users steer conversations with slash commands: {commands}. /help lists the ones \
         available in the current chat.\n\
         When this is not enough and you have a web tool, read the documentation for this \
         version: the user guides start at {docs}/krabb-docs/README.md and the maintainer \
         handbook at {docs}/krabb-handbook/README.md, and the pages they link sit beside \
         them. Otherwise say you are unsure instead of guessing.",
        krabb_core::session::MESSAGE_HISTORY_LIMIT,
        compaction::UNBUDGETED,
        docs = documentation_url(),
    );

    Message {
        id: format!("{}runtime", state::SYSTEM_CONTEXT),
        session: session.into(),
        role: Role::System,
        sender: None,
        content: vec![Content::Text { text }],
    }
}

/// Where the documentation of this exact version is served as plain Markdown, which a web tool
/// reads without a page around it and which never describes a newer release than this one. A
/// repository outside GitHub falls back to its own address.
fn documentation_url() -> String {
    let repository = env!("CARGO_PKG_REPOSITORY").trim_end_matches('/');
    let repository = repository.strip_suffix(".git").unwrap_or(repository);

    match repository.strip_prefix("https://github.com/") {
        Some(path) => format!("https://raw.githubusercontent.com/{path}/v{VERSION}"),
        None => repository.to_owned(),
    }
}

fn context_at(session: &str, root: &Path) -> Vec<Message> {
    let instructions = [
        ("KRAB.md", "Krabb identity, values, and communication style."),
        ("KLAW.md", "Krabb behavioral instructions and workflows."),
    ];

    let header_bytes = instructions
        .iter()
        .map(|(name, description)| name.len() + description.len() + 32)
        .sum::<usize>();

    let file_limit = CONTEXT_LIMIT.saturating_sub(header_bytes) / instructions.len();
    let mut messages = Vec::with_capacity(instructions.len());

    for (name, description) in instructions {
        let Some(text) = context_file(&root.join(name), file_limit) else {
            continue;
        };

        messages.push(Message {
            id: format!("{}{name}", state::SYSTEM_CONTEXT),
            session: session.into(),
            role: Role::System,
            sender: None,
            content: vec![Content::Text { text: format!("{description}\n\n{text}") }],
        });
    }

    messages
}

fn context_file(path: &Path, limit: usize) -> Option<String> {
    if limit == 0 {
        return None;
    }

    let metadata = std::fs::symlink_metadata(path).ok()?;

    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return None;
    }

    let mut bytes = Vec::new();

    std::fs::File::open(path)
        .ok()?
        .take((limit as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .ok()?;

    if bytes.len() > limit {
        bytes.truncate(limit);
    }

    let mut value = String::from_utf8_lossy(&bytes).into_owned();

    while value.len() > limit {
        value.pop();
    }

    (!value.trim().is_empty()).then_some(value)
}

fn allowed(policy: &ChannelConfig, event: &serde_json::Value, chat: &str) -> bool {
    let private = event["private"] == true;

    if !private && policy.allow.is_empty() {
        return false;
    }

    if !private && !policy.allow.is_empty() && !policy.allow.iter().any(|value| value == chat) {
        return false;
    }

    // Native commands and bot-addressed commands are addressed as explicitly as a mention.
    if let Some(marker) = policy.mention.as_deref()
        && event["addressed"] != true
        && !event["text"].as_str().is_some_and(|text| mentions(text, marker))
    {
        return false;
    }

    if !policy.topic.is_empty() && !policy.topic.iter().any(|value| same_id(&event["topic"], value))
    {
        return false;
    }

    if !policy.thread.is_empty()
        && !policy.thread.iter().any(|value| same_id(&event["thread"], value))
    {
        return false;
    }

    let restricted =
        policy.owner.is_some() || !policy.admin.is_empty() || !policy.member.is_empty();

    !restricted || access::sender(policy, event).is_some()
}

fn tools_allowed(
    policy: &ChannelConfig,
    event: &serde_json::Value,
    chat: &str,
    approvals: bool,
) -> bool {
    approvals && schedule_allowed(policy, event, chat)
}

fn schedule_allowed(policy: &ChannelConfig, event: &serde_json::Value, chat: &str) -> bool {
    if policy.tools != Some(true) || !allowed(policy, event, chat) {
        return false;
    }

    event["private"] != true
        || policy.allow.iter().any(|value| value == chat)
        || access::sender(policy, event).is_some()
}

fn channel_shell_allowed(
    policy: &ChannelConfig,
    event: &serde_json::Value,
    chat: &str,
    approvals: bool,
    shell_enabled: bool,
) -> bool {
    shell_enabled || (policy.shell == Some(true) && tools_allowed(policy, event, chat, approvals))
}

fn mentions(text: &str, marker: &str) -> bool {
    let marker = marker.trim();

    if marker.is_empty() {
        return true;
    }

    text.split(|value: char| !value.is_alphanumeric() && value != '_' && value != '-')
        .any(|value| value.eq_ignore_ascii_case(marker.trim_start_matches('@')))
}

fn same_id(value: &serde_json::Value, expected: &str) -> bool {
    event_id(value).is_some_and(|value| value == expected)
}

fn isolate(session: &str) -> Result<Option<PathBuf>, Box<dyn std::error::Error + Send + Sync>> {
    isolate_at(session, &home())
}

fn worktree_command(root: &Path) -> std::process::Command {
    let mut command = git_command();

    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };

    command
        .env_remove("GIT_CONFIG")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env_remove("GIT_CONFIG_COUNT")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", null)
        .env("GIT_NO_LAZY_FETCH", "1")
        .args(["-c", &format!("core.hooksPath={null}")])
        .args(["-c", "core.fsmonitor=false", "-c", "submodule.recurse=false"])
        .args(["-c", "protocol.allow=never", "-c", "gc.auto=0", "-c", "maintenance.auto=false"])
        .arg("-C")
        .arg(worktree::git_path(root));

    command
}

fn check_checkout(root: &Path) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let config = command_output(worktree_command(root).args([
        "config",
        "--get-regexp",
        r"^(filter\..*\.(clean|smudge|process)|remote\..*\.promisor|extensions\.partialclone)$",
    ]))?;

    match config.status.code() {
        Some(1) => Ok(()),

        Some(0) => {
            Err("Automatic worktrees cannot use checkout filters or partial clones. Prepare the worktree through an explicitly approved shell operation.".into())
        }

        _ => Err("The workspace Git configuration could not be checked.".into()),
    }
}

fn isolate_at(
    session: &str,
    home: &Path,
) -> Result<Option<PathBuf>, Box<dyn std::error::Error + Send + Sync>> {
    if !valid(session) {
        return Ok(None);
    }

    let home = std::fs::canonicalize(home)?;

    let root = match std::fs::canonicalize(home.join("data/workspaces/repository")) {
        Ok(root) => root,

        Err(_) => {
            return Err("Worktrees are not initialized. Run krabb worktree setup first.".into());
        }
    };

    let check =
        command_output(worktree_command(&root).args(["rev-parse", "--is-inside-work-tree"]));

    if !check.is_ok_and(|output| output.status.success()) {
        return Err("The configured workspace is not a Git worktree.".into());
    }

    let path = krabb_file::directory(&home, Path::new("worktrees"))?.join(session);

    if std::fs::symlink_metadata(&path).is_ok() {
        if std::fs::symlink_metadata(&path)?.file_type().is_symlink() {
            return Err("The isolated worktree path cannot be a symbolic link.".into());
        }

        let path = std::fs::canonicalize(path)?;

        if !path.starts_with(home.join("worktrees")) {
            return Err("The isolated room worktree leaves the configured root.".into());
        }

        let check =
            command_output(worktree_command(&path).args(["rev-parse", "--is-inside-work-tree"]))?;

        if !check.status.success() {
            return Err("The isolated room worktree is not a Git worktree.".into());
        }

        return Ok(Some(path));
    }

    check_checkout(&root)?;
    worktree::baseline(&root)?;

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;

        let parent = std::fs::canonicalize(parent)?;

        if !parent.starts_with(home.join("worktrees")) {
            return Err("The isolated worktree path leaves the configured root.".into());
        }
    }

    let output = command_output(
        worktree_command(&root)
            .args(["worktree", "add", "--detach", "--no-checkout"])
            .arg(worktree::git_path(&path))
            .arg("HEAD"),
    )?;

    if !output.status.success() {
        return Err("The isolated room worktree could not be created.".into());
    }

    let checkout = check_checkout(&path).and_then(|()| {
        let output = command_output(worktree_command(&path).args(["reset", "--hard", "HEAD"]))?;

        if output.status.success() {
            Ok(())
        } else {
            Err("The isolated room worktree could not be checked out.".into())
        }
    });

    if let Err(error) = checkout {
        let removed = command_output(
            worktree_command(&root)
                .args(["worktree", "remove", "--force"])
                .arg(worktree::git_path(&path)),
        )?;

        if !removed.status.success() {
            return Err("The incomplete room worktree could not be removed.".into());
        }

        return Err(error);
    }

    let path = std::fs::canonicalize(path)?;

    if !path.starts_with(home.join("worktrees")) {
        return Err("The isolated worktree leaves the configured root.".into());
    }

    Ok(Some(path))
}

fn workspace_failure(
    store: &mut state::Store,
    channel: &str,
    event: &str,
    chat: &str,
    thread: Option<String>,
) -> std::io::Result<()> {
    store.queue_delivery(
        format!("workspace-{channel}-{event}"),
        channel,
        chat,
        false,
        thread,
        format!(
            "I could not create an isolated workspace for this conversation. Ask the operator \
             to check the daemon log and run krabb worktree setup {channel}, \
             or explicitly set channels.{channel}.worktree=false to use the shared workspace."
        ),
    )
}

fn version(json: bool) {
    // A broken channel record still shows the version; `krabb update` explains the record.
    let record = channel::current().ok();
    let name = record.as_ref().map(|record| record.channel.as_str());
    let branch = record.as_ref().and_then(|record| record.branch.as_deref());

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "name": NAME,
                "version": VERSION,
                "commit": commit(),
                "channel": name,
                "branch": branch,
            }))
            .expect("serializing version JSON cannot fail")
        );

        return;
    }

    let label = version_label();

    match name {
        Some(name) => println!("{NAME} {label} {}", channel::described(name, branch)),
        None => println!("{NAME} {label}"),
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

fn health(
    root: &Path,
    path: PathBuf,
    expected: &str,
    config: &Config,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let root = root.to_path_buf();
    let expected = expected.to_owned();
    let config = config.clone();

    std::thread::spawn(move || {
        let runtime = tokio::runtime::Runtime::new()
            .map_err(|error| -> Box<dyn std::error::Error + Send + Sync> { error.into() })?;

        runtime.block_on(async move {
            let process = launch(&root, path, &expected, None, true, &config).await?;
            process.stop().await?;
            Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
        })
    })
    .join()
    .map_err(|_| "Plugin health check panicked.")??;

    Ok(())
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
fn remove(name: PluginRemove) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    remove_at(name, &home())
}

#[cfg(test)]
fn remove_at(
    name: PluginRemove,
    home_root: &Path,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let _offline = offline_lock(home_root)?;

    let id = name.id.clone();

    remove_guarded(name, home_root, |lock| ensure_no_orphaned_plugin_state(lock, &id, home_root))
        .map(drop)
}

fn remove_guarded(
    name: PluginRemove,
    home_root: &Path,
    guard: impl FnOnce(&Lock) -> Result<(), Box<dyn std::error::Error + Send + Sync>>,
) -> Result<revoke::Revoked, Box<dyn std::error::Error + Send + Sync>> {
    let _lock = lock_at(home_root, ".plugins.lock")?;

    if !valid(&name.id) {
        return Err(format!("Invalid plugin ID: {}.", name.id).into());
    }

    if !name.yes {
        return Err("Uninstalling a plugin requires --yes (-y).".into());
    }

    let mut lock = load_lock_at(home_root)?;
    let previous_lock = lock.clone();
    let dest = home_root.join("plugins").join(&name.id);
    let plugins = home_root.join("plugins");
    let backup = plugins.join(format!(".{}.backup-remove-{}", name.id, now()));
    let had_destination = dest.exists();

    if !lock.plugins.contains_key(&name.id) && !had_destination {
        return Err(format!("Plugin {} is not installed.", name.id).into());
    }

    guard(&lock)?;

    // Kept first: an uninstall that fails later still has a lock entry, which takes precedence.
    let state = lock.plugins.get(&name.id).and_then(|entry| entry.state.as_ref());

    updates::state::keep(home_root, &name.id, state)?;
    upgrade::uninstalled(home_root, &name.id)?;

    let revoked = revoke::revoke(home_root, &name.id, &lock)?;

    if had_destination {
        std::fs::rename(&dest, &backup)?;
    }

    lock.plugins.remove(&name.id);

    if let Err(error) = save_lock_at(home_root, &lock) {
        let restored_lock = save_lock_at(home_root, &previous_lock);

        let restored_plugin =
            if had_destination { std::fs::rename(&backup, &dest) } else { Ok(()) };

        if let Err(restore) = restored_lock {
            return Err(format!(
                "Could not save the plugin lock: {}. Rollback failed: {}.",
                sentence(error.to_string()),
                sentence(restore.to_string())
            )
            .into());
        }

        if let Err(restore) = restored_plugin {
            return Err(format!(
                "Could not save the plugin lock: {}. Rollback failed: {}.",
                sentence(error.to_string()),
                sentence(restore.to_string())
            )
            .into());
        }

        return Err(error);
    }

    if had_destination {
        let _ = std::fs::remove_dir_all(backup);
    }

    Ok(revoked)
}

fn ensure_no_orphaned_plugin_state(
    lock: &Lock,
    id: &str,
    home_root: &Path,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let (model, channel) = last_plugin_state(lock, id, home_root);

    if !model && !channel {
        return Ok(());
    }

    let store = sessions_at(home_root)?;

    check_plugin_state(
        lock,
        id,
        home_root,
        &serde_json::json!({
            "sessions": !store.sessions.is_empty(),
            "deliveries": !store.outbox.is_empty(),
        }),
    )
}

fn last_plugin_state(lock: &Lock, id: &str, home_root: &Path) -> (bool, bool) {
    let Some(entry) = lock.plugins.get(id) else {
        return (false, false);
    };

    let removes_last_model = entry.capabilities.iter().any(|capability| capability == "model")
        && !lock.plugins.iter().any(|(other_id, entry)| {
            other_id != id && model_plugin_available(other_id, entry, home_root)
        });

    let removes_last_channel = entry.capabilities.iter().any(|capability| capability == "channel")
        && !lock.plugins.iter().any(|(other_id, entry)| {
            other_id != id
                && entry.capabilities.iter().any(|capability| capability == "channel")
                && binary_at(other_id, home_root).is_some()
        });

    (removes_last_model, removes_last_channel)
}

fn load_metadata(path: &Path, limit: u64) -> std::io::Result<Option<Vec<u8>>> {
    // Callers hold .metadata.lock across recovery and access.
    if std::fs::symlink_metadata(path).is_ok() {
        krabb_file::private(path)?;
    }

    krabb_file::load(path, limit)
}

fn load_config_text(root: &Path) -> Result<Option<String>, PluginError> {
    if !root.try_exists()? {
        return Ok(None);
    }

    let _lock = metadata_lock(root)?;

    load_metadata(&crate::home::at(root, "config.toml"), LOCK_LIMIT)?
        .map(String::from_utf8)
        .transpose()
        .map_err(Into::into)
}

fn load_config_at(root: &Path) -> Result<Config, PluginError> {
    match load_config_text(root)? {
        Some(text) => Ok(toml::from_str(&text)?),
        None => Ok(Config::default()),
    }
}

fn load_lock_at(root: &Path) -> Result<Lock, Box<dyn std::error::Error + Send + Sync>> {
    if !root.try_exists()? {
        return Ok(Lock::default());
    }

    let _lock = metadata_lock(root)?;

    let Some(bytes) = load_metadata(&crate::home::at(root, "plugins.lock"), LOCK_LIMIT)? else {
        return Ok(Lock::default());
    };

    Ok(serde_json::from_slice(&bytes)?)
}

fn save_lock_at(root: &Path, lock: &Lock) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    std::fs::create_dir_all(root)?;

    let bytes = serde_json::to_vec_pretty(lock)?;

    if bytes.len() as u64 > LOCK_LIMIT {
        return Err("Plugin lock exceeds the size limit.".into());
    }

    secure(crate::home::at(root, "plugins.lock"), bytes)?;

    Ok(())
}

fn secure(path: impl AsRef<Path>, content: impl AsRef<[u8]>) -> std::io::Result<()> {
    let path = path.as_ref();

    let _lock = if matches!(
        path.file_name().and_then(|name| name.to_str()),
        Some("config.toml" | "plugins.lock")
    ) {
        let lock = metadata_lock(path.parent().unwrap_or(Path::new(".")))?;
        krabb_file::recover(path)?;
        Some(lock)
    } else {
        None
    };

    save_file(path, content)
}

fn list_at(
    root: &Path,
    runtime: Option<Runtime>,
    page: usize,
    json: bool,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    validate_page(page)?;

    let plugin_root = root.join("plugins");
    let mut rows = Vec::new();

    let lock = load_lock_at(root).unwrap_or_default();
    let states = status::plugin_states(root, &lock, runtime);
    let table = load_config_at(root).map(|config| config.plugins).unwrap_or_default();
    let capabilities = composition::summary(&table, &lock);

    if plugin_root.exists() {
        for entry in std::fs::read_dir(&plugin_root)? {
            let entry = entry?;
            let path = entry.path();

            if !path.is_dir() || entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }

            let id = entry.file_name().to_string_lossy().into_owned();

            let manifest = read_manifest_checked(&path)
                .map_err(|error| format!("Plugin {id} is invalid: {error}."))?;

            let binary = path.join("bin").join(plugin_name(&id)).is_file();

            rows.push(status::listed(plugin_summary(&manifest, "installed"), &states, binary));
        }
    }

    rows.sort_by(|left: &Value, right: &Value| left["id"].as_str().cmp(&right["id"].as_str()));

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "items": rows,
                "capabilities": capabilities,
            }))?
        );
    } else if rows.is_empty() {
        println!("{NO_PLUGINS}");
    } else {
        println!("{}", format_plugin_list(&rows, page)?);

        let lines = capabilities.iter().map(composition::line).collect::<Vec<_>>();

        println!("\nCapabilities\n{}", format_tree_list(&lines));
    }

    Ok(())
}

fn read_manifest(root: &Path) -> Option<Manifest> {
    read_manifest_checked(root).ok()
}

fn read_manifest_checked(
    root: &Path,
) -> Result<Manifest, Box<dyn std::error::Error + Send + Sync>> {
    let path = root.join("krabb-plugin.toml");

    let bytes = read_bounded(&path, MANIFEST_LIMIT).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            format!("manifest not found at {}", path.display())
        } else {
            format!("could not read manifest at {}: {error}", path.display())
        }
    })?;

    let manifest: Manifest = toml::from_slice(&bytes)
        .map_err(|error| format!("manifest parse failed at {}: {error}", path.display()))?;

    manifest
        .validate()
        .map_err(|error| format!("manifest validation failed at {}: {error}", path.display()))?;

    Ok(manifest)
}

fn read_bounded(path: &Path, limit: u64) -> std::io::Result<Vec<u8>> {
    let metadata = std::fs::symlink_metadata(path)?;

    if metadata.file_type().is_symlink() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "File cannot be a symbolic link.",
        ));
    }

    if !metadata.is_file() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "File is not regular."));
    }

    if metadata.len() > limit {
        return Err(std::io::Error::new(
            std::io::ErrorKind::FileTooLarge,
            "File exceeds the size limit.",
        ));
    }

    let mut bytes = Vec::new();

    std::fs::File::open(path)?.take(limit.saturating_add(1)).read_to_end(&mut bytes)?;

    if bytes.len() as u64 > limit {
        return Err(std::io::Error::new(
            std::io::ErrorKind::FileTooLarge,
            "File exceeds the size limit.",
        ));
    }

    Ok(bytes)
}

#[cfg(test)]
mod tests;
