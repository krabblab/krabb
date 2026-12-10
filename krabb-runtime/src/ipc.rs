mod attach;
mod queue;
mod remote;
mod requests;
mod tasks;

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

const FRAME: usize = jsonl::MAX;
const WRITE_LIMIT: Duration = Duration::from_secs(10);
/// Connections kept beyond the work slots so task controls stay reachable while work is busy.
const CONTROL_CONNECTIONS: usize = 16;
const SUMMARY_LIMIT: usize = 1024;
const DETAIL_LIMIT: usize = 16 * 1024;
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
    let authorized =
        bool::from(subtle::ConstantTimeEq::ct_eq(request.token.as_bytes(), state.token.as_bytes()));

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
        return IpcResponse::fail(
            request.id,
            -32601,
            "The selected model plugin has no model-list command.",
        );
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
            (None, Some(value)) => IpcResponse::ok(request.id, value),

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

async fn session_answer(
    request: &IpcRequest,
    state: &State,
    output: &mut tokio::net::tcp::OwnedWriteHalf,
) -> io::Result<()> {
    let Some(id) = request.params["id"].as_str() else {
        return write_frame(
            output,
            IpcResponse::fail(request.id, -32602, "session.answer.id is required."),
        )
        .await;
    };

    let client_id = match requester(request, state, "session.answer") {
        Ok(client) => client,

        Err(message) => {
            return write_frame(output, IpcResponse::fail(request.id, -32602, message)).await;
        }
    };

    let source = super::sharing::Principal::Client(client_id.into());

    let live = match state.client(client_id) {
        Ok(live) => live,

        Err(error) => {
            let message = super::diagnostic(super::sentence(error.to_string()));
            return write_frame(output, IpcResponse::fail(request.id, -32000, message)).await;
        }
    };

    let Some(plugin_id) = request.params["plugin"].as_str() else {
        return write_frame(
            output,
            IpcResponse::fail(request.id, -32602, "session.answer.plugin is required."),
        )
        .await;
    };

    match requests::replay(request, state, id, client_id, plugin_id) {
        Ok(Some(saved)) => return write_frame(output, IpcResponse::ok(request.id, saved)).await,

        Ok(None) => {}

        Err(error) => {
            return write_frame(output, IpcResponse::fail(request.id, -32602, error.to_string()))
                .await;
        }
    }

    let Some(provider) = state.plugins.get(plugin_id).await else {
        return write_frame(output, IpcResponse::fail(request.id, -32004, MODEL_NOT_RUNNING)).await;
    };

    if !provider.supports(Capability::Model) {
        return write_frame(
            output,
            IpcResponse::fail(
                request.id,
                -32602,
                "The selected plugin is not an intelligence provider.",
            ),
        )
        .await;
    }

    let snapshot = (|| {
        let mut sessions =
            state.sessions.lock().map_err(|error| (-32000, lock(error).to_string()))?;

        let session =
            sessions.sessions.get_mut(id).ok_or((-32004, "Session was not found.".to_owned()))?;

        if !session.has_live_tui_reservation() || session.reservation_active {
            return Err((-32000, "Session is not reserved for a turn.".to_owned()));
        }

        if !session.conversation().next_back().is_some_and(|message| {
            message.role == Role::User
                && message.sender.as_deref() == Some(client_id)
                && request
                    .params
                    .get("request")
                    .is_none_or(|identity| identity.as_str() == Some(message.id.as_str()))
        }) {
            return Err((-32602, "The client turn has no saved user message.".to_owned()));
        }

        let owner = session
            .reservation_owner
            .clone()
            .ok_or((-32000, "Session reservation owner is unavailable.".to_owned()))?;

        session.reservation_active = true;

        Ok((session.model.clone(), session.workspace.clone(), owner))
    })();

    let (model, workspace, owner) = match snapshot {
        Ok(snapshot) => snapshot,

        Err((code, message)) => {
            return write_frame(output, IpcResponse::fail(request.id, code, message)).await;
        }
    };

    let reservation = Reservation {
        sessions: &state.sessions,
        id,
        owner,
        wake: &state.plugins.tasks.wake,
        release: true,
    };

    let policy = state.config.clients.get(client_id).cloned().unwrap_or_default();

    let prepared = (|| -> io::Result<_> {
        let workspace = attach::workspace(state, id, policy.worktree, workspace)?;

        let mut sessions = state.sessions.lock().map_err(lock)?;
        sessions.client(id, client_id)?;
        sessions.storage(id, workspace.as_deref(), policy.worktree)?;

        Ok((workspace, model_context(&sessions.sessions[id])))
    })();

    let (workspace, messages) = match prepared {
        Ok(prepared) => prepared,

        Err(error) => {
            let message = super::diagnostic(super::sentence(error.to_string()));
            return write_frame(output, IpcResponse::fail(request.id, -32000, message)).await;
        }
    };

    let (notices, mut receiver) = tokio::sync::mpsc::channel(32);

    let deadline = tokio::time::Instant::now() + state.config.inference.envelope();

    if request.params[krabb_core::execution::ENVELOPE] == true {
        let budget = krabb_core::execution::Envelope {
            total_millis: state.config.inference.envelope().as_millis() as u64,
        };

        if let Err(error) = budget.validate() {
            let message = super::diagnostic(super::sentence(error.to_string()));

            return write_frame(output, IpcResponse::fail(request.id, -32000, message)).await;
        }

        write_frame(
            output,
            IpcResponse::ok(
                request.id,
                json!({
                    "event": krabb_core::execution::ENVELOPE,
                    "budget": budget,
                }),
            ),
        )
        .await?;
    }

    let mut messages = super::turn_messages(id, &state.home, messages);

    let reach = {
        let store = state.sessions.lock().map_err(lock)?;

        super::access::turn(&state.config, source.clone(), client_id, store.sessions.get(id))
            .reach()
    };

    if !policy.worktree {
        super::context::append(
            &mut messages,
            &*state.sessions.lock().map_err(lock)?,
            id,
            &super::sharing::sources(&state.config, &source, super::sharing::Data::Context, reach),
            reach,
            &state.config,
        );
    }

    let mut call_id = request.id;
    let memory_scope = super::origin::scope(&source, id, id, None);

    super::append_conversation_memory(
        &state.plugins,
        &mut messages,
        &memory_scope,
        &source,
        reach,
        if policy.worktree { workspace.as_deref() } else { None },
        &mut call_id,
    )
    .await;

    let cancel = super::cancellation(&state.cancels, id);

    let media_root = match &workspace {
        Some(workspace) => match super::worktree::media(workspace, client_id) {
            Ok(root) => root,

            Err(error) => {
                let message = super::diagnostic(super::sentence(error.to_string()));
                return write_frame(output, IpcResponse::fail(request.id, -32000, message)).await;
            }
        },

        None => super::media_root_at(&state.home),
    };

    // From here the turn may run tools, so a crash must never put its message back in the queue.
    if let Err(error) =
        state.sessions.lock().map_err(lock).and_then(|mut store| store.begin_turn(id))
    {
        let message = super::diagnostic(super::sentence(error.to_string()));
        return write_frame(output, IpcResponse::fail(request.id, -32000, message)).await;
    }

    let mut failed_tool = None;

    let answer = super::answer(
        &provider,
        &state.plugins,
        &model,
        messages,
        id,
        client_id,
        id,
        None,
        &state.sessions,
        workspace.as_deref().or(Some(state.root.as_path())),
        &media_root,
        live.tools.load(Ordering::Acquire),
        !policy.worktree,
        !policy.worktree && live.shell.load(Ordering::Acquire),
        super::sharing::approval(&state.config, &source, state.config.approval_mode()),
        Arc::clone(&state.pending),
        &cancel,
        &state.stop,
        deadline,
        &mut call_id,
        &mut failed_tool,
        None,
        notices,
        None,
        None,
        None,
    );

    // A stalled or disconnected client stops receiving frames, since a failed write may have
    // left one partial, but its turn still finishes and saves the answer, as a chat's would;
    // only an explicit cancellation stops it.
    let mut stalled = false;

    let result = async {
        tokio::pin!(answer);
        let result = loop {
            tokio::select! {
                result = &mut answer => break result,

                notice = receiver.recv() => {
                    let Some(notice) = notice else { continue };

                    if stalled {
                        continue;
                    }

                    if let Err(error) = write_stream_notice(output, request.id, notice).await {
                        detached(id, &error);
                        stalled = true;
                    }
                }
            }
        };

        while let Some(notice) = receiver.recv().await {
            if stalled {
                continue;
            }

            if let Err(error) = write_stream_notice(output, request.id, notice).await {
                detached(id, &error);
                stalled = true;
            }
        }

        Ok::<_, io::Error>(result)
    }
    .await;

    let persist_result = if let Ok(Ok(reply)) = &result {
        persist_client_answer(
            state,
            id,
            client_id,
            request.id,
            &reply.text,
            reply.foreground.as_ref().map(|foreground| foreground.run.id.as_str()),
        )
    } else {
        Ok(())
    };

    let status_result = match state.sessions.lock() {
        Ok(mut sessions) => {
            let _ = sessions.set_status(id, "idle");
            Ok(())
        }

        Err(error) => Err(lock(error).to_string()),
    };

    let _ = super::acknowledge(&state.cancels, id);
    let result = result?;

    drop(reservation);

    if stalled {
        if let Err(error) = &persist_result {
            warn!(session = id, error = %super::diagnostic(super::sentence(error.to_string())),
                "A stalled client's answer could not be saved.");
        }

        return Ok(());
    }

    if let Err(error) = persist_result {
        drop(result);
        return write_frame(output, IpcResponse::fail(request.id, -32000, error.to_string())).await;
    }

    if let Err(message) = status_result {
        drop(result);
        return write_frame(output, IpcResponse::fail(request.id, -32000, message)).await;
    }

    let restart = matches!(&result, Ok(reply) if reply.restart);

    let response = match result {
        Ok(reply) => IpcResponse::ok(request.id, json!({"done": true, "text": reply.text})),

        Err(error) if error.is::<super::tasks::Failure>() => {
            let failure = error.downcast_ref::<super::tasks::Failure>().unwrap();
            let published = state
                .sessions
                .lock()
                .map_err(lock)
                .and_then(|mut sessions| sessions.publish_task_notice(&failure.id));

            match published {
                Ok(()) => IpcResponse::ok(
                    request.id,
                    json!({"done":true, "text":"",
                    "task":{"id":failure.id, "state":failure.state}}),
                ),

                Err(error) => IpcResponse::fail(
                    request.id,
                    -32000,
                    super::diagnostic(super::sentence(error.to_string())),
                ),
            }
        }

        Err(error) => {
            warn!(error = %super::diagnostic(super::sentence(error.to_string())),
                "Model turn failed.");

            IpcResponse::fail(request.id, -32000, super::failure::reply(error.as_ref(), false))
        }
    };

    let written = write_frame(output, response).await;

    if restart && written.is_ok() {
        super::settings::restart();
    }

    written
}

fn detached(session: &str, error: &io::Error) {
    if !is_client_disconnect(error.kind()) && error.kind() != io::ErrorKind::TimedOut {
        warn!(session, error = %super::diagnostic(super::sentence(error.to_string())),
            "A client stopped receiving its turn, which continues.");
    }
}

async fn session_compact(
    request: &IpcRequest,
    state: &State,
    output: &mut tokio::net::tcp::OwnedWriteHalf,
) -> io::Result<()> {
    let Some(id) = request.params["id"].as_str() else {
        return write_frame(
            output,
            IpcResponse::fail(request.id, -32602, "session.compact.id is required."),
        )
        .await;
    };

    let Some(plugin_id) = request.params["plugin"].as_str() else {
        return write_frame(
            output,
            IpcResponse::fail(request.id, -32602, "session.compact.plugin is required."),
        )
        .await;
    };

    let Some(owner) = request.params["owner"].as_str() else {
        return write_frame(
            output,
            IpcResponse::fail(request.id, -32602, "session.compact.owner is required."),
        )
        .await;
    };

    let Some(provider) = state.plugins.get(plugin_id).await else {
        return write_frame(output, IpcResponse::fail(request.id, -32004, MODEL_NOT_RUNNING)).await;
    };

    if !provider.supports(Capability::Model) {
        return write_frame(
            output,
            IpcResponse::fail(
                request.id,
                -32602,
                "The selected plugin is not an intelligence provider.",
            ),
        )
        .await;
    }

    let _reservation = match Reservation::acquire(state, id, owner) {
        Ok(reservation) => reservation,

        Err(error) => {
            return write_frame(output, IpcResponse::fail(request.id, -32000, error.to_string()))
                .await;
        }
    };

    let deadline = tokio::time::Instant::now() + super::TURN_LIMIT;

    let response = match compact_reserved(state, id, owner, &provider, request.id, false, deadline)
        .await
    {
        Ok(CompactOutcome::Compacted(result)) => IpcResponse::ok(
            request.id,
            json!({
                "compacted": true,
                "removed": result.removed,
                "retained": result.messages.len(),
            }),
        ),

        Ok(CompactOutcome::AlreadyCompacted) => {
            IpcResponse::ok(request.id, json!({"compacted": false, "reason": "already_compacted"}))
        }

        Ok(CompactOutcome::InsufficientHistory) => IpcResponse::ok(
            request.id,
            json!({"compacted": false, "reason": "insufficient_history"}),
        ),
        Err(error) => IpcResponse::fail(request.id, -32000, super::sentence(error.to_string())),
    };

    let _ = super::acknowledge(&state.cancels, id);

    write_frame(output, response).await
}

struct CompactResult {
    messages: Vec<Message>,
    removed: usize,
}

enum CompactOutcome {
    Compacted(CompactResult),
    AlreadyCompacted,
    InsufficientHistory,
}

async fn compact_reserved(
    state: &State,
    id: &str,
    owner: &str,
    provider: &super::Live,
    request_id: u64,
    automatic: bool,
    deadline: tokio::time::Instant,
) -> io::Result<CompactOutcome> {
    let (model, transcript, messages, workspace, compacted_through) = {
        let sessions = state.sessions.lock().map_err(lock)?;
        let session = sessions
            .sessions
            .get(id)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Session was not found."))?;

        if session.inflight.is_some()
            || session.status != "working"
            || session.reservation_owner.as_deref() != Some(owner)
        {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "Session reservation is unavailable.",
            ));
        }

        (
            session.model.clone(),
            session.messages.clone(),
            model_context(session),
            session.workspace.clone(),
            session.compacted_through.clone(),
        )
    };

    if compacted_through.as_deref() == transcript.last().map(|message| message.id.as_str())
        && compacted_through.is_some()
    {
        return Ok(CompactOutcome::AlreadyCompacted);
    }

    if last_interaction_was_compaction(&transcript) {
        return Ok(CompactOutcome::AlreadyCompacted);
    }

    let history_bytes = messages
        .iter()
        .flat_map(|message| &message.content)
        .map(|content| content.render().len())
        .sum::<usize>();

    if automatic && history_bytes < AUTO_COMPACT_HISTORY_BYTES {
        return Ok(CompactOutcome::InsufficientHistory);
    }

    let Some(boundary) = compaction_boundary(&messages) else {
        return Ok(CompactOutcome::InsufficientHistory);
    };

    let older = &messages[..boundary];
    let recent = &messages[boundary..];

    let cleanup = super::process::Cleanup::default();
    let cancel = super::cancellation(&state.cancels, id);

    let summary = tokio::select! {
        _ = cancel.cancelled() => Err(io::Error::other("Compaction was cancelled.")),
        _ = state.stop.notified() => Err(io::Error::other("Compaction was interrupted.")),

        result = tokio::time::timeout_at(
            deadline,
            summarize(
                provider,
                &model,
                workspace.as_deref(),
                older,
                request_id,
                &cleanup,
                state.config.inference.task_millis(),
                (&state.plugins.inference, state.config.inference.day_tokens),
            ),
        ) => result
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "Compaction timed out."))
            .and_then(|result| result),
    };

    cleanup.finish().await.map_err(io::Error::other)?;

    let summary = summary?;

    let compacted = summarized(format!("tui-compact-{request_id}"), id, &summary, recent);

    let mut sessions = state.sessions.lock().map_err(lock)?;

    sessions.set_compacted_context_reserved(id, owner, compacted.clone())?;

    Ok(CompactOutcome::Compacted(CompactResult { messages: compacted, removed: older.len() }))
}

/// The model context after compaction: one summary message followed by the recent turns.
pub(crate) fn summarized(
    message: String,
    session: &str,
    summary: &str,
    recent: &[Message],
) -> Vec<Message> {
    let mut compacted = Vec::with_capacity(recent.len() + 1);

    compacted.push(Message {
        id: message,
        session: session.to_owned(),
        role: Role::Assistant,
        sender: Some(super::compaction::SUMMARY.into()),
        content: vec![Content::Text { text: format!("Earlier conversation summary:\n{summary}") }],
    });

    compacted.extend_from_slice(recent);
    compacted
}

fn model_context(session: &crate::state::Session) -> Vec<Message> {
    session.context()
}

fn last_interaction_was_compaction(messages: &[Message]) -> bool {
    let Some(last) = messages.last() else {
        return false;
    };

    last.role == Role::Assistant
        && last.content.iter().any(|content| {
            matches!(content, Content::Text { text } if text.starts_with("Compacted ") || text.starts_with("This conversation was just compacted;"))
        })
}

pub(crate) fn compaction_boundary(messages: &[Message]) -> Option<usize> {
    let users = messages
        .iter()
        .enumerate()
        .filter(|(_, message)| message.role == Role::User)
        .map(|(index, _)| index)
        .collect::<Vec<_>>();

    (users.len() > COMPACT_RETAIN_TURNS).then(|| users[users.len() - COMPACT_RETAIN_TURNS])
}

/// How long one host request to a provider may take: the turn limit, or CEILING when shorter.
fn request_limit(ceiling: Option<u64>) -> Duration {
    ceiling.map_or(super::TURN_LIMIT, |millis| super::TURN_LIMIT.min(Duration::from_millis(millis)))
}

/// Summarizes MESSAGES for compaction, without streaming or tools.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn summarize(
    provider: &super::Live,
    model: &str,
    workspace: Option<&str>,
    messages: &[Message],
    request_id: u64,
    cleanup: &super::process::Cleanup,
    ceiling: Option<u64>,
    tokens: (&super::inference::History, Option<u64>),
) -> io::Result<String> {
    let limit = request_limit(ceiling);
    let (account, cap) = tokens;
    let estimate = krabb_core::context::estimate(messages, &[]);
    let reserved = account.reserve(cap, estimate).map_err(io::Error::other)?;

    let summary = cleanup
        .compact(
            Arc::clone(&provider.process),
            &provider.turns,
            &ModelRequest {
                generation: None,
                model: model.to_owned(),
                workspace: workspace.map(str::to_owned),
                messages: messages.to_vec(),
                stream: false,
                tools: Vec::new(),
            },
            request_id,
            tokio::time::Instant::now() + limit,
        )
        .await
        .map_err(io::Error::other)?;

    account.settle(&reserved, estimate.saturating_add(krabb_core::context::text_tokens(&summary)));

    Ok(summary)
}

/// Asks PROVIDER for one reply to MESSAGES without tools, for host requests such as hatching
/// that need the model's own answer rather than a summary of it.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn generate(
    provider: &super::Live,
    model: &str,
    messages: &[Message],
    request_id: u64,
    cleanup: &super::process::Cleanup,
    ceiling: Option<u64>,
    queue: Duration,
    calls: usize,
) -> io::Result<String> {
    let deadline = tokio::time::Instant::now() + request_limit(ceiling);

    // A busy provider is waited for only as long as a chat turn would wait, so a caller that
    // already holds it, such as a turn asking through a tool, fails fast instead of hanging.
    let queued = deadline.min(tokio::time::Instant::now() + queue);

    let request = if provider.supports(Capability::Context) {
        super::answer::context_request(request_id, model, messages, &[], None)
    } else {
        super::answer::model_request(
            request_id,
            model,
            messages,
            &[],
            None,
            provider.hello.protocol,
        )
    }
    .map_err(io::Error::other)?;

    let admission = cleanup
        .admit(
            Arc::clone(&provider.process),
            &provider.turns,
            super::turns::Class::Interactive,
            model,
            request_id,
            queued,
            deadline,
            calls,
        )
        .await
        .map_err(io::Error::other)?;

    // Hatching needs no web search, which compaction would otherwise turn on.
    let mut request = request;

    if admission.profile.search {
        super::inference::forbid_search(&mut request, &admission.profile)
            .map_err(|error| io::Error::other(error.to_string()))?;
    }

    // The request offers no tools and no session to act on, so the host refuses whatever the
    // plugin asks of it.
    let response = cleanup
        .call_admitted(
            admission,
            request,
            deadline,
            |_| async { Ok(()) },
            |request| async move {
                Ok(krabb_core::types::Response::fail(
                    request.id().unwrap_or_default(),
                    -32601,
                    "This request accepts no host requests.",
                ))
            },
            None,
        )
        .await
        .map_err(io::Error::other)?;

    let value = response.result.ok_or_else(|| {
        let message =
            response.error.map_or_else(|| "Empty model response.".into(), |error| error.message);

        io::Error::other(message)
    })?;

    let reply = serde_json::from_value::<krabb_core::types::ModelReply>(value)?;

    Ok(reply.text)
}

async fn session_command(
    request: &IpcRequest,
    state: &State,
    output: &mut tokio::net::tcp::OwnedWriteHalf,
) -> io::Result<()> {
    let Some(id) = request.params["id"].as_str() else {
        return write_frame(
            output,
            IpcResponse::fail(request.id, -32602, "session.command.id is required."),
        )
        .await;
    };

    let Some(owner) = request.params["owner"].as_str() else {
        return write_frame(
            output,
            IpcResponse::fail(request.id, -32602, "session.command.owner is required."),
        )
        .await;
    };

    let client_id = match requester(request, state, "session.command") {
        Ok(client) => client,

        Err(message) => {
            return write_frame(output, IpcResponse::fail(request.id, -32602, message)).await;
        }
    };

    let _reservation = match Reservation::acquire(state, id, owner) {
        Ok(reservation) => reservation,

        Err(error) => {
            return write_frame(output, IpcResponse::fail(request.id, -32000, error.to_string()))
                .await;
        }
    };

    let (command, workspace) = {
        let snapshot = (|| {
            let sessions =
                state.sessions.lock().map_err(|error| (-32000, lock(error).to_string()))?;

            let session =
                sessions.sessions.get(id).ok_or((-32004, "Session was not found.".to_owned()))?;

            let Some(message) = session.conversation().next_back().filter(|message| {
                message.role == Role::User && message.sender.as_deref() == Some(client_id)
            }) else {
                return Err((-32602, "The terminal command was not saved.".to_owned()));
            };

            let command = message
                .content
                .iter()
                .find_map(|content| match content {
                    Content::Text { text } => text.strip_prefix('!').map(str::to_owned),
                    _ => None,
                })
                .ok_or((
                    -32602,
                    "session.command requires a message beginning with !.".to_owned(),
                ))?;

            Ok((command, session.workspace.clone()))
        })();

        match snapshot {
            Ok(snapshot) => snapshot,

            Err((code, message)) => {
                return write_frame(output, IpcResponse::fail(request.id, code, message)).await;
            }
        }
    };

    let workspace = workspace.as_deref().map(Path::new).unwrap_or(state.root.as_path());

    let grant = state.sessions.lock().ok().map(|store| {
        let source = super::sharing::Principal::Client(client_id.into());

        super::access::turn(&state.config, source, client_id, store.sessions.get(id))
    });

    let Some(grant) = grant else {
        return write_frame(output, IpcResponse::fail(request.id, -32000, super::state::POISONED))
            .await;
    };

    let shell = state.client(client_id).is_ok_and(|client| client.shell.load(Ordering::Acquire));

    let folder = match shell.then(|| super::access::files::folder(&grant, id, Some(workspace))) {
        Some(Ok(folder)) => folder,
        None => None,

        Some(Err(error)) => {
            let message = super::sentence(error.to_string());

            return write_frame(output, IpcResponse::fail(request.id, -32000, message)).await;
        }
    };

    let workspace = folder.as_deref().unwrap_or(workspace);
    let cancel = super::cancellation(&state.cancels, id);

    let result = async {
        let shell = state.client(client_id)?.shell.load(Ordering::Acquire);

        let contained =
            matches!(super::permissions::Place::current(), super::permissions::Place::Container(_));

        let text = if shell && contained {
            let caller = (client_id, id, grant);

            contained_command(state, caller, request.id, &command, workspace, &cancel)
                .await
                .unwrap_or_else(|error| {
                    format!("Command failed: {}", super::sentence(error.to_string()))
                })
        } else if shell {
            let (notices, mut receiver) = tokio::sync::mpsc::channel(8);
            let confinement = terminal_confinement(state, &grant, workspace)?;
            let command_task = run_terminal_command(
                &command,
                workspace,
                confinement.as_ref(),
                notices,
                Arc::clone(&cancel),
                tokio::time::Instant::now() + super::TURN_LIMIT,
            );

            tokio::pin!(command_task);
            let text = loop {
                tokio::select! {
                    result = &mut command_task => {
                        break result.unwrap_or_else(|error| {
                            format!("Command failed: {}", super::sentence(error.to_string()))
                        });
                    }

                    notice = receiver.recv() => {
                        let Some(notice) = notice else { continue };

                        if let Err(error) = write_stream_notice(output, request.id, notice).await {
                            receiver.close();
                            cancel.request();
                            let _ = command_task.await;

                            return Err(error);
                        }
                    }
                }
            };

            while let Some(notice) = receiver.recv().await {
                write_stream_notice(output, request.id, notice).await?;
            }

            text
        } else {
            format!(
                "Shell access is disabled in the running daemon. Enable `clients.{client_id}.shell` \
                 in {}.",
                crate::home::at(&state.home, "config.toml").display()
            )
        };

        let assistant = Message {
            id: format!("{client_id}-system-command-{}-{}", super::now(), request.id),
            session: id.into(),
            role: Role::Assistant,
            sender: None,
            content: vec![Content::Text { text: super::clip(text.clone(), DETAIL_LIMIT) }],
        };

        if let Err(error) = state
            .sessions
            .lock()
            .map_err(lock)
            .and_then(|mut sessions| sessions.append(id, assistant))
        {
            return write_frame(output, IpcResponse::fail(request.id, -32000, error.to_string()))
                .await;
        }

        write_frame(output, IpcResponse::ok(request.id, json!({"done": true, "text": text}))).await
    }
    .await;

    if result.is_err()
        && let Ok(mut sessions) = state.sessions.lock()
    {
        let _ = sessions.set_status(id, "idle");
    }

    let _ = super::acknowledge(&state.cancels, id);

    result
}

async fn run_terminal_command(
    command: &str,
    workspace: &Path,
    confinement: Option<&krabb_process::Confinement>,
    notices: tokio::sync::mpsc::Sender<super::StreamNotice>,
    cancel: Arc<super::Cancellation>,
    deadline: tokio::time::Instant,
) -> io::Result<String> {
    let mut process = terminal_shell(command, confinement)?;

    strip_secrets(&mut process, std::env::vars_os().map(|(name, _)| name));

    #[cfg(windows)]
    let process_job = krabb_process::TerminalJob::new()?;

    #[cfg(windows)]
    process.creation_flags(krabb_process::CREATE_SUSPENDED);

    process
        .current_dir(workspace)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);

    #[cfg(unix)]
    process.stdin(std::process::Stdio::piped());

    #[cfg(target_os = "linux")]
    let _ = krabb_process::restrict_process_group(process.as_std_mut());

    let mut child = process.spawn()?;
    let process_id = child.id();

    #[cfg(unix)]
    let _containment = process_id.map(TerminalContainment::new);

    #[cfg(unix)]
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(b"\n").await?;
    }

    #[cfg(windows)]
    {
        let Some(process_id) = process_id else {
            let _ = child.kill().await;
            let _ = child.wait().await;

            return Err(io::Error::other("The shell process ID is unavailable."));
        };

        if let Err(error) = process_job.assign_and_resume(process_id) {
            process_job.terminate();
            let _ = child.kill().await;
            let _ = child.wait().await;

            return Err(error);
        }
    }

    let stdout =
        child.stdout.take().ok_or_else(|| io::Error::other("Shell stdout was not captured."))?;

    let stderr =
        child.stderr.take().ok_or_else(|| io::Error::other("Shell stderr was not captured."))?;

    let text = Arc::new(Mutex::new(String::new()));

    let mut stdout_task =
        tokio::spawn(stream_terminal_output(stdout, notices.clone(), Arc::clone(&text)));

    let mut stderr_task = tokio::spawn(stream_terminal_output(stderr, notices, Arc::clone(&text)));

    let completion = {
        let completion = async {
            let status = child.wait().await?;

            (&mut stdout_task).await.map_err(|error| io::Error::other(error.to_string()))??;
            (&mut stderr_task).await.map_err(|error| io::Error::other(error.to_string()))??;

            Ok::<_, io::Error>(status)
        };

        tokio::pin!(completion);

        tokio::select! {
            result = tokio::time::timeout_at(deadline, &mut completion) => Some(result),
            _ = cancel.cancelled() => None,
        }
    };

    let status = match completion {
        Some(Ok(status)) => status?,

        Some(Err(_)) => {
            terminate_terminal_process(
                process_id,
                &mut child,
                #[cfg(windows)]
                &process_job,
            )
            .await;
            stop_terminal_readers(&mut stdout_task, &mut stderr_task).await;

            return Err(io::Error::new(io::ErrorKind::TimedOut, "Shell command timed out."));
        }

        None => {
            terminate_terminal_process(
                process_id,
                &mut child,
                #[cfg(windows)]
                &process_job,
            )
            .await;
            stop_terminal_readers(&mut stdout_task, &mut stderr_task).await;

            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Shell command was interrupted.",
            ));
        }
    };

    let mut text = text.lock().map_err(lock)?.clone();

    if !status.success() {
        let status = status.code().map_or_else(|| "terminated".to_owned(), |code| code.to_string());

        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }

        text.push_str(&format!("Process exited with status {status}."));
    }

    if text.len() >= SHELL_OUTPUT_LIMIT {
        text.push_str("\n[output truncated at 16 KiB]");
    }

    Ok(text)
}

#[cfg(unix)]
struct TerminalContainment {
    process_id: u32,
}

#[cfg(unix)]
impl TerminalContainment {
    fn new(process_id: u32) -> Self {
        Self { process_id }
    }
}

#[cfg(unix)]
impl Drop for TerminalContainment {
    fn drop(&mut self) {
        if let Some(process_id) = rustix::process::Pid::from_raw(self.process_id as i32) {
            let _ = rustix::process::kill_process_group(process_id, rustix::process::Signal::KILL);
        }
    }
}

fn strip_secrets(
    process: &mut tokio::process::Command,
    names: impl IntoIterator<Item = std::ffi::OsString>,
) {
    for name in names {
        if name.to_str().is_some_and(secret_variable) {
            process.env_remove(name);
        }
    }
}

fn secret_variable(name: &str) -> bool {
    let name = name.to_ascii_uppercase();

    let suffix = ["_TOKEN", "_KEY", "_SECRET"].iter().any(|suffix| name.ends_with(suffix));

    super::service::SERVICE_SECRETS.contains(&name.as_str())
        || name == "KRABB_CREDENTIALS_KEY"
        || (name.starts_with("KRABB_") && suffix)
}

async fn terminate_terminal_process(
    process_id: Option<u32>,
    child: &mut tokio::process::Child,
    #[cfg(windows)] process_job: &krabb_process::TerminalJob,
) {
    #[cfg(unix)]
    if let Some(process_id) = process_id {
        let process_id = rustix::process::Pid::from_raw(process_id as i32);

        if let Some(process_id) = process_id {
            let _ = rustix::process::kill_process_group(process_id, rustix::process::Signal::KILL);
        }
    }

    #[cfg(windows)]
    process_job.terminate();

    #[cfg(not(unix))]
    let _ = process_id;

    let _ = child.kill().await;
    let _ = child.wait().await;
}

async fn stop_terminal_readers(
    stdout_task: &mut tokio::task::JoinHandle<io::Result<()>>,
    stderr_task: &mut tokio::task::JoinHandle<io::Result<()>>,
) {
    stdout_task.abort();
    stderr_task.abort();

    let _ = stdout_task.await;
    let _ = stderr_task.await;
}

#[cfg(any(windows, test))]
fn windows_terminal_shell(
    command: &str,
    confinement: Option<&krabb_process::Confinement>,
) -> tokio::process::Command {
    let mut process = match confinement {
        Some(confinement) => tokio::process::Command::from(confinement.command("cmd.exe")),
        None => tokio::process::Command::new("cmd.exe"),
    };

    // cmd never undoes the quoting Rust adds around an argument, so the script goes as written.
    #[cfg(windows)]
    process.raw_arg(krabb_process::cmd_arguments(command));

    #[cfg(not(windows))]
    process.args(["/C", command]);

    process.env("NoDefaultCurrentDirectoryInExePath", "1");
    process
}

#[cfg(test)]
mod windows_terminal_environment {
    #[test]
    fn typed_cmd_never_runs_programs_from_the_current_directory() {
        let process = super::windows_terminal_shell("findstr x", None);

        let found = process.as_std().get_envs().any(|(name, value)| {
            name == "NoDefaultCurrentDirectoryInExePath" && value == Some("1".as_ref())
        });

        assert!(found);
        assert_eq!(process.as_std().get_program(), "cmd.exe");
    }
}

/// Runs a typed command through the tools plugin's `shell_run`, so it runs in the same container
/// as the model's commands. Its output arrives once the command ends, and a cancelled call
/// restarts the plugin, which removes the container.
async fn contained_command(
    state: &State,
    (client, id, grant): (&str, &str, super::access::Grant),
    call: u64,
    command: &str,
    workspace: &Path,
    cancel: &super::Cancellation,
) -> io::Result<String> {
    let source = super::sharing::Principal::Client(client.into());

    let registry = super::ToolRegistry {
        owners: BTreeMap::from([("shell_run".to_owned(), "tools".to_owned())]),
        source: Some(source.clone()),
        grant: Some(grant),
        ..super::ToolRegistry::default()
    };

    let scope = super::origin::scope(&source, id, id, None);
    let turn = format!("{id}:command");
    let mut failed = None;

    let run = super::tool_with_registry(
        &state.plugins,
        &registry,
        call,
        "shell_run",
        json!({"command": command}),
        true,
        Some(workspace),
        &scope,
        id,
        &turn,
        &mut failed,
    );

    let result = tokio::select! {
        result = run => Some(result),
        _ = cancel.cancelled() => None,
    };

    registry.cleanup.finish().await.map_err(|error| io::Error::other(error.to_string()))?;

    let Some(result) = result else {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "Shell command was interrupted."));
    };

    let result = result.map_err(|error| io::Error::other(error.to_string()))?;
    let value = serde_json::from_str::<Value>(&super::tool_result_text(&result))
        .map_err(|error| io::Error::other(error.to_string()))?;

    Ok(contained_text(&value))
}

/// A `shell_run` result as a typed command shows it: the output, then the status when it failed.
fn contained_text(value: &Value) -> String {
    let mut text = [&value["stdout"], &value["stderr"]]
        .into_iter()
        .filter_map(Value::as_str)
        .collect::<String>();

    if value["status"] != 0 {
        let status =
            value["status"].as_i64().map_or_else(|| "terminated".into(), |code| code.to_string());

        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }

        text.push_str(&format!("Process exited with status {status}."));
    }

    if value["truncated"] == true {
        text.push_str("\n[output truncated]");
    }

    text
}

/// The sandbox a typed command under GRANT runs in: the same folders a `shell_run` call from
/// that client reaches, or none when the machine has no sandbox or the role runs unconfined.
fn terminal_confinement(
    state: &State,
    grant: &super::access::Grant,
    workspace: &Path,
) -> io::Result<Option<krabb_process::Confinement>> {
    let level = super::access::files::reach(grant);

    let home = super::access::files::user_home();

    match krabb_process::roots(level, workspace, home.as_deref()) {
        Some(roots) if krabb_process::supports(&roots) => {
            let hidden = super::access::files::hidden(&state.home);

            #[cfg(windows)]
            krabb_process::sandbox_key(&super::access::files::sandbox_key(&state.home)?);

            krabb_process::Confinement::new(&roots, &hidden).map(Some)
        }

        _ => Ok(None),
    }
}

#[cfg(windows)]
fn terminal_shell(
    command: &str,
    confinement: Option<&krabb_process::Confinement>,
) -> io::Result<tokio::process::Command> {
    Ok(windows_terminal_shell(command, confinement))
}

#[cfg(unix)]
fn terminal_shell(
    command: &str,
    confinement: Option<&krabb_process::Confinement>,
) -> io::Result<tokio::process::Command> {
    let mut process = match confinement {
        Some(confinement) => tokio::process::Command::from(confinement.command("sh")),
        None => tokio::process::Command::new("sh"),
    };

    process.args(["-c", "IFS= read -r _; eval \"$1\"", "krabb-terminal", command]);
    process.process_group(0);
    Ok(process)
}

#[cfg(not(any(unix, windows)))]
fn terminal_shell(
    _: &str,
    _: Option<&krabb_process::Confinement>,
) -> io::Result<tokio::process::Command> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Typed shell commands are unavailable on this platform.",
    ))
}

async fn stream_terminal_output<R>(
    mut stream: R,
    notices: tokio::sync::mpsc::Sender<super::StreamNotice>,
    output: Arc<Mutex<String>>,
) -> io::Result<()>
where
    R: AsyncRead + Unpin,
{
    let mut buffer = [0_u8; 4096];

    loop {
        let count = stream.read(&mut buffer).await?;

        if count == 0 {
            return Ok(());
        }

        let chunk = String::from_utf8_lossy(&buffer[..count]);
        let text = {
            let mut output = output.lock().map_err(lock)?;
            let remaining = SHELL_OUTPUT_LIMIT.saturating_sub(output.len());
            let mut end = chunk.len().min(remaining);

            while !chunk.is_char_boundary(end) {
                end -= 1;
            }

            let text = chunk[..end].to_owned();
            output.push_str(&text);
            text
        };

        if !text.is_empty() {
            let _ = notices.send(super::StreamNotice::Text(text)).await;
        }
    }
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

        Notice::Approval { tool, arguments, command, text, approve, always, .. } => {
            let id = approve.split('.').next().unwrap_or_default();
            json!({
                "event": "approval",
                "id": id,
                "text": text,
                "tool": tool,
                "arguments": arguments,
                "command": command,
                "always": always.is_some()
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

async fn approval_list(request: &IpcRequest, state: &State) -> IpcResponse {
    let items = match state.pending.lock().await.list() {
        Ok(items) => items,
        Err(error) => return IpcResponse::fail(request.id, -32000, error.to_string()),
    };

    let result = json!({"items": items});

    if serde_json::to_vec(&result).map_or(true, |value| value.len() >= FRAME) {
        return IpcResponse::fail(request.id, -32000, "Approval list exceeds the IPC frame limit.");
    }

    IpcResponse::ok(request.id, result)
}

async fn approval_resolve(request: &IpcRequest, state: &State) -> IpcResponse {
    let Some(id) = request.params["id"].as_str() else {
        return IpcResponse::fail(request.id, -32602, "approval.resolve.id is required.");
    };

    let Some(approved) = request.params["approved"].as_bool() else {
        return IpcResponse::fail(request.id, -32602, "approval.resolve.approved is required.");
    };

    let always = approved && request.params["always"] == true;

    let resolved = match always {
        true => state.pending.lock().await.resolve_local_lasting(id),
        false => state.pending.lock().await.resolve_local(id, approved),
    };

    let owner = crate::access::Role::Owner;
    let lasting = always && resolved == Some(true);
    let saved = lasting && crate::save_lasting(&state.pending, owner, &state.home, id).await;
    let source = answer_source(&request.params);

    if let Some(approved) = resolved {
        info!(approval = id, approved, always, saved, source, "Answered an approval locally.");
    }

    match resolved {
        Some(approved) => IpcResponse::ok(
            request.id,
            json!({"resolved": true, "approved": approved, "saved": saved}),
        ),

        None => IpcResponse::fail(
            request.id,
            -32004,
            "Approval is no longer pending or its ID is invalid.",
        ),
    }
}

/// Who answered through the local API, for the log: the CLI names itself, and the TUI sends
/// nothing.
fn answer_source(params: &Value) -> &'static str {
    match params["source"].as_str() {
        Some("cli") => "cli",
        _ => "tui",
    }
}

/// Saves a rule ahead of time as the owner, with the same admin-level check as Always allow,
/// and puts it in force at once.
async fn approval_allow(request: &IpcRequest, state: &State) -> IpcResponse {
    use crate::access::{Role, rules};

    let params = &request.params;

    let (Some(scope), Some(tool)) = (params["scope"].as_str(), params["tool"].as_str()) else {
        return IpcResponse::fail(
            request.id,
            -32602,
            "approval.allow.scope and tool are required.",
        );
    };

    let config = match crate::load_config_at(&state.home) {
        Ok(config) => config,
        Err(error) => return IpcResponse::fail(request.id, -32000, error.to_string()),
    };

    let args = &params["args"];

    let Some(rule) = rules::Rule::new(scope, tool, args, Role::Owner)
        .filter(|_| rules::may_save(&config, scope, Role::Owner, tool, args))
    else {
        return IpcResponse::fail(
            request.id,
            -32602,
            "A rule needs shell_run with a command, or file_write with a path.",
        );
    };

    let mut gate = state.pending.lock().await;

    if let Err(error) = rules::save(&state.home, &rule) {
        return IpcResponse::fail(request.id, -32000, error.to_string());
    }

    gate.rules.retain(|known| known.id != rule.id);
    gate.rules.push(rule.clone());

    let source = answer_source(params);

    info!(rule = %rule.id, scope, source, "Saved an always-allow rule ahead of time.");

    IpcResponse::ok(request.id, json!({"rule": rule}))
}

/// Removes a rule from `config.toml` and from the rules in force, so Krabb asks again at once.
async fn approval_forget(request: &IpcRequest, state: &State) -> IpcResponse {
    let Some(id) = request.params["id"].as_str() else {
        return IpcResponse::fail(request.id, -32602, "approval.forget.id is required.");
    };

    let mut gate = state.pending.lock().await;

    let removed = match crate::access::rules::forget(&state.home, id) {
        Ok(removed) => removed,
        Err(error) => return IpcResponse::fail(request.id, -32000, error.to_string()),
    };

    let before = gate.rules.len();

    gate.rules.retain(|rule| rule.id != id);

    let removed = removed || gate.rules.len() < before;
    let source = answer_source(&request.params);

    if removed {
        info!(rule = id, source, "Forgot an always-allow rule.");
    }

    IpcResponse::ok(request.id, json!({"id": id, "removed": removed}))
}

async fn capability_call(request: &IpcRequest, state: &State) -> IpcResponse {
    let Some(service) = request.params["service"].as_str() else {
        return IpcResponse::fail(request.id, -32602, "capability.call.service is required.");
    };

    let Some(method) = request.params["method"].as_str() else {
        return IpcResponse::fail(request.id, -32602, "capability.call.method is required.");
    };

    let Some(params) = request.params.get("params") else {
        return IpcResponse::fail(request.id, -32602, "capability.call.params is required.");
    };

    if serde_json::to_vec(params).map_or(true, |value| value.len() > DETAIL_LIMIT) {
        return IpcResponse::fail(request.id, -32602, "Capability request exceeds its size limit.");
    }

    let (capability, allowed) = match service {
        "scheduler" => (
            Capability::Scheduler,
            ["add", "approve", "list", "pause", "remove", "resume", "run", "retry", "update"]
                .as_slice(),
        ),
        "memory" => (
            Capability::Memory,
            ["audit", "forget", "index", "learning", "list", "recall", "remember", "search"]
                .as_slice(),
        ),
        "sqlite" => (Capability::Store, ["data", "delete", "get", "put"].as_slice()),

        _ => {
            return IpcResponse::fail(
                request.id,
                -32602,
                "Capability is not available to the TUI.",
            );
        }
    };

    if !allowed.contains(&method) {
        return IpcResponse::fail(
            request.id,
            -32602,
            "Capability method is not available to the TUI.",
        );
    }

    let target = match request.params.get("plugin") {
        None | Some(Value::Null) => None,
        Some(Value::String(id)) => Some(id.as_str()),

        Some(_) => {
            return IpcResponse::fail(request.id, -32602, "capability.call.plugin must be an ID.");
        }
    };

    let plugins = &state.plugins;
    let members = plugins.members(&capability).await;
    let merged = target.is_none() && !members.also.is_empty();

    if merged && service == "scheduler" && method == "list" {
        return match crate::schedules::owners::list(plugins, request.id, "list", params.clone())
            .await
        {
            Ok(value) => IpcResponse::ok(request.id, value),
            Err(error) => IpcResponse::fail(request.id, -32000, error),
        };
    }

    let chosen = match target {
        Some(id) => plugins.named(&capability, id).await.map(|plugin| (id.to_owned(), plugin)),

        None if merged && service == "scheduler" && method != "add" => {
            match params["id"].as_u64() {
                Some(id) => crate::schedules::owners::owner(plugins, id).await,
                None => members.primary.clone(),
            }
            .ok_or_else(|| "The requested capability plugin is not loaded.".into())
        }

        None => members
            .primary
            .clone()
            .ok_or_else(|| "The requested capability plugin is not loaded.".into()),
    };

    let plugin = match chosen {
        Ok((_, plugin)) => plugin,
        Err(error) => return IpcResponse::fail(request.id, -32000, error),
    };

    let result = match plugin.call(Request::call(request.id, method, params.clone())).await {
        Ok(response) => {
            if let Some(error) = response.error {
                return IpcResponse::fail(request.id, error.code, error.message);
            }

            let Some(result) = response.result else {
                return IpcResponse::fail(request.id, -32000, "Capability returned no result.");
            };

            result
        }

        Err(error) => return IpcResponse::fail(request.id, -32000, error.to_string()),
    };

    let mut result = result;

    let items = result.get_mut("items").filter(|_| service == "memory");

    if let Some(items) = items.and_then(Value::as_array_mut) {
        for entry in items.iter_mut() {
            *entry = crate::sourced(std::mem::take(entry), None);
        }
    }

    // Memory reads also search every additional memory plugin, each entry naming its source.
    if merged && service == "memory" && matches!(method, "index" | "search") {
        for (source, plugin) in &members.also {
            let request = Request::call(request.id, method, params.clone());
            let answer = plugin.call_within(request, crate::dispatch::ADDITIONAL_LIMIT).await;

            let Some(Ok(Some(found))) =
                answer.map(|response| response.map(|response| response.result))
            else {
                continue;
            };

            let items = found["items"].as_array().into_iter().flatten();
            let items =
                items.map(|entry| crate::sourced(entry.clone(), Some(source.as_str()))).collect();

            crate::merge_items(&mut result, items);
        }
    }

    if serde_json::to_vec(&result).map_or(true, |value| value.len().saturating_add(1024) > FRAME) {
        return IpcResponse::fail(
            request.id,
            -32000,
            "Capability response exceeds the IPC frame limit.",
        );
    }

    IpcResponse::ok(request.id, result)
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

async fn setup(request: &IpcRequest, state: &State) -> IpcResponse {
    let (Some(id), Some(path)) =
        (request.params["id"].as_str(), request.params["credentials"].as_str())
    else {
        return IpcResponse::fail(
            request.id,
            -32602,
            "Plugin ID and credential path are required.",
        );
    };

    if let Err(error) = super::setup::activation(&state.home, id, std::path::Path::new(path)) {
        return IpcResponse::fail(request.id, -32000, error.to_string());
    }

    load(request, state).await
}

async fn update(request: &IpcRequest, state: &State) -> IpcResponse {
    let (Some(id), Some(snapshot), Some(hash)) = (
        request.params["id"].as_str(),
        request.params["snapshot"].as_str(),
        request.params["hash"].as_str(),
    ) else {
        return IpcResponse::fail(
            request.id,
            -32602,
            "Plugin update requires ID, snapshot and hash.",
        );
    };

    match super::updates::replace(&state.home, &state.plugins, id, snapshot, hash).await {
        Ok(value) => IpcResponse::ok(request.id, value),
        Err(error) => IpcResponse::fail(request.id, -32000, error.to_string()),
    }
}

async fn load(request: &IpcRequest, state: &State) -> IpcResponse {
    let Some(id) = request.params["id"].as_str() else {
        return IpcResponse::fail(request.id, -32602, "plugin.load.id is required.");
    };

    let capability = if id == state.channel {
        if !super::ready_at(
            id,
            Some(&super::setup::path(&state.home)),
            &super::credentials::key_path(&state.home),
        ) {
            return IpcResponse::fail(request.id, -32000, "Channel credentials are not ready.");
        }

        Some(Capability::Channel)
    } else if id == state.model {
        Some(Capability::Model)
    } else {
        None
    };

    match super::load_plugin(&state.home, id, capability, false, &state.config, &state.plugins)
        .await
    {
        Ok(hello) => IpcResponse::ok(
            request.id,
            json!({"id": hello.id, "version": hello.version, "loaded": true}),
        ),
        Err(error) => IpcResponse::fail(request.id, -32000, error.to_string()),
    }
}

async fn attach(request: &IpcRequest, state: &State) -> IpcResponse {
    if let Some(id) = request.params["id"].as_str()
        && state.plugins.get(id).await.is_some()
    {
        state.plugins.detached.write().await.remove(id);
        return IpcResponse::ok(request.id, json!({"id": id, "loaded": true}));
    }

    load(request, state).await
}

async fn drop_deliveries(request: &IpcRequest, state: &State) -> IpcResponse {
    let Ok(_lifecycle) = timeout(CANCEL_WAIT, state.plugins.lifecycle.write()).await else {
        return IpcResponse::fail(
            request.id,
            -32000,
            "Active work did not settle for delivery drop.",
        );
    };

    dispatch(request, state)
        .unwrap_or_else(|error| IpcResponse::fail(request.id, -32000, error.to_string()))
}

async fn unload(request: &IpcRequest, state: &State) -> IpcResponse {
    let Some(id) = request.params["id"].as_str().filter(|id| super::valid(id)) else {
        return IpcResponse::fail(request.id, -32602, "plugin.unload.id is required.");
    };

    let Ok(_lifecycle) = timeout(CANCEL_WAIT, state.plugins.lifecycle.write()).await else {
        return IpcResponse::fail(
            request.id,
            -32000,
            "Active work did not settle for plugin detach.",
        );
    };

    if request.method == "plugin.detach" {
        state.plugins.detached.write().await.insert(id.into());
    }

    match super::unload_plugin(id, &state.plugins).await {
        Ok(unloaded) => IpcResponse::ok(request.id, json!({"id": id, "unloaded": unloaded})),
        Err(error) => IpcResponse::fail(request.id, -32000, error.to_string()),
    }
}

async fn uninstall(request: &IpcRequest, state: &State) -> IpcResponse {
    let Some(id) = request.params["id"].as_str().filter(|id| super::valid(id)) else {
        return IpcResponse::fail(request.id, -32602, "plugin.uninstall.id is invalid.");
    };

    let Ok(_lifecycle) = timeout(CANCEL_WAIT, state.plugins.lifecycle.write()).await else {
        return IpcResponse::fail(request.id, -32000, "Active work did not settle for uninstall.");
    };

    let result = async {
        let lock = super::load_lock_at(&state.home)?;
        let version = lock.plugins.get(id).map(|entry| entry.version.clone());
        let (sessions, deliveries) = super::last_plugin_state(&lock, id, &state.home);
        let purged = if request.params["force"] == true && (sessions || deliveries) {
            let response = dispatch(
                &IpcRequest::call(
                    request.id,
                    "",
                    "state.purge",
                    json!({
                        "yes": true, "sessions": sessions, "deliveries": deliveries,
                    }),
                ),
                state,
            )?;
            Some(response.result.ok_or("State purge failed.")?)
        } else {
            None
        };

        let guard = dispatch(&IpcRequest::call(request.id, "", "plugin.guard", json!({})), state)?
            .result
            .ok_or("State guard failed.")?;
        super::check_plugin_state(&lock, id, &state.home, &guard)?;
        let unloaded = super::unload_plugin(id, &state.plugins).await?;
        let removal = super::remove_guarded(
            super::PluginRemove { id: id.into(), yes: true },
            &state.home,
            |lock| super::check_plugin_state(lock, id, &state.home, &guard),
        );

        let revoked = match removal {
            Ok(revoked) => revoked,

            Err(error) => {
                if unloaded {
                    super::load_plugin(&state.home, id, None, false, &state.config, &state.plugins)
                        .await?;
                }

                return Err(error);
            }
        };

        Ok::<_, super::PluginError>(json!({
            "id": id, "version": version, "status": "uninstalled",
            "unloaded": unloaded, "purged": purged, "revoked": revoked,
        }))
    }
    .await;

    match result {
        Ok(value) => IpcResponse::ok(request.id, value),
        Err(error) => IpcResponse::fail(request.id, -32000, error.to_string()),
    }
}

/// What this daemon observes about its plugins, with programs checked on its own PATH.
async fn runtime(state: &State) -> super::plugins::Runtime {
    let active = state.plugins.all().await.into_iter().map(|(id, _)| id).collect::<Vec<_>>();
    let failures = state.plugins.failures.read().await.clone();
    let home = state.home.clone();

    // Reading every manifest is file work, so it stays off the IPC thread.
    let missing = tokio::task::spawn_blocking(move || {
        super::load_lock_at(&home)
            .map(|lock| super::requirement::missing(&home, &lock))
            .unwrap_or_default()
    })
    .await
    .unwrap_or_default();

    let build = Some(super::version_label().to_owned());

    super::plugins::Runtime { active, failures, missing, build }
}

/// The installed plugins with their manifests and runtime states, as `krabb plugin list` shows.
///
/// `{"states": false}` skips the states, whose credential checks may decrypt the store or
/// probe a sign-in, for a client that only needs the inventory.
async fn plugin_list(request: &IpcRequest, state: &State) -> IpcResponse {
    let wanted = request.params["states"] != false;
    let runtime = if wanted { Some(runtime(state).await) } else { None };

    let home = state.home.clone();

    let items = tokio::task::spawn_blocking(move || {
        let states = runtime
            .and_then(|runtime| {
                let lock = super::load_lock_at(&home).ok()?;

                Some(super::status::plugin_states(&home, &lock, Some(runtime)))
            })
            .unwrap_or_default();

        plugin_items(&home, true, &states)
    })
    .await;

    match items {
        Ok(items) => IpcResponse::ok(request.id, json!({"items": items})),
        Err(_) => IpcResponse::fail(request.id, -32000, "The plugin list stopped unexpectedly."),
    }
}

async fn active(request: &IpcRequest, state: &State) -> IpcResponse {
    let detached = state.plugins.detached.read().await.iter().cloned().collect::<Vec<_>>();
    let runtime = runtime(state).await;

    IpcResponse::ok(
        request.id,
        json!({"items": runtime.active, "detached": detached, "failures": runtime.failures,
            "missing": runtime.missing, "build": runtime.build}),
    )
}

/// How long a plugin gets to pause its writes for a backup before it is copied while it runs.
const QUIESCE_WAIT: Duration = Duration::from_secs(5);

/// Backs up the home while the daemon runs. Plugins that pause for it stay paused for the copy,
/// and the session store stays locked while its own files are copied, so a turn's save waits
/// instead of tearing the copy.
async fn backup(request: &IpcRequest, state: &State) -> IpcResponse {
    let args: super::backup::CreateArgs = match serde_json::from_value(request.params.clone()) {
        Ok(args) => args,
        Err(error) => return IpcResponse::fail(request.id, -32602, error.to_string()),
    };

    let Some(destination) = args.to.clone() else {
        return IpcResponse::fail(request.id, -32602, "backup.create.to is required.");
    };

    // Only plugins that declare saved state have anything to pause.
    let stateful = super::load_lock_at(&state.home)
        .map(|lock| {
            lock.plugins
                .into_iter()
                .filter(|(_, entry)| entry.state.is_some())
                .map(|(id, _)| id)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    let home = state.home.clone();
    let sessions = Arc::clone(&state.sessions);

    let created =
        paused(&state.plugins, stateful, request.id, QUIESCE_WAIT, move |live, copied| {
            let layout = krabb_file::Layout::of(&home);

            let running = super::backup::Running { store: &sessions, live, copied };

            super::backup::create(&layout, &destination, &args, Some(running))
        })
        .await;

    match created {
        Ok(Ok(manifest)) => IpcResponse::ok(request.id, json!({"manifest": manifest})),
        Ok(Err(error)) => IpcResponse::fail(request.id, -32000, error.to_string()),
        Err(error) => IpcResponse::fail(request.id, -32000, error.to_string()),
    }
}

/// Asks the plugins IDS name to pause their writes, runs COPY with those that did not, and
/// resumes the paused ones once COPY calls back that their state is copied, or ends. A paused
/// plugin's slot stays held from its pause to its resume, so calls to it wait in the host: none
/// writes while its state is copied and none is dropped. Each plugin gets WAIT for its slot
/// and for each answer.
async fn paused<T: Send + 'static>(
    plugins: &crate::Plugins,
    ids: Vec<String>,
    request: u64,
    wait: Duration,
    copy: impl FnOnce(Vec<String>, Box<dyn FnOnce() + Send>) -> T + Send + 'static,
) -> Result<T, tokio::task::JoinError> {
    let mut held = Vec::new();
    let mut live = Vec::new();

    for id in ids {
        let Some(plugin) = plugins.get(&id).await else { continue };

        // A plugin busy with a long call is copied while it runs rather than stalling the
        // backup, and with it every plugin already paused.
        let Ok(mut slot) =
            tokio::time::timeout(wait, Arc::clone(&plugin.process).lock_owned()).await
        else {
            live.push(id);
            continue;
        };

        let pause = Request::call(request, "quiesce", json!({}));

        if answered(&plugin, &mut slot, pause, wait).await {
            held.push((plugin, slot));
        } else {
            live.push(id);
        }
    }

    let (done, state) = tokio::sync::oneshot::channel::<()>();

    let signal: Box<dyn FnOnce() + Send> = Box::new(move || {
        let _ = done.send(());
    });

    let mut copy = tokio::task::spawn_blocking(move || copy(live, signal));

    // A copy that fails before the state is done drops its signal, which resumes them too.
    let ended = tokio::select! {
        _ = state => None,
        result = &mut copy => Some(result),
    };

    for (plugin, mut slot) in held {
        let resume = Request::call(request, "resume", json!({}));

        answered(&plugin, &mut slot, resume, wait).await;
    }

    match ended {
        Some(result) => result,
        None => copy.await,
    }
}

/// Sends REQUEST through the held SLOT and whether it succeeded within WAIT. A plugin that
/// runs out restarts, so its late answer is never read as the reply to a later call.
async fn answered(
    plugin: &crate::Live,
    slot: &mut tokio::sync::OwnedMutexGuard<Option<crate::Process>>,
    request: Request,
    wait: Duration,
) -> bool {
    let Some(process) = slot.as_mut() else {
        return false;
    };

    let request = crate::messaging::prepare(request, &process.hello.formats);

    match tokio::time::timeout(wait, process.call(request)).await {
        Ok(Ok(response)) => response.error.is_none(),
        Ok(Err(_)) => false,

        Err(_) => {
            if process.restart().await.is_ok() {
                plugin.restarted();
            }

            false
        }
    }
}

/// The status screen `krabb status` prints, for clients that cannot read the host's state.
async fn status_report(request: &IpcRequest, state: &State) -> IpcResponse {
    let runtime = runtime(state).await;
    let home = state.home.clone();

    // Credential checks for plugins that did not load may decrypt the store or probe a sign-in.
    let report =
        tokio::task::spawn_blocking(move || super::status::status_with(&home, Some(runtime))).await;

    match report {
        Ok(Ok(value)) => {
            let installed = value["plugins"].as_u64().unwrap_or(0) as usize;

            let text = super::status::status_text(&value, installed);

            IpcResponse::ok(request.id, json!({"text": text}))
        }

        Ok(Err(error)) => IpcResponse::fail(request.id, -32000, error.to_string()),
        Err(_) => IpcResponse::fail(request.id, -32000, "The status check stopped unexpectedly."),
    }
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

/// A fingerprint of the saved session, so a client that polls `session.get` with the
/// revision it last saw receives the conversation again only after it changes.
fn revision(session: &super::state::Session) -> String {
    use std::hash::Hasher as _;

    struct Fingerprint(std::collections::hash_map::DefaultHasher);

    impl std::io::Write for Fingerprint {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.write(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let mut fingerprint = Fingerprint(std::collections::hash_map::DefaultHasher::new());
    let _ = serde_json::to_writer(&mut fingerprint, session);

    format!("{:016x}", fingerprint.0.finish())
}

pub(crate) fn summary(session: &super::state::Session) -> Value {
    let short =
        |value: Option<&String>| value.map(|value| super::clip(value.clone(), SUMMARY_LIMIT));

    json!({
        "id": super::clip(session.id.clone(), SUMMARY_LIMIT),
        "model": super::clip(session.model.clone(), SUMMARY_LIMIT),
        "pinned": session.pinned,
        "channel": short(session.channel.as_ref()),
        "chat": short(session.chat.as_ref()),
        "thread": short(session.thread.as_ref()),
        "private": session.private,
        "archived": session.archived,
        "context_usage": session.context_usage,
        "status": super::clip(session.status.clone(), SUMMARY_LIMIT),
        "messages": session.messages.len(),
        "queued": session.queued.len(),
        "inflight": session.inflight.is_some(),
        "created": session.created,
        "updated": session.updated,
    })
}

pub(crate) fn delivery(item: &super::state::Delivery) -> Value {
    json!({
        "id": super::clip(item.id.clone(), SUMMARY_LIMIT),
        "channel": super::clip(item.channel.clone(), SUMMARY_LIMIT),
        "chat": super::clip(item.chat.clone(), SUMMARY_LIMIT),
        "thread": item.thread.as_ref().map(|value| super::clip(value.clone(), SUMMARY_LIMIT)),
        "message_id": item.message_id.as_ref().map(|value| super::clip(value.clone(), SUMMARY_LIMIT)),
        "status": format!("{:?}", item.status).to_lowercase(),
        "attempts": item.attempts,
        "error": item.last_error.as_ref().map(|value| super::clip(value.clone(), SUMMARY_LIMIT)),
        "created": item.created,
        "updated": item.updated,
    })
}

pub(crate) fn detail(session: &super::state::Session) -> Value {
    let mut messages = Vec::new();
    let mut truncated = false;
    let queue = queue::view(session);
    let reserved =
        serde_json::to_vec(&queue).map_or(FRAME, |bytes| bytes.len()).saturating_add(DETAIL_LIMIT);

    for item in session.messages.iter().rev() {
        let item = message_value(item);
        messages.push(item);

        if serde_json::to_vec(&messages)
            .map_or(true, |bytes| bytes.len().saturating_add(reserved) > FRAME)
        {
            messages.pop();

            truncated = true;
            break;
        }
    }

    messages.reverse();
    let mut value = summary(session);
    value["messages"] = Value::Array(messages);
    value["queue"] = queue;
    value["workspace"] =
        session.workspace.as_ref().map_or(Value::Null, |path| Value::String(path.clone()));

    value["truncated"] = Value::Bool(truncated);
    value
}

fn message_value(message: &Message) -> Value {
    let role = match message.role {
        Role::System => "system",
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::Tool => "tool",
    };

    let content = message
        .content
        .iter()
        .filter_map(|item| {
            Some(match item {
                Content::Context { .. } => return None,
                Content::Text { text } => json!({
                    "kind": "text",
                    "text": super::clip(text.clone(), DETAIL_LIMIT),
                }),

                Content::Image { uri, alt } => json!({
                    "kind": "image",
                    "uri": super::clip(uri.clone(), DETAIL_LIMIT),
                    "alt": alt.as_ref().map(|value| super::clip(value.clone(), DETAIL_LIMIT)),
                }),

                Content::File { uri, name, mime } => json!({
                    "kind": "file",
                    "uri": super::clip(uri.clone(), DETAIL_LIMIT),
                    "name": super::clip(name.clone(), DETAIL_LIMIT),
                    "mime": mime.as_ref().map(|value| super::clip(value.clone(), DETAIL_LIMIT)),
                }),

                Content::Audio { uri, mime } => json!({
                    "kind": "audio",
                    "uri": super::clip(uri.clone(), DETAIL_LIMIT),
                    "mime": mime.as_ref().map(|value| super::clip(value.clone(), DETAIL_LIMIT)),
                }),

                Content::ToolCall { name, args, id, thought_signature } => json!({
                    "kind": "tool_call",
                    "name": super::clip(name.clone(), DETAIL_LIMIT),
                    "args": args,
                    "id": id.as_ref().map(|value| super::clip(value.clone(), SUMMARY_LIMIT)),
                    "thought_signature": thought_signature
                        .as_ref()
                        .map(|value| super::clip(value.clone(), DETAIL_LIMIT)),
                }),
            })
        })
        .collect::<Vec<_>>();

    json!({
        "id": super::clip(message.id.clone(), SUMMARY_LIMIT),
        "session": super::clip(message.session.clone(), SUMMARY_LIMIT),
        "role": role,
        "sender": message.sender.as_ref().map(|value| super::clip(value.clone(), SUMMARY_LIMIT)),
        "content": content,
    })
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
mod tests {
    use super::super::{Stop, state::Store};
    use super::{
        FRAME, State, active, approval_allow, approval_forget, approval_list, approval_resolve,
        cancel as cancel_request, capability_call, compaction_boundary, dispatch,
        is_client_disconnect, last_interaction_was_compaction, load, plugins, run_terminal_command,
        unload, write_stream_notice,
    };

    use krabb_core::{
        jsonl,
        types::{Content, IpcRequest, IpcResponse, Message, Role},
    };

    use serde_json::json;
    use std::{
        collections::BTreeMap,
        io,
        path::PathBuf,
        sync::{Arc, Mutex},
    };

    #[test]
    fn treats_transport_disconnects_as_debug_events() {
        for kind in [
            io::ErrorKind::BrokenPipe,
            io::ErrorKind::ConnectionAborted,
            io::ErrorKind::ConnectionReset,
            io::ErrorKind::UnexpectedEof,
        ] {
            assert!(is_client_disconnect(kind));
        }

        assert!(!is_client_disconnect(io::ErrorKind::TimedOut));
        assert!(!is_client_disconnect(io::ErrorKind::PermissionDenied));
    }

    use tokio::{
        io::{BufReader, duplex},
        net::{TcpListener, TcpStream},
        sync::Semaphore,
        time::Duration,
    };

    fn state() -> State {
        state_at("")
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn direct_terminal_command_streams_output_without_the_tools_plugin() {
        let (notices, mut receiver) = tokio::sync::mpsc::channel(8);
        let workspace = std::env::temp_dir();
        let command = run_terminal_command(
            "printf first; sleep 0.05; printf second",
            &workspace,
            None,
            notices,
            Arc::new(crate::Cancellation::new()),
            tokio::time::Instant::now() + Duration::from_secs(5),
        );

        tokio::pin!(command);
        let mut streamed = String::new();

        let output = loop {
            tokio::select! {
                result = &mut command => break result.unwrap(),

                notice = receiver.recv() => {
                    if let Some(crate::StreamNotice::Text(text)) = notice {
                        streamed.push_str(&text);
                    }
                }
            }
        };

        while let Some(crate::StreamNotice::Text(text)) = receiver.recv().await {
            streamed.push_str(&text);
        }

        assert_eq!(output, "firstsecond");
        assert_eq!(streamed, "firstsecond");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn terminal_command_deadline_covers_output_drain_and_kills_background_child() {
        let (notices, _receiver) = tokio::sync::mpsc::channel(8);
        let result = tokio::time::timeout(
            Duration::from_secs(2),
            run_terminal_command(
                "sleep 30 &",
                &std::env::temp_dir(),
                None,
                notices,
                Arc::new(crate::Cancellation::new()),
                tokio::time::Instant::now() + Duration::from_millis(100),
            ),
        )
        .await
        .expect("terminal command should be bounded by its deadline");

        assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn terminal_command_cancellation_kills_background_child() {
        let (notices, _receiver) = tokio::sync::mpsc::channel(8);
        let cancel = Arc::new(crate::Cancellation::new());
        let workspace = std::env::temp_dir();
        let command = run_terminal_command(
            "sleep 30 &",
            &workspace,
            None,
            notices,
            Arc::clone(&cancel),
            tokio::time::Instant::now() + Duration::from_secs(5),
        );

        tokio::pin!(command);

        tokio::time::sleep(Duration::from_millis(100)).await;
        cancel.request();

        let result = tokio::time::timeout(Duration::from_secs(2), command)
            .await
            .expect("cancelled terminal command should finish promptly");

        assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::Interrupted);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn terminal_command_cannot_leave_its_process_group() {
        let (notices, _receiver) = tokio::sync::mpsc::channel(8);
        let marker = std::env::temp_dir().join(format!(
            "krabb-ipc-blocked-setsid-{}-{}",
            std::process::id(),
            super::super::now()
        ));

        let _ = std::fs::remove_file(&marker);
        let command = format!("setsid sh -c 'touch {}'", marker.display());
        let output = run_terminal_command(
            &command,
            &std::env::temp_dir(),
            None,
            notices,
            Arc::new(crate::Cancellation::new()),
            tokio::time::Instant::now() + Duration::from_secs(2),
        )
        .await
        .unwrap();

        assert!(output.contains("Operation not permitted"));
        assert!(!marker.exists(), "setsid command escaped its process group");
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn terminal_command_deadline_kills_detached_pipe_holders() {
        let (notices, _receiver) = tokio::sync::mpsc::channel(8);
        let marker = std::env::temp_dir().join(format!(
            "krabb-ipc-detached-{}-{}",
            std::process::id(),
            super::super::now()
        ));

        let command = format!("setsid sh -c 'sleep 0.5; touch {}' & sleep 30", marker.display());
        let result = tokio::time::timeout(
            Duration::from_secs(2),
            run_terminal_command(
                &command,
                &std::env::temp_dir(),
                None,
                notices,
                Arc::new(crate::Cancellation::new()),
                tokio::time::Instant::now() + Duration::from_millis(100),
            ),
        )
        .await
        .expect("terminal command should not wait for a detached pipe holder");

        tokio::time::sleep(Duration::from_millis(700)).await;

        assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
        let continued = marker.exists();
        let _ = std::fs::remove_file(&marker);

        assert!(!continued, "detached command continued after the deadline");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn dropping_terminal_command_kills_descendants() {
        let (notices, _receiver) = tokio::sync::mpsc::channel(8);
        let marker = std::env::temp_dir().join(format!(
            "krabb-ipc-dropped-{}-{}",
            std::process::id(),
            super::super::now()
        ));

        let _ = std::fs::remove_file(&marker);
        let command = format!("sh -c 'sleep 0.5; touch {}' & sleep 0.05; exit 0", marker.display());
        let workspace = std::env::temp_dir();
        let task = tokio::spawn(async move {
            run_terminal_command(
                &command,
                &workspace,
                None,
                notices,
                Arc::new(crate::Cancellation::new()),
                tokio::time::Instant::now() + Duration::from_secs(5),
            )
            .await
        });

        tokio::time::sleep(Duration::from_millis(100)).await;
        task.abort();
        let _ = task.await;
        tokio::time::sleep(Duration::from_millis(700)).await;

        let continued = marker.exists();
        let _ = std::fs::remove_file(&marker);

        assert!(!continued, "detached command continued after its task was dropped");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn successful_terminal_command_kills_background_descendants() {
        let (notices, _receiver) = tokio::sync::mpsc::channel(8);
        let marker = std::env::temp_dir().join(format!(
            "krabb-ipc-success-descendant-{}-{}",
            std::process::id(),
            super::super::now()
        ));

        let _ = std::fs::remove_file(&marker);
        let command =
            format!("sh -c 'sleep 0.5; touch {}' >/dev/null 2>&1 </dev/null &", marker.display());

        run_terminal_command(
            &command,
            &std::env::temp_dir(),
            None,
            notices,
            Arc::new(crate::Cancellation::new()),
            tokio::time::Instant::now() + Duration::from_secs(2),
        )
        .await
        .unwrap();

        tokio::time::sleep(Duration::from_millis(700)).await;

        let continued = marker.exists();
        let _ = std::fs::remove_file(&marker);

        assert!(!continued, "background descendant continued after successful command");
    }

    #[test]
    fn terminal_commands_drop_credential_variables() {
        for name in [
            "KRABB_TELEGRAM_TOKEN",
            "KRABB_WHATSAPP_VERIFY",
            "KRABB_SIGNAL_ACCOUNT",
            "KRABB_CREDENTIALS_KEY",
            "KRABB_EXAMPLE_TOKEN",
            "krabb_example_key",
            "KRABB_EXAMPLE_SECRET",
        ] {
            assert!(super::secret_variable(name), "{name} should be removed");
        }

        for name in ["PATH", "HOME", "KRABB_HOME", "KRABB_MODEL", "GITHUB_TOKEN"] {
            assert!(!super::secret_variable(name), "{name} should be kept");
        }

        let mut process = tokio::process::Command::new("sh");

        process.env("KRABB_EXAMPLE_TOKEN", "secret").env("KRABB_MODEL", "default");

        super::strip_secrets(
            &mut process,
            ["KRABB_EXAMPLE_TOKEN", "KRABB_MODEL", "KRABB_SLACK_BOT_TOKEN"].map(Into::into),
        );

        let environment = process
            .as_std()
            .get_envs()
            .map(|(name, value)| (name.to_owned(), value.map(ToOwned::to_owned)))
            .collect::<std::collections::BTreeMap<_, _>>();

        assert_eq!(environment[std::ffi::OsStr::new("KRABB_EXAMPLE_TOKEN")], None);
        assert_eq!(environment[std::ffi::OsStr::new("KRABB_SLACK_BOT_TOKEN")], None);
        assert_eq!(
            environment[std::ffi::OsStr::new("KRABB_MODEL")],
            Some(std::ffi::OsString::from("default"))
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn terminal_command_runs_in_its_own_process_group() {
        let (notices, _receiver) = tokio::sync::mpsc::channel(8);

        let output = run_terminal_command(
            "echo $$; ps -o pgid= -p $$",
            &std::env::temp_dir(),
            None,
            notices,
            Arc::new(crate::Cancellation::new()),
            tokio::time::Instant::now() + Duration::from_secs(5),
        )
        .await
        .unwrap();

        let lines = output.lines().map(str::trim).collect::<Vec<_>>();
        let own = rustix::process::getpgrp().as_raw_pid().to_string();

        assert_eq!(lines[0], lines[1]);
        assert_ne!(lines[1], own);
    }

    #[test]
    fn a_contained_command_shows_its_output_and_a_failed_status() {
        let done = json!({"status": 0, "stdout": "ok\n", "stderr": "", "truncated": false});
        let failed = json!({"status": 2, "stdout": "", "stderr": "missing", "truncated": true});

        assert_eq!(super::contained_text(&done), "ok\n");

        assert_eq!(
            super::contained_text(&failed),
            "missing\nProcess exited with status 2.\n[output truncated]"
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[tokio::test]
    async fn terminal_command_stays_in_the_os_sandbox() {
        let base = std::env::temp_dir()
            .join(format!("krabb-terminal-sandbox-{}", super::token().unwrap()));
        let root = base.join("workspace");
        let home = base.join("home");

        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("credentials.json"), "secret-token").unwrap();

        if !krabb_process::supports(std::slice::from_ref(&root)) {
            assert_eq!(std::env::consts::OS, "linux", "the macOS sandbox is unavailable");
            let _ = std::fs::remove_dir_all(&base);
            return;
        }

        let confinement = krabb_process::Confinement::new(
            std::slice::from_ref(&root),
            std::slice::from_ref(&home),
        )
        .unwrap();
        let (notices, _receiver) = tokio::sync::mpsc::channel(8);

        let output = run_terminal_command(
            &format!(
                "printf inside > note; cat note; cat '{}' || printf ' denied'",
                home.join("credentials.json").display()
            ),
            &root,
            Some(&confinement),
            notices,
            Arc::new(crate::Cancellation::new()),
            tokio::time::Instant::now() + Duration::from_secs(5),
        )
        .await
        .unwrap();

        assert!(output.contains("inside"), "{output}");
        assert!(output.contains("denied"), "{output}");
        assert!(!output.contains("secret-token"));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn terminal_command_retires_cancellation_after_cleanup_and_pins_reservation() {
        use tokio::io::AsyncWriteExt;

        let mut state = state_at("terminal-lifecycle");
        std::fs::create_dir_all(&state.home).unwrap();
        state.root = state.home.clone();
        state
            .client(krabb_core::client::TUI)
            .unwrap()
            .shell
            .store(true, std::sync::atomic::Ordering::Release);

        state.sessions.lock().unwrap().create("terminal", "fixture").unwrap();
        let state = Arc::new(state);

        for (index, mode) in ["cancel", "success", "disconnect"].iter().enumerate() {
            let command = if *mode == "success" {
                "!printf completed"
            } else {
                "!printf started; sleep 1; touch continued"
            };

            {
                let mut sessions = state.sessions.lock().unwrap();
                sessions.reserve("terminal", "owner".into()).unwrap();
                sessions
                    .append_reserved(
                        "terminal",
                        "owner",
                        Message {
                            id: format!("user-{index}"),
                            session: "terminal".into(),
                            role: Role::User,
                            sender: Some("tui".into()),
                            content: vec![Content::Text { text: command.into() }],
                        },
                    )
                    .unwrap();
            }

            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
            let (server, _) = listener.accept().await.unwrap();
            let (_, mut output) = server.into_split();

            if *mode == "disconnect" {
                output.shutdown().await.unwrap();
            }

            let token = crate::cancellation(&state.cancels, "terminal");
            let running = Arc::clone(&state);
            let task = tokio::spawn(async move {
                let request = IpcRequest::call(
                    1,
                    "secret",
                    "session.command",
                    json!({"id": "terminal", "owner": "owner"}),
                );

                super::session_command(&request, &running, &mut output).await
            });

            let mut input = BufReader::new(client);

            if *mode == "cancel" {
                let notice: IpcResponse =
                    tokio::time::timeout(Duration::from_secs(5), jsonl::read(&mut input, FRAME))
                        .await
                        .unwrap()
                        .unwrap()
                        .unwrap();

                assert_eq!(notice.result.unwrap()["text"], "started");

                {
                    let mut sessions = state.sessions.lock().unwrap();
                    let session = sessions.sessions.get_mut("terminal").unwrap();
                    session.reservation_until = Some(0);

                    assert!(session.reservation_active);
                }

                assert!(
                    dispatch(
                        &IpcRequest::call(
                            2,
                            "secret",
                            "session.reserve",
                            json!({"id": "terminal"})
                        ),
                        &state,
                    )
                    .is_err()
                );

                let response = tokio::time::timeout(
                    Duration::from_secs(5),
                    cancel_request(
                        &IpcRequest::call(3, "secret", "session.cancel", json!({"id": "terminal"})),
                        &state,
                    ),
                )
                .await
                .expect("terminal cancellation must be acknowledged promptly");

                assert_eq!(response.result.unwrap()["status"], "cancelled");
            }

            let result = tokio::time::timeout(Duration::from_secs(5), task).await.unwrap().unwrap();

            assert_eq!(result.is_err(), *mode == "disconnect");
            tokio::time::timeout(Duration::from_secs(1), token.wait()).await.unwrap();

            assert!(!state.cancels.lock().unwrap().contains_key("terminal"));
            assert!(!state.sessions.lock().unwrap().sessions["terminal"].reservation_active);

            if *mode == "success" {
                let sessions = state.sessions.lock().unwrap();
                let reply = sessions.sessions["terminal"].messages.last().unwrap();

                assert_eq!(reply.content[0].render(), "completed");
            } else {
                tokio::time::sleep(Duration::from_millis(1200)).await;

                assert!(!state.home.join("continued").exists());
            }
        }

        std::fs::remove_dir_all(&state.home).unwrap();
    }

    #[tokio::test]
    async fn a_clients_disabled_command_is_saved_as_its_system_reply() {
        let mut state = state_at("disabled-terminal-command");
        state.home =
            std::env::temp_dir().join(format!("krabb-ipc-disabled-command-{}", std::process::id()));

        let _ = std::fs::remove_dir_all(&state.home);

        std::fs::create_dir_all(&state.home).unwrap();
        state.config.clients.entry("desktop".into()).or_default().shell = Some(false);

        dispatch(
            &IpcRequest::call(
                1,
                "secret",
                "session.ensure",
                json!({"id": "terminal", "model": "test-model"}),
            ),
            &state,
        )
        .unwrap();

        let owner = dispatch(
            &IpcRequest::call(2, "secret", "session.reserve", json!({"id": "terminal"})),
            &state,
        )
        .unwrap()
        .result
        .unwrap()["owner"]
            .as_str()
            .unwrap()
            .to_owned();

        let user = Message {
            id: "tui-user-1".into(),
            session: "terminal".into(),
            role: Role::User,
            sender: Some("desktop".into()),
            content: vec![Content::Text { text: "!pwd".into() }],
        };

        dispatch(
            &IpcRequest::call(
                3,
                "secret",
                "session.append_reserved",
                json!({"id": "terminal", "owner": owner.clone(), "message": user}),
            ),
            &state,
        )
        .unwrap();

        let listener = match TcpListener::bind(("127.0.0.1", 0)).await {
            Ok(listener) => listener,
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => return,
            Err(error) => panic!("listener failed: {error}"),
        };

        let port = listener.local_addr().unwrap().port();
        std::fs::write(state.home.join("ipc.token"), "secret").unwrap();
        std::fs::write(state.home.join("ipc.port"), port.to_string()).unwrap();
        let state = Arc::new(state);
        let task_state = Arc::clone(&state);
        let task = tokio::spawn(async move { super::serve(listener, task_state).await });

        let stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let (input, mut output) = stream.into_split();

        jsonl::write(
            &mut output,
            &IpcRequest::call(
                4,
                "secret",
                "session.command",
                json!({"id": "terminal", "owner": owner, "client": "desktop"}),
            ),
        )
        .await
        .unwrap();

        let response: IpcResponse =
            jsonl::read(&mut BufReader::new(input), FRAME).await.unwrap().unwrap();

        let text = response.result.unwrap()["text"].as_str().unwrap().to_owned();

        assert!(text.contains("Shell access is disabled in the running daemon."));
        assert!(text.contains("`clients.desktop.shell`"));

        let messages = state.sessions.lock().unwrap().sessions["terminal"].messages.clone();

        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].content[0].render(), "!pwd");
        assert_eq!(messages[1].role, Role::Assistant);
        assert!(messages[1].id.starts_with("desktop-system-command-"));
        assert_eq!(messages[1].content[0].render(), text);

        state.stop.signal();
        task.await.unwrap().unwrap();
        let _ = std::fs::remove_dir_all(&state.home);
    }

    #[tokio::test]
    async fn a_turn_that_cannot_be_prepared_is_answered_with_an_error() {
        let mut state = state_at("unprepared-answer");

        dispatch(
            &IpcRequest::call(
                1,
                "secret",
                "session.ensure",
                json!({"id": "conversation", "model": "test-model"}),
            ),
            &state,
        )
        .unwrap();

        let owner = dispatch(
            &IpcRequest::call(2, "secret", "session.reserve", json!({"id": "conversation"})),
            &state,
        )
        .unwrap()
        .result
        .unwrap()["owner"]
            .as_str()
            .unwrap()
            .to_owned();

        let user = Message {
            id: "tui-user-1".into(),
            session: "conversation".into(),
            role: Role::User,
            sender: Some("tui".into()),
            content: vec![Content::Text { text: "Hello.".into() }],
        };

        dispatch(
            &IpcRequest::call(
                3,
                "secret",
                "session.append_reserved",
                json!({"id": "conversation", "owner": owner, "message": user}),
            ),
            &state,
        )
        .unwrap();

        let provider = krabb_core::plugin::Process::start_with("sh", ["-c", r#"
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/^{"jsonrpc":"2.0","id":\([0-9][0-9]*\).*/\1/p')

    case "$line" in
        *'"method":"hello"'*)
            printf '{"jsonrpc":"2.0","id":%s,"result":{"protocol":{"major":0,"minor":1},"id":"fixture","version":"0.1.0","capabilities":["model"]}}\n' "$id"
            ;;
        *'"method":"shutdown"'*) exit 0 ;;
    esac
done
"#])
        .await
        .unwrap();

        state.plugins.insert(crate::Live::new(provider)).await;

        let home = state.home.with_extension("blocked");

        std::fs::write(&home, "not a directory").unwrap();
        state.home.clone_from(&home);
        state.config.clients.entry("tui".into()).or_default().worktree = true;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
        let (socket, _) = listener.accept().await.unwrap();
        let (_, mut output) = socket.into_split();

        let request = IpcRequest::call(
            4,
            "secret",
            "session.answer",
            json!({"id": "conversation", "plugin": "fixture"}),
        );

        super::session_answer(&request, &state, &mut output).await.unwrap();

        let response: IpcResponse =
            jsonl::read(&mut BufReader::new(client), FRAME).await.unwrap().unwrap();

        let error = response.error.unwrap();

        assert_eq!(error.code, -32000, "{}", error.message);
        assert!(!error.message.is_empty());
        assert!(!state.sessions.lock().unwrap().sessions["conversation"].reservation_active);

        let _ = std::fs::remove_file(&home);
    }

    #[test]
    fn a_busy_session_reports_the_shared_busy_message_to_clients() {
        let state = state_at("busy-contract");

        let ensure = json!({"id": "conversation", "model": "test-model"});
        dispatch(&IpcRequest::call(1, "secret", "session.ensure", ensure), &state).unwrap();

        let reserve = json!({"id": "conversation"});
        dispatch(&IpcRequest::call(2, "secret", "session.reserve", reserve.clone()), &state)
            .unwrap();

        let busy =
            match dispatch(&IpcRequest::call(3, "secret", "session.reserve", reserve), &state) {
                Ok(response) => response.error.unwrap().message,
                Err(error) => error.to_string(),
            };

        assert!(busy.contains(krabb_core::types::SESSION_BUSY), "{busy}");
    }

    #[tokio::test]
    async fn command_replies_reach_clients_as_text_and_as_the_same_structured_reply() {
        let state = state_at("command-reply");
        let params = json!({"client": "tui", "session": "tui-reply", "text": "/status"});
        let request = IpcRequest::call(1, "secret", "command.run", params);
        let result = super::command(&request, &state).await.result.unwrap();

        let reply: krabb_text::reply::Reply =
            serde_json::from_value(result["reply"].clone()).unwrap();

        assert_eq!(result["handled"], true);
        assert_eq!(result["text"], reply.text());
        assert_eq!(reply.title, Some(format!("Krabb {}", crate::VERSION)));
        assert!(reply.branches[0].label.starts_with("Intelligence: "), "{reply:?}");
        assert!(result["text"].as_str().unwrap().contains("\n└─ Conversation: new conversation"));
    }

    /// Plugins by ID that pause for a backup, reject the request as older plugins do
    /// (`older`), or never answer it (`stuck`), and answer every other call at once.
    #[cfg(unix)]
    async fn pausing_fixtures(fixtures: &[(&str, &str)]) -> crate::Plugins {
        let plugins = crate::Plugins::default();

        let script = r#"
id="$1"
mode="$2"
while IFS= read -r line; do
    call=$(printf '%s' "$line" | sed -n 's/^{"jsonrpc":"2.0","id":\([0-9][0-9]*\).*/\1/p')

    case "$line" in
        *'"method":"hello"'*)
            printf '{"jsonrpc":"2.0","id":%s,"result":{"protocol":{"major":0,"minor":1},"id":"%s","version":"0.1.0","capabilities":["memory"]}}\n' "$call" "$id"
            ;;
        *'"method":"quiesce"'*)
            if [ "$mode" = stuck ]; then
                continue
            elif [ "$mode" = older ]; then
                printf '{"jsonrpc":"2.0","id":%s,"error":{"code":-32601,"message":"Method not found."}}\n' "$call"
            else
                printf '{"jsonrpc":"2.0","id":%s,"result":{"ok":true}}\n' "$call"
            fi
            ;;
        *'"method":"shutdown"'*) exit 0 ;;
        *) printf '{"jsonrpc":"2.0","id":%s,"result":{"ok":true}}\n' "$call" ;;
    esac
done
"#;

        for (id, mode) in fixtures {
            let process =
                krabb_core::plugin::Process::start_with("sh", ["-c", script, "sh", id, mode])
                    .await
                    .unwrap();

            plugins.insert(crate::Live::new(process)).await;
        }

        plugins
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_backup_holds_calls_to_paused_plugins_and_copies_older_ones_live() {
        let plugins = pausing_fixtures(&[("pausing", "pausing"), ("older", "older")]).await;
        let pausing = plugins.get("pausing").await.unwrap();
        let older = plugins.get("older").await.unwrap();
        let handle = tokio::runtime::Handle::current();

        let ids = vec!["pausing".into(), "older".into(), "absent".into()];

        let (live, waiting, resumed, through) =
            super::paused(&plugins, ids, 1, Duration::from_secs(5), move |live, copied| {
                let write = |plugin: Arc<crate::Live>| {
                    handle.spawn(async move {
                        plugin.call(krabb_core::types::Request::call(9, "put", json!({}))).await
                    })
                };

                let held = write(pausing);
                let through = write(older);

                // The older plugin answers while it is copied; the paused one is still waiting.
                let through =
                    handle.block_on(tokio::time::timeout(Duration::from_secs(5), through));

                let waiting = !held.is_finished();

                // Once the state is copied, the paused plugin answers while the copy goes on.
                copied();

                let resumed = handle.block_on(tokio::time::timeout(Duration::from_secs(5), held));

                (live, waiting, resumed, through.is_ok())
            })
            .await
            .unwrap();

        assert_eq!(live, ["older"]);
        assert!(through, "an older plugin keeps answering while it is copied");
        assert!(waiting, "a paused plugin's call waits until its state is copied");
        assert!(resumed.unwrap().unwrap().unwrap().error.is_none());

        crate::tests::stop_registry(&plugins).await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_plugin_that_cannot_pause_in_time_is_copied_live_without_stalling_the_backup() {
        let plugins = pausing_fixtures(&[("stuck", "stuck"), ("busy", "pausing")]).await;
        let stuck = plugins.get("stuck").await.unwrap();
        let busy = plugins.get("busy").await.unwrap();
        let restarts = stuck.restart_generation();

        // Another caller holds the slot, as a long request would.
        let slot = Arc::clone(&busy.process).lock_owned().await;
        let wait = Duration::from_millis(200);
        let ids = vec!["stuck".into(), "busy".into()];

        let started = std::time::Instant::now();
        let live = super::paused(&plugins, ids, 1, wait, |live, _| live).await.unwrap();

        assert_eq!(live, ["stuck", "busy"]);
        assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
        assert_eq!(stuck.restart_generation(), restarts + 1, "a late pause restarts the plugin");

        drop(slot);
        crate::tests::stop_registry(&plugins).await;
    }

    pub(super) fn state_at(label: &str) -> State {
        let path = test_store_path(label);
        let thread = std::thread::current()
            .name()
            .unwrap_or("test")
            .chars()
            .map(|value| if value.is_ascii_alphanumeric() { value } else { '_' })
            .collect::<String>();

        let _ = std::fs::remove_file(&path);
        let temp = std::env::temp_dir();
        let plugins = crate::Plugins::default();

        State {
            token: "secret".into(),
            sessions: Arc::new(Mutex::new(Store::load(path).unwrap())),
            stop: Arc::new(Stop::new()),
            slots: Arc::new(Semaphore::new(super::CLIENTS)),
            cancels: Arc::new(Mutex::new(BTreeMap::new())),
            root: temp.clone(),
            home: temp.join(format!("krabb-ipc-home-{}-{thread}-{label}", std::process::id())),
            approval_mode: "off".into(),
            pending: Arc::new(tokio::sync::Mutex::new(crate::approval::Gate::new().unwrap())),
            plugins,
            config: crate::Config::default(),
            channel: "telegram".into(),
            model: "codex".into(),
        }
    }

    #[test]
    fn compaction_keeps_the_two_newest_user_turns() {
        let messages = (0..4)
            .map(|index| Message {
                id: format!("user-{index}"),
                session: "main".into(),
                role: Role::User,
                sender: None,
                content: vec![Content::Text { text: format!("turn {index}") }],
            })
            .collect::<Vec<_>>();

        assert_eq!(compaction_boundary(&messages), Some(2));
        assert_eq!(compaction_boundary(&messages[2..]), None);
    }

    #[test]
    fn skips_a_compaction_when_the_last_message_is_a_compaction_result() {
        let message = |id: &str, role, text: &str| Message {
            id: id.into(),
            session: "main".into(),
            role,
            sender: None,
            content: vec![Content::Text { text: text.into() }],
        };

        let mut messages = vec![message(
            "tui-system-interaction-assistant-1709164860000-1",
            Role::Assistant,
            "Compacted 11 older messages into a summary; kept 5 recent messages.",
        )];

        assert!(last_interaction_was_compaction(&messages));

        messages.push(message("tui-user-1709164900000-2", Role::User, "New topic"));

        assert!(!last_interaction_was_compaction(&messages));

        messages.push(message("tui-assistant-1709164960000-2", Role::Assistant, "New reply"));

        assert!(!last_interaction_was_compaction(&messages));
    }

    #[cfg(unix)]
    pub(super) async fn pending_tui_provider(mode: &str) -> Arc<State> {
        let state = state_at(mode);
        let _ = std::fs::remove_dir_all(&state.home);
        std::fs::create_dir_all(&state.home).unwrap();
        let script = r#"
import json, pathlib, sys, time
root, mode = pathlib.Path(sys.argv[1]), sys.argv[2]
for line in sys.stdin:
    request = json.loads(line)
    method = request['method']
    if method == 'hello':
        result = {'protocol': {'major': 0, 'minor': 1}, 'id': 'fixture',
                  'version': '0.1.0', 'capabilities': ['model', 'context'] if mode == 'budget' else ['model']}
    elif method == 'model.info':
        result = {'window': {'tokens': 32768, 'output': 4096}}
    elif method == 'generate':
        count = len(list(root.glob('started-*')))
        (root / f'started-{count}').touch()
        if mode == 'stream' and count == 0:
            print(json.dumps({'jsonrpc': '2.0', 'method': 'event',
                              'params': {'kind': 'text', 'text': 'started'}}), flush=True)
        if mode == 'budget' or count == 0:
            while not (root / f'release-{count}').exists():
                time.sleep(0.01)
        result = {'text': 'fresh answer', 'stop': 'stop'}
    elif method == 'shutdown':
        break
    else:
        result = {}
    print(json.dumps({'jsonrpc': '2.0', 'id': request['id'], 'result': result}), flush=True)
"#;

        let process = krabb_core::plugin::Process::start_with(
            "python3",
            ["-u", "-c", script, state.home.to_str().unwrap(), mode],
        )
        .await
        .unwrap();

        state.plugins.insert(crate::Live::new(process)).await;

        {
            let mut sessions = state.sessions.lock().unwrap();
            sessions.create("turn", "fixture").unwrap();

            for index in 0..if mode == "stream" { 1 } else { 4 } {
                sessions
                    .append(
                        "turn",
                        Message {
                            id: format!("user-{index}"),
                            session: "turn".into(),
                            role: Role::User,
                            sender: Some("tui".into()),
                            content: vec![Content::Text { text: "x".repeat(30 * 1024) }],
                        },
                    )
                    .unwrap();
            }

            sessions.reserve("turn", "owner".into()).unwrap();
        }

        Arc::new(state)
    }

    #[cfg(unix)]
    const TUI_REQUEST_WAIT: Duration = Duration::from_secs(15);

    #[cfg(unix)]
    pub(super) async fn wait_for_tui_request(state: &State, index: usize) {
        let started = state.home.join(format!("started-{index}"));

        tokio::time::timeout(TUI_REQUEST_WAIT, async {
            while !started.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!("the fixture provider did not receive generate request {index} in time")
        });
    }

    #[cfg(unix)]
    async fn advance_tui_time(seconds: u64) {
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(seconds)).await;
        tokio::time::resume();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn failed_compaction_retires_requests_before_reusing_ids() {
        for mode in ["timeout", "deadline", "cancel"] {
            let state = pending_tui_provider(mode).await;
            let compacting = Arc::clone(&state);

            let deadline = tokio::time::Instant::now()
                + Duration::from_secs(if mode == "deadline" { 1 } else { 300 });

            let task = tokio::spawn(async move {
                let provider = compacting.plugins.get("fixture").await.unwrap();
                super::compact_reserved(&compacting, "turn", "owner", &provider, 7, true, deadline)
                    .await
                    .err()
                    .expect("compaction must fail")
            });

            wait_for_tui_request(&state, 0).await;

            if mode == "cancel" {
                crate::cancellation(&state.cancels, "turn").request();
            } else {
                advance_tui_time(if mode == "timeout" { 301 } else { 2 }).await;
            }

            tokio::time::timeout(Duration::from_secs(5), task).await.unwrap().unwrap();

            assert!(state.sessions.lock().unwrap().sessions["turn"].compacted_context.is_none());

            let provider = state.plugins.get("fixture").await.unwrap();

            let reply = tokio::time::timeout(
                Duration::from_secs(5),
                provider.call(krabb_core::types::Request::call(7, "generate", json!({}))),
            )
            .await
            .unwrap()
            .unwrap();

            assert_eq!(reply.result.unwrap()["text"], "fresh answer");

            provider.stop().await.unwrap();
            std::fs::remove_dir_all(&state.home).unwrap();
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn execution_envelopes_are_sent_only_to_clients_that_request_them() {
        for negotiate in [false, true] {
            let state = pending_tui_provider("stream").await;
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
            let (server, _) = listener.accept().await.unwrap();
            let (_, mut output) = server.into_split();
            let answering = Arc::clone(&state);

            let handle = tokio::spawn(async move {
                super::session_answer(
                    &IpcRequest::call(
                        7,
                        "secret",
                        "session.answer",
                        json!({"id":"turn","plugin":"fixture","execution":negotiate}),
                    ),
                    &answering,
                    &mut output,
                )
                .await
            });

            let mut reader = BufReader::new(client);

            let first: IpcResponse =
                tokio::time::timeout(Duration::from_secs(5), jsonl::read(&mut reader, FRAME))
                    .await
                    .unwrap()
                    .unwrap()
                    .unwrap();

            assert_eq!(first.id, 7);

            let event = first.result.unwrap();

            if negotiate {
                assert_eq!(event["event"], krabb_core::execution::ENVELOPE);

                let budget: krabb_core::execution::Envelope =
                    serde_json::from_value(event["budget"].clone()).unwrap();

                budget.validate().unwrap();

                assert_eq!(
                    budget.total_millis,
                    state.config.inference.envelope().as_millis() as u64
                );
            } else {
                assert_eq!(event["event"], "text");
                assert_eq!(event["text"], "started");
            }

            wait_for_tui_request(&state, 0).await;
            crate::cancellation(&state.cancels, "turn").request();
            tokio::time::timeout(Duration::from_secs(5), handle).await.unwrap().unwrap().unwrap();
            state.plugins.get("fixture").await.unwrap().stop().await.unwrap();
            std::fs::remove_dir_all(&state.home).unwrap();
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn automatic_compaction_and_generation_share_the_turn_deadline() {
        let state = pending_tui_provider("budget").await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
        let (server, _) = listener.accept().await.unwrap();
        let (_, mut output) = server.into_split();
        let answering = Arc::clone(&state);

        let handle = tokio::spawn(async move {
            super::session_answer(
                &IpcRequest::call(
                    7,
                    "secret",
                    "session.answer",
                    json!({"id": "turn", "plugin": "fixture"}),
                ),
                &answering,
                &mut output,
            )
            .await
        });

        for index in 0..2 {
            wait_for_tui_request(&state, index).await;
            advance_tui_time(110).await;
            std::fs::write(state.home.join(format!("release-{index}")), "").unwrap();
        }

        wait_for_tui_request(&state, 2).await;
        advance_tui_time(81).await;
        tokio::time::timeout(Duration::from_secs(5), handle).await.unwrap().unwrap().unwrap();

        let mut reader = BufReader::new(client);

        let response = loop {
            let response: IpcResponse = jsonl::read(&mut reader, FRAME).await.unwrap().unwrap();

            if response.result.as_ref().is_some_and(|result| result["done"] == true) {
                break response;
            }

            assert!(response.error.is_none());
            assert_eq!(response.result.unwrap()["event"], "system");
        };

        assert_eq!(response.result.unwrap()["task"]["state"], "waiting");

        {
            let sessions = state.sessions.lock().unwrap();
            let session = &sessions.sessions["turn"];

            assert!(session.compacted_context.is_some());
            assert_eq!(session.messages.len(), 5);
            assert!(
                session.messages.last().unwrap().content[0]
                    .render()
                    .starts_with("The request failed. Its saved task will retry no earlier than ")
            );

            assert_eq!(sessions.tasks.len(), 1);
            assert!(sessions.tasks.values().all(|task| task.result.is_none()));
            let task = sessions.tasks.values().next().unwrap();

            assert_eq!(task.failures, 1);
            assert_eq!(
                task.retry.as_ref().unwrap().failure.kind,
                krabb_core::failure::Kind::TimedOut
            );

            assert!(task.retry.as_ref().unwrap().at > super::super::unix_seconds());

            assert_eq!(session.status, "idle");
            assert!(!session.reservation_active);
        }

        assert!(!state.cancels.lock().unwrap().contains_key("turn"));

        state.plugins.get("fixture").await.unwrap().stop().await.unwrap();
        std::fs::remove_dir_all(&state.home).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_broken_stream_detaches_the_turn_and_still_saves_its_reply() {
        use tokio::io::AsyncWriteExt;

        let state = pending_tui_provider("stream").await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let _client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
        let (server, _) = listener.accept().await.unwrap();
        let (_, mut output) = server.into_split();

        output.shutdown().await.unwrap();

        let cancel = crate::cancellation(&state.cancels, "turn");

        let request = IpcRequest::call(
            7,
            "secret",
            "session.answer",
            json!({"id": "turn", "plugin": "fixture"}),
        );

        let release = async {
            while !state.home.join("started-0").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }

            std::fs::write(state.home.join("release-0"), "").unwrap();
        };

        let (answered, ()) = tokio::time::timeout(Duration::from_secs(10), async {
            tokio::join!(super::session_answer(&request, &state, &mut output), release)
        })
        .await
        .unwrap();

        let _ = answered;

        assert!(!cancel.requested(), "a lost window must not cancel the turn");

        {
            let sessions = state.sessions.lock().unwrap();
            let session = &sessions.sessions["turn"];

            assert_eq!(session.status, "idle");
            assert!(!session.reservation_active);

            let replies = session
                .messages
                .iter()
                .filter(|message| {
                    message.content.iter().any(|item| item.render() == "fresh answer")
                })
                .count();

            assert_eq!(replies, 1, "the reply is saved once for the next window");
        }

        state.plugins.get("fixture").await.unwrap().stop().await.unwrap();
        std::fs::remove_dir_all(&state.home).unwrap();
    }

    #[tokio::test]
    async fn queued_uninstall_allows_reserved_history_but_blocks_new_work() {
        let state = Arc::new(state_at("reserved-history"));

        std::fs::create_dir_all(&state.home).unwrap();

        {
            let mut sessions = state.sessions.lock().unwrap();
            sessions.create("turn", "fixture").unwrap();
            sessions.reserve("turn", "owner".into()).unwrap();
        }

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();

        std::fs::write(state.home.join("ipc.token"), "secret").unwrap();

        std::fs::write(
            state.home.join("ipc.port"),
            listener.local_addr().unwrap().port().to_string(),
        )
        .unwrap();

        let server = tokio::spawn(super::serve(listener, Arc::clone(&state)));
        let turn = state.plugins.lifecycle.read().await;
        let lifecycle = Arc::clone(&state.plugins.lifecycle);
        let uninstall = tokio::spawn(async move { lifecycle.write_owned().await });

        tokio::time::timeout(Duration::from_secs(1), async {
            while state.plugins.lifecycle.try_read().is_ok() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();

        for owner in ["wrong", "owner"] {
            let result = tokio::time::timeout(
                Duration::from_secs(1),
                super::call(
                    &state.home,
                    "session.append_reserved",
                    json!({
                        "id": "turn", "owner": owner,
                        "message": {"id": "approval", "session": "turn", "role": "user",
                                    "content": [{"kind": "text", "text": "/approve"}]}
                    }),
                ),
            )
            .await
            .unwrap();

            assert_eq!(result.is_ok(), owner == "owner");
        }

        assert!(
            tokio::time::timeout(
                Duration::from_millis(100),
                super::call(&state.home, "session.new", json!({"id": "new"})),
            )
            .await
            .is_err()
        );

        assert!(!state.sessions.lock().unwrap().sessions.contains_key("new"));
        assert!(!uninstall.is_finished());

        drop(turn);
        drop(uninstall.await.unwrap());
        state.stop.signal();
        server.await.unwrap().unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn compacts_reserved_history_with_the_selected_model() {
        use std::os::unix::fs::PermissionsExt;

        let state = state_at("session-compact");

        std::fs::create_dir_all(&state.home).unwrap();

        let session_path = test_store_path("session-compact");

        {
            let mut store = state.sessions.lock().unwrap();
            store.create("tui-work", "codex").unwrap();

            for index in 0..4 {
                store
                    .append(
                        "tui-work",
                        Message {
                            id: format!("user-{index}"),
                            session: "tui-work".into(),
                            role: Role::User,
                            sender: Some("tui".into()),
                            content: vec![Content::Text { text: format!("goal {index}") }],
                        },
                    )
                    .unwrap();
                store
                    .append(
                        "tui-work",
                        Message {
                            id: format!("assistant-{index}"),
                            session: "tui-work".into(),
                            role: Role::Assistant,
                            sender: None,
                            content: vec![Content::Text { text: format!("answer {index}") }],
                        },
                    )
                    .unwrap();
            }

            store.reserve("tui-work", "owner".into()).unwrap();
        }

        let binary = PathBuf::from(format!("/tmp/krabb-ipc-compact-{}", std::process::id()));

        let script = r##"#!/bin/sh
while IFS= read -r line; do
    case "$line" in
        *hello*) printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"codex","version":"0.1.0","capabilities":["model"]}}' ;;
        *generate*) touch __STARTED__; while [ ! -e __CONTINUE__ ]; do sleep 0.01; done; printf '%s\n' '{"jsonrpc":"2.0","id":7,"result":{"text":"Keep the user goals and choices.","stop":"stop"}}' ;;
        *shutdown*) printf '%s\n' '{"jsonrpc":"2.0","id":9999,"result":{"ok":true}}'; exit 0 ;;
    esac
done"##;

        let script = script
            .replace("__STARTED__", &state.home.join("started").display().to_string())
            .replace("__CONTINUE__", &state.home.join("continue").display().to_string());

        std::fs::write(&binary, script).unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();

        let process = krabb_core::plugin::Process::start(&binary).await.unwrap();

        state.plugins.insert(crate::Live::new(process)).await;

        let provider = state.plugins.get("codex").await.unwrap();

        let transcript = state.sessions.lock().unwrap().sessions["tui-work"].messages.clone();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
        let (server, _) = listener.accept().await.unwrap();
        let (_, mut output) = server.into_split();

        let request = IpcRequest::call(
            7,
            "secret",
            "session.compact",
            json!({"id": "tui-work", "owner": "owner", "plugin": "codex"}),
        );

        let compact = super::session_compact(&request, &state, &mut output);

        tokio::pin!(compact);

        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                tokio::select! {
                    result = &mut compact => panic!("compaction finished early: {result:?}"),

                    _ = tokio::time::sleep(Duration::from_millis(10)) => {
                        if state.home.join("started").exists() { break; }
                    }
                }
            }
        })
        .await
        .unwrap();

        {
            let mut sessions = state.sessions.lock().unwrap();
            let session = sessions.sessions.get_mut("tui-work").unwrap();
            session.reservation_until = Some(0);

            assert!(session.reservation_active);
        }

        assert!(
            dispatch(
                &IpcRequest::call(8, "secret", "session.reserve", json!({"id": "tui-work"})),
                &state,
            )
            .is_err()
        );

        std::fs::write(state.home.join("continue"), "").unwrap();
        tokio::time::timeout(Duration::from_secs(5), compact).await.unwrap().unwrap();

        let response: IpcResponse =
            jsonl::read(&mut BufReader::new(client), FRAME).await.unwrap().unwrap();

        let response = response.result.unwrap();

        assert_eq!(response["compacted"], true);

        let result = {
            let sessions = state.sessions.lock().unwrap();
            let session = &sessions.sessions["tui-work"];

            assert!(!session.reservation_active);

            super::CompactResult {
                messages: session.compacted_context.clone().unwrap(),
                removed: response["removed"].as_u64().unwrap() as usize,
            }
        };

        assert_eq!(result.removed, 4);
        assert_eq!(result.messages.len(), 5);

        assert_eq!(
            result.messages[0].content[0].render(),
            "Earlier conversation summary:\nKeep the user goals and choices."
        );

        assert_eq!(result.messages[1].id, "user-2");
        assert_eq!(result.messages[4].id, "assistant-3");

        let mut continued = {
            let sessions = state.sessions.lock().unwrap();
            let session = &sessions.sessions["tui-work"];

            assert_eq!(session.messages, transcript);
            assert_eq!(session.compacted_context.as_deref(), Some(result.messages.as_slice()));
            assert_eq!(
                session.compacted_through.as_deref(),
                transcript.last().map(|m| m.id.as_str())
            );

            session.clone()
        };

        let following = Message {
            id: "user-4".into(),
            session: "tui-work".into(),
            role: Role::User,
            sender: Some("tui".into()),
            content: vec![Content::Text { text: "continue".into() }],
        };

        continued.messages.push(following.clone());

        let context = super::model_context(&continued);

        assert_eq!(context.len(), result.messages.len() + 1);
        assert_eq!(context.last(), Some(&following));

        assert!(matches!(
            super::compact_reserved(
                &state,
                "tui-work",
                "owner",
                &provider,
                8,
                false,
                tokio::time::Instant::now() + crate::TURN_LIMIT,
            )
            .await,
            Ok(super::CompactOutcome::AlreadyCompacted)
        ));

        if let Some(plugin) = state.plugins.remove("codex").await {
            plugin.stop().await.unwrap();
        }

        let _ = std::fs::remove_file(binary);
        let _ = std::fs::remove_file(session_path);

        std::fs::remove_dir_all(&state.home).unwrap();
    }

    pub(super) fn test_store_path(label: &str) -> PathBuf {
        let thread = std::thread::current()
            .name()
            .unwrap_or("test")
            .chars()
            .map(|value| if value.is_ascii_alphanumeric() { value } else { '_' })
            .collect::<String>();

        std::env::temp_dir()
            .join(format!("krabb-ipc-test-{}-{thread}-{label}.json", std::process::id()))
    }

    #[tokio::test]
    async fn writes_streamed_text_as_an_ipc_event() {
        let (client_input, mut server_output) = duplex(1024);

        write_stream_notice(
            &mut server_output,
            7,
            super::super::StreamNotice::Text("A streamed reply".into()),
        )
        .await
        .unwrap();

        let response: IpcResponse =
            jsonl::read(&mut BufReader::new(client_input), FRAME).await.unwrap().unwrap();

        assert_eq!(response.id, 7);

        assert_eq!(
            response.result.unwrap(),
            json!({
                "event": "text",
                "text": "A streamed reply"
            })
        );
    }

    #[tokio::test]
    async fn contextual_progress_remains_compatible_with_system_events() {
        let (client_input, mut server_output) = duplex(1024);

        write_stream_notice(
            &mut server_output,
            7,
            super::super::StreamNotice::Progress("I'll verify the release notes.".into()),
        )
        .await
        .unwrap();

        let response: IpcResponse =
            jsonl::read(&mut BufReader::new(client_input), FRAME).await.unwrap().unwrap();

        let result = response.result.unwrap();

        assert_eq!(result["event"], "system");
        assert_eq!(result["text"], "I'll verify the release notes.");
        assert_eq!(result["progress"], true);
    }

    #[tokio::test]
    async fn a_status_line_is_a_system_event_marked_as_status() {
        let (client_input, mut server_output) = duplex(1024);

        write_stream_notice(
            &mut server_output,
            7,
            super::super::StreamNotice::Status("Still working.".into()),
        )
        .await
        .unwrap();

        let response: IpcResponse =
            jsonl::read(&mut BufReader::new(client_input), FRAME).await.unwrap().unwrap();

        assert_eq!(
            response.result.unwrap(),
            json!({"event": "system", "text": "Still working.", "status": true})
        );
    }

    #[tokio::test]
    async fn includes_tool_arguments_in_streamed_approval_events() {
        let (client_input, mut server_output) = duplex(1024);

        write_stream_notice(
            &mut server_output,
            8,
            super::super::StreamNotice::Approval {
                chat: "chat".into(),
                thread: None,
                tool: "shell_run".into(),
                arguments: "{\"command\":\"rm foo\"}".into(),
                command: Some("rm foo".into()),
                text: "Krabb requests approval to run this shell command: rm foo.".into(),
                approve: "approval-id.signature".into(),
                deny: "deny-id.signature".into(),
                always: None,
                deadline: tokio::time::Instant::now(),
            },
        )
        .await
        .unwrap();

        let response: IpcResponse =
            jsonl::read(&mut BufReader::new(client_input), FRAME).await.unwrap().unwrap();

        assert_eq!(
            response.result.unwrap(),
            json!({
                "event": "approval",
                "id": "approval-id",
                "text": "Krabb requests approval to run this shell command: rm foo.",
                "tool": "shell_run",
                "arguments": "{\"command\":\"rm foo\"}",
                "command": "rm foo",
                "always": false
            })
        );
    }

    #[test]
    fn persists_tui_answers_in_the_session_store_before_returning() {
        let state = state_at("tui-answer");
        let path = test_store_path("tui-answer");

        {
            let mut sessions = state.sessions.lock().unwrap();
            sessions.create("tui-work", "model").unwrap();
            sessions
                .append(
                    "tui-work",
                    Message {
                        id: "user-1".into(),
                        session: "tui-work".into(),
                        role: Role::User,
                        sender: Some("tui".into()),
                        content: vec![Content::Text { text: "What is here?".into() }],
                    },
                )
                .unwrap();
        }

        super::persist_client_answer(
            &state,
            "tui-work",
            krabb_core::client::TUI,
            7,
            "The project files are here.",
            None,
        )
        .unwrap();

        let sessions = crate::state::Store::load(path).unwrap();
        let messages = &sessions.sessions["tui-work"].messages;

        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].role, Role::User);
        assert_eq!(messages[1].role, Role::Assistant);

        assert_eq!(
            messages[1].content,
            vec![Content::Text { text: "The project files are here.".into() }]
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn tui_answers_use_configured_workspace_tools() {
        client_workspace(krabb_core::client::TUI, false).await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn tui_worktrees_override_shared_scopes() {
        client_workspace(krabb_core::client::TUI, true).await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn desktop_answers_use_their_own_identity_and_workspace_policy() {
        client_workspace("desktop", false).await;
    }

    #[cfg(unix)]
    async fn client_workspace(client_id: &str, isolated: bool) {
        use krabb_core::plugin::Process;

        let mut state = state_at("tui-workspace-tools");

        let workspace = std::env::temp_dir().join(format!(
            "krabb-ipc-tui-tools-{}-{}",
            std::process::id(),
            std::thread::current().name().unwrap_or("test")
        ));

        let _ = std::fs::remove_dir_all(&workspace);

        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(&state.home).unwrap();
        state.root = workspace.clone();
        state.config.clients.entry(client_id.into()).or_default();

        if isolated {
            let repository = krabb_file::directory(
                &state.home,
                std::path::Path::new("data/workspaces/repository"),
            )
            .unwrap();

            crate::worktree::initialize(&repository).unwrap();

            let policy = state.config.clients.entry(client_id.into()).or_default();

            policy.worktree = true;

            policy.visibility = Some(vec![crate::sharing::Rule {
                data: vec![
                    crate::sharing::Data::Context,
                    crate::sharing::Data::Memory,
                    crate::sharing::Data::Approvals,
                ],
                resources: vec![krabb_core::visibility::Resource::Global],
            }]);
        }

        state.client(client_id).unwrap().tools.store(true, std::sync::atomic::Ordering::Release);

        let provider_script = r#"
count=0
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p')
    case "$line" in
        *'"method":"hello"'*)
            printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"protocol":{"major":0,"minor":1},"id":"fixture","version":"0.1.0","capabilities":["model"]}}'
            ;;
        *'"method":"generate"'*)
            if [ "$count" = 0 ]; then
                count=1
                case "$line" in
                    *'"name":"file_read"'*)
                        printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"text":"","stop":"tool","events":[{"kind":"tool","name":"file_read","args":{"path":"note.txt"},"approve":false}]}}'
                        ;;
                    *)
                        printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"text":"workspace tools were not advertised","stop":"stop"}}'
                        ;;
                esac
            else
                printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"text":"The fixture note was read.","stop":"stop"}}'
            fi
            ;;
        *'"method":"shutdown"'*)
            printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"ok":true}}'
            exit 0
            ;;
    esac
done
"#;

        let tool_script = r#"
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p')
    case "$line" in
        *'"method":"hello"'*)
            printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"protocol":{"major":0,"minor":1},"id":"tools","version":"0.1.0","capabilities":["tool"]}}'
            ;;
        *'"method":"tools/list"'*)
            printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"tools":[{"name":"file_read","description":"Read a fixture file.","schema":{"type":"object","properties":{"path":{"type":"string"}},"required":["path"],"additionalProperties":false}}]}}'
            ;;
        *'"method":"file_read"'* | *'"method":"visible"'*)
            printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"text":"fixture note contents"}}'
            ;;
        *'"method":"shutdown"'*)
            printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"ok":true}}'
            exit 0
            ;;
    esac
done
"#;

        let provider = Process::start_with("sh", ["-c", provider_script]).await.unwrap();
        let tool = Process::start_with("sh", ["-c", tool_script]).await.unwrap();

        state.plugins.insert(crate::Live::new(provider)).await;
        state.plugins.insert(crate::Live::new(tool)).await;

        let session = "tui-tools-smoke";
        let owner = "tui-tools-owner";

        {
            let mut sessions = state.sessions.lock().unwrap();
            sessions.create(session, "fixture").unwrap();
            sessions.reserve(session, owner.into()).unwrap();
            sessions
                .append_reserved(
                    session,
                    owner,
                    Message {
                        id: "user-1".into(),
                        session: session.into(),
                        role: Role::User,
                        sender: Some(client_id.into()),
                        content: vec![Content::Text { text: "Read note.txt.".into() }],
                    },
                )
                .unwrap();
        }

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();

        let address = listener.local_addr().unwrap();
        let client = TcpStream::connect(address).await.unwrap();
        let (server, _) = listener.accept().await.unwrap();
        let (_, mut output) = server.into_split();

        let request = IpcRequest::call(
            7,
            "secret",
            "session.answer",
            json!({"id": session, "plugin": "fixture", "client":client_id}),
        );

        super::session_answer(&request, &state, &mut output).await.unwrap();
        drop(output);

        let mut input = BufReader::new(client);
        let mut final_response = None;

        while let Some(response) = jsonl::read::<IpcResponse>(&mut input, FRAME).await.unwrap() {
            if response.result.as_ref().is_some_and(|result| result["done"] == true) {
                final_response = Some(response);
            }
        }

        let response = final_response.expect("TUI turn should return a final response");

        assert_eq!(response.result.unwrap()["text"], "The fixture note was read.");

        assert_eq!(
            state.sessions.lock().unwrap().sessions[session].source,
            Some(crate::sharing::Principal::Client(client_id.into()))
        );

        let messages = state.sessions.lock().unwrap().sessions[session].messages.clone();

        assert_eq!(messages.len(), 4);
        assert_eq!(messages[2].role, Role::Tool);
        assert_eq!(messages[2].content[0].render(), "fixture note contents");
        assert_eq!(messages[3].content[0].render(), "The fixture note was read.");

        let directory = state.sessions.lock().unwrap().sessions[session].isolated.clone();

        if isolated {
            assert_eq!(
                directory,
                Some(std::fs::canonicalize(&state.home).unwrap().join("worktrees").join(session))
            );
        } else {
            assert!(directory.is_none());
        }

        for (_, plugin) in state.plugins.all().await {
            plugin.stop().await.unwrap();
        }

        let _ = std::fs::remove_dir_all(workspace);
        let _ = std::fs::remove_dir_all(&state.home);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn tui_cancellation_retires_model_responses_before_reusing_request_ids() {
        let state = state_at("tui-model-cancel");
        let _ = std::fs::remove_dir_all(&state.home);

        std::fs::create_dir_all(&state.home).unwrap();

        let script = r#"
import json, pathlib, sys, time
started = pathlib.Path(sys.argv[1]) / 'started'
for line in sys.stdin:
    request = json.loads(line)
    method = request['method']
    if method == 'hello':
        result = {'protocol': {'major': 0, 'minor': 1}, 'id': 'fixture',
                  'version': '0.1.0', 'capabilities': ['model']}
    elif method == 'generate':
        if not started.exists():
            started.touch()
            time.sleep(2)
            text = 'cancelled answer'
        else:
            text = 'fresh answer'
        result = {'text': text, 'stop': 'stop'}
    elif method == 'shutdown':
        break
    else:
        result = {}
    print(json.dumps({'jsonrpc': '2.0', 'id': request['id'], 'result': result}), flush=True)
"#;

        let process = krabb_core::plugin::Process::start_with(
            "python3",
            ["-u", "-c", script, state.home.to_str().unwrap()],
        )
        .await
        .unwrap();

        state.plugins.insert(crate::Live::new(process)).await;
        state.sessions.lock().unwrap().create("model-cancel", "fixture").unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
        let (server, _) = listener.accept().await.unwrap();
        let (_, mut output) = server.into_split();

        let request = IpcRequest::call(
            1,
            "secret",
            "session.answer",
            json!({"id": "model-cancel", "plugin": "fixture"}),
        );

        for turn in 0..2 {
            {
                let mut sessions = state.sessions.lock().unwrap();
                sessions.reserve("model-cancel", "owner".into()).unwrap();
                sessions
                    .append_reserved(
                        "model-cancel",
                        "owner",
                        Message {
                            id: format!("user-{turn}"),
                            session: "model-cancel".into(),
                            role: Role::User,
                            sender: Some("tui".into()),
                            content: vec![Content::Text { text: format!("Prompt {turn}") }],
                        },
                    )
                    .unwrap();
            }

            let answer = super::session_answer(&request, &state, &mut output);

            tokio::pin!(answer);

            if turn == 0 {
                tokio::time::timeout(Duration::from_secs(5), async {
                    loop {
                        tokio::select! {
                            result = &mut answer => panic!("turn finished early: {result:?}"),

                            _ = tokio::time::sleep(Duration::from_millis(10)) => {
                                if state.home.join("started").exists() { break; }
                            }
                        }
                    }
                })
                .await
                .unwrap();

                let cancel =
                    IpcRequest::call(2, "secret", "session.cancel", json!({"id": "model-cancel"}));

                let (response, result) = tokio::join!(cancel_request(&cancel, &state), answer);

                assert_eq!(response.result.unwrap()["status"], "cancelled");

                result.unwrap();
            } else {
                tokio::time::timeout(Duration::from_secs(5), answer).await.unwrap().unwrap();
            }
        }

        let messages = state.sessions.lock().unwrap().sessions["model-cancel"].messages.clone();

        let replies = messages
            .iter()
            .filter(|message| message.role == Role::Assistant)
            .map(|message| message.content[0].render())
            .collect::<Vec<_>>();

        assert_eq!(
            replies,
            ["Task cancelled. This does not undo effects of earlier actions.", "fresh answer"]
        );

        drop(client);
        state.plugins.get("fixture").await.unwrap().stop().await.unwrap();
        std::fs::remove_dir_all(&state.home).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn tui_cancellation_stops_an_approved_host_shell_before_acknowledging() {
        let mut state = state_at("tui-shell-cancel");
        let _ = std::fs::remove_dir_all(&state.home);

        std::fs::create_dir_all(&state.home).unwrap();
        state.root = state.home.clone();
        state.config.approval = "prompt".into();
        state
            .client(krabb_core::client::TUI)
            .unwrap()
            .tools
            .store(true, std::sync::atomic::Ordering::Release);

        state
            .client(krabb_core::client::TUI)
            .unwrap()
            .shell
            .store(true, std::sync::atomic::Ordering::Release);

        let script = r#"
import json, os, subprocess, sys

role, root = sys.argv[1:]

for line in sys.stdin:
    request = json.loads(line)
    if "id" not in request:
        continue
    method = request["method"]
    if method == "hello":
        result = {"protocol": {"major": 0, "minor": 1}, "id": role,
                  "version": "0.1.0", "capabilities": ["model" if role == "fixture" else "tool"]}
    elif method == "generate":
        result = {"text": "", "stop": "tool", "events": [{"kind": "tool", "name": "shell_run",
                  "args": {"command": "touch started; sleep 2; echo changed > result"},
                  "approve": True}]}
    elif method == "tools/list" and role == "browser":
        result = {"tools": []}
    elif method == "tools/list":
        result = {"tools": [{"name": "shell_run", "description": "Run a fixture shell command.",
                  "schema": {"type": "object", "properties": {"command": {"type": "string"}},
                             "required": ["command"], "additionalProperties": False}}]}
    elif method == "shell_run":
        assert request["params"]["approve"] is True
        subprocess.run(request["params"]["command"], shell=True, cwd=root, preexec_fn=os.setpgrp)
        result = {"text": "finished"}
    elif method == "shutdown":
        break
    else:
        result = {"pid": os.getpid()}
    print(json.dumps({"jsonrpc": "2.0", "id": request["id"], "result": result}), flush=True)
"#;

        for role in ["fixture", "tools", "browser"] {
            let process = krabb_core::plugin::Process::start_with(
                "python3",
                ["-u", "-c", script, role, state.home.to_str().unwrap()],
            )
            .await
            .unwrap();

            state.plugins.insert(crate::Live::new(process)).await;
        }

        let browser = state.plugins.get("browser").await.unwrap();

        let identity = browser
            .call(krabb_core::types::Request::call(80, "identity", json!({})))
            .await
            .unwrap()
            .result;

        {
            let mut sessions = state.sessions.lock().unwrap();
            sessions.create("shell-cancel", "fixture").unwrap();
            sessions.reserve("shell-cancel", "owner".into()).unwrap();
            sessions
                .append_reserved(
                    "shell-cancel",
                    "owner",
                    Message {
                        id: "user-1".into(),
                        session: "shell-cancel".into(),
                        role: Role::User,
                        sender: Some("tui".into()),
                        content: vec![Content::Text { text: "Run the shell command.".into() }],
                    },
                )
                .unwrap();
        }

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();

        let client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
        let (server, _) = listener.accept().await.unwrap();
        let (_, mut output) = server.into_split();
        let state = Arc::new(state);
        let answering = Arc::clone(&state);

        let turn = tokio::spawn(async move {
            let request = IpcRequest::call(
                7,
                "secret",
                "session.answer",
                json!({"id": "shell-cancel", "plugin": "fixture"}),
            );

            super::session_answer(&request, &answering, &mut output).await.unwrap();
        });

        let approval = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Some(approval) = state.pending.lock().await.list().unwrap().first() {
                    break approval.id.clone();
                }

                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        {
            let mut sessions = state.sessions.lock().unwrap();
            let session = sessions.sessions.get_mut("shell-cancel").unwrap();
            session.reservation_until = Some(0);

            assert!(session.reservation_active);
            assert!(session.has_live_tui_reservation());
        }

        assert!(
            dispatch(
                &IpcRequest::call(81, "secret", "session.reserve", json!({"id": "shell-cancel"})),
                &state,
            )
            .is_err()
        );

        assert!(
            dispatch(
                &IpcRequest::call(
                    82,
                    "secret",
                    "session.release",
                    json!({"id": "shell-cancel", "owner": "owner"}),
                ),
                &state,
            )
            .is_err()
        );

        let approved = approval_resolve(
            &IpcRequest::call(
                8,
                "secret",
                "approval.resolve",
                json!({"id": approval, "approved": true}),
            ),
            &state,
        )
        .await;

        assert_eq!(approved.result.unwrap()["approved"], true);

        tokio::time::timeout(Duration::from_secs(5), async {
            while !state.home.join("started").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        let response = cancel_request(
            &IpcRequest::call(9, "secret", "session.cancel", json!({"id": "shell-cancel"})),
            &state,
        )
        .await;

        assert_eq!(response.result.unwrap()["status"], "cancelled");

        tokio::time::timeout(Duration::from_secs(5), turn).await.unwrap().unwrap();
        tokio::time::sleep(Duration::from_millis(2200)).await;

        assert!(!state.sessions.lock().unwrap().sessions["shell-cancel"].reservation_active);
        assert!(!state.home.join("result").exists());

        assert_eq!(
            browser
                .call(krabb_core::types::Request::call(83, "identity", json!({})))
                .await
                .unwrap()
                .result,
            identity
        );

        drop(client);

        for (_, plugin) in state.plugins.all().await {
            plugin.stop().await.unwrap();
        }

        std::fs::remove_dir_all(&state.home).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn proxies_only_supported_capability_calls() {
        use std::os::unix::fs::PermissionsExt;

        let state = state_at("capability-call");
        let binary = PathBuf::from(format!("/tmp/krabb-ipc-capability-{}", std::process::id()));

        let script = r#"#!/bin/sh

while IFS= read -r line; do id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p'); case "$line" in *'"method":"hello"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"protocol":{"major":0,"minor":1},"id":"scheduler","version":"0.1.0","capabilities":["scheduler"]}}' ;; *'"method":"list"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"items":[{"id":7,"text":"scheduled task"}]}}' ;; *'"method":"run"'*|*'"method":"retry"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"id":7,"status":"active"}}' ;; *'"method":"shutdown"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"ok":true}}'; exit 0 ;; esac; done"#;

        std::fs::write(&binary, script).unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();

        let process = krabb_core::plugin::Process::start(&binary).await.unwrap();

        state.plugins.insert(crate::Live::new(process)).await;

        let response = capability_call(
            &IpcRequest::call(
                1,
                "secret",
                "capability.call",
                json!({"service": "scheduler", "method": "list", "params": {}}),
            ),
            &state,
        )
        .await;

        assert_eq!(response.result.unwrap()["items"][0]["id"], 7);

        for (id, method) in [(4, "run"), (5, "retry")] {
            let response = capability_call(
                &IpcRequest::call(
                    id,
                    "secret",
                    "capability.call",
                    json!({"service": "scheduler", "method": method, "params": {}}),
                ),
                &state,
            )
            .await;

            assert_eq!(response.result.unwrap()["status"], "active");
        }

        let denied = capability_call(
            &IpcRequest::call(
                2,
                "secret",
                "capability.call",
                json!({"service": "scheduler", "method": "due", "params": {}}),
            ),
            &state,
        )
        .await;

        assert_eq!(denied.error.unwrap().code, -32602);

        let bad_service = capability_call(
            &IpcRequest::call(
                3,
                "secret",
                "capability.call",
                json!({"service": "tools", "method": "execute", "params": {}}),
            ),
            &state,
        )
        .await;

        assert_eq!(bad_service.error.unwrap().code, -32602);

        if let Some(plugin) = state.plugins.remove("scheduler").await {
            plugin.stop().await.unwrap();
        }

        let _ = std::fs::remove_file(binary);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn proxies_value_and_structured_data_operations_to_the_sqlite_store() {
        let state = state_at("sqlite-capability-call");
        let script = r#"while IFS= read -r line; do id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p'); case "$line" in *hello*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"protocol":{"major":0,"minor":1},"id":"sqlite","version":"0.1.0","capabilities":["store"]}}' ;; *put*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"ok":true}}' ;; *get*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"found":true,"value":"stored"}}' ;; *delete*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"deleted":true}}' ;; *data*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"items":[]}}' ;; *shutdown*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"ok":true}}'; exit 0 ;; esac; done"#;
        let process = krabb_core::plugin::Process::start_with("sh", ["-c", script]).await.unwrap();

        state.plugins.insert(crate::Live::new(process)).await;

        for (id, method, expected) in [
            (1, "put", serde_json::json!({"ok": true})),
            (2, "get", serde_json::json!({"found": true, "value": "stored"})),
            (3, "delete", serde_json::json!({"deleted": true})),
            (4, "data", serde_json::json!({"items": []})),
        ] {
            let response = capability_call(
                &IpcRequest::call(
                    id,
                    "secret",
                    "capability.call",
                    json!({"service": "sqlite", "method": method, "params": {"key": "tui:default:item"}}),
                ),
                &state,
            )
            .await;

            assert_eq!(response.result.unwrap(), expected);
        }

        let denied = capability_call(
            &IpcRequest::call(
                5,
                "secret",
                "capability.call",
                json!({"service": "sqlite", "method": "enqueue", "params": {}}),
            ),
            &state,
        )
        .await;

        assert_eq!(denied.error.unwrap().code, -32602);

        for (_, plugin) in state.plugins.all().await {
            plugin.stop().await.unwrap();
        }

        let _ = std::fs::remove_dir_all(state.home);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn uninstall_settles_channel_turns_before_guarding_and_removing() {
        let state = Arc::new(state_at("uninstall-turn"));

        std::fs::create_dir_all(&state.home).unwrap();

        let script = r#"import json, pathlib, sys, time
name, root = sys.argv[1], pathlib.Path(sys.argv[2])
first = True
for line in sys.stdin:
    request = json.loads(line)
    method = request['method']
    result = {'ok': True}
    error = None
    if method == 'hello':
        result = {'id': name, 'version': '0.1.0', 'protocol': {'major': 0, 'minor': 1}, 'capabilities': ['channel' if name == 'telegram' else 'model']}
    elif method == 'poll':
        result = {'events': [{'id': 1, 'chat': 7, 'private': True, 'sender': 8, 'text': 'hi'}] if first else []}
        first = False
        time.sleep(0.01)
    elif method == 'generate':
        (root / 'ready').touch()
        while not (root / 'release').exists():
            time.sleep(0.01)
        result = {'text': 'reply', 'stop': 'stop'}
    elif method == 'send':
        error = {'code': -32000, 'message': 'delivery uncertain'}
    elif method == 'shutdown':
        break
    response = {'jsonrpc': '2.0', 'id': request['id']}
    response['error' if error else 'result'] = error or result
    print(json.dumps(response), flush=True)
"#;

        for id in ["telegram", "codex"] {
            let process = crate::Process::start_with(
                "python3",
                ["-c", script, id, state.home.to_str().unwrap()],
            )
            .await
            .unwrap();

            state.plugins.insert(crate::Live::new(process)).await;
        }

        let plugin = state.home.join("plugins/telegram");
        let binary = plugin.join("bin").join(crate::plugin_name("telegram"));

        std::fs::create_dir_all(binary.parent().unwrap()).unwrap();
        std::fs::write(&binary, "fixture").unwrap();

        let entry = crate::Entry {
            source: "test".into(),
            revision: "local".into(),
            pinned: false,
            default: false,
            hash: String::new(),
            version: "0.1.0".into(),
            protocol: krabb_core::types::Protocol::CURRENT,
            capabilities: vec!["channel".into()],
            permissions: Vec::new(),
            variables: Vec::new(),
            settings: Vec::new(),
            linked: false,
            commands: Vec::new(),
            state: None,
        };

        crate::save_lock_at(
            &state.home,
            &crate::Lock { plugins: BTreeMap::from([("telegram".into(), entry)]) },
        )
        .unwrap();

        let bridge_state = Arc::clone(&state);

        let bridge = tokio::spawn(async move {
            crate::bridge(
                &bridge_state.plugins,
                "telegram",
                "codex",
                "test",
                Arc::clone(&bridge_state.sessions),
                Arc::clone(&bridge_state.stop),
                Arc::clone(&bridge_state.cancels),
                BTreeMap::new(),
                crate::ApprovalMode::Off,
            )
            .await
            .unwrap();
        });

        tokio::time::timeout(Duration::from_secs(5), async {
            while !state.home.join("ready").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        assert!(state.sessions.lock().unwrap().outbox.is_empty());

        let removal_state = Arc::clone(&state);

        let removal = tokio::spawn(async move {
            super::uninstall(
                &IpcRequest::call(1, "secret", "plugin.uninstall", json!({"id": "telegram"})),
                &removal_state,
            )
            .await
        });

        tokio::time::timeout(Duration::from_secs(2), async {
            while state.plugins.lifecycle.try_read().is_ok() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();

        assert!(!removal.is_finished());
        assert!(binary.exists());

        std::fs::write(state.home.join("release"), "").unwrap();

        let response =
            tokio::time::timeout(Duration::from_secs(5), removal).await.unwrap().unwrap();

        assert!(response.error.unwrap().message.contains("deliveries are pending or uncertain"));
        assert!(state.plugins.get("telegram").await.is_some());
        assert!(binary.exists());

        let response = super::uninstall(
            &IpcRequest::call(
                2,
                "secret",
                "plugin.uninstall",
                json!({"id": "telegram", "force": true}),
            ),
            &state,
        )
        .await;

        assert!(response.error.is_none(), "{:?}", response.error);
        assert_eq!(response.result.unwrap()["status"], "uninstalled");
        assert!(state.plugins.get("telegram").await.is_none());
        assert!(!binary.exists());
        assert!(state.sessions.lock().unwrap().outbox.is_empty());
        assert!(state.sessions.lock().unwrap().dead.is_empty());

        state.stop.signal();
        tokio::time::timeout(Duration::from_secs(2), bridge).await.unwrap().unwrap();

        for (_, plugin) in state.plugins.all().await {
            plugin.stop().await.unwrap();
        }

        let _ = std::fs::remove_dir_all(&state.home);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn loads_a_plugin_into_the_running_registry() {
        use std::os::unix::fs::PermissionsExt;

        let state = state_at("plugin-load");
        let home = state.home.clone();
        let plugin = state.home.join("plugins/tools");
        let binary = plugin.join("bin/krabb-plugin-tools");
        let _ = std::fs::remove_dir_all(&home);

        std::fs::create_dir_all(binary.parent().unwrap()).unwrap();

        std::fs::write(
            plugin.join("krabb-plugin.toml"),
            "id = 'tools'\nversion = '0.1.0'\nprotocol = { major = 0, minor = 1 }\ncapabilities = ['tool']\n",
        )
        .unwrap();

        std::fs::write(
            &binary,
            "#!/bin/sh\nwhile IFS= read -r line; do case \"$line\" in *hello*) printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocol\":{\"major\":0,\"minor\":1},\"id\":\"tools\",\"version\":\"0.1.0\",\"capabilities\":[\"tool\"]}}' ;; *shutdown*) printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"ok\":true}}'; exit 0 ;; esac; done\n",
        )
        .unwrap();

        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();

        let entry = crate::Entry {
            source: "test".into(),
            revision: "local".into(),
            pinned: false,
            default: false,
            hash: crate::digest(&plugin.join("krabb-plugin.toml"), &binary).unwrap(),
            version: "0.1.0".into(),
            protocol: krabb_core::types::Protocol::CURRENT,
            capabilities: vec!["tool".into()],
            permissions: Vec::new(),
            variables: Vec::new(),
            settings: Vec::new(),
            linked: false,
            commands: Vec::new(),
            state: None,
        };

        crate::save_lock_at(
            &state.home,
            &crate::Lock { plugins: BTreeMap::from([("tools".into(), entry)]) },
        )
        .unwrap();

        let request = IpcRequest::call(1, "secret", "plugin.load", json!({"id": "tools"}));

        let response = load(&request, &state).await;

        assert!(response.error.is_none(), "{:?}", response.error);
        assert_eq!(response.result.unwrap()["loaded"], true);

        let loaded = state.plugins.get("tools").await.unwrap();

        assert_eq!(loaded.hello.id, "tools");

        let request = IpcRequest::call(2, "secret", "plugin.active", json!({}));
        let response = active(&request, &state).await;

        assert_eq!(response.result.unwrap()["items"], json!(["tools"]));

        let request = IpcRequest::call(2, "secret", "status.report", json!({}));
        let report = super::status_report(&request, &state).await.result.unwrap();
        let text = report["text"].as_str().unwrap();

        assert!(text.starts_with(&format!("Krabb {}", crate::VERSION)), "{text}");
        assert!(text.contains("├─ Runtime: running"), "{text}");
        assert!(text.contains("tools: ready"), "{text}");

        state.plugins.detached.write().await.insert("telegram".into());

        let response = active(&request, &state).await;

        assert_eq!(response.result.unwrap()["detached"], json!(["telegram"]));

        let request = IpcRequest::call(2, "secret", "plugin.setup", json!({"id": "tools"}));

        assert_eq!(super::setup(&request, &state).await.error.unwrap().code, -32602);

        let credentials = home.join("credentials.json");

        crate::save_file(&credentials, br#"{"KRABB_SETUP_TEST":"synthetic"}"#).unwrap();

        let request = IpcRequest::call(
            2,
            "secret",
            "plugin.setup",
            json!({"id": "tools", "credentials": home.join("different.json")}),
        );

        assert!(super::setup(&request, &state).await.error.is_some());

        let mut manifest = crate::read_manifest_checked(&plugin).unwrap();

        manifest.variables = vec!["KRABB_SETUP_TEST".into()];

        manifest.settings =
            vec![crate::setup::Setting { name: "KRABB_SETUP_TEST_SETTING".into(), default: None }];

        crate::credentials::save(
            &credentials,
            &home.join("credentials.key"),
            BTreeMap::from([("KRABB_SETUP_TEST_SETTING".into(), "saved-setting".into())]),
            Some(false),
        )
        .unwrap();

        let script = std::fs::read_to_string(&binary).unwrap().replacen(
            "#!/bin/sh\n",
            "#!/bin/sh\n[ \"$KRABB_SETUP_TEST_SETTING\" = saved-setting ] || exit 1\n",
            1,
        );

        std::fs::write(&binary, script).unwrap();
        std::fs::write(plugin.join("krabb-plugin.toml"), toml::to_string(&manifest).unwrap())
            .unwrap();
        let mut lock = crate::load_lock_at(&home).unwrap();

        let entry = lock.plugins.get_mut("tools").unwrap();

        entry.variables = manifest.variables;
        entry.settings = manifest.settings;
        entry.hash = crate::digest(&plugin.join("krabb-plugin.toml"), &binary).unwrap();
        crate::save_lock_at(&home, &lock).unwrap();

        let request = IpcRequest::call(
            2,
            "secret",
            "plugin.setup",
            json!({"id": "tools", "credentials": credentials.canonicalize().unwrap()}),
        );

        let response = super::setup(&request, &state).await;

        assert!(response.error.is_none(), "{:?}", response.error);
        assert_eq!(response.result.unwrap()["loaded"], true);

        let request = IpcRequest::call(2, "secret", "plugin.unload", json!({"id": "tools"}));
        let response = unload(&request, &state).await;

        assert_eq!(response.result.unwrap()["unloaded"], true);
        assert!(state.plugins.get("tools").await.is_none());

        let request = IpcRequest::call(3, "secret", "plugin.active", json!({}));
        let response = active(&request, &state).await;

        assert_eq!(response.result.unwrap()["items"], json!([]));

        let _ = std::fs::remove_dir_all(home);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn loads_model_provider_without_prechecking_credentials() {
        use std::os::unix::fs::PermissionsExt;

        let state = state_at("model-load-without-credentials");
        let home = state.home.clone();
        let plugin = state.home.join("plugins/codex");
        let binary = plugin.join("bin/krabb-plugin-codex");
        let _ = std::fs::remove_dir_all(&home);

        std::fs::create_dir_all(binary.parent().unwrap()).unwrap();

        std::fs::write(
            plugin.join("krabb-plugin.toml"),
            "id = 'codex'\nversion = '0.1.0'\nprotocol = { major = 0, minor = 1 }\ncapabilities = ['model']\n",
        )
        .unwrap();

        std::fs::write(
            &binary,
            "#!/bin/sh\nwhile IFS= read -r line; do case \"$line\" in *hello*) printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocol\":{\"major\":0,\"minor\":1},\"id\":\"codex\",\"version\":\"0.1.0\",\"capabilities\":[\"model\"]}}' ;; *shutdown*) printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"ok\":true}}'; exit 0 ;; esac; done\n",
        )
        .unwrap();

        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();

        let entry = crate::Entry {
            source: "test".into(),
            revision: "local".into(),
            pinned: false,
            default: false,
            hash: crate::digest(&plugin.join("krabb-plugin.toml"), &binary).unwrap(),
            version: "0.1.0".into(),
            protocol: krabb_core::types::Protocol::CURRENT,
            capabilities: vec!["model".into()],
            permissions: Vec::new(),
            variables: Vec::new(),
            settings: Vec::new(),
            linked: false,
            commands: Vec::new(),
            state: None,
        };

        crate::save_lock_at(
            &state.home,
            &crate::Lock { plugins: BTreeMap::from([("codex".into(), entry)]) },
        )
        .unwrap();

        let request = IpcRequest::call(1, "secret", "plugin.load", json!({"id": "codex"}));
        let response = load(&request, &state).await;

        assert!(response.error.is_none(), "{:?}", response.error);
        assert_eq!(response.result.unwrap()["loaded"], true);

        let loaded = state.plugins.get("codex").await.unwrap();

        assert!(loaded.supports(super::Capability::Model));

        if let Some(plugin) = state.plugins.remove("codex").await {
            plugin.stop().await.unwrap();
        }

        let _ = std::fs::remove_dir_all(home);
    }

    #[tokio::test]
    async fn a_retried_append_saves_the_message_once() {
        let state = state();

        dispatch(&IpcRequest::call(1, "secret", "session.new", json!({"id": "one"})), &state)
            .unwrap();

        let message = Message {
            id: "one-user-1".into(),
            session: "one".into(),
            role: Role::User,
            sender: Some("tui".into()),
            content: vec![Content::Text { text: "hello".into() }],
        };

        for id in [2, 3] {
            let request = IpcRequest::call(
                id,
                "secret",
                "session.append",
                json!({"id": "one", "message": message}),
            );

            assert_eq!(dispatch(&request, &state).unwrap().result.unwrap()["saved"], true);
        }

        let saved = state.sessions.lock().unwrap().sessions["one"].messages.len();

        assert_eq!(saved, 1);
    }

    #[tokio::test]
    async fn appends_report_history_others_added_and_refuse_a_reused_identity() {
        let state = state();

        dispatch(&IpcRequest::call(1, "secret", "session.new", json!({"id": "one"})), &state)
            .unwrap();

        let message = |id: &str, text: &str| Message {
            id: id.into(),
            session: "one".into(),
            role: Role::User,
            sender: Some("tui".into()),
            content: vec![Content::Text { text: text.into() }],
        };

        let append = |message: Message, after: Option<&str>| {
            let params = json!({"id": "one", "message": message, "after": after});

            dispatch(&IpcRequest::call(2, "secret", "session.append", params), &state)
        };

        append(message("seen", "from the tui"), None).unwrap();
        append(message("telegram-1", "from a channel"), None).unwrap();
        append(message("telegram-2", "from a channel again"), None).unwrap();

        let saved = append(message("late", "back from a disconnect"), Some("seen")).unwrap();

        assert_eq!(saved.result.unwrap()["concurrent"], 2);

        // A retry of the same message is still idempotent, while another one under its
        // identity is refused instead of answered with the saved copy.

        assert!(append(message("late", "back from a disconnect"), Some("seen")).is_ok());

        let error = append(message("late", "something else"), None).unwrap_err();

        assert_eq!(error.to_string(), krabb_core::types::MESSAGE_CONFLICT);
        assert_eq!(state.sessions.lock().unwrap().sessions["one"].messages.len(), 4);
    }

    #[tokio::test]
    async fn dispatches_authenticated_session_calls() {
        let state = state();
        let status = dispatch(&IpcRequest::call(0, "secret", "status", json!({})), &state).unwrap();
        let status = status.result.unwrap();

        assert_eq!(status["sessions"], 0);
        assert!(status["plugins"].is_array());
        assert_eq!(status["approval"], "off");

        let new =
            dispatch(&IpcRequest::call(1, "secret", "session.new", json!({"id": "one"})), &state)
                .unwrap();

        assert_eq!(new.result.unwrap()["id"], "one");

        let ensured = dispatch(
            &IpcRequest::call(
                21,
                "secret",
                "session.ensure",
                json!({"id": "terminal", "model": "test-model"}),
            ),
            &state,
        )
        .unwrap();

        assert_eq!(ensured.result.unwrap()["id"], "terminal");

        let ensured = dispatch(
            &IpcRequest::call(
                22,
                "secret",
                "session.ensure",
                json!({"id": "terminal", "model": "ignored-model"}),
            ),
            &state,
        )
        .unwrap();

        assert_eq!(ensured.result.unwrap()["id"], "terminal");

        let reserved = dispatch(
            &IpcRequest::call(25, "secret", "session.reserve", json!({"id": "terminal"})),
            &state,
        )
        .unwrap();

        let owner = reserved.result.unwrap()["owner"].as_str().unwrap().to_owned();

        let renewed = dispatch(
            &IpcRequest::call(
                29,
                "secret",
                "session.renew",
                json!({"id": "terminal", "owner": owner}),
            ),
            &state,
        )
        .unwrap();

        assert_eq!(renewed.result.unwrap()["renewed"], true);

        assert!(
            dispatch(
                &IpcRequest::call(26, "secret", "session.reserve", json!({"id": "terminal"})),
                &state,
            )
            .is_err()
        );

        let message = Message {
            id: "terminal-user-1".into(),
            session: "terminal".into(),
            role: Role::User,
            sender: Some("tui".into()),
            content: vec![Content::Text { text: "hello".into() }],
        };

        let appended = dispatch(
            &IpcRequest::call(
                23,
                "secret",
                "session.append_reserved",
                json!({"id": "terminal", "owner": owner, "message": message}),
            ),
            &state,
        )
        .unwrap();

        assert_eq!(appended.result.unwrap()["saved"], true);

        let terminal = dispatch(
            &IpcRequest::call(24, "secret", "session.get", json!({"id": "terminal"})),
            &state,
        )
        .unwrap()
        .result
        .unwrap();

        assert_eq!(terminal["messages"][0]["content"][0]["text"], "hello");
        assert_eq!(terminal["status"], "working");

        assert!(
            dispatch(
                &IpcRequest::call(
                    27,
                    "secret",
                    "session.append",
                    json!({
                        "id": "terminal",
                        "message": {
                            "id": "terminal-user-2",
                            "session": "terminal",
                            "role": "user",
                            "sender": "tui",
                            "content": [{"type": "text", "text": "second"}]
                        }
                    })
                ),
                &state,
            )
            .is_err()
        );

        let released = dispatch(
            &IpcRequest::call(
                28,
                "secret",
                "session.release",
                json!({"id": "terminal", "owner": owner}),
            ),
            &state,
        )
        .unwrap();

        assert_eq!(released.result.unwrap()["released"], true);

        let invalid_message = Message {
            id: "terminal-tool-1".into(),
            session: "terminal".into(),
            role: Role::Tool,
            sender: None,
            content: vec![Content::Text { text: "untrusted".into() }],
        };

        assert!(
            dispatch(
                &IpcRequest::call(
                    25,
                    "secret",
                    "session.append",
                    json!({"id": "terminal", "message": invalid_message}),
                ),
                &state,
            )
            .is_err()
        );

        state.sessions.lock().unwrap().set_status("terminal", "working").unwrap();

        assert!(
            dispatch(
                &IpcRequest::call(26, "secret", "session.clear", json!({"id": "terminal"}),),
                &state,
            )
            .is_err()
        );

        state.sessions.lock().unwrap().set_status("terminal", "idle").unwrap();

        let cleared = dispatch(
            &IpcRequest::call(27, "secret", "session.clear", json!({"id": "terminal"})),
            &state,
        )
        .unwrap();

        assert_eq!(cleared.result.unwrap()["cleared"], true);

        let terminal = dispatch(
            &IpcRequest::call(28, "secret", "session.get", json!({"id": "terminal"})),
            &state,
        )
        .unwrap()
        .result
        .unwrap();

        assert!(terminal["messages"].as_array().unwrap().is_empty());

        let list =
            dispatch(&IpcRequest::call(2, "secret", "session.list", json!({})), &state).unwrap();

        assert_eq!(list.result.unwrap()["items"][0]["id"], "one");

        let get =
            dispatch(&IpcRequest::call(3, "secret", "session.get", json!({"id": "one"})), &state)
                .unwrap();

        assert_eq!(get.result.unwrap()["model"], "unset");

        let model = dispatch(
            &IpcRequest::call(
                4,
                "secret",
                "session.model",
                json!({"id": "one", "model": "test-model"}),
            ),
            &state,
        )
        .unwrap();

        assert_eq!(model.result.unwrap()["model"], "test-model");

        let get = |id, params| {
            dispatch(&IpcRequest::call(id, "secret", "session.get", params), &state)
                .unwrap()
                .result
                .unwrap()
        };

        let full = get(40, json!({"id": "one"}));
        let revision = full["revision"].as_str().unwrap().to_owned();

        assert_eq!(full["model"], "test-model");

        let unchanged = get(41, json!({"id": "one", "revision": revision}));

        assert_eq!(unchanged["unchanged"], true);
        assert!(unchanged.get("messages").is_none());

        let stale = get(42, json!({"id": "one", "revision": "0000000000000000"}));

        assert!(stale["messages"].is_array());
        assert_eq!(stale["revision"], full["revision"]);

        state.sessions.lock().unwrap().set_status("one", "working").unwrap();

        let changed = get(43, json!({"id": "one", "revision": revision}));

        assert!(changed["messages"].is_array());
        assert_ne!(changed["revision"], full["revision"]);

        state.sessions.lock().unwrap().set_status("one", "idle").unwrap();

        let fork = dispatch(
            &IpcRequest::call(
                5,
                "secret",
                "session.fork",
                json!({"source": "one", "target": "copy"}),
            ),
            &state,
        )
        .unwrap();

        assert_eq!(fork.result.unwrap()["id"], "copy");

        state.sessions.lock().unwrap().set_status("one", "working").unwrap();

        assert!(
            dispatch(
                &IpcRequest::call(6, "secret", "session.delete", json!({"id": "one"})),
                &state,
            )
            .is_err()
        );

        state.sessions.lock().unwrap().set_status("one", "idle").unwrap();

        let cancelled = cancel_request(
            &IpcRequest::call(6, "secret", "session.cancel", json!({"id": "copy"})),
            &state,
        )
        .await;

        assert_eq!(cancelled.result.unwrap()["status"], "cancelled");

        let deleted = dispatch(
            &IpcRequest::call(6, "secret", "session.delete", json!({"id": "copy"})),
            &state,
        )
        .unwrap();

        assert_eq!(deleted.result.unwrap()["id"], "copy");

        assert_eq!(
            dispatch(&IpcRequest::call(7, "secret", "unknown", json!({})), &state)
                .unwrap()
                .error
                .unwrap()
                .code,
            -32601
        );

        assert!(
            dispatch(&IpcRequest::call(8, "secret", "session.get", json!({})), &state).is_err()
        );

        assert!(
            dispatch(
                &IpcRequest::call(9, "secret", "session.get", json!({"id": "missing"})),
                &state
            )
            .is_err()
        );

        assert!(
            dispatch(&IpcRequest::call(10, "secret", "session.new", json!({})), &state).is_err()
        );

        assert!(
            dispatch(
                &IpcRequest::call(11, "secret", "session.new", json!({"id": "bad_id"})),
                &state
            )
            .is_err()
        );

        assert!(
            dispatch(&IpcRequest::call(12, "secret", "session.new", json!({"id": "one"})), &state)
                .is_err()
        );

        assert!(
            dispatch(
                &IpcRequest::call(
                    13,
                    "secret",
                    "session.fork",
                    json!({"source": "missing", "target": "new"})
                ),
                &state
            )
            .is_err()
        );

        assert!(
            cancel_request(
                &IpcRequest::call(14, "secret", "session.cancel", json!({"id": "missing"})),
                &state,
            )
            .await
            .error
            .is_some()
        );

        assert!(
            dispatch(
                &IpcRequest::call(16, "secret", "session.fork", json!({"target": "new"})),
                &state,
            )
            .is_err()
        );

        assert!(
            dispatch(
                &IpcRequest::call(17, "secret", "session.fork", json!({"source": "one"})),
                &state,
            )
            .is_err()
        );

        assert!(
            cancel_request(&IpcRequest::call(18, "secret", "session.cancel", json!({})), &state,)
                .await
                .error
                .is_some()
        );

        assert!(
            dispatch(&IpcRequest::call(19, "secret", "session.model", json!({})), &state,).is_err()
        );

        assert!(
            dispatch(
                &IpcRequest::call(20, "secret", "session.model", json!({"id": "one"})),
                &state,
            )
            .is_err()
        );

        assert!(
            dispatch(
                &IpcRequest::call(
                    21,
                    "secret",
                    "session.model",
                    json!({"id": "one", "model": ""}),
                ),
                &state,
            )
            .is_err()
        );

        let shutdown =
            dispatch(&IpcRequest::call(15, "secret", "shutdown", json!({})), &state).unwrap();

        assert_eq!(shutdown.result.unwrap()["ok"], true);
    }

    #[test]
    fn daemon_reservations_end_on_drop_and_do_not_survive_reload() {
        let state = state_at("owned-reservation");

        {
            let mut sessions = state.sessions.lock().unwrap();
            sessions.create("terminal", "fixture").unwrap();
            sessions.reserve("terminal", "owner".into()).unwrap();
        }

        assert!(super::Reservation::acquire(&state, "terminal", "other").is_err());

        let reservation = super::Reservation::acquire(&state, "terminal", "owner").unwrap();

        assert!(super::Reservation::acquire(&state, "terminal", "owner").is_err());

        {
            let mut sessions = state.sessions.lock().unwrap();
            sessions.sessions.get_mut("terminal").unwrap().reservation_until = Some(0);
            sessions.recover_reservations().unwrap();
            sessions.phase("terminal", "unsafe").unwrap();

            assert!(sessions.reserve("terminal", "other".into()).is_err());
            assert_eq!(sessions.sessions["terminal"].status, "working");
        }

        let mut reloaded = Store::load(test_store_path("owned-reservation")).unwrap();

        reloaded.recover_reservations().unwrap();

        assert_eq!(reloaded.sessions["terminal"].status, "idle");

        {
            let mut sessions = state.sessions.lock().unwrap();
            sessions.cancel("terminal").unwrap();

            assert!(sessions.reserve("terminal", "other".into()).is_err());
            assert!(sessions.rename_session("terminal", "renamed").is_err());
        }

        drop(reservation);

        let mut sessions = state.sessions.lock().unwrap();

        sessions.recover_reservations().unwrap();

        assert!(!sessions.sessions["terminal"].reservation_active);
        assert!(sessions.phase("terminal", "unsafe").is_err());

        sessions.reserve("terminal", "other".into()).unwrap();

        let _ = std::fs::remove_file(test_store_path("owned-reservation"));
    }

    #[test]
    fn standalone_compaction_keeps_the_client_lease_until_its_explicit_release() {
        let state = state_at("compaction-client-lease");

        {
            let mut store = state.sessions.lock().unwrap();
            store.create("terminal", "fixture").unwrap();
            store.reserve("terminal", "owner".into()).unwrap();
        }

        let guard = super::Reservation::acquire(&state, "terminal", "owner").unwrap();

        drop(guard);

        {
            let store = state.sessions.lock().unwrap();

            assert!(!store.sessions["terminal"].reservation_active);
            assert_eq!(store.sessions["terminal"].reservation_owner.as_deref(), Some("owner"));
            assert_eq!(store.sessions["terminal"].status, "working");
        }

        assert_eq!(
            dispatch(
                &IpcRequest::call(
                    7,
                    "secret",
                    "session.release",
                    json!({"id":"terminal","owner":"owner"})
                ),
                &state
            )
            .unwrap()
            .result
            .unwrap()["released"],
            true
        );
    }

    #[test]
    fn recovers_expired_tui_reservations_before_new_work() {
        let state = state();

        dispatch(&IpcRequest::call(1, "secret", "session.new", json!({"id": "terminal"})), &state)
            .unwrap();

        let previous = dispatch(
            &IpcRequest::call(2, "secret", "session.reserve", json!({"id": "terminal"})),
            &state,
        )
        .unwrap()
        .result
        .unwrap()["owner"]
            .as_str()
            .unwrap()
            .to_owned();

        state.sessions.lock().unwrap().sessions.get_mut("terminal").unwrap().reservation_until =
            Some(0);

        let response = dispatch(
            &IpcRequest::call(3, "secret", "session.reserve", json!({"id": "terminal"})),
            &state,
        )
        .unwrap();

        let current = response.result.unwrap()["owner"].as_str().unwrap().to_owned();

        assert_eq!(state.sessions.lock().unwrap().sessions["terminal"].status, "working");

        assert!(
            dispatch(
                &IpcRequest::call(
                    5,
                    "secret",
                    "session.release",
                    json!({"id": "terminal", "owner": previous}),
                ),
                &state,
            )
            .is_err()
        );

        assert!(
            dispatch(
                &IpcRequest::call(
                    6,
                    "secret",
                    "session.renew",
                    json!({"id": "terminal", "owner": previous}),
                ),
                &state,
            )
            .is_err()
        );

        let stale_message = Message {
            id: "stale-user-1".into(),
            session: "terminal".into(),
            role: Role::User,
            sender: Some("tui".into()),
            content: vec![Content::Text { text: "stale".into() }],
        };

        assert!(
            dispatch(
                &IpcRequest::call(
                    7,
                    "secret",
                    "session.append_reserved",
                    json!({"id": "terminal", "owner": previous, "message": stale_message}),
                ),
                &state,
            )
            .is_err()
        );

        {
            let sessions = state.sessions.lock().unwrap();
            let session = &sessions.sessions["terminal"];

            assert_eq!(session.reservation_owner.as_deref(), Some(current.as_str()));
            assert_eq!(session.status, "working");
        }

        state.sessions.lock().unwrap().create("legacy", "model").unwrap();

        state.sessions.lock().unwrap().set_status("legacy", "working").unwrap();
        state.sessions.lock().unwrap().sessions.get_mut("legacy").unwrap().updated = 0;

        let response = dispatch(
            &IpcRequest::call(4, "secret", "session.reserve", json!({"id": "legacy"})),
            &state,
        )
        .unwrap();

        assert!(response.result.unwrap()["owner"].as_str().is_some());
    }

    #[test]
    fn applies_tui_tools_configuration_live() {
        let state = state_at("config-client-set");

        let tools = || {
            state
                .client(krabb_core::client::TUI)
                .unwrap()
                .tools
                .load(std::sync::atomic::Ordering::Acquire)
        };

        assert!(tools());

        let response = dispatch(
            &IpcRequest::call(
                1,
                "secret",
                "config.client.set",
                json!({"client": "tui", "tools": false}),
            ),
            &state,
        )
        .unwrap();

        assert_eq!(response.result.unwrap()["tools"], false);
        assert!(!tools());
    }

    #[test]
    fn archives_and_restores_sessions_through_ipc() {
        let state = state_at("session-archive");

        state.sessions.lock().unwrap().create("saved", "model").unwrap();

        let renamed = dispatch(
            &IpcRequest::call(
                1,
                "secret",
                "session.rename",
                json!({"id": "saved", "target": "renamed"}),
            ),
            &state,
        )
        .unwrap()
        .result
        .unwrap();

        assert_eq!(renamed["renamed_from"], "saved");

        let archived = dispatch(
            &IpcRequest::call(2, "secret", "session.archive", json!({"id": "renamed"})),
            &state,
        )
        .unwrap()
        .result
        .unwrap();

        assert_eq!(archived["archived"], true);
        assert_eq!(archived["changed"], true);

        let unchanged = dispatch(
            &IpcRequest::call(22, "secret", "session.archive", json!({"id": "renamed"})),
            &state,
        )
        .unwrap()
        .result
        .unwrap();

        assert_eq!(unchanged["archived"], true);
        assert_eq!(unchanged["changed"], false);

        let listed = dispatch(&IpcRequest::call(3, "secret", "session.list", json!({})), &state)
            .unwrap()
            .result
            .unwrap();

        assert_eq!(listed["items"][0]["archived"], true);
        assert!(listed["items"][0]["created"].as_u64().is_some());
        assert_eq!(listed["items"][0]["messages"], 0);

        let restored = dispatch(
            &IpcRequest::call(4, "secret", "session.unarchive", json!({"id": "renamed"})),
            &state,
        )
        .unwrap()
        .result
        .unwrap();

        assert_eq!(restored["archived"], false);
        assert_eq!(restored["changed"], true);

        let unchanged = dispatch(
            &IpcRequest::call(23, "secret", "session.unarchive", json!({"id": "renamed"})),
            &state,
        )
        .unwrap()
        .result
        .unwrap();

        assert_eq!(unchanged["archived"], false);
        assert_eq!(unchanged["changed"], false);
    }

    #[test]
    fn lists_safe_plugins_only() {
        let root = std::env::temp_dir().join(format!("krabb-ipc-plugins-{}", std::process::id()));
        let plugin_root = root.join("plugins");
        let _ = std::fs::remove_dir_all(&root);

        std::fs::create_dir_all(&plugin_root).unwrap();
        std::fs::create_dir(plugin_root.join("codex")).unwrap();
        std::fs::create_dir(plugin_root.join("telegram-1")).unwrap();

        std::fs::write(
            plugin_root.join("codex/krabb-plugin.toml"),
            "id = 'codex'\nversion = '1.2.3'\nprotocol = { major = 0, minor = 1 }\ncapabilities = ['model', 'vision']\npermissions = ['network']\n[[commands]]\nname = 'codex'\ndescription = 'Run Codex.'\ninteractive = true\n",
        )
        .unwrap();

        std::fs::write(plugin_root.join("file"), "not a plugin").unwrap();

        std::fs::create_dir(plugin_root.join("Bad")).unwrap();

        assert_eq!(
            plugins(&root),
            vec![
                json!({
                    "id": "codex",
                    "status": "installed",
                    "health": "missing"
                }),
                json!({"id": "telegram-1", "status": "installed", "health": "missing"}),
            ]
        );

        let inventory = super::plugin_items(&root, true, &[]);

        assert_eq!(inventory[0]["version"], "1.2.3");
        assert_eq!(inventory[0]["capabilities"], json!(["model", "vision"]));
        assert_eq!(inventory[0]["commands"][0]["name"], "codex");
        assert_eq!(inventory[0]["health"], "missing");

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn dispatches_delivery_controls_with_confirmation() {
        let state = state_at("delivery");
        let mut store = state.sessions.lock().unwrap();

        store.create("one", "model").unwrap();
        store
            .reply(
                "one",
                Message {
                    id: "reply".into(),
                    session: "one".into(),
                    role: Role::Assistant,
                    sender: None,
                    content: vec![Content::Text { text: "hello".into() }],
                },
                "delivery",
                "telegram",
                "7",
                None,
                "hello",
            )
            .unwrap();

        store.uncertain("delivery", "timeout").unwrap();
        drop(store);

        let list =
            dispatch(&IpcRequest::call(1, "secret", "delivery.list", json!({})), &state).unwrap();

        assert_eq!(list.result.unwrap()["items"][0]["status"], "uncertain");

        assert!(
            dispatch(
                &IpcRequest::call(2, "secret", "delivery.retry", json!({"id": "delivery"})),
                &state
            )
            .unwrap()
            .error
            .is_some()
        );

        dispatch(
            &IpcRequest::call(
                3,
                "secret",
                "delivery.retry",
                json!({"id": "delivery", "yes": true}),
            ),
            &state,
        )
        .unwrap();

        dispatch(
            &IpcRequest::call(4, "secret", "delivery.drop", json!({"id": "delivery", "yes": true})),
            &state,
        )
        .unwrap();

        assert!(state.sessions.lock().unwrap().outbox.is_empty());
    }

    #[test]
    fn stores_only_canonical_session_workspaces() {
        let state = state_at("workspace");

        let root = std::env::temp_dir().join(format!("krabb-ipc-workspace-{}", std::process::id()));

        let _ = std::fs::remove_dir_all(&root);

        std::fs::create_dir_all(&root).unwrap();
        dispatch(&IpcRequest::call(1, "secret", "session.new", json!({"id": "one"})), &state)
            .unwrap();

        let selected = dispatch(
            &IpcRequest::call(
                2,
                "secret",
                "session.workspace",
                json!({"id": "one", "workspace": root.display().to_string()}),
            ),
            &state,
        )
        .unwrap()
        .result
        .unwrap();

        assert_eq!(
            selected["workspace"],
            std::fs::canonicalize(&root).unwrap().display().to_string()
        );

        let session =
            dispatch(&IpcRequest::call(3, "secret", "session.get", json!({"id": "one"})), &state)
                .unwrap()
                .result
                .unwrap();

        assert_eq!(session["workspace"], selected["workspace"]);

        assert!(
            dispatch(
                &IpcRequest::call(
                    4,
                    "secret",
                    "session.workspace",
                    json!({"id": "one", "workspace": root.join("missing").display().to_string()}),
                ),
                &state,
            )
            .is_err()
        );

        let reset = dispatch(
            &IpcRequest::call(
                5,
                "secret",
                "session.workspace",
                json!({"id": "one", "workspace": null}),
            ),
            &state,
        )
        .unwrap()
        .result
        .unwrap();

        assert!(reset["workspace"].is_null());

        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn cancellation_waits_for_turn_acknowledgement() {
        let state = Arc::new(state());

        #[cfg(unix)]
        let browser = {
            let script = r#"
import json, os, sys
for line in sys.stdin:
    request = json.loads(line)
    if request['method'] == 'hello':
        result = {'protocol': {'major': 0, 'minor': 1}, 'id': 'browser',
                  'version': '0.1.0', 'capabilities': ['tool']}
    elif request['method'] == 'shutdown':
        break
    else:
        result = {'pid': os.getpid()}
    print(json.dumps({'jsonrpc': '2.0', 'id': request['id'], 'result': result}), flush=True)
"#;

            let process = krabb_core::plugin::Process::start_with("python3", ["-u", "-c", script])
                .await
                .unwrap();

            state.plugins.insert(crate::Live::new(process)).await;

            let browser = state.plugins.get("browser").await.unwrap();

            let identity = browser
                .call(krabb_core::types::Request::call(80, "identity", json!({})))
                .await
                .unwrap()
                .result;

            state.sessions.lock().unwrap().create("idle", "model").unwrap();

            let idle = cancel_request(
                &IpcRequest::call(81, "secret", "session.cancel", json!({"id": "idle"})),
                &state,
            )
            .await;

            assert!(idle.error.is_none());

            assert_eq!(
                browser
                    .call(krabb_core::types::Request::call(82, "identity", json!({})))
                    .await
                    .unwrap()
                    .result,
                identity
            );

            (browser, identity)
        };

        state.sessions.lock().unwrap().create("active", "model").unwrap();
        state
            .sessions
            .lock()
            .unwrap()
            .begin(
                "active",
                Message {
                    id: "message".into(),
                    session: "active".into(),
                    role: Role::User,
                    sender: None,
                    content: vec![Content::Text { text: "cancel me".into() }],
                },
            )
            .unwrap();

        let request = IpcRequest::call(1, "secret", "session.cancel", json!({"id": "active"}));
        let cancel_state = Arc::clone(&state);

        let cancel_request =
            tokio::spawn(async move { cancel_request(&request, &cancel_state).await });

        let token = tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if let Some(token) = state.cancels.lock().unwrap().get("active").cloned() {
                    break token;
                }

                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();

        tokio::time::timeout(Duration::from_secs(1), token.cancelled()).await.unwrap();

        assert!(!cancel_request.is_finished());

        token.acknowledge();

        let response = cancel_request.await.unwrap();

        assert_eq!(response.result.unwrap()["status"], "cancelled");
        assert!(state.cancels.lock().unwrap().get("active").is_none());

        #[cfg(unix)]
        {
            assert_eq!(
                browser
                    .0
                    .call(krabb_core::types::Request::call(83, "identity", json!({})))
                    .await
                    .unwrap()
                    .result,
                browser.1
            );
            browser.0.stop().await.unwrap();
        }
    }

    #[tokio::test]
    async fn lists_and_resolves_approvals_over_authenticated_ipc() {
        let state = state_at("approval-controls");

        let challenge = state
            .pending
            .lock()
            .await
            .issue(crate::approval::Target {
                source: krabb_core::scope::Principal::Channel("telegram".into()),
                channel: "telegram".into(),
                chat: "7".into(),
                thread: None,
                session: "telegram-7".into(),
                tool: "file_write".into(),
                args: json!({"path": "note.txt", "text": "approved"}),
                requester: None,
            })
            .unwrap();

        let request = IpcRequest::call(1, "secret", "approval.list", json!({}));
        let listed = approval_list(&request, &state).await;
        let listed = listed.result.unwrap();
        let id = listed["items"][0]["id"].as_str().unwrap();

        assert_eq!(id.len(), 24);

        let request =
            IpcRequest::call(2, "secret", "approval.resolve", json!({"id": id, "approved": true}));

        let resolved = approval_resolve(&request, &state).await;

        assert_eq!(resolved.result.unwrap()["approved"], true);
        assert!(challenge.answer.await.unwrap());
    }

    #[tokio::test]
    async fn approving_with_always_saves_the_rule_as_the_owner() {
        let state = state_at("approval-always");

        crate::home::init_at(&state.home).unwrap();

        let challenge = state
            .pending
            .lock()
            .await
            .issue(crate::approval::Target {
                source: krabb_core::scope::Principal::Channel("telegram".into()),
                channel: "telegram".into(),
                chat: "7".into(),
                thread: None,
                session: "telegram-7".into(),
                tool: "shell_run".into(),
                args: json!({"command": "cargo test"}),
                requester: None,
            })
            .unwrap();

        let id = challenge.approve.split('.').next().unwrap().to_owned();

        let request = IpcRequest::call(
            1,
            "secret",
            "approval.resolve",
            json!({"id": id, "approved": true, "always": true, "source": "cli"}),
        );

        let resolved = approval_resolve(&request, &state).await.result.unwrap();

        assert_eq!(
            (resolved["approved"].clone(), resolved["saved"].clone()),
            (json!(true), json!(true))
        );

        assert!(challenge.answer.await.unwrap());

        let rules = crate::load_config_at(&state.home).unwrap().rules;

        assert_eq!(rules[0].scope, "telegram:7");
        assert_eq!(rules[0].saved_by, crate::access::Role::Owner);
        assert_eq!(state.pending.lock().await.rules, rules);

        let _ = std::fs::remove_dir_all(&state.home);
    }

    #[tokio::test]
    async fn validates_approval_resolution_requests() {
        let state = state_at("approval-invalid");

        let missing_id = approval_resolve(
            &IpcRequest::call(1, "secret", "approval.resolve", json!({"approved": true})),
            &state,
        )
        .await;

        assert!(missing_id.error.unwrap().message.contains(".id is required"));

        let missing_action = approval_resolve(
            &IpcRequest::call(1, "secret", "approval.resolve", json!({"id": "bad"})),
            &state,
        )
        .await;

        assert!(missing_action.error.unwrap().message.contains(".approved is required"));

        let expired = approval_resolve(
            &IpcRequest::call(
                1,
                "secret",
                "approval.resolve",
                json!({"id": "0123456789abcdef01234567", "approved": true}),
            ),
            &state,
        )
        .await;

        assert_eq!(expired.error.unwrap().code, -32004);
    }

    #[tokio::test]
    async fn rules_saved_or_forgotten_through_the_daemon_take_effect_at_once() {
        let state = state_at("approval-rules");

        crate::home::init_at(&state.home).unwrap();

        // Above the owner's default admin level, so the saved rule cannot count yet.
        let shell = json!({"command": "sudo systemctl restart nginx"});

        let allow = IpcRequest::call(
            1,
            "secret",
            "approval.allow",
            json!({"scope": "telegram:7", "tool": "shell_run", "args": shell, "source": "cli"}),
        );

        let saved = approval_allow(&allow, &state).await.result.unwrap();
        let id = saved["rule"]["id"].as_str().unwrap().to_owned();
        let config = crate::load_config_at(&state.home).unwrap();

        assert_eq!(saved["rule"]["saved_by"], "owner");
        assert_eq!(config.rules.len(), 1);
        assert_eq!(state.pending.lock().await.rules.len(), 1);

        assert!(
            !crate::access::rules::allowed(
                &config,
                &config.rules,
                "telegram:7",
                "shell_run",
                &shell,
                crate::access::Role::Owner,
            ),
            "an admin rule counts only while its saver's admin level covers the command"
        );

        let vague = IpcRequest::call(
            2,
            "secret",
            "approval.allow",
            json!({"scope": "tui", "tool": "web_fetch", "args": {"url": "https://x"}}),
        );

        assert!(approval_allow(&vague, &state).await.error.is_some());

        let forget = IpcRequest::call(3, "secret", "approval.forget", json!({"id": id}));

        assert_eq!(approval_forget(&forget, &state).await.result.unwrap()["removed"], true);
        assert!(state.pending.lock().await.rules.is_empty());
        assert!(crate::load_config_at(&state.home).unwrap().rules.is_empty());

        let again = approval_forget(&forget, &state).await.result.unwrap();

        assert_eq!(again["removed"], false);

        let _ = std::fs::remove_dir_all(&state.home);
    }

    #[test]
    fn session_lists_show_conversations_but_not_work_sessions() {
        let state = state_at("-work");

        {
            let mut sessions = state.sessions.lock().unwrap();

            sessions.create("chat", "model").unwrap();
            sessions.create("background", "model").unwrap();
            sessions.sessions.get_mut("background").unwrap().kind =
                crate::state::SessionKind::Foreground;
        }

        let listed = dispatch(&IpcRequest::call(1, "secret", "session.list", json!({})), &state)
            .unwrap()
            .result
            .unwrap();

        let ids = listed["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>();

        assert_eq!(ids, ["chat"]);
    }

    #[test]
    fn bounds_session_list_payloads() {
        let state = state_at("-large");

        {
            let mut sessions = state.sessions.lock().unwrap();
            sessions.create("large", "model").unwrap();

            for index in 0..100 {
                sessions.sessions.get_mut("large").unwrap().messages.push(Message {
                    id: index.to_string(),
                    session: "large".into(),
                    role: Role::User,
                    sender: None,
                    content: vec![Content::Text { text: "x".repeat(256 * 1024) }],
                });
            }
        }

        let response =
            dispatch(&IpcRequest::call(1, "secret", "session.list", json!({})), &state).unwrap();

        let encoded = serde_json::to_vec(&response).unwrap();

        assert!(encoded.len().saturating_add(1) <= FRAME);
        assert_eq!(response.result.unwrap()["items"][0]["messages"], 100);

        let detail =
            dispatch(&IpcRequest::call(2, "secret", "session.get", json!({"id": "large"})), &state)
                .unwrap();

        assert!(serde_json::to_vec(&detail).unwrap().len().saturating_add(1) <= FRAME);
    }

    #[test]
    fn reports_pending_worktree_cleanup() {
        let root = std::env::temp_dir().join(format!("krabb-ipc-cleanup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);

        std::fs::create_dir_all(root.join("worktrees/copy")).unwrap();

        let state = State {
            token: "secret".into(),
            sessions: Arc::new(Mutex::new(Store::load(root.join("sessions.json")).unwrap())),
            stop: Arc::new(Stop::new()),
            slots: Arc::new(Semaphore::new(super::CLIENTS)),
            cancels: Arc::new(Mutex::new(BTreeMap::new())),
            root: root.clone(),
            home: root.clone(),
            approval_mode: "off".into(),
            pending: Arc::new(tokio::sync::Mutex::new(crate::approval::Gate::new().unwrap())),
            plugins: crate::Plugins::default(),
            config: crate::Config::default(),
            channel: "telegram".into(),
            model: "codex".into(),
        };

        state.sessions.lock().unwrap().create("copy", "model").unwrap();

        let response = dispatch(
            &IpcRequest::call(1, "secret", "session.delete", json!({"id": "copy"})),
            &state,
        )
        .unwrap();

        let result = response.result.unwrap();

        assert_eq!(result["worktree"]["status"], "pending");
        assert!(result["worktree"]["error"].as_str().is_some());
        assert!(!state.sessions.lock().unwrap().sessions.contains_key("copy"));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn deep_session_delete_removes_its_shared_record() {
        let root =
            std::env::temp_dir().join(format!("krabb-ipc-deep-delete-{}", std::process::id()));

        let _ = std::fs::remove_dir_all(&root);
        let path = root.join("data/sessions/index.json");
        let mut sessions = Store::load(&path).unwrap();

        sessions.create("copy", "model").unwrap();

        let state = State {
            token: "secret".into(),
            sessions: Arc::new(Mutex::new(sessions)),
            stop: Arc::new(Stop::new()),
            slots: Arc::new(Semaphore::new(super::CLIENTS)),
            cancels: Arc::new(Mutex::new(BTreeMap::new())),
            root: root.clone(),
            home: root.clone(),
            approval_mode: "off".into(),
            pending: Arc::new(tokio::sync::Mutex::new(crate::approval::Gate::new().unwrap())),
            plugins: crate::Plugins::default(),
            config: crate::Config::default(),
            channel: "telegram".into(),
            model: "codex".into(),
        };

        let response = dispatch(
            &IpcRequest::call(1, "secret", "session.delete", json!({"id": "copy", "deep": true})),
            &state,
        )
        .unwrap();

        assert_eq!(response.result.unwrap()["id"], "copy");
        assert_eq!(std::fs::read_dir(root.join("data/sessions/records")).unwrap().count(), 0);
        assert!(!state.sessions.lock().unwrap().sessions.contains_key("copy"));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn purges_requested_session_and_delivery_state_atomically() {
        let state = state_at("state-purge");

        {
            let mut store = state.sessions.lock().unwrap();
            store.create("saved", "test-model").unwrap();
            store.sessions.get_mut("saved").unwrap().status = "working".into();

            store.outbox.push(crate::state::Delivery {
                id: "pending".into(),
                channel: "telegram".into(),
                chat: "chat".into(),
                private: true,
                thread: None,
                text: "pending message".into(),
                attempts: 0,
                created: 1,
                status: crate::state::DeliveryStatus::Pending,
                last_error: None,
                message_id: None,
                updated: 1,
            });

            let dead = store.outbox[0].clone();
            store.dead.push(dead);

            store.save().unwrap();
        }

        let unconfirmed = dispatch(
            &IpcRequest::call(
                1,
                "secret",
                "state.purge",
                json!({"sessions": true, "deliveries": true}),
            ),
            &state,
        )
        .unwrap();

        assert!(unconfirmed.error.is_some());

        let active_session = dispatch(
            &IpcRequest::call(
                2,
                "secret",
                "state.purge",
                json!({"sessions": true, "deliveries": true, "yes": true}),
            ),
            &state,
        )
        .unwrap_err();

        assert_eq!(active_session.kind(), std::io::ErrorKind::WouldBlock);

        {
            let mut store = state.sessions.lock().unwrap();

            assert_eq!(store.sessions.len(), 1);
            store.sessions.get_mut("saved").unwrap().status = "idle".into();
        }

        let purged = dispatch(
            &IpcRequest::call(
                3,
                "secret",
                "state.purge",
                json!({"sessions": true, "deliveries": true, "yes": true}),
            ),
            &state,
        )
        .unwrap()
        .result
        .unwrap();

        assert_eq!(purged["sessions"], 1);
        assert_eq!(purged["deliveries"], 2);
        assert!(purged["pending_worktrees"].as_array().unwrap().is_empty());

        let store = state.sessions.lock().unwrap();

        assert!(store.sessions.is_empty());
        assert!(store.outbox.is_empty());
        assert!(store.dead.is_empty());
    }

    #[tokio::test]
    async fn rejects_bad_credentials_and_missing_ipc_files() {
        let root = std::env::temp_dir().join(format!("krabb-ipc-missing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);

        assert!(super::call(&root, "status", json!({})).await.is_err());

        assert_eq!(
            super::to_io(krabb_core::Error::Denied("no".into())).kind(),
            std::io::ErrorKind::InvalidData
        );

        assert_eq!(super::invalid("bad").kind(), std::io::ErrorKind::InvalidInput);
        assert_eq!(super::not_found("missing").kind(), std::io::ErrorKind::NotFound);
        assert_eq!(super::token().unwrap().len(), 64);
        assert!(super::valid(&IpcResponse::ok(1, json!({}))));
        assert!(!super::valid(&IpcResponse::ok(2, json!({}))));
    }

    #[tokio::test]
    async fn uninstall_guards_use_live_state_without_recovering_the_catalog() {
        let mut state = state_at("uninstall-guard");
        let root = state.home.clone();

        state.home = root.clone();

        let _ = std::fs::remove_dir_all(&root);

        std::fs::create_dir_all(&root).unwrap();

        let _owner = crate::daemon_lock(&root).unwrap();
        let catalog = root.join("index.json");
        let mut store = Store::load(&catalog).unwrap();

        store.create("active", "model").unwrap();
        store
            .begin(
                "active",
                Message {
                    id: "request".into(),
                    session: "active".into(),
                    role: Role::User,
                    sender: None,
                    content: vec![Content::Text { text: "hello".into() }],
                },
            )
            .unwrap();

        state.sessions = Arc::new(Mutex::new(store));

        let before = std::fs::read(&catalog).unwrap();

        let entry = crate::Entry {
            source: "test".into(),
            revision: "local".into(),
            pinned: false,
            default: false,
            hash: String::new(),
            version: "0.1.0".into(),
            protocol: krabb_core::types::Protocol::CURRENT,
            capabilities: vec!["model".into()],
            permissions: Vec::new(),
            variables: Vec::new(),
            settings: Vec::new(),
            linked: false,
            commands: Vec::new(),
            state: None,
        };

        crate::save_lock_at(
            &root,
            &crate::Lock { plugins: BTreeMap::from([("model".into(), entry)]) },
        )
        .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();

        std::fs::write(root.join("ipc.token"), "secret").unwrap();
        std::fs::write(root.join("ipc.port"), listener.local_addr().unwrap().port().to_string())
            .unwrap();
        let state = Arc::new(state);

        let task = tokio::spawn(super::serve(listener, state.clone()));

        let error = crate::uninstall_plugin_at(&root, "model", false).await.unwrap_err();

        assert!(error.to_string().contains("sessions exist"));
        assert_eq!(std::fs::read(&catalog).unwrap(), before);
        assert!(state.sessions.lock().unwrap().sessions["active"].inflight.is_some());

        assert!(
            crate::remove_at(crate::PluginRemove { id: "model".into(), yes: true }, &root).is_err()
        );

        assert_eq!(std::fs::read(&catalog).unwrap(), before);

        state.sessions.lock().unwrap().clear("active", "idle").unwrap();
        state.sessions.lock().unwrap().remove("active").unwrap();

        let before = std::fs::read(&catalog).unwrap();

        let result = crate::uninstall_plugin_at(&root, "model", false).await.unwrap();

        assert_eq!(result["status"], "uninstalled");
        assert_eq!(std::fs::read(&catalog).unwrap(), before);
        assert!(!crate::load_lock_at(&root).unwrap().plugins.contains_key("model"));

        state.stop.signal();
        task.await.unwrap().unwrap();
        drop(_owner);

        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn serves_authenticated_and_rejects_unknown_clients() {
        let root = std::env::temp_dir().join(format!("krabb-ipc-serve-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);

        std::fs::create_dir_all(&root).unwrap();

        let listener = match TcpListener::bind(("127.0.0.1", 0)).await {
            Ok(listener) => listener,
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => return,
            Err(error) => panic!("listener failed: {error}"),
        };

        let port = listener.local_addr().unwrap().port();

        std::fs::write(root.join("ipc.token"), "secret").unwrap();
        std::fs::write(root.join("ipc.port"), port.to_string()).unwrap();

        let state = Arc::new(State {
            token: "secret".into(),
            sessions: Arc::new(Mutex::new(Store::load(root.join("sessions.json")).unwrap())),
            stop: Arc::new(Stop::new()),
            slots: Arc::new(Semaphore::new(super::CLIENTS)),
            cancels: Arc::new(Mutex::new(BTreeMap::new())),
            root: root.clone(),
            home: root.clone(),
            approval_mode: "off".into(),
            pending: Arc::new(tokio::sync::Mutex::new(crate::approval::Gate::new().unwrap())),
            plugins: crate::Plugins::default(),
            config: crate::Config::default(),
            channel: "telegram".into(),
            model: "codex".into(),
        });

        let task_state = Arc::clone(&state);
        let task = tokio::spawn(async move { super::serve(listener, task_state).await });

        let status = super::call(&root, "status", json!({})).await.unwrap();

        assert_eq!(status["running"], true);

        let stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let (read, mut write) = stream.into_split();

        jsonl::write(&mut write, &IpcRequest::call(2, "wrong", "status", json!({}))).await.unwrap();

        let mut read = BufReader::new(read);
        let response: IpcResponse = jsonl::read(&mut read, FRAME).await.unwrap().unwrap();

        assert_eq!(response.error.unwrap().code, 401);

        state.stop.signal();
        task.await.unwrap().unwrap();

        let _ = std::fs::remove_dir_all(root);
    }
}

#[cfg(test)]
#[path = "tests/replies.rs"]
mod replies;
