mod approvals;
mod attach;
mod compaction;
mod lifecycle;
mod proxy;
mod queue;
mod remote;
mod requests;
mod settings;
mod tasks;
mod terminal;
mod turns;
mod views;

use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, atomic::Ordering},
};

use krabb_core::{
    jsonl,
    types::{Capability, Content, IpcRequest, IpcResponse, Message, ModelRequest, Request, Role},
};

use serde_json::{Value, json};
use subtle::ConstantTimeEq;

use tokio::{
    io::{AsyncRead, AsyncReadExt, BufReader},
    net::{TcpListener, TcpStream},
    sync::{OwnedSemaphorePermit, Semaphore},
    time::{Duration, timeout},
};

#[cfg(unix)]
use tokio::io::AsyncWriteExt;

use tracing::{debug, info, warn};

use super::{Cancellation, Stop, state::Store};

use approvals::*;
use compaction::*;
use lifecycle::*;
use proxy::*;
use terminal::*;
use turns::*;
use views::*;

pub(crate) use compaction::{compaction_boundary, generate, summarize, summarized};
pub(crate) use views::{delivery, detail, detail_around, summary};

const FRAME: usize = jsonl::MAX;
const WRITE_LIMIT: Duration = Duration::from_secs(10);
/// Connections kept beyond the work slots so task controls stay reachable while work is busy.
const CONTROL_CONNECTIONS: usize = 16;
const SUMMARY_LIMIT: usize = 1024;
pub(crate) const DETAIL_LIMIT: usize = 16 * 1024;
const SHELL_OUTPUT_LIMIT: usize = 16 * 1024;
const CANCEL_WAIT: Duration = Duration::from_secs(310);
const AUTO_COMPACT_HISTORY_BYTES: usize = 16 * 1024;
const COMPACT_RETAIN_TURNS: usize = 2;
/// Work connections the daemon serves at once; control requests have their own room.
pub(crate) const CLIENTS: usize = 64;

#[cfg(all(test, unix))]
#[path = "tests/controls.rs"]
mod controls;

#[cfg(all(test, unix))]
#[path = "tests/selection.rs"]
mod selection_tests;

#[cfg(all(test, unix))]
#[path = "tests/composition.rs"]
mod composition_tests;

pub fn token() -> io::Result<String> {
    let mut bytes = [0_u8; 32];

    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
    Ok(super::digest::hex(&bytes))
}

pub struct State {
    pub token: String,
    pub sessions: Arc<Mutex<Store>>,
    pub stop: Arc<Stop>,
    pub slots: Arc<Semaphore>,
    pub cancels: Arc<Mutex<BTreeMap<String, Arc<Cancellation>>>>,
    pub root: PathBuf,
    pub home: PathBuf,
    pub approval_mode: String,
    pub pending: Arc<tokio::sync::Mutex<super::approval::Gate>>,
    pub plugins: super::Plugins,
    pub config: super::Config,
    pub channel: String,
    pub model: String,
}

impl State {
    fn client(&self, id: &str) -> io::Result<super::clients::Policy> {
        self.plugins.clients.get(id, &self.config)
    }

    /// Whether `id` names a built-in or configured client.
    fn known_client(&self, id: &str) -> bool {
        super::valid(id) && (krabb_core::client::known(id) || self.config.clients.contains_key(id))
    }
}

pub async fn serve(listener: TcpListener, state: Arc<State>) -> io::Result<()> {
    let connections = Arc::new(Semaphore::new(CLIENTS.saturating_add(CONTROL_CONNECTIONS)));

    loop {
        tokio::select! {
            _ = state.stop.notified() => return Ok(()),

            result = listener.accept() => {
                let (stream, _) = result?;
                let Ok(slot) = Arc::clone(&connections).try_acquire_owned() else {
                    warn!("IPC client limit reached, connection rejected.");
                    continue;
                };

                let state = Arc::clone(&state);
                tokio::spawn(async move {
                    if let Err(error) = handle(stream, state, slot).await {
                        let kind = error.kind();
                        let message = super::diagnostic(super::sentence(error.to_string()));

                        if is_client_disconnect(kind) {
                            debug!(error = %message, "IPC client disconnected.");
                        } else {
                            warn!(error = %message, "IPC client request failed.");
                        }
                    }
                });
            }
        }
    }
}

fn is_client_disconnect(kind: io::ErrorKind) -> bool {
    matches!(
        kind,
        io::ErrorKind::BrokenPipe
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::UnexpectedEof
    )
}

fn control_method(method: &str) -> bool {
    matches!(
        method,
        "task.list"
            | "task.receipt"
            | "task.defer"
            | "task.budget"
            | "task.control"
            | "task.message"
            | "session.enqueue"
            | "remote.catalog"
            | "remote.call"
            | "session.queue"
            | "session.unqueue"
            | "session.cancel"
            | "approval.resolve"
            | "approval.list"
            | "approval.allow"
            | "approval.forget"
            | "status"
            | "status.report"
    )
}

async fn handle(
    stream: TcpStream,
    state: Arc<State>,
    _slot: OwnedSemaphorePermit,
) -> io::Result<()> {
    let (input, output) = stream.into_split();

    let mut input = BufReader::new(input);
    let mut output = output;

    let request = timeout(Duration::from_secs(10), jsonl::read::<IpcRequest>(&mut input, FRAME))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "IPC authentication timed out."))?
        .map_err(to_io)?;

    let Some(request) = request else {
        return Ok(());
    };

    // Any local process can connect and guess, so the comparison must not reveal how many
    // leading bytes matched.
    let authorized = bool::from(request.token.as_bytes().ct_eq(state.token.as_bytes()));

    if !request.valid() || !authorized {
        warn!(method = %super::diagnostic(&request.method), "Rejected unauthorized IPC request.");
        write_frame(&mut output, IpcResponse::fail(request.id, 401, "Unauthorized.")).await?;

        return Ok(());
    }

    // A remote command does real work, such as asking a provider for its models, so it takes a
    // work slot and waits out plugin updates like any local command.
    let control = control_method(&request.method)
        && !(request.method == "remote.call" && request.params["operation"] == "command_run");

    let _work = if control {
        None
    } else {
        let Ok(slot) = Arc::clone(&state.slots).try_acquire_owned() else {
            return write_frame(
                &mut output,
                IpcResponse::fail(
                    request.id,
                    -32000,
                    "All work slots are busy, but task controls remain available.",
                ),
            )
            .await;
        };

        Some(slot)
    };

    // Existing turns must be able to record approval replies while uninstall
    // waits for their lifecycle guards to be released.
    let _lifecycle = if control
        || matches!(
            request.method.as_str(),
            "plugin.uninstall"
                | "plugin.update"
                | "plugin.unload"
                | "plugin.detach"
                | "delivery.drop"
                | "session.append_reserved"
        ) {
        None
    } else {
        Some(state.plugins.lifecycle.read().await)
    };

    if request.method == "session.answer" {
        return session_answer(&request, &state, &mut output).await;
    }

    if request.method == "session.attach" {
        return attach::attach(&request, &state, &mut output).await;
    }

    if request.method == "session.command" {
        return session_command(&request, &state, &mut output).await;
    }

    // Both may ask a model, which a setting can give more time than the client would wait.
    if matches!(request.method.as_str(), "session.compact" | "command.run")
        && request.params[krabb_core::execution::ENVELOPE] == true
    {
        let total = state.config.limits.turn(crate::TURN_LIMIT);

        let event = json!({
            "event": krabb_core::execution::ENVELOPE,
            "budget": krabb_core::execution::Envelope { total_millis: total.as_millis() as u64 },
        });

        write_frame(&mut output, IpcResponse::ok(request.id, event)).await?;
    }

    if request.method == "session.compact" {
        return session_compact(&request, &state, &mut output).await;
    }

    let response = match request.method.as_str() {
        "plugin.update" => update(&request, &state).await,
        "plugin.load" => load(&request, &state).await,
        "plugin.attach" => attach(&request, &state).await,
        "plugin.setup" => setup(&request, &state).await,
        "plugin.unload" | "plugin.detach" => unload(&request, &state).await,
        "plugin.uninstall" => uninstall(&request, &state).await,
        "plugin.active" => active(&request, &state).await,
        "status.report" => status_report(&request, &state).await,
        "plugin.list" => plugin_list(&request, &state).await,
        "delivery.drop" => drop_deliveries(&request, &state).await,
        "capability.call" => capability_call(&request, &state).await,
        "model.list" => model_list(&request, &state).await,
        "settings.read" => settings::read(&request, &state).await,
        "settings.write" => settings::write(&request, &state).await,
        "command.run" => command(&request, &state).await,

        "remote.call" if request.params["operation"] == "command_run" => {
            remote::command(&request, &state).await
        }

        "approval.list" => approval_list(&request, &state).await,
        "approval.resolve" => approval_resolve(&request, &state).await,
        "approval.allow" => approval_allow(&request, &state).await,
        "approval.forget" => approval_forget(&request, &state).await,

        "session.cancel" => cancel(&request, &state).await,
        "backup.create" => backup(&request, &state).await,
        _ => dispatch(&request, &state)
            .unwrap_or_else(|error| IpcResponse::fail(request.id, -32000, error.to_string())),
    };

    write_frame(&mut output, response).await
}

/// Runs a shared slash command typed in a client conversation; other text is left unhandled.
async fn command(request: &IpcRequest, state: &State) -> IpcResponse {
    let (Some(client), Some(session), Some(text)) = (
        request.params["client"].as_str(),
        request.params["session"].as_str(),
        request.params["text"].as_str(),
    ) else {
        return IpcResponse::fail(
            request.id,
            -32602,
            "command.run needs client, session, and text.",
        );
    };

    if !state.known_client(client) || text.len() > krabb_core::task::INSTRUCTION_LIMIT {
        return IpcResponse::fail(request.id, -32602, "Invalid client command.");
    }

    let owned = match state.sessions.lock() {
        Ok(store) => store.sessions.get(session).is_none_or(|value| {
            requests::owned(value, &super::sharing::Principal::Client(client.into()))
        }),

        Err(_) => false,
    };

    if !owned {
        return IpcResponse::fail(
            request.id,
            -32602,
            "This is not a conversation for that client.",
        );
    }

    let Some(invocation) = krabb_core::slash::parse(text) else {
        return IpcResponse::ok(request.id, json!({"handled": false}));
    };

    // A remote agent answers with its own provider and model rather than the host's default.
    let agent = (request.params["provider"].as_str(), request.params["model"].as_str());
    let (provider, model) = super::selection::current(&state.config, agent, (None, None));

    let host = super::slash::Host {
        plugins: &state.plugins,
        sessions: &state.sessions,
        cancels: &state.cancels,
        approvals: &state.pending,
        stop: &state.stop,
        provider: &provider,
        model: &model,
        call: request.id,
        answering: false,
        home: Some(&state.home),
    };

    let tools = state
        .client(client)
        .is_ok_and(|policy| policy.tools.load(std::sync::atomic::Ordering::Relaxed));

    let grant = {
        let Ok(store) = state.sessions.lock() else {
            return IpcResponse::fail(request.id, -32000, super::state::POISONED);
        };

        let source = super::sharing::Principal::Client(client.into());

        super::access::turn(&state.config, source, client, store.sessions.get(session))
    };

    let caller = super::slash::Caller {
        integration: client,
        chat: session,
        thread: None,
        session,
        sender: Some(client),
        tools,
        owner: false,
        private: true,
        origin: super::slash::Origin::Text,
        grant,
    };

    match super::slash::run(&host, &caller, invocation).await {
        // Text for clients that print it, and the same reply as data for those that draw it.
        Ok(reply) => IpcResponse::ok(
            request.id,
            json!({"handled": true, "text": reply.text(), "reply": reply}),
        ),
        Err(error) => IpcResponse::fail(request.id, -32000, error.to_string()),
    }
}

/// The `model.list` error for a provider whose models can only be typed.
pub(crate) const NO_MODEL_LIST: &str = "The selected model plugin has no model-list command.";

/// The `model.list` error for a plugin the daemon does not run, which callers can tell apart.
pub(crate) const MODEL_NOT_RUNNING: &str = "The selected model plugin is not running.";

async fn model_list(request: &IpcRequest, state: &State) -> IpcResponse {
    let Some(plugin_id) = request.params["plugin"].as_str() else {
        return IpcResponse::fail(request.id, -32602, "model.list.plugin is required.");
    };

    let Some(plugin) = state.plugins.get(plugin_id).await else {
        return IpcResponse::fail(request.id, -32004, MODEL_NOT_RUNNING);
    };

    if !plugin.supports(Capability::Model) {
        return IpcResponse::fail(
            request.id,
            -32602,
            "The selected plugin is not an intelligence provider.",
        );
    }

    let Some(command) = plugin.hello.commands.iter().find(|command| command.name == plugin_id)
    else {
        return IpcResponse::fail(request.id, -32601, NO_MODEL_LIST);
    };

    match plugin
        .call(Request::call(
            request.id,
            "command",
            json!({"name": command.name, "args": ["models"]}),
        ))
        .await
    {
        Ok(response) => match (response.error, response.result) {
            (Some(error), _) => IpcResponse::fail(request.id, error.code, error.message),

            (None, Some(mut value)) => {
                // Clients that offer the models as choices need the ids without the text around.
                if let Some(text) = value["text"].as_str() {
                    value["models"] = json!(crate::onboard::model_ids(text));
                }

                IpcResponse::ok(request.id, value)
            }

            (None, None) => {
                IpcResponse::fail(request.id, -32000, "The model plugin returned no model list.")
            }
        },

        Err(error) => IpcResponse::fail(request.id, -32000, error.to_string()),
    }
}

struct Reservation<'a> {
    sessions: &'a Mutex<Store>,
    id: &'a str,
    owner: String,
    wake: &'a tokio::sync::Notify,
    release: bool,
}

impl<'a> Reservation<'a> {
    fn acquire(state: &'a State, id: &'a str, owner: &str) -> io::Result<Self> {
        let mut store = state.sessions.lock().map_err(lock)?;

        let session =
            store.sessions.get_mut(id).ok_or_else(|| not_found("Session was not found."))?;

        if !session.has_live_tui_reservation()
            || session.reservation_active
            || session.reservation_owner.as_deref() != Some(owner)
        {
            return Err(invalid("Session reservation is unavailable."));
        }

        session.reservation_active = true;

        Ok(Self {
            sessions: &state.sessions,
            id,
            owner: owner.into(),
            wake: &state.plugins.tasks.wake,
            release: false,
        })
    }
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        if let Ok(mut sessions) = self.sessions.lock()
            && let Some(session) = sessions.sessions.get_mut(self.id)
            && session.reservation_owner.as_deref().is_none_or(|owner| owner == self.owner)
        {
            session.reservation_active = false;

            if self.release
                && session.status == "working"
                && session.inflight.is_none()
                && let Err(error) = sessions.set_status(self.id, "idle")
            {
                warn!(error=%super::diagnostic(error.to_string()), "Session lease cleanup remains \
                    pending.");
            }
        }

        self.wake.notify_one();
    }
}

/// Reads the configured client a session request acts for; the terminal is the default.
fn requester<'a>(request: &'a IpcRequest, state: &State, method: &str) -> Result<&'a str, String> {
    let client = match request.params.get("client") {
        None => krabb_core::client::TUI,
        Some(Value::String(id)) => id.as_str(),
        _ => return Err(format!("{method}.client must be a client identity.")),
    };

    if client.len() > 128 || !state.known_client(client) {
        return Err("The client identity is invalid or is not configured.".into());
    }

    Ok(client)
}

fn persist_client_answer(
    state: &State,
    session: &str,
    client: &str,
    request_id: u64,
    text: &str,
    task: Option<&str>,
) -> io::Result<()> {
    let assistant = Message {
        id: format!("{client}-assistant-{}-{request_id}", super::now()),
        session: session.into(),
        role: Role::Assistant,
        sender: None,
        content: vec![Content::Text {
            text: super::clip(
                text.to_owned(),
                if task.is_some() { super::TEXT_LIMIT } else { DETAIL_LIMIT },
            ),
        }],
    };

    state.sessions.lock().map_err(lock)?.client_foreground_reply(task, assistant)
}

async fn write_stream_notice<W>(
    output: &mut W,
    id: u64,
    notice: super::StreamNotice,
) -> io::Result<()>
where
    W: tokio::io::AsyncWrite + Unpin,
{
    use super::StreamNotice as Notice;

    let event = match notice {
        Notice::Text(text) => json!({"event": "text", "text": text}),
        Notice::Tool(name) => json!({"event": "tool", "name": name}),
        Notice::System(text) => json!({"event": "system", "text": text}),
        Notice::Status(text) => json!({"event": "system", "text": text, "status": true}),

        Notice::Progress(text) => {
            json!({"event": "system", "text": text, "progress": true})
        }

        Notice::Approval { tool, arguments, command, text, approve, always, deadline, .. } => {
            let id = approve.split('.').next().unwrap_or_default();
            let wait = deadline.saturating_duration_since(tokio::time::Instant::now());

            json!({
                "event": "approval",
                "id": id,
                "text": text,
                "tool": tool,
                "arguments": arguments,
                "command": command,
                "always": always.is_some(),
                "seconds": wait.as_secs()
            })
        }
    };

    write_frame(output, IpcResponse::ok(id, event)).await
}

async fn write_frame<W: tokio::io::AsyncWrite + Unpin>(
    output: &mut W,
    response: IpcResponse,
) -> io::Result<()> {
    timeout(WRITE_LIMIT, jsonl::write(output, &response))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "IPC response write timed out."))?
        .map_err(to_io)
}

async fn cancel(request: &IpcRequest, state: &State) -> IpcResponse {
    let Some(id) = request.params["id"].as_str() else {
        return IpcResponse::fail(request.id, -32602, "session.cancel.id is required.");
    };

    let current_only = match request.params.get("turn") {
        None => false,
        Some(Value::Bool(value)) => *value,

        Some(_) => {
            return IpcResponse::fail(request.id, -32602, "session.cancel.turn must be a boolean.");
        }
    };

    let token = {
        let mut sessions = match state.sessions.lock() {
            Ok(sessions) => sessions,
            Err(error) => return IpcResponse::fail(request.id, -32000, lock(error).to_string()),
        };

        let active = sessions
            .sessions
            .get(id)
            .is_some_and(|session| session.inflight.is_some() || session.status == "working");

        let result =
            if current_only { sessions.interrupt_foreground(id) } else { sessions.cancel(id) };

        if let Err(error) = result {
            return IpcResponse::fail(request.id, -32000, error.to_string());
        }

        for task in sessions.tasks.values().filter(|task| {
            (task.origin.session == id || task.id == id)
                && (!current_only || task.status == crate::state::TaskStatus::Cancelling)
        }) {
            state.plugins.tasks.cancel(&task.id);
        }

        if active {
            let mut cancels = match state.cancels.lock() {
                Ok(cancels) => cancels,

                Err(error) => {
                    return IpcResponse::fail(request.id, -32000, lock(error).to_string());
                }
            };

            Some(Arc::clone(
                cancels.entry(id.into()).or_insert_with(|| Arc::new(Cancellation::new())),
            ))
        } else {
            None
        }
    };

    if let Some(token) = token {
        token.request();

        if timeout(CANCEL_WAIT, token.wait()).await.is_err() {
            return IpcResponse::fail(
                request.id,
                -32000,
                "Cancellation was requested but the active turn did not acknowledge it.",
            );
        }

        match state.cancels.lock() {
            Ok(mut cancels) => {
                if cancels.get(id).is_some_and(|current| Arc::ptr_eq(current, &token)) {
                    cancels.remove(id);
                }
            }

            Err(error) => return IpcResponse::fail(request.id, -32000, lock(error).to_string()),
        }
    } else if let Ok(mut cancels) = state.cancels.lock() {
        cancels.remove(id);
    }

    IpcResponse::ok(request.id, json!({"id": id, "status": "cancelled"}))
}

fn dispatch(request: &IpcRequest, state: &State) -> io::Result<IpcResponse> {
    if !control_method(&request.method) {
        state.sessions.lock().map_err(lock)?.recover_reservations()?;
    }

    let result = match request.method.as_str() {
        "task.list" => tasks::list(state)?,
        "task.receipt" => requests::receipt(&request.params, state)?,
        "session.cleanup" => requests::cleanup(&request.params, state)?,
        "task.budget" => tasks::grant(&request.params, state)?,
        "task.defer" => tasks::defer(&request.params, state)?,
        "task.control" => tasks::control(&request.params, state)?,
        "task.message" => tasks::message(&request.params, state)?,
        "session.enqueue" => tasks::enqueue(&request.params, state)?,
        "remote.catalog" => remote::catalog(&request.params, state)?,
        "remote.call" => remote::call(&request.params, state)?,
        "session.queue" => queue::add(&request.params, state)?,
        "session.unqueue" => queue::remove(&request.params, state)?,
        "session.next" => queue::next(&request.params, state)?,

        "status" => {
            json!({
                "running": true,
                "sessions": state.sessions.lock().map_err(lock)?.sessions.len(),
                "plugins": plugins(&state.home),
                "approval": state.approval_mode.as_str(),
            })
        }

        // What an update waits for before it stops Krabb: replies being written, and task steps
        // whose effect a restart could leave unknown.
        "update.busy" => {
            let sessions = state.sessions.lock().map_err(lock)?;

            let turns = sessions
                .sessions
                .values()
                .filter(|session| session.inflight.is_some() || session.status == "working")
                .count();

            let steps = sessions
                .tasks
                .values()
                .filter(|task| task.status == super::state::TaskStatus::Running && task.unsafe_step)
                .count();

            json!({"turns": turns, "steps": steps})
        }

        "plugin.guard" => {
            let sessions = state.sessions.lock().map_err(lock)?;
            json!({
                "sessions": !sessions.sessions.is_empty(),
                "deliveries": !sessions.outbox.is_empty(),
            })
        }

        "config.selection.reload" => {
            let config =
                crate::load_config_at(&state.home).map_err(|error| invalid(&error.to_string()))?;
            config.validate().map_err(|error| invalid(&error))?;
            let policy = super::selection::Policy::new(&config);

            *state.plugins.selection.lock().map_err(lock)? = Some(policy);
            json!({"applied": true})
        }

        "config.plugins.reload" => {
            let config =
                super::load_config_at(&state.home).map_err(|error| invalid(&error.to_string()))?;
            config.validate().map_err(|error| invalid(&error))?;

            let installed =
                super::load_lock_at(&state.home).map_err(|error| invalid(&error.to_string()))?;
            super::composition::validate_installed(&config.plugins, &installed)
                .map_err(|error| invalid(&error))?;

            *state.plugins.composition.lock().map_err(lock)? = Some(config.plugins);
            state.plugins.touch();
            json!({"applied": true})
        }

        "config.client.set" => {
            let Some(client_id) = request.params["client"].as_str() else {
                return Ok(IpcResponse::fail(request.id, -32602, "A client identity is required."));
            };

            if !krabb_core::client::known(client_id)
                && !state.config.clients.contains_key(client_id)
            {
                return Ok(IpcResponse::fail(request.id, -32602, "The client is not configured."));
            }

            let Some(tools) = request.params["tools"].as_bool() else {
                return Ok(IpcResponse::fail(
                    request.id,
                    -32602,
                    "config.client.set.tools must be a boolean.",
                ));
            };

            state.client(client_id)?.tools.store(tools, Ordering::Release);
            json!({"client": client_id, "tools": tools})
        }

        "session.list" => {
            let sessions = state.sessions.lock().map_err(lock)?;

            // Work sessions belong to tasks and schedules, which have their own commands.
            let items = sessions
                .sessions
                .values()
                .filter(|session| !session.is_work())
                .map(summary)
                .collect::<Vec<_>>();

            json!({"items": items})
        }

        "session.search" => {
            let query = request.params["query"].as_str().unwrap_or_default();
            let prefix = request.params["prefix"].as_str().unwrap_or_default();
            let sessions = state.sessions.lock().map_err(lock)?;

            crate::search::search(&sessions, query, prefix).map_err(|error| invalid(&error))?
        }

        "delivery.list" => {
            let sessions = state.sessions.lock().map_err(lock)?;
            json!({"items": sessions.outbox.iter().map(delivery).collect::<Vec<_>>()})
        }

        "state.purge" => {
            if request.params["yes"] != Value::Bool(true) {
                return Ok(IpcResponse::fail(
                    request.id,
                    -32602,
                    "State purge requires confirmation.",
                ));
            }

            let purge_sessions = request.params["sessions"] == Value::Bool(true);
            let purge_deliveries = request.params["deliveries"] == Value::Bool(true);

            if !purge_sessions && !purge_deliveries {
                return Ok(IpcResponse::fail(
                    request.id,
                    -32602,
                    "State purge requires at least one state category.",
                ));
            }

            let (session_ids, deliveries) =
                state.sessions.lock().map_err(lock)?.purge(purge_sessions, purge_deliveries)?;

            let mut pending_worktrees = Vec::new();

            for id in &session_ids {
                if let Err(error) = super::state::remove_worktree(&state.home, id) {
                    pending_worktrees.push(json!({
                        "id": id,
                        "error": super::sentence(error.to_string()),
                    }));
                }
            }

            json!({
                "sessions": session_ids.len(),
                "deliveries": deliveries,
                "pending_worktrees": pending_worktrees,
            })
        }

        "delivery.retry" => {
            if request.params["yes"] != Value::Bool(true) {
                return Ok(IpcResponse::fail(
                    request.id,
                    -32602,
                    "Delivery retry requires confirmation.",
                ));
            }

            let id = request.params["id"]
                .as_str()
                .ok_or_else(|| invalid("delivery.retry.id is required."))?;
            let mut sessions = state.sessions.lock().map_err(lock)?;

            sessions.retry_delivery(id)?;
            json!({"id": id, "status": "pending"})
        }

        "delivery.drop" => {
            if request.params["yes"] != Value::Bool(true) {
                return Ok(IpcResponse::fail(
                    request.id,
                    -32602,
                    "Delivery drop requires confirmation.",
                ));
            }

            let mut sessions = state.sessions.lock().map_err(lock)?;

            super::delivery::apply(&mut sessions, &request.params)?
        }

        "session.get" => {
            let id = request.params["id"]
                .as_str()
                .ok_or_else(|| invalid("session.get.id is required."))?;
            let sessions = state.sessions.lock().map_err(lock)?;

            let session =
                sessions.sessions.get(id).ok_or_else(|| not_found("Session was not found."))?;

            if let Some(message) = request.params["message"].as_str() {
                let part = crate::search::around(session, message)
                    .ok_or_else(|| not_found("Message was not found."))?;

                return Ok(IpcResponse::ok(request.id, detail_around(&part, message)));
            }

            let revision = revision(session);

            if request.params["revision"].as_str() == Some(revision.as_str()) {
                json!({"id": id, "revision": revision, "unchanged": true})
            } else {
                let mut value = detail(session);

                value["revision"] = Value::String(revision);
                value
            }
        }

        "session.ensure" => {
            let id = request.params["id"]
                .as_str()
                .ok_or_else(|| invalid("session.ensure.id is required."))?;
            let model = request.params["model"].as_str().unwrap_or("unset");

            let mut sessions = state.sessions.lock().map_err(lock)?;
            sessions.ensure(id, model)?;
            json!({"id": id})
        }

        "session.reserve" => {
            let id = request.params["id"]
                .as_str()
                .ok_or_else(|| invalid("session.reserve.id is required."))?;

            let mut sessions = state.sessions.lock().map_err(lock)?;

            let owner = token()?;
            sessions.reserve(id, owner.clone())?;
            json!({"id": id, "reserved": true, "owner": owner})
        }

        "session.renew" => {
            let id = request.params["id"]
                .as_str()
                .ok_or_else(|| invalid("session.renew.id is required."))?;
            let owner = request.params["owner"]
                .as_str()
                .ok_or_else(|| invalid("session.renew.owner is required."))?;

            let mut sessions = state.sessions.lock().map_err(lock)?;
            sessions.renew_reservation(id, owner)?;
            json!({"id": id, "renewed": true})
        }

        "session.release" => {
            let id = request.params["id"]
                .as_str()
                .ok_or_else(|| invalid("session.release.id is required."))?;
            let owner = request.params["owner"]
                .as_str()
                .ok_or_else(|| invalid("session.release.owner is required."))?;

            let mut sessions = state.sessions.lock().map_err(lock)?;
            let session =
                sessions.sessions.get(id).ok_or_else(|| not_found("Session was not found."))?;

            if session.reservation_active
                || session.inflight.is_some()
                || session.status != "working"
                || session.reservation_until.is_none()
                || session.reservation_owner.as_deref() != Some(owner)
            {
                return Err(invalid("Session reservation is unavailable."));
            }

            sessions.set_status(id, "idle")?;
            json!({"id": id, "released": true})
        }

        "session.new" => {
            let id = request.params["id"]
                .as_str()
                .ok_or_else(|| invalid("session.new.id is required."))?;
            let model = request.params["model"].as_str().unwrap_or("unset");

            let mut sessions = state.sessions.lock().map_err(lock)?;
            sessions.create(id, model)?;
            json!({"id": id})
        }

        "session.append" | "session.append_reserved" => 'append: {
            let reserved = request.method == "session.append_reserved";
            let id = request.params["id"]
                .as_str()
                .ok_or_else(|| invalid("session.append.id is required."))?;
            let mut message: Message = serde_json::from_value(request.params["message"].clone())
                .map_err(|error| invalid(&format!("session.append.message is invalid: {error}")))?;

            let client =
                requester(request, state, "session.append").map_err(|error| invalid(&error))?;

            if !state.sessions.lock().map_err(lock)?.sessions.contains_key(id) {
                return Err(not_found("Session was not found."));
            }

            let root = message
                .content
                .iter()
                .any(|content| matches!(content, Content::Image { .. }))
                .then(|| attach::media(state, id, client))
                .transpose()?;

            if message.session != id
                || !matches!(&message.role, Role::User | Role::Assistant)
                || message.content.is_empty()
                || message.content.iter().any(|content| !attach::accepted(content, root.as_deref()))
            {
                return Err(invalid("session.append.message is outside the supported bounds."));
            }

            let mut sessions = state.sessions.lock().map_err(lock)?;
            let session =
                sessions.sessions.get(id).ok_or_else(|| not_found("Session was not found."))?;

            if session.inflight.is_some() || reserved != (session.status == "working") {
                return Err(invalid(krabb_core::types::SESSION_BUSY));
            }

            // Messages others added after the one the client last saw, not counting this one
            // when it is a retry, so a client back from a disconnect can say its own were
            // saved after them.
            let concurrent = request.params["after"].as_str().and_then(|after| {
                let seen = session.messages.iter().position(|kept| kept.id == after)?;
                let later = &session.messages[seen + 1..];

                Some(later.iter().filter(|kept| kept.id != message.id).count())
            });

            // The quoted message is checked even on a retry, so a reference to one this session
            // does not hold is refused either way.
            let reply = match request.params.get("reply_to").filter(|value| !value.is_null()) {
                Some(target) => {
                    let target = target
                        .as_str()
                        .ok_or_else(|| invalid("reply_to must be a message ID or last."))?;

                    let reply = krabb_core::reply::Reply::select(&session.messages, target)
                        .ok_or_else(|| {
                            not_found("The referenced message is unavailable in this session.")
                        })?;

                    Some(reply)
                }

                None => None,
            };

            if !reserved
                && let Some(saved) = session.messages.iter().find(|kept| kept.id == message.id)
            {
                // A retry repeats what was sent; anything else under the same ID is another
                // message, which is reported instead of silently replaced by the saved one.
                // Quoting rewrote a reply's saved text, so only its role can be compared.
                let retried = if reply.is_some() {
                    saved.role == message.role
                } else {
                    same(saved, &message)
                };

                if !retried {
                    return Err(conflict(krabb_core::types::MESSAGE_CONFLICT));
                }

                break 'append json!({"id": id, "saved": true, "message": saved,
                    "concurrent": concurrent});
            }

            if let Some(reply) = &reply {
                message.content = super::quote(std::mem::take(&mut message.content), reply);
            }

            let owner = if reserved {
                let owner = request.params["owner"]
                    .as_str()
                    .ok_or_else(|| invalid("session.append.owner is required."))?;

                Some(owner)
            } else {
                None
            };

            let uploads = match &root {
                Some(root) => {
                    let (content, uploads) =
                        attach::admit(std::mem::take(&mut message.content), root);

                    message.content = content;
                    uploads
                }

                None => Vec::new(),
            };

            let saved = serde_json::to_value(&message)?;

            match owner {
                Some(owner) => sessions.append_reserved(id, owner, message)?,
                None => sessions.append(id, message)?,
            }

            attach::release(&uploads);

            json!({"id": id, "saved": true, "message": saved, "concurrent": concurrent})
        }

        "session.clear" => {
            let id = request.params["id"]
                .as_str()
                .ok_or_else(|| invalid("session.clear.id is required."))?;
            let mut sessions = state.sessions.lock().map_err(lock)?;

            let session =
                sessions.sessions.get(id).ok_or_else(|| not_found("Session was not found."))?;

            if session.inflight.is_some() || session.status == "working" {
                return Err(invalid("A working session cannot be cleared."));
            }

            sessions.clear_history(id)?;
            json!({"id": id, "cleared": true})
        }

        "session.fork" => {
            let source = request.params["source"]
                .as_str()
                .ok_or_else(|| invalid("session.fork.source is required."))?;
            let target = request.params["target"]
                .as_str()
                .ok_or_else(|| invalid("session.fork.target is required."))?;

            let mut sessions = state.sessions.lock().map_err(lock)?;
            sessions.fork(source, target)?;
            json!({"id": target})
        }

        "session.rename" => {
            let source = request.params["id"]
                .as_str()
                .ok_or_else(|| invalid("session.rename.id is required."))?;

            let target = request.params["target"]
                .as_str()
                .ok_or_else(|| invalid("session.rename.target is required."))?;

            let mut sessions = state.sessions.lock().map_err(lock)?;
            sessions.rename_session(source, target)?;

            if let Err(error) = super::state::rename_worktree(&state.home, source, target) {
                if let Err(rollback) = sessions.rename_session(target, source) {
                    return Err(io::Error::other(format!(
                        "Could not rename the session worktree ({error}), and session rollback failed ({rollback})."
                    )));
                }

                return Err(error);
            }

            let mut cancels = state.cancels.lock().map_err(lock)?;

            if let Some(cancel) = cancels.remove(source) {
                cancels.insert(target.to_owned(), cancel);
            }

            json!({"id": target, "renamed_from": source})
        }

        "session.delete" => {
            let id = request.params["id"]
                .as_str()
                .ok_or_else(|| invalid("session.delete.id is required."))?;
            let mut sessions = state.sessions.lock().map_err(lock)?;

            if request.params["deep"].as_bool() == Some(true) {
                sessions.remove_deep(id)?;
            } else {
                sessions.remove(id)?;
            }

            // Git can take minutes on a stuck tree, and everything else waits for this lock.
            drop(sessions);

            let worktree = match super::state::remove_worktree(&state.home, id) {
                Ok(()) => json!({"status": "removed"}),
                Err(error) => json!({
                    "status": "pending",
                    "error": super::sentence(error.to_string()),
                }),
            };

            state.cancels.lock().map_err(lock)?.remove(id);
            json!({"id": id, "worktree": worktree})
        }

        "session.archive" | "session.unarchive" => {
            let id = request.params["id"]
                .as_str()
                .ok_or_else(|| invalid("session archive id is required."))?;

            let archived = request.method == "session.archive";

            let mut sessions = state.sessions.lock().map_err(lock)?;
            let current = sessions
                .sessions
                .get(id)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Session was not found."))?;

            let changed = current.archived != archived;

            if changed {
                sessions.archive_session(id, archived)?;
            }

            json!({"id": id, "archived": archived, "changed": changed})
        }

        "session.model" => {
            let id = request.params["id"]
                .as_str()
                .ok_or_else(|| invalid("session.model.id is required."))?;
            let model = request.params["model"]
                .as_str()
                .ok_or_else(|| invalid("session.model.model is required."))?;

            let mut sessions = state.sessions.lock().map_err(lock)?;
            sessions.set_model(id, model)?;
            json!({"id": id, "model": model, "pinned": sessions.sessions[id].pinned})
        }

        "session.workspace" => {
            let id = request.params["id"]
                .as_str()
                .ok_or_else(|| invalid("session.workspace.id is required."))?;
            let workspace = match &request.params["workspace"] {
                Value::Null => None,

                Value::String(path) if !path.trim().is_empty() && path.len() <= 4096 => {
                    let path = Path::new(path)
                        .canonicalize()
                        .map_err(|_| invalid("Workspace directory is unavailable."))?;

                    if !path.is_dir() {
                        return Err(invalid("Workspace must be a directory."));
                    }

                    Some(path.to_string_lossy().into_owned())
                }

                _ => return Err(invalid("session.workspace.workspace is invalid.")),
            };

            let mut sessions = state.sessions.lock().map_err(lock)?;
            sessions.set_workspace(id, workspace.as_deref())?;
            json!({"id": id, "workspace": workspace})
        }

        "shutdown" => {
            state.stop.signal();
            json!({"ok": true})
        }

        _ => return Ok(IpcResponse::fail(request.id, -32601, "Method not found.")),
    };

    Ok(IpcResponse::ok(request.id, result))
}

pub async fn call(
    home: impl AsRef<std::path::Path>,
    method: &str,
    params: Value,
) -> io::Result<Value> {
    let home = home.as_ref();
    let token = std::fs::read_to_string(address(home, "ipc.token"))?.trim().to_owned();
    let port = std::fs::read_to_string(address(home, "ipc.port"))?
        .trim()
        .parse::<u16>()
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;

    let stream = TcpStream::connect(("127.0.0.1", port)).await?;
    let (input, output) = stream.into_split();
    let mut input = BufReader::new(input);
    let mut output = output;
    jsonl::write(&mut output, &IpcRequest::call(1, token, method, params)).await.map_err(to_io)?;
    let response: IpcResponse =
        jsonl::read(&mut input, FRAME).await.map_err(to_io)?.ok_or_else(|| {
            io::Error::new(io::ErrorKind::UnexpectedEof, "IPC closed before response.")
        })?;

    if !valid(&response) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "IPC response was invalid."));
    }

    match (response.result, response.error) {
        (Some(value), _) => Ok(value),
        (_, Some(error)) => Err(io::Error::new(io::ErrorKind::PermissionDenied, error.message)),
        _ => Err(io::Error::new(io::ErrorKind::InvalidData, "IPC response was empty.")),
    }
}

/// The daemon's NAME file in its runtime folder, or beside the data of a home from before it.
fn address(home: &std::path::Path, name: &str) -> std::path::PathBuf {
    krabb_file::existing(crate::home::at(home, &format!("run/{name}")), home.join(name))
}

fn to_io(error: krabb_core::Error) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
}

fn plugins(home: &std::path::Path) -> Vec<Value> {
    plugin_items(home, false, &[])
}

/// Installed plugin folders; a known state replaces the binary check when STATES has one.
fn plugin_items(home: &std::path::Path, include_manifest: bool, states: &[Value]) -> Vec<Value> {
    let mut items = std::fs::read_dir(home.join("plugins"))
        .ok()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let entry = entry.ok()?;

            let file_type = entry.file_type().ok()?;

            if !file_type.is_dir() {
                return None;
            }

            let id = entry.file_name().into_string().ok()?;

            if id.is_empty() || id.len() > SUMMARY_LIMIT || !id.bytes().all(valid_plugin_byte) {
                return None;
            }

            let binary = if cfg!(windows) {
                format!("krabb-plugin-{id}.exe")
            } else {
                format!("krabb-plugin-{id}")
            };

            let present = entry.path().join("bin").join(binary).is_file();
            let health = if present { "installed" } else { "missing" };

            let item = if include_manifest {
                super::read_manifest(&entry.path()).map_or_else(
                    || {
                        json!({
                            "id": id,
                            "status": "installed",
                            "health": health,
                        })
                    },
                    |manifest| {
                        let item = super::plugin_summary(&manifest, health);

                        super::status::listed(item, states, present)
                    },
                )
            } else {
                json!({
                    "id": id,
                    "status": "installed",
                    "health": health,
                })
            };

            Some(item)
        })
        .take(256)
        .collect::<Vec<_>>();

    items.sort_by(|left, right| left["id"].as_str().cmp(&right["id"].as_str()));
    items
}

fn valid_plugin_byte(byte: u8) -> bool {
    byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'
}

fn valid(response: &IpcResponse) -> bool {
    response.id == 1 && response.valid()
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn not_found(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, message)
}

fn conflict(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::AlreadyExists, message)
}

/// Whether SAVED is the message a client sends again: the same role and text. Attachments are
/// left out, since saving rewrites them to the copies it keeps.
fn same(saved: &Message, message: &Message) -> bool {
    saved.role == message.role && texts(saved) == texts(message)
}

fn texts(message: &Message) -> Vec<&str> {
    message
        .content
        .iter()
        .filter_map(|content| match content {
            Content::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn lock<T>(_: std::sync::PoisonError<T>) -> io::Error {
    io::Error::other(crate::state::POISONED)
}

#[cfg(test)]
// Some fixtures here serve only Unix tests.
#[cfg_attr(not(unix), allow(unused_imports, dead_code))]
mod tests;

#[cfg(test)]
#[path = "tests/replies.rs"]
mod replies;
