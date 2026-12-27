#![forbid(unsafe_code)]

mod approvals;
mod attachments;
mod control;
mod conversation;
mod daemon;
mod data;
mod date;
mod echo;
mod help;
mod intake;
#[cfg(test)]
mod offline;
mod queue;
mod recovery;
mod runner;
mod schedules;
mod screens;
mod settings;
mod stores;
#[cfg(test)]
mod tools;
mod transport;
mod ui;

#[cfg(test)]
use krabb_core::plugin::Process;

use krabb_core::{
    client, jsonl,
    plugin::serve_with,
    types::{
        Capability, CommandSpec, Content, Hello, IpcRequest, IpcResponse, Message, Protocol,
        Request, Response, Role,
    },
};

use base64::Engine;
#[cfg(test)]
use krabb_core::types::ToolSpec;
use krabb_text::tree::{format_tree, format_tree_entry};
use serde_json::Value;
#[cfg(test)]
use std::sync::Arc;

use std::{
    future::Future,
    io::{BufRead, Read},
    path::PathBuf,
    pin::Pin,
};

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader, duplex};

use tokio::net::TcpStream;
#[cfg(test)]
use tokio::sync::Mutex;
use tokio::sync::mpsc;
use tokio::time::{Duration, timeout};

use approvals::*;
use control::*;
use conversation::*;
use daemon::*;
use echo::*;
use help::*;
use intake::*;
use runner::*;
use schedules::*;
use screens::*;
use stores::*;
#[cfg(test)]
use tools::*;

const DEFAULT_MODEL: &str = "default";
const DEFAULT_NAME: &str = "Krabb";
const DEFAULT_SESSION_ID: &str = "default";
const SESSION_LIST_PAGE_SIZE: usize = 5;
const PLUGIN_LIST_PAGE_SIZE: usize = 5;
const SCHEDULE_HISTORY_PAGE_SIZE: usize = 5;
const STREAMING_TURN_TIMEOUT: Duration = Duration::from_secs(310);
/// How long an approval stays open when a daemon before 0.2 does not say it.
const APPROVAL_LIFE: Duration = Duration::from_secs(300);
const CONTROL_TIMEOUT: Duration = Duration::from_secs(5);
const COMPACTION_TIMEOUT: Duration = Duration::from_secs(305);
#[cfg(test)]
const SAVED_REPLY_LIMIT: usize = 16 * 1024;
/// How approvals from daemons before fact lines began.
const LEGACY_APPROVAL: &str = "Krabb requests approval to ";
// 365 days (one year), expressed in seconds.
const MAX_SCHEDULE_DELAY_SECONDS: u64 = 31_536_000;

#[tokio::main]
async fn main() -> std::process::ExitCode {
    let args = std::env::args().skip(1).collect::<Vec<_>>();

    if args.first().is_some_and(|value| value == "--krabb-cli") {
        let command_args = &args[1..];
        let json = command_args.iter().any(|value| value == "--json");
        let debug = command_args.iter().any(|value| value == "--debug");
        let verbose = command_args.iter().any(|value| value == "--verbose");

        let verbosity = if debug {
            krabb_log::Verbosity::Debug
        } else if verbose {
            krabb_log::Verbosity::Verbose
        } else {
            krabb_log::Verbosity::Quiet
        };

        krabb_log::initialize(krabb_log::Mode::Command { verbosity, json });

        return match run_cli(&args[1..]).await {
            Ok(()) => std::process::ExitCode::SUCCESS,

            Err(error) => {
                eprintln!("{}", printable(&cli_error_message(&error)));
                std::process::ExitCode::FAILURE
            }
        };
    }

    krabb_log::run_plugin("tui", serve_with(hello(), call)).await
}

fn cli_error_message(error: &krabb_core::Error) -> String {
    match error {
        krabb_core::Error::Denied(message) => message.clone(),
        _ => error.to_string(),
    }
}

fn hello() -> Hello {
    Hello {
        formats: vec![],
        protocol: Protocol::CURRENT,
        id: client::TUI.into(),
        version: env!("CARGO_PKG_VERSION").into(),
        capabilities: vec![Capability::Client],
        commands: vec![CommandSpec {
            name: client::TUI.into(),
            description: "Open the TUI while the Krabb daemon is running.".into(),
            interactive: true,
        }],
    }
}

async fn call(request: Request) -> krabb_core::Result<Option<Response>> {
    let Request::Call { id, method, params, .. } = request else {
        return Ok(None);
    };

    if method != "command" || params["name"] != "tui" {
        return Ok(None);
    }

    let args = params["args"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect::<Vec<_>>();

    match run(&args).await? {
        Some(output) => Ok(Some(Response::ok(id, Value::String(output)))),
        None => Ok(Some(Response::ok(id, serde_json::json!({"status": "closed"})))),
    }
}

#[derive(Debug, Default, Eq, PartialEq)]
struct TuiOptions {
    once: Option<String>,
    session: Option<String>,
    model: Option<String>,
    plugin: Option<String>,
}

struct EngineConfig {
    home: String,
    plugin: String,
    model: String,
    model_override: Option<String>,
    session: String,
}

#[cfg(test)]
struct ToolsProcess {
    process: Process,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum EngineEvent {
    GenerationStarted,
    CompactionStarted,
    CompactionFinished,
    CommandStarted(String),
    CommandFinished,
    UserSaved(String),
    AssistantText(String),
    SystemText(String),
    RequestFailed(String),
    SystemNotice(String),
    /// The notice at the start that no provider is installed, which the setup list also says.
    ProviderMissing {
        provider: String,
        notice: String,
    },
    /// An approval the daemon issued: its ID, what it runs in one line, and the notice to show.
    Approval {
        id: String,
        summary: String,
        notice: String,
        /// How long the daemon keeps it open.
        life: Duration,
    },
    ControlNotice(String),
    /// The turn ended without an answer, for this reason, which the conversation also stores.
    Unanswered(String),
    InputQueued {
        input: String,
        receipt: String,
    },
    InputRejected {
        input: String,
        reason: String,
    },
    Queue(Vec<queue::Queued>),
    QueueStarted {
        id: String,
        text: String,
    },
    Progress(String),
    /// The host's line about work still running, which belongs to no reply.
    Status(String),
    DraftDiscarded,
    /// The final reply, which takes the draft's place at once because it does not continue it.
    DraftReplaced(String),
    AssistantFinished,
    GenerationFinished {
        interrupted: bool,
    },
}

type StreamingHost = fn(
    String,
    String,
    Value,
    mpsc::UnboundedSender<EngineEvent>,
) -> Pin<Box<dyn Future<Output = krabb_core::Result<Value>> + Send>>;

#[derive(Default)]
struct EngineEvents {
    session: Option<mpsc::UnboundedSender<ui::SessionView>>,
    engine: Option<mpsc::UnboundedSender<EngineEvent>>,
    streaming_host: Option<StreamingHost>,
    stop_after_generation: bool,
    wake: Option<mpsc::UnboundedReceiver<()>>,
}

/// Waits for the interface to report that the session's queue may start, or forever.
async fn woken(wake: &mut Option<mpsc::UnboundedReceiver<()>>) {
    if let Some(receiver) = wake
        && receiver.recv().await.is_some()
    {
        while receiver.try_recv().is_ok() {}

        return;
    }

    std::future::pending::<()>().await
}

struct SessionReservation {
    release: Option<Pin<Box<dyn Future<Output = krabb_core::Result<Value>> + Send>>>,
    owner: String,
}

impl SessionReservation {
    fn new<C, F>(home: String, session: String, owner: String, host: C) -> Self
    where
        C: Fn(String, String, Value) -> F + Copy + Send + 'static,
        F: Future<Output = krabb_core::Result<Value>> + Send + 'static,
    {
        let release_owner = owner.clone();
        let release = async move {
            host(
                home,
                "session.release".into(),
                serde_json::json!({"id": session, "owner": release_owner}),
            )
            .await
        };

        Self { release: Some(Box::pin(release)), owner }
    }

    async fn release(&mut self) -> krabb_core::Result<Value> {
        self.release
            .take()
            .ok_or_else(|| krabb_core::Error::Denied("Session reservation was released.".into()))?
            .await
    }
}

impl Drop for SessionReservation {
    fn drop(&mut self) {
        if let Some(release) = self.release.take() {
            tokio::spawn(release);
        }
    }
}

fn parse_options(args: &[String]) -> krabb_core::Result<TuiOptions> {
    let mut options = TuiOptions::default();

    let mut index = 0;

    while index < args.len() {
        let name = args[index].as_str();

        index += 1;

        let value = match name {
            "--once" | "--session" | "--model" | "--plugin" => {
                let value = args.get(index).ok_or_else(|| {
                    krabb_core::Error::Denied(format!("{name} requires a value."))
                })?;
                index += 1;
                value.clone()
            }

            _ => {
                return Err(krabb_core::Error::Denied(format!(
                    "Unknown TUI option {name}.\nUse `krabb tui --help` for usage."
                )));
            }
        };

        match name {
            "--once" => options.once = Some(value),
            "--session" => options.session = Some(value),
            "--model" => options.model = Some(value),
            "--plugin" => options.plugin = Some(value),
            _ => unreachable!(),
        }
    }

    if options.once.as_ref().is_some_and(|prompt| prompt.trim().is_empty()) {
        return Err(krabb_core::Error::Denied("--once requires a non-empty prompt.".into()));
    }

    if options.session.as_deref().is_some_and(|id| !valid_session(id)) {
        return Err(krabb_core::Error::Denied("Session ID is invalid.".into()));
    }

    Ok(options)
}

async fn run(args: &[String]) -> krabb_core::Result<Option<String>> {
    let mut options = parse_options(args)?;

    if let Some(prompt) = options.once.take() {
        return run_one_shot(options, prompt).await.map(Some);
    }

    run_interactive(options).await
}

async fn run_cli(args: &[String]) -> krabb_core::Result<()> {
    let mut options = parse_options(args)?;

    if let Some(prompt) = options.once.take() {
        let output = run_one_shot(options, prompt).await?;

        println!("{}", printable(&output));

        return Ok(());
    }

    if let Some(reason) = run_interactive(options).await? {
        eprintln!("{reason}");
    }

    Ok(())
}

/// TEXT with control characters other than newlines and tabs shown as a replacement mark, so
/// a reply printed straight to the terminal cannot move the cursor, retitle the window, or set
/// the clipboard.
fn printable(text: &str) -> String {
    text.replace("\r\n", "\n")
        .chars()
        .map(|character| match character {
            '\n' | '\t' => character,
            character if character.is_control() => '\u{fffd}',
            character => character,
        })
        .collect()
}

async fn run_one_shot(options: TuiOptions, prompt: String) -> krabb_core::Result<String> {
    let model_override = options.model.clone();

    let plugin = options
        .plugin
        .or_else(|| std::env::var("KRABB_MODEL_PLUGIN").ok())
        .unwrap_or_else(|| "codex".into());

    let model = options
        .model
        .or_else(|| std::env::var("KRABB_MODEL").ok())
        .unwrap_or_else(|| DEFAULT_MODEL.into());

    let home = data_home();

    require_daemon(&home).await?;

    let temporary_session = options.session.is_none();

    let session = match options.session {
        Some(session) => selected_session_id(Some(session)),
        None => temporary_run_namespace()?,
    };

    let mut result = run_once(
        home.clone(),
        plugin,
        model,
        model_override,
        session.clone(),
        prompt,
        daemon_unattended_control,
    )
    .await;

    if temporary_session
        && let Some(retained) = recovery::cleanup(&home, &session, daemon_control).await
        && let Ok(shown) | Err(krabb_core::Error::Denied(shown)) = &mut result
    {
        if !shown.is_empty() {
            shown.push('\n');
        }

        shown.push_str(&retained);
    }

    result
}

async fn run_interactive(options: TuiOptions) -> krabb_core::Result<Option<String>> {
    let model_override = options.model.clone();

    let plugin = options
        .plugin
        .or_else(|| std::env::var("KRABB_MODEL_PLUGIN").ok())
        .unwrap_or_else(|| "codex".into());

    let model = options
        .model
        .or_else(|| std::env::var("KRABB_MODEL").ok())
        .unwrap_or_else(|| DEFAULT_MODEL.into());

    let home = data_home();

    require_daemon(&home).await?;

    let session = resolve_session_id(&home, options.session, daemon_control).await?;

    let input = terminal("r")?;
    let output = terminal("w")?;

    // The TUI writes UTF-8 straight to the console, which Windows PowerShell reads in a legacy
    // code page, so the console stays at UTF-8 while it runs, in either mode.
    #[cfg(windows)]
    let _utf8 = krabb_process::Utf8Console::enter();

    run_at(input, output, home, plugin, model, model_override, session).await
}

fn selected_session_id(session: Option<String>) -> String {
    tui_session_id(&session.unwrap_or_else(|| DEFAULT_SESSION_ID.into()))
}

fn temporary_run_namespace() -> krabb_core::Result<String> {
    let mut random = [0_u8; 8];

    getrandom::fill(&mut random).map_err(|error| {
        krabb_core::Error::Denied(format!("Could not create a temporary run namespace: {error}."))
    })?;

    let suffix = random.iter().map(|byte| format!("{byte:02x}")).collect::<String>();

    Ok(format!("tui-once-{suffix}"))
}

async fn resolve_session_id<C, F>(
    home: &str,
    session: Option<String>,
    host: C,
) -> krabb_core::Result<String>
where
    C: Fn(String, String, Value) -> F + Copy + Send + Sync + 'static,
    F: Future<Output = krabb_core::Result<Value>> + Send + 'static,
{
    if session.is_some() {
        return Ok(selected_session_id(session));
    }

    let response = host(home.to_owned(), "session.list".into(), Value::Null).await?;
    let state_path = data::plugin_file(home, "tui", "last-session.json");
    let last_session = data::load_last_session(&state_path);

    Ok(resume_session_id(&response, last_session.as_deref()))
}

fn resume_session_id(sessions: &Value, last_session: Option<&str>) -> String {
    let Some(items) = sessions["items"].as_array() else {
        return selected_session_id(None);
    };

    let available = |item: &&Value| {
        item["id"]
            .as_str()
            .is_some_and(|id| tui_session_name(id).is_some() && item["archived"] != true)
    };

    if let Some(last_session) = last_session
        && items.iter().filter(available).any(|item| item["id"] == last_session)
    {
        return last_session.to_owned();
    }

    items
        .iter()
        .filter(available)
        .max_by_key(|item| item["updated"].as_u64().unwrap_or_default())
        .and_then(|item| item["id"].as_str())
        .map(str::to_owned)
        .unwrap_or_else(|| selected_session_id(None))
}

fn tui_session_id(name: &str) -> String {
    format!("tui-{name}")
}

fn tui_session_name(id: &str) -> Option<&str> {
    let name = id.strip_prefix("tui-")?;
    valid_session(name).then_some(name)
}

async fn run_at(
    _input: std::fs::File,
    output: std::fs::File,
    home: String,
    plugin: String,
    model: String,
    model_override: Option<String>,
    session: String,
) -> krabb_core::Result<Option<String>> {
    let name = std::env::var("KRABB_NAME").unwrap_or_else(|_| DEFAULT_NAME.into());
    ui::run(
        output,
        home,
        ui::ModelOptions { plugin, model, model_override },
        session,
        name,
        daemon_control,
    )
    .await
    .map_err(closed_by)
}

/// States that the TUI closed because of ERROR, ending with a next action when it has none.
fn closed_by(error: krabb_core::Error) -> krabb_core::Error {
    let message = cli_error_message(&error);
    let message = message.trim_end();

    if message.contains('\n') {
        return krabb_core::Error::Denied(format!("The TUI closed because of an error: {message}"));
    }

    krabb_core::Error::Denied(format!(
        "The TUI closed because of an error: {}.\nRun `krabb tui` to open it again.",
        message.trim_end_matches('.')
    ))
}

async fn run_once<C, F>(
    home: String,
    plugin: String,
    model: String,
    model_override: Option<String>,
    session: String,
    prompt: String,
    host: C,
) -> krabb_core::Result<String>
where
    C: Fn(String, String, Value) -> F + Copy + Send + Sync + 'static,
    F: Future<Output = krabb_core::Result<Value>> + Send + 'static,
{
    if krabb_core::task::command(prompt.trim()) {
        ensure_session(&home, &session, &model, host).await?;

        if let Some(reply) = task_message(&home, &session, prompt.trim(), &mut 0, host).await {
            return reply;
        }
    }

    let (mut input, engine_input) = duplex(16 * 1024);

    let (_output, engine_output) = duplex(64 * 1024);
    let (engine_events, mut event_rx) = mpsc::unbounded_channel();
    let (interrupt_tx, interrupt_rx) = mpsc::unbounded_channel();
    drop(interrupt_tx);

    let engine = tokio::spawn(run_with(
        engine_input,
        engine_output,
        EngineConfig { home, plugin, model, model_override, session: session.clone() },
        host,
        EngineEvents {
            engine: Some(engine_events),
            stop_after_generation: true,
            ..EngineEvents::default()
        },
        interrupt_rx,
    ));

    input.write_all(serde_json::to_string(&prompt)?.as_bytes()).await?;
    input.write_all(b"\n").await?;

    engine.await.map_err(|error| krabb_core::Error::Denied(error.to_string()))??;

    let mut reply = String::new();
    let mut failed = false;
    let mut receipt = None;
    let mut unanswered = None;

    while let Ok(event) = event_rx.try_recv() {
        match event {
            EngineEvent::AssistantText(text) => reply.push_str(&text),
            EngineEvent::DraftDiscarded => reply.clear(),
            EngineEvent::DraftReplaced(text) => reply = text,
            EngineEvent::ControlNotice(text) => receipt = Some(text),
            EngineEvent::Unanswered(reason) => unanswered = Some(reason),

            // A temporary session's ID means nothing to the person, so such an error stays generic.
            EngineEvent::RequestFailed(text) if !text.contains(&session) => {
                unanswered = Some(text);
            }

            EngineEvent::RequestFailed(_)
            | EngineEvent::SystemNotice(_)
            | EngineEvent::Approval { .. } => failed = true,

            _ => {}
        }
    }

    if let Some(mut reason) = unanswered {
        // Text beside a refusal is the note about tool actions `--once` denied.
        if !reply.is_empty() {
            reason.push_str("\n\n");
            reason.push_str(&reply);
        }

        return Err(krabb_core::Error::Denied(reason));
    }

    if failed {
        return Err(krabb_core::Error::Denied("The one-shot request did not complete.".into()));
    }

    Ok(if reply.is_empty() { receipt.unwrap_or_default() } else { reply })
}

#[cfg(test)]
mod tests;
