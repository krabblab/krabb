//! IPC methods a remote-client bridge such as `krabb a2a serve` calls for one remote caller.
//!
//! The bridge holds the daemon's IPC token, but each request also carries the remote caller's
//! own bearer token. The daemon resolves that token to a configured client and acts only as that
//! client, so a caller reaches only its granted agents and only the tasks it started.
//!
//! What a caller may do is one catalog of operations, each behind a grant. A bridge lists the
//! catalog for the caller and runs operations by name, so it never decides what is allowed.

use super::*;

use crate::{
    remote::{
        CROWDED, ENDED, Grant, IDLE, INVALID, MISSING, Overflow, REFUSED, UNAUTHORIZED, UNGRANTED,
        UNKNOWN, UNPERMITTED, UNSEEN,
    },
    sharing::Principal,
    state::TaskStatus,
};

use serde::{Deserialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};

/// The longest context identifier a remote caller may choose.
const CONTEXT_LIMIT: usize = 256;

/// One operation a remote caller may run, and the grant it needs.
struct Operation {
    name: &'static str,
    description: &'static str,
    grant: Grant,
    mutates: bool,
    input: fn() -> Value,
    run: fn(&State, Caller) -> io::Result<Value>,
}

/// The caller an operation runs for: its client, its arguments, and its request ID.
struct Caller {
    client: String,
    arguments: Value,
    id: Option<String>,
}

const OPERATIONS: [Operation; 13] = [
    Operation {
        name: "agents_list",
        description: "List the Krabb agents this client may reach.",
        grant: Grant::Read,
        mutates: false,
        input: || schema(json!({}), &[]),
        run: agents,
    },
    Operation {
        name: "agent_send",
        description: "Send a message to a Krabb agent. It starts a task; read its result with \
                      task_read.",
        grant: Grant::Create,
        mutates: true,
        input: || {
            schema(
                json!({
                    "agent": {"type": "string"},
                    "text": {"type": "string"},
                    "context": {"type": "string",
                        "description": "Keep messages with the same context in one conversation."}
                }),
                &["agent", "text"],
            )
        },
        run: send,
    },
    Operation {
        name: "task_read",
        description: "Read a task's state and, once done, its result.",
        grant: Grant::Read,
        mutates: false,
        input: task_input,
        run: task,
    },
    Operation {
        name: "task_cancel",
        description: "Cancel a task this client started, and read its state.",
        grant: Grant::Create,
        mutates: true,
        input: task_input,
        run: cancel,
    },
    Operation {
        name: "task_approve",
        description: "Approve the action a task this client started is waiting on, named by the \
                      approval ID task_read or approvals_list shows.",
        grant: Grant::Create,
        mutates: true,
        input: decision_input,
        run: approve,
    },
    Operation {
        name: "task_deny",
        description: "Deny the action a task this client started is waiting on, named by the \
                      approval ID task_read or approvals_list shows.",
        grant: Grant::Create,
        mutates: true,
        input: decision_input,
        run: deny,
    },
    Operation {
        name: "approvals_list",
        description: "List the actions this client's tasks are waiting on.",
        grant: Grant::Read,
        mutates: false,
        input: || schema(json!({}), &[]),
        run: approvals,
    },
    Operation {
        name: "conversations_list",
        description: "List this client's conversations, newest first.",
        grant: Grant::Read,
        mutates: false,
        input: || schema(json!({}), &[]),
        run: conversations,
    },
    Operation {
        name: "conversation_read",
        description: "Read the messages of one of this client's conversations.",
        grant: Grant::Read,
        mutates: false,
        input: || schema(json!({"conversation": {"type": "string"}}), &["conversation"]),
        run: conversation,
    },
    Operation {
        name: "task_pause",
        description: "Pause a task this client started; a running step stops safely first.",
        grant: Grant::Control,
        mutates: true,
        input: task_input,
        run: pause,
    },
    Operation {
        name: "task_resume",
        description: "Resume a paused task this client started.",
        grant: Grant::Control,
        mutates: true,
        input: task_input,
        run: resume,
    },
    Operation {
        name: "task_steer",
        description: "Add an instruction to a task this client started. A running task pauses \
                      safely and continues with it; a paused one keeps it until resumed. A \
                      request ID makes a retry add it only once.",
        grant: Grant::Control,
        mutates: true,
        input: || {
            schema(
                json!({"task": {"type": "string"}, "instruction": {"type": "string"}}),
                &["task", "instruction"],
            )
        },
        run: steer,
    },
    Operation {
        name: "command_run",
        description: "Run a read-only conversation command, such as /status, /help, /model list, \
                      /plugin, /approvals or /task list, in one of this client's conversations, \
                      and read its reply as text and as data.",
        grant: Grant::Commands,
        mutates: false,
        input: || {
            schema(
                json!({
                    "agent": {"type": "string"},
                    "text": {"type": "string"},
                    "context": {"type": "string",
                        "description": "The conversation, as agent_send names it."}
                }),
                &["agent", "text", "context"],
            )
        },
        run: asynchronous,
    },
];

/// Commands run asynchronously, so `command` serves `command_run` before this table is used.
fn asynchronous(_: &State, _: Caller) -> io::Result<Value> {
    Err(io::Error::other("command_run runs on the asynchronous path."))
}

/// Whether a remote caller may run the command TEXT names: only commands that read, never
/// ones that change models, plugins, access or other people's work.
fn readable(text: &str) -> bool {
    let Some(invocation) = krabb_core::slash::parse(text) else { return false };

    let arguments = invocation.arguments.trim();

    invocation.unknown.is_none()
        && match invocation.spec.name {
            "help" => true,
            "status" | "plugin" | "approvals" => arguments.is_empty(),
            "model" => matches!(arguments, "" | "list") || arguments.starts_with("list "),
            "task" => matches!(arguments, "" | "list"),
            _ => false,
        }
}

/// Runs a read-only conversation command for the caller, as `command.run` does for local
/// clients, once its token, grant, agent and command allow it.
pub(super) async fn command(request: &IpcRequest, state: &State) -> IpcResponse {
    match prepared(&request.params, state) {
        Ok(params) => {
            let call = IpcRequest::call(request.id, "", "command.run", params);

            super::command(&call, state).await
        }

        Err(error) => IpcResponse::fail(
            request.id,
            crate::remote::code(&error.to_string()),
            error.to_string(),
        ),
    }
}

/// The `command.run` parameters for a caller's `command_run`, or why it is refused.
fn prepared(params: &Value, state: &State) -> io::Result<Value> {
    let request: Call = serde_json::from_value(params.clone()).map_err(io::Error::other)?;

    let client = client(state, &request.token)?;

    if !crate::remote::holds(&state.config.clients[&client], Grant::Commands) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, UNPERMITTED));
    }

    let caller = Caller { client, arguments: request.arguments.unwrap_or_default(), id: None };
    let request: Message = arguments(&caller)?;

    let granted = state.config.clients[&caller.client].agents.contains(&request.agent);

    let Some(agent) = state.config.agents.get(&request.agent).filter(|_| granted) else {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, UNGRANTED));
    };

    if !readable(&request.text) {
        return Err(invalid("only read-only commands can run here"));
    }

    let context = match request.context {
        Some(context) if !context.is_empty() && context.len() <= CONTEXT_LIMIT => context,
        _ => return Err(invalid("the context must be 1 to 256 bytes, as agent_send names it")),
    };

    let session = self::session(&caller.client, &request.agent, &context);

    Ok(json!({"client": caller.client, "session": session, "text": request.text,
        "provider": agent.provider, "model": agent.model}))
}

fn schema(properties: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": properties, "required": required,
        "additionalProperties": false})
}

fn task_input() -> Value {
    schema(json!({"task": {"type": "string"}}), &["task"])
}

fn decision_input() -> Value {
    schema(
        json!({"task": {"type": "string"}, "approval": {"type": "string"}}),
        &["task", "approval"],
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Credential {
    token: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    token: String,
    operation: String,
    #[serde(default)]
    arguments: Option<Value>,
    #[serde(default)]
    id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Message {
    agent: String,
    #[serde(default)]
    context: Option<String>,
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskQuery {
    task: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Steering {
    task: String,
    instruction: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Decision {
    task: String,
    approval: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConversationQuery {
    conversation: String,
}

/// The most conversations one listing returns.
const CONVERSATION_LIMIT: usize = 100;

/// The most recent messages one conversation read returns.
const MESSAGE_LIMIT: usize = 200;

/// The most text one conversation read returns, well within a protocol frame.
const MESSAGE_BYTES: usize = 1024 * 1024;

/// The configured client that TOKEN identifies.
fn client(state: &State, token: &str) -> io::Result<String> {
    crate::remote::client(&state.config.clients, token)
        .map(str::to_owned)
        .ok_or_else(|| io::Error::new(io::ErrorKind::PermissionDenied, UNAUTHORIZED))
}

/// The caller's client and the operations its grants allow.
pub(super) fn catalog(params: &Value, state: &State) -> io::Result<Value> {
    let request: Credential = serde_json::from_value(params.clone()).map_err(io::Error::other)?;

    let client = client(state, &request.token)?;
    let config = &state.config.clients[&client];

    let operations = OPERATIONS
        .iter()
        .filter(|operation| crate::remote::holds(config, operation.grant))
        .map(|operation| {
            json!({
                "name": operation.name,
                "description": operation.description,
                "input": (operation.input)(),
                "mutates": operation.mutates,
            })
        })
        .collect::<Vec<_>>();

    Ok(json!({"client": client, "operations": operations}))
}

/// Runs one operation for the caller, once its token and grants allow it.
pub(super) fn call(params: &Value, state: &State) -> io::Result<Value> {
    let request: Call = serde_json::from_value(params.clone()).map_err(io::Error::other)?;
    let client = client(state, &request.token)?;

    let Some(operation) = OPERATIONS.iter().find(|operation| operation.name == request.operation)
    else {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, UNKNOWN));
    };

    if !crate::remote::holds(&state.config.clients[&client], operation.grant) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, UNPERMITTED));
    }

    let caller = Caller {
        client,
        arguments: request.arguments.unwrap_or_else(|| json!({})),
        id: request.id,
    };

    (operation.run)(state, caller)
}

fn arguments<T: DeserializeOwned>(caller: &Caller) -> io::Result<T> {
    serde_json::from_value(caller.arguments.clone()).map_err(|error| invalid(&error.to_string()))
}

/// The agents the caller may reach, by name only.
fn agents(state: &State, caller: Caller) -> io::Result<Value> {
    let Empty {} = arguments(&caller)?;

    let names = state.config.clients[&caller.client]
        .agents
        .iter()
        .filter(|name| state.config.agents.contains_key(*name))
        .collect::<Vec<_>>();

    Ok(json!({"client": caller.client, "agents": names}))
}

/// Starts a durable task with one of the caller's agents, in the conversation its context
/// names. A repeated request ID replays the task instead of running it twice.
fn send(state: &State, caller: Caller) -> io::Result<Value> {
    let request: Message = arguments(&caller)?;

    let Some(id) = caller.id.filter(|id| !id.is_empty()) else {
        return Err(invalid("a request ID is required"));
    };

    // Checked before the conversation is saved, so a malformed message leaves nothing behind.
    if id.len() > crate::META_LIMIT {
        return Err(invalid("the request ID is too long"));
    }

    if request.text.trim().is_empty() || request.text.len() > crate::TEXT_LIMIT {
        return Err(invalid("the text must be visible and within the text limit"));
    }

    let client = caller.client;
    let granted = state.config.clients[&client].agents.contains(&request.agent);

    let Some(agent) = state.config.agents.get(&request.agent).filter(|_| granted) else {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, UNGRANTED));
    };

    let context = match request.context {
        Some(context) if !context.is_empty() && context.len() <= CONTEXT_LIMIT => context,
        Some(_) => return Err(invalid("the context must be 1 to 256 bytes")),

        // Derived from the request ID, so a retry of a lost reply lands in the same
        // conversation and replays its task instead of starting another.
        None => digest(&format!("context\0{client}\0{id}"), 16),
    };

    let session = self::session(&client, &request.agent, &context);
    let model = agent.model.clone().unwrap_or_else(|| "unset".into());

    let mut store = state.sessions.lock().map_err(lock)?;
    let created = !store.sessions.contains_key(&session);

    // Chosen before the new conversation exists, so the new one is never the one that goes.
    let mut evict = if created { room(state, &store, &client)? } else { None };

    let mut removed = None;

    // A full host refuses the new conversation, so then room is made first, and a failed
    // start below cannot bring the removed conversation back.
    if store.full()
        && let Some(oldest) = evict.take()
    {
        store.remove_deep(&oldest)?;
        removed = Some(oldest);
    }

    store.ensure(&session, &model)?;

    let submission = tasks::Submission {
        session: session.clone(),
        client: client.clone(),
        plugin: agent.provider.clone(),
        id,
        text: request.text,
        instructions: agent.instructions.clone(),
    };

    let started = queue(state, &mut store, submission, &model, &context);

    // The owner is set with the task, so a conversation left by a failed start would count
    // against the host's limit and no client's, and nothing would ever make room from it.
    if started.is_err() && created {
        store.remove_deep(&session)?;
    }

    // Removed only once the new message is queued, so a failed send costs no history.
    if let Some(oldest) = evict.filter(|_| started.is_ok()) {
        match store.remove_deep(&oldest) {
            Ok(()) => removed = Some(oldest),

            Err(error) => {
                warn!(conversation = %oldest, error = %error, "The client's oldest idle conversation stays.")
            }
        }
    }

    drop(store);

    if let Some(oldest) = removed {
        forget(state, &client, &oldest)?;
    }

    let mut started = started?;

    started["context"] = json!(context);
    started["conversation"] = json!(session);

    Ok(started)
}

/// Brings the conversation up to date with its agent and queues the task SUBMISSION names.
fn queue(
    state: &State,
    store: &mut Store,
    submission: tasks::Submission,
    model: &str,
    context: &str,
) -> io::Result<Value> {
    let session = submission.session.as_str();

    let stale =
        store.sessions.get(session).is_some_and(|saved| saved.model != model && !saved.replying());

    // A changed agent model applies to its existing conversations, between turns only.
    if stale {
        store.set_model(session, model)?;
    }

    store.set_context(session, context)?;

    tasks::enqueue_in(submission, state, store).map_err(|error| {
        if error.kind() == io::ErrorKind::AlreadyExists {
            invalid("this request ID was already used for another message")
        } else {
            error
        }
    })
}

/// The conversation of CLIENT that goes to make room for one more within its `conversations`
/// limit: none while the client is under it, else its own idle conversation that changed
/// longest ago. A client that refuses instead, or has nothing idle, is refused. One goes per
/// new conversation, so a client already over its limit keeps its count and its history.
fn room(state: &State, store: &Store, client: &str) -> io::Result<Option<String>> {
    let config = &state.config.clients[client];
    let principal = Principal::Client(client.to_owned());
    let evicts = config.overflow.unwrap_or_default() == Overflow::Evict;

    let owned =
        store.sessions.values().filter(|session| own(session, &principal)).collect::<Vec<_>>();

    if owned.len() < crate::remote::conversations(config) {
        return Ok(None);
    }

    owned
        .into_iter()
        .filter(|session| evicts && super::requests::idle(store, session))
        .min_by_key(|session| session.updated)
        .map(|session| Some(session.id.clone()))
        .ok_or_else(|| io::Error::new(io::ErrorKind::WouldBlock, CROWDED))
}

/// Clears what a conversation removed for room leaves outside the store, as a cleanup does,
/// after the sessions lock is released, since removing a worktree can be slow.
fn forget(state: &State, client: &str, conversation: &str) -> io::Result<()> {
    if let Err(error) = crate::state::remove_worktree(&state.home, conversation) {
        warn!(conversation, error = %error, "The removed conversation's worktree stays.");
    }

    state.cancels.lock().map_err(lock)?.remove(conversation);

    info!(client, conversation, "Removed the client's oldest idle conversation.");

    Ok(())
}

/// The conversation for one caller, agent, and context. Hashing keeps any context the caller
/// chooses to a valid session ID, and the caller and agent keep conversations apart.
fn session(client: &str, agent: &str, context: &str) -> String {
    format!("remote-{}", digest(&format!("{client}\0{agent}\0{context}"), 12))
}

/// The first BYTES bytes of TEXT's SHA-256, in hex.
fn digest(text: &str, bytes: usize) -> String {
    let digest = Sha256::digest(text.as_bytes());

    digest.iter().take(bytes).map(|byte| format!("{byte:02x}")).collect()
}

fn invalid(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, format!("{INVALID}: {reason}."))
}

/// A task's state and result, for the caller that started it.
fn task(state: &State, caller: Caller) -> io::Result<Value> {
    let request: TaskQuery = arguments(&caller)?;
    let store = state.sessions.lock().map_err(lock)?;
    let task = owned(&store, &caller.client, &request.task)?;

    let text = matches!(task.status, TaskStatus::Reporting | TaskStatus::Completed)
        .then_some(task.result.as_deref())
        .flatten();

    let context =
        store.sessions.get(&task.origin.session).and_then(|session| session.context.clone());

    Ok(json!({
        "task": task.id,
        "state": task.status,
        "text": text,
        "context": context,
        "conversation": task.origin.session,
        "approval": waiting(task),
        "reason": stopped(task),
    }))
}

/// Why TASK stopped without a reply and needs the owner, or null: the notice waiting to be
/// posted, or the last one posted once it was delivered. A notice posted before the task
/// last changed is about an earlier step, not this stop.
fn stopped(task: &crate::state::Task) -> Value {
    let needs_owner = match task.status {
        TaskStatus::Failed => true,
        TaskStatus::Blocked => pending(task).is_none(),
        _ => false,
    };

    let reason = match &task.notice {
        Some(notice) => Some(notice.text()),
        None if task.last_notified >= task.updated => Some(task.last_notice.as_str()),
        None => None,
    };

    match reason {
        Some(reason) if needs_owner && !reason.is_empty() => json!(reason),
        _ => Value::Null,
    }
}

/// The action TASK is waiting on, as its approval prompt shows it, or null.
fn waiting(task: &crate::state::Task) -> Value {
    pending(task).map_or(
        Value::Null,
        |approval| json!({"id": approval.id, "tool": approval.tool, "text": approval.text}),
    )
}

/// The undecided approval of a blocked task. Before the task blocks, its live prompt may still
/// be answered elsewhere, and a decision here would be refused.
fn pending(task: &crate::state::Task) -> Option<&crate::state::Approval> {
    task.approval
        .as_ref()
        .filter(|approval| approval.decision.is_none() && task.status == TaskStatus::Blocked)
}

fn approve(state: &State, caller: Caller) -> io::Result<Value> {
    decide(state, caller, krabb_core::task::Action::Approve)
}

fn deny(state: &State, caller: Caller) -> io::Result<Value> {
    decide(state, caller, krabb_core::task::Action::Deny)
}

/// Answers the approval a task the caller started is waiting on. The caller names the approval
/// it read, so a late or repeated decision never lands on a different action asked for since.
fn decide(state: &State, caller: Caller, action: krabb_core::task::Action) -> io::Result<Value> {
    use krabb_core::task::Action::Approve;

    let request: Decision = arguments(&caller)?;

    // A retry after a lost answer finds its decision already applied, and replays it.
    let decided = {
        let store = state.sessions.lock().map_err(lock)?;
        let task = owned(&store, &caller.client, &request.task)?;

        task.approval.as_ref().is_some_and(|approval| {
            approval.id == request.approval && approval.decision == Some(action == Approve)
        })
    };

    if decided {
        return task(state, Caller { arguments: json!({"task": request.task}), ..caller });
    }

    tasks::apply(state, &request.task, |store| {
        let task = owned(store, &caller.client, &request.task)?;

        if pending(task).is_none_or(|approval| approval.id != request.approval) {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, IDLE));
        }

        let command = krabb_core::task::Command {
            id: format!("remote-decide-{}", request.approval),
            action,
            revision: task.revision,
            instruction: String::new(),
        };

        store.control_task(&request.task, &command)
    })?;

    task(state, Caller { arguments: json!({"task": request.task}), ..caller })
}

/// The caller's tasks that wait on an approval.
fn approvals(state: &State, caller: Caller) -> io::Result<Value> {
    let Empty {} = arguments(&caller)?;
    let store = state.sessions.lock().map_err(lock)?;
    let principal = Principal::Client(caller.client.clone());

    let waiting = store
        .tasks
        .values()
        .filter(|task| remote(task, &principal) && pending(task).is_some())
        .map(|task| {
            json!({"task": task.id, "conversation": task.origin.session,
                "approval": waiting(task)})
        })
        .collect::<Vec<_>>();

    Ok(json!({"approvals": waiting}))
}

/// The caller's conversations, newest first, without their messages.
fn conversations(state: &State, caller: Caller) -> io::Result<Value> {
    let Empty {} = arguments(&caller)?;
    let store = state.sessions.lock().map_err(lock)?;
    let principal = Principal::Client(caller.client.clone());

    let mut owned =
        store.sessions.values().filter(|session| own(session, &principal)).collect::<Vec<_>>();

    owned.sort_by_key(|session| std::cmp::Reverse(session.updated));

    let listed = owned
        .into_iter()
        .take(CONVERSATION_LIMIT)
        .map(|session| {
            json!({"conversation": session.id, "context": session.context,
                "messages": session.messages.len(), "updated": session.updated})
        })
        .collect::<Vec<_>>();

    Ok(json!({"conversations": listed}))
}

/// One of the caller's conversations, as the person's and Krabb's text messages.
fn conversation(state: &State, caller: Caller) -> io::Result<Value> {
    let request: ConversationQuery = arguments(&caller)?;
    let store = state.sessions.lock().map_err(lock)?;
    let principal = Principal::Client(caller.client.clone());

    let session = store
        .sessions
        .get(&request.conversation)
        .filter(|session| own(session, &principal))
        .ok_or_else(|| not_found(UNSEEN))?;

    let mut messages = Vec::new();
    let mut size = 0;

    // Newest first, so the bounds keep the latest messages, then back in order.
    for message in session.messages.iter().rev() {
        if !matches!(message.role, Role::User | Role::Assistant) {
            continue;
        }

        let text = message.content.iter().map(Content::render).collect::<Vec<_>>().join("\n");

        size += text.len();

        if messages.len() == MESSAGE_LIMIT || size > MESSAGE_BYTES {
            break;
        }

        messages.push(json!({"role": message.role, "text": text}));
    }

    messages.reverse();

    Ok(json!({"conversation": session.id, "context": session.context, "messages": messages}))
}

/// Whether TASK belongs to a remote conversation PRINCIPAL started.
fn remote(task: &crate::state::Task, principal: &Principal) -> bool {
    task.origin.session.starts_with("remote-") && task.origin.source() == *principal
}

/// Whether SESSION is a remote conversation PRINCIPAL started.
fn own(session: &crate::state::Session, principal: &Principal) -> bool {
    session.id.starts_with("remote-") && session.source.as_ref() == Some(principal)
}

/// Cancels a task for the caller that started it, and answers with its state.
fn cancel(state: &State, caller: Caller) -> io::Result<Value> {
    let request: TaskQuery = arguments(&caller)?;

    // The revision is read under the same lock that applies the cancel, so a busy task cannot
    // make it stale.
    tasks::apply(state, &request.task, |store| {
        let task = owned(store, &caller.client, &request.task)?;

        // A reporting task has its result already, and A2A shows it as completed.
        if task.status.terminal() || task.status == TaskStatus::Reporting {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, ENDED));
        }

        let command = krabb_core::task::Command {
            id: format!("remote-cancel-{}", task.revision),
            action: krabb_core::task::Action::Cancel,
            revision: task.revision,
            instruction: String::new(),
        };

        store.control_task(&request.task, &command)
    })?;

    task(state, caller)
}

fn pause(state: &State, caller: Caller) -> io::Result<Value> {
    let request: TaskQuery = arguments(&caller)?;

    control(state, caller, &request.task, krabb_core::task::Action::Pause, String::new())
}

fn resume(state: &State, caller: Caller) -> io::Result<Value> {
    let request: TaskQuery = arguments(&caller)?;

    control(state, caller, &request.task, krabb_core::task::Action::Resume, String::new())
}

fn steer(state: &State, caller: Caller) -> io::Result<Value> {
    let request: Steering = arguments(&caller)?;

    if request.instruction.trim().is_empty()
        || request.instruction.len() > krabb_core::task::INSTRUCTION_LIMIT
    {
        return Err(invalid("the instruction must be visible and within the instruction limit"));
    }

    control(state, caller, &request.task, krabb_core::task::Action::Steer, request.instruction)
}

/// Applies ACTION to a task the caller started, as its owner would with `/task`, and answers
/// with the task's state.
fn control(
    state: &State,
    caller: Caller,
    id: &str,
    action: krabb_core::task::Action,
    instruction: String,
) -> io::Result<Value> {
    // The revision is read under the same lock that applies the control, so a busy task cannot
    // make it stale.
    tasks::apply(state, id, |store| {
        let task = owned(store, &caller.client, id)?;

        if task.status.terminal() || task.status == TaskStatus::Reporting {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, ENDED));
        }

        // A caller's request ID names the control, so a retried steer is applied once.
        let name = match &caller.id {
            Some(request) => digest(&format!("{}\0{request}", caller.client), 12),
            None => task.revision.to_string(),
        };

        let command = krabb_core::task::Command {
            id: format!("remote-{action:?}-{name}").to_lowercase(),
            action,
            revision: task.revision,
            instruction,
        };

        // A retry finds the control already applied, at the revision it had then.
        if task.commands.iter().any(|receipt| receipt.command.id == command.id) {
            return Ok(());
        }

        store.control_task(id, &command).map(|_| ()).map_err(|error| {
            io::Error::new(io::ErrorKind::PermissionDenied, format!("{REFUSED}: {error}"))
        })
    })?;

    // Read back by the task alone, since a steer's caller also carries its instruction.
    task(state, Caller { arguments: json!({"task": id}), ..caller })
}

/// The task, only when CLIENT started it.
fn owned<'a>(store: &'a Store, client: &str, id: &str) -> io::Result<&'a crate::state::Task> {
    store
        .tasks
        .get(id)
        .filter(|task| {
            // Only remote conversations: a client ID used locally too keeps its other tasks.
            remote(task, &Principal::Client(client.to_owned()))
        })
        .ok_or_else(|| not_found(MISSING))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALPHA: &str = "alpha-token";
    const BETA: &str = "beta-token";

    fn fixture(label: &str) -> State {
        let mut state = super::super::tests::state_at(&format!("remote-{label}"));
        let _ = std::fs::remove_dir_all(&state.home);

        std::fs::create_dir_all(state.home.join("plugins").join("fixture")).unwrap();

        state.sessions = Arc::new(Mutex::new(
            crate::state::Store::load(state.home.join("data/sessions/index.json")).unwrap(),
        ));

        state.config.agents.insert(
            "research".into(),
            crate::remote::Agent {
                provider: "fixture".into(),
                model: None,
                instructions: Some("Cite every source.".into()),
            },
        );

        for (id, token, agents) in
            [("alpha", ALPHA, vec!["research".to_owned()]), ("beta", BETA, vec![])]
        {
            state.config.clients.insert(
                id.into(),
                crate::ClientConfig {
                    agents,
                    token: Some(crate::remote::hash(token)),
                    ..crate::ClientConfig::default()
                },
            );
        }

        state
    }

    fn run(state: &State, token: &str, operation: &str, arguments: Value) -> io::Result<Value> {
        call(&json!({"token": token, "operation": operation, "arguments": arguments}), state)
    }

    fn start(state: &State, token: &str, id: &str) -> io::Result<Value> {
        call(
            &json!({"token": token, "operation": "agent_send", "id": id, "arguments":
                {"agent": "research", "context": "trip", "text": "Plan the trip."}}),
            state,
        )
    }

    fn start_with(state: &State, id: &str, text: &str) -> io::Result<Value> {
        call(
            &json!({"token": ALPHA, "operation": "agent_send", "id": id, "arguments":
                {"agent": "research", "context": "trip", "text": text}}),
            state,
        )
    }

    fn agents(state: &State, token: &str) -> Value {
        run(state, token, "agents_list", json!({})).unwrap()["agents"].clone()
    }

    #[test]
    fn an_unknown_token_reaches_nothing() {
        let state = fixture("unknown");

        let refusals = [
            catalog(&json!({"token": "guess"}), &state),
            run(&state, "guess", "agents_list", json!({})),
            start(&state, "guess", "request-1"),
            run(&state, "guess", "task_read", json!({"task": "any"})),
            run(&state, "guess", "task_cancel", json!({"task": "any"})),
        ];

        for refusal in refusals {
            assert_eq!(refusal.unwrap_err().to_string(), UNAUTHORIZED);
        }

        assert!(state.sessions.lock().unwrap().tasks.is_empty());
    }

    #[test]
    fn a_client_reaches_only_its_granted_agents_with_their_instructions() {
        let state = fixture("granted");

        assert_eq!(agents(&state, ALPHA), json!(["research"]));
        assert_eq!(agents(&state, BETA), json!([]));
        assert!(start(&state, BETA, "request-1").unwrap_err().to_string().contains("may not"));

        let started = start(&state, ALPHA, "request-1").unwrap();
        let id = started["task"].as_str().unwrap().to_owned();

        assert_eq!(started["context"], "trip");
        assert_eq!(started["status"], "queued");

        let replayed = start(&state, ALPHA, "request-1").unwrap();

        assert_eq!(replayed["task"], id.as_str());
        assert_eq!(replayed["replayed"], true);

        let store = state.sessions.lock().unwrap();
        let saved = &store.tasks[&id];

        assert!(saved.instruction.starts_with("Agent instructions:\nCite every source."));
        assert!(saved.instruction.ends_with("Plan the trip."));
        assert_eq!(store.tasks.len(), 1);
    }

    #[test]
    fn only_the_client_that_started_a_task_can_read_or_cancel_it() {
        let state = fixture("owned");
        let id = start(&state, ALPHA, "request-1").unwrap()["task"].as_str().unwrap().to_owned();

        let task = |token: &str| run(&state, token, "task_read", json!({"task": id}));
        let cancel = |token: &str| run(&state, token, "task_cancel", json!({"task": id}));

        let current = task(ALPHA).unwrap();

        assert_eq!(
            (current["state"].as_str(), current["context"].as_str()),
            (Some("queued"), Some("trip"))
        );

        for denied in [task(BETA), cancel(BETA)] {
            assert_eq!(denied.unwrap_err().kind(), io::ErrorKind::NotFound);
        }

        let cancelled = cancel(ALPHA).unwrap();

        assert!(["cancelled", "cancelling"].contains(&cancelled["state"].as_str().unwrap()));

        let status = state.sessions.lock().unwrap().tasks[&id].status;

        assert!(matches!(status, TaskStatus::Cancelled | TaskStatus::Cancelling), "{status:?}");

        for ended in [TaskStatus::Reporting, TaskStatus::Completed] {
            state.sessions.lock().unwrap().tasks.get_mut(&id).unwrap().status = ended;

            assert_eq!(cancel(ALPHA).unwrap_err().to_string(), ENDED);
        }
    }

    #[test]
    fn grants_decide_which_operations_a_client_sees_and_runs() {
        let mut state = fixture("grants");

        let names = |state: &State| {
            catalog(&json!({"token": ALPHA}), state).unwrap()["operations"]
                .as_array()
                .unwrap()
                .iter()
                .map(|operation| operation["name"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };

        assert_eq!(
            names(&state),
            [
                "agents_list",
                "agent_send",
                "task_read",
                "task_cancel",
                "task_approve",
                "task_deny",
                "approvals_list",
                "conversations_list",
                "conversation_read",
            ]
        );

        let id = start(&state, ALPHA, "request-1").unwrap()["task"].as_str().unwrap().to_owned();

        state.config.clients.get_mut("alpha").unwrap().grants = Some(vec![Grant::Read]);

        assert_eq!(
            names(&state),
            [
                "agents_list",
                "task_read",
                "approvals_list",
                "conversations_list",
                "conversation_read"
            ]
        );

        assert_eq!(start(&state, ALPHA, "request-2").unwrap_err().to_string(), UNPERMITTED);

        let refused = run(&state, ALPHA, "task_cancel", json!({"task": id}));

        assert_eq!(refused.unwrap_err().to_string(), UNPERMITTED);
        assert_eq!(run(&state, ALPHA, "task_read", json!({"task": id})).unwrap()["task"], id);
        assert_eq!(state.sessions.lock().unwrap().tasks.len(), 1);
    }

    #[test]
    fn a_call_needs_a_known_operation_its_own_arguments_and_a_request_id_to_send() {
        let state = fixture("arguments");

        let unknown = run(&state, ALPHA, "shell_run", json!({"command": "ls"}));

        assert_eq!(unknown.unwrap_err().to_string(), UNKNOWN);

        let extra = run(&state, ALPHA, "agents_list", json!({"all": true}));

        assert!(extra.unwrap_err().to_string().contains("arguments are invalid"));

        let anonymous = run(&state, ALPHA, "agent_send", json!({"agent": "research", "text": "x"}));

        assert!(anonymous.unwrap_err().to_string().contains("request ID"));

        let blank = start_with(&state, "request-1", "  ");

        assert!(blank.unwrap_err().to_string().starts_with(INVALID));
        assert!(
            state.sessions.lock().unwrap().sessions.keys().all(|id| !id.starts_with("remote-"))
        );

        start_with(&state, "request-1", "Plan the trip.").unwrap();

        let reused = start_with(&state, "request-1", "Plan another trip.");

        assert!(reused.unwrap_err().to_string().starts_with(INVALID));

        let described = catalog(&json!({"token": ALPHA}), &state).unwrap();

        assert_eq!(described["client"], "alpha");
        assert_eq!(described["operations"][1]["input"]["required"], json!(["agent", "text"]));
        assert_eq!(described["operations"][1]["mutates"], true);
        assert_eq!(state.sessions.lock().unwrap().tasks.len(), 1);
    }

    #[test]
    fn a_retried_request_without_a_context_replays_its_task() {
        let state = fixture("retry");

        let message = |id: &str| {
            call(
                &json!({"token": ALPHA, "operation": "agent_send", "id": id,
                    "arguments": {"agent": "research", "text": "Plan the trip."}}),
                &state,
            )
            .unwrap()
        };

        let first = message("request-1");
        let retried = message("request-1");

        assert_eq!((&retried["task"], &retried["context"]), (&first["task"], &first["context"]));
        assert_eq!(retried["replayed"], true);
        assert_ne!(message("request-2")["context"], first["context"]);
        assert_eq!(state.sessions.lock().unwrap().tasks.len(), 2);
    }

    #[test]
    fn only_the_client_that_started_a_task_answers_its_approval() {
        let state = fixture("approve");
        let started = start(&state, ALPHA, "request-1").unwrap();
        let id = started["task"].as_str().unwrap().to_owned();

        let decision = json!({"task": id, "approval": "approval-1"});
        let idle = run(&state, ALPHA, "task_approve", decision.clone());

        assert_eq!(idle.unwrap_err().to_string(), IDLE);

        {
            let mut store = state.sessions.lock().unwrap();
            let task = store.tasks.get_mut(&id).unwrap();

            task.status = TaskStatus::Blocked;
            task.approval = Some(crate::state::Approval {
                id: "approval-1".into(),
                tool: "file_write".into(),
                args: json!({"path": "trip.md"}),
                text: "Write trip.md.".into(),
                generation: task.step,
                decision: None,
                started: false,
            });
        }

        let listed = run(&state, ALPHA, "approvals_list", json!({})).unwrap();

        assert_eq!(listed["approvals"][0]["task"], id.as_str());
        assert_eq!(listed["approvals"][0]["approval"]["text"], "Write trip.md.");
        assert_eq!(run(&state, BETA, "approvals_list", json!({})).unwrap()["approvals"], json!([]));

        let read = run(&state, ALPHA, "task_read", json!({"task": id})).unwrap();

        assert_eq!(read["approval"]["id"], "approval-1");
        assert_eq!(read["approval"]["tool"], "file_write");
        assert_eq!(read["conversation"], started["conversation"]);

        let stranger = run(&state, BETA, "task_approve", decision.clone());

        assert_eq!(stranger.unwrap_err().kind(), io::ErrorKind::NotFound);

        let stale = run(&state, ALPHA, "task_approve", json!({"task": id, "approval": "old"}));

        assert_eq!(stale.unwrap_err().to_string(), IDLE);

        run(&state, ALPHA, "task_deny", decision.clone()).unwrap();

        let retried = run(&state, ALPHA, "task_deny", decision.clone());

        assert_eq!(retried.unwrap()["task"], id.as_str());
        assert_eq!(run(&state, ALPHA, "task_approve", decision).unwrap_err().to_string(), IDLE);

        let decided = state.sessions.lock().unwrap().tasks[&id].approval.clone().unwrap();

        assert_eq!(decided.decision, Some(false));
    }

    #[test]
    fn a_task_that_needs_the_owner_says_why() {
        let state = fixture("reason");
        let started = start(&state, ALPHA, "request-1").unwrap();
        let id = started["task"].as_str().unwrap().to_owned();
        let read = || run(&state, ALPHA, "task_read", json!({"task": id})).unwrap();

        assert!(read()["reason"].is_null());

        {
            let mut store = state.sessions.lock().unwrap();
            let task = store.tasks.get_mut(&id).unwrap();

            task.status = TaskStatus::Blocked;
            task.last_notice = "Still searching flights.".into();
            task.last_notified = task.updated.saturating_sub(5);
        }

        assert!(read()["reason"].is_null(), "an earlier step's update is not why it stopped");

        {
            let mut store = state.sessions.lock().unwrap();
            let task = store.tasks.get_mut(&id).unwrap();

            task.last_notice = "The turn exceeds the model's input budget.".into();
            task.last_notified = task.updated;
        }

        assert_eq!(read()["reason"], "The turn exceeds the model's input budget.");

        {
            let mut store = state.sessions.lock().unwrap();
            let task = store.tasks.get_mut(&id).unwrap();

            task.approval = Some(crate::state::Approval {
                id: "approval-1".into(),
                tool: "file_write".into(),
                args: json!({"path": "trip.md"}),
                text: "Write trip.md.".into(),
                generation: task.step,
                decision: None,
                started: false,
            });
        }

        let waiting = read();

        assert!(waiting["reason"].is_null());
        assert_eq!(waiting["approval"]["id"], "approval-1");
    }

    #[test]
    fn a_client_lists_and_reads_only_its_own_conversations() {
        let state = fixture("conversations");
        let started = start(&state, ALPHA, "request-1").unwrap();
        let conversation = started["conversation"].as_str().unwrap().to_owned();

        let listed = run(&state, ALPHA, "conversations_list", json!({})).unwrap();

        assert_eq!(listed["conversations"][0]["conversation"], conversation.as_str());
        assert_eq!(listed["conversations"][0]["context"], "trip");

        let empty = run(&state, BETA, "conversations_list", json!({})).unwrap();

        assert_eq!(empty["conversations"], json!([]));

        let read = |token: &str| {
            run(&state, token, "conversation_read", json!({"conversation": conversation}))
        };

        assert_eq!(read(ALPHA).unwrap()["context"], "trip");
        assert_eq!(read(BETA).unwrap_err().to_string(), UNSEEN);

        let local = run(&state, ALPHA, "conversation_read", json!({"conversation": "main"}));

        assert_eq!(local.unwrap_err().to_string(), UNSEEN);
    }

    #[test]
    fn each_caller_agent_and_context_has_its_own_valid_conversation() {
        let one = session("alpha", "research", "context-1");

        assert!(crate::valid(&one));
        assert_eq!(one, session("alpha", "research", "context-1"));
        assert_ne!(one, session("beta", "research", "context-1"));
        assert_ne!(one, session("alpha", "writer", "context-1"));
        assert_ne!(one, session("alpha", "research", "context-2"));
        assert!(crate::valid(&session("alpha", "research", &"x".repeat(256))));
    }

    /// Saves an idle conversation of CLIENT that last changed at UPDATED.
    fn plant(state: &State, client: &str, id: &str, updated: u64) {
        let mut store = state.sessions.lock().unwrap();

        store.ensure(id, "unset").unwrap();

        let session = store.sessions.get_mut(id).unwrap();

        session.source = Some(Principal::Client(client.into()));
        session.updated = updated;
    }

    fn kept(state: &State, id: &str) -> bool {
        state.sessions.lock().unwrap().sessions.contains_key(id)
    }

    fn owned_by(state: &State, client: &str) -> usize {
        let principal = Principal::Client(client.into());
        let store = state.sessions.lock().unwrap();

        store.sessions.values().filter(|session| own(session, &principal)).count()
    }

    fn limited(label: &str, overflow: Option<Overflow>) -> State {
        let mut state = fixture(label);
        let alpha = state.config.clients.get_mut("alpha").unwrap();

        alpha.conversations = Some(2);
        alpha.overflow = overflow;

        state
    }

    #[test]
    fn a_failed_send_leaves_no_conversation_it_created() {
        let state = fixture("failed");

        let started = start(&state, ALPHA, "request-1").unwrap();
        let kept_conversation = started["conversation"].as_str().unwrap().to_owned();
        let before = state.sessions.lock().unwrap().sessions.len();

        std::fs::remove_dir_all(state.home.join("plugins").join("fixture")).unwrap();

        let fresh = call(
            &json!({"token": ALPHA, "operation": "agent_send", "id": "request-2", "arguments":
                {"agent": "research", "context": "elsewhere", "text": "Plan another trip."}}),
            &state,
        );

        assert!(fresh.unwrap_err().to_string().contains("not installed"));
        assert!(start(&state, ALPHA, "request-3").is_err());

        let store = state.sessions.lock().unwrap();

        assert_eq!(store.sessions.len(), before);
        assert!(store.sessions.contains_key(&kept_conversation));
    }

    #[test]
    fn a_full_client_makes_room_from_its_own_oldest_idle_conversation() {
        let state = limited("evict", None);

        plant(&state, "beta", "remote-beta-old", 0);
        plant(&state, "alpha", "remote-alpha-old", 1);
        plant(&state, "alpha", "remote-alpha-new", 2);

        let started = start(&state, ALPHA, "request-1").unwrap();

        assert!(!kept(&state, "remote-alpha-old"));
        assert!(kept(&state, "remote-alpha-new"));
        assert!(kept(&state, "remote-beta-old"));
        assert!(kept(&state, started["conversation"].as_str().unwrap()));
        assert_eq!(owned_by(&state, "alpha"), 2);
    }

    #[test]
    fn a_client_over_its_limit_loses_one_conversation_per_new_one() {
        let mut state = limited("over", None);

        state.config.clients.get_mut("alpha").unwrap().conversations = Some(10);

        for index in 0..13 {
            plant(&state, "alpha", &format!("remote-alpha-{index}"), index);
        }

        start(&state, ALPHA, "request-1").unwrap();

        assert_eq!(owned_by(&state, "alpha"), 13);
        assert!(!kept(&state, "remote-alpha-0"));
        assert!((1..13).all(|index| kept(&state, &format!("remote-alpha-{index}"))));
    }

    #[test]
    fn a_failed_send_removes_no_conversation_for_room() {
        let state = limited("unsent", None);

        plant(&state, "alpha", "remote-alpha-old", 1);
        plant(&state, "alpha", "remote-alpha-new", 2);

        std::fs::remove_dir_all(state.home.join("plugins").join("fixture")).unwrap();

        assert!(start(&state, ALPHA, "request-1").is_err());
        assert!(kept(&state, "remote-alpha-old"));
        assert!(kept(&state, "remote-alpha-new"));
        assert_eq!(owned_by(&state, "alpha"), 2);
    }

    #[test]
    fn a_conversation_with_work_left_is_never_removed_for_room() {
        let state = limited("busy", None);

        plant(&state, "alpha", "remote-alpha-old", 1);
        plant(&state, "alpha", "remote-alpha-new", 2);

        state.sessions.lock().unwrap().sessions.get_mut("remote-alpha-old").unwrap().status =
            "working".into();

        start(&state, ALPHA, "request-1").unwrap();

        assert!(kept(&state, "remote-alpha-old"));
        assert!(!kept(&state, "remote-alpha-new"));

        // The conversation just started holds a queued task, so nothing is idle now.
        let crowded = call(
            &json!({"token": ALPHA, "operation": "agent_send", "id": "request-3", "arguments":
                {"agent": "research", "context": "elsewhere", "text": "Plan another trip."}}),
            &state,
        )
        .unwrap_err();

        assert_eq!(crowded.to_string(), CROWDED);
        assert_eq!(crate::remote::code(&crowded.to_string()), -32002);
    }

    #[test]
    fn a_client_that_refuses_keeps_its_conversations() {
        let state = limited("refuse", Some(Overflow::Refuse));

        plant(&state, "alpha", "remote-alpha-old", 1);
        plant(&state, "alpha", "remote-alpha-new", 2);

        assert_eq!(start(&state, ALPHA, "request-1").unwrap_err().to_string(), CROWDED);
        assert!(kept(&state, "remote-alpha-old"));
        assert!(kept(&state, "remote-alpha-new"));
    }

    #[test]
    fn other_conversations_do_not_count_toward_a_client_limit() {
        let state = limited("others", Some(Overflow::Refuse));

        plant(&state, "alpha", "remote-alpha-old", 1);

        for index in 0..3 {
            plant(&state, "beta", &format!("remote-beta-{index}"), index);
        }

        state.sessions.lock().unwrap().ensure("chat", "unset").unwrap();

        start(&state, ALPHA, "request-1").unwrap();

        assert!(kept(&state, "remote-alpha-old"));
        assert!((0..3).all(|index| kept(&state, &format!("remote-beta-{index}"))));
    }

    #[test]
    fn only_remote_clients_take_a_conversation_limit_within_the_host_limit() {
        let mut clients = BTreeMap::new();
        let mut client = crate::ClientConfig {
            token: Some(crate::remote::hash(ALPHA)),
            conversations: Some(0),
            ..crate::ClientConfig::default()
        };

        clients.insert("alpha".to_owned(), client.clone());

        assert!(crate::remote::validate(&BTreeMap::new(), &clients).is_err());

        client.conversations = Some(crate::state::LIMIT);
        clients.insert("alpha".to_owned(), client.clone());

        assert!(crate::remote::validate(&BTreeMap::new(), &clients).is_ok());

        client.token = None;
        clients.insert("alpha".to_owned(), client);

        assert!(crate::remote::validate(&BTreeMap::new(), &clients).is_err());
    }

    async fn command_run(state: &State, token: &str, text: &str) -> IpcResponse {
        let params = json!({"token": token, "operation": "command_run",
            "arguments": {"agent": "research", "context": "trip", "text": text}});

        command(&IpcRequest::call(7, "", "remote.call", params), state).await
    }

    #[tokio::test]
    async fn a_granted_client_runs_read_only_commands_and_reads_the_reply_as_data() {
        let mut state = fixture("commands-granted");

        state.config.clients.get_mut("alpha").unwrap().grants =
            Some(vec![Grant::Read, Grant::Commands]);

        let listed = catalog(&json!({"token": ALPHA}), &state).unwrap();

        assert!(
            listed["operations"].as_array().unwrap().iter().any(|op| op["name"] == "command_run")
        );

        let response = command_run(&state, ALPHA, "/help").await;
        let result = response.result.unwrap_or_else(|| panic!("{:?}", response.error));

        assert_eq!(response.id, 7);
        assert_eq!(result["handled"], true);
        assert!(!result["text"].as_str().unwrap().is_empty());
        assert!(result["reply"]["title"].is_string(), "{result}");

        let _ = std::fs::remove_dir_all(&state.home);
    }

    #[tokio::test]
    async fn commands_need_their_own_grant_a_granted_agent_and_a_read_only_command() {
        let mut state = fixture("commands-refused");

        // A client from before grants existed keeps read and create, but not commands.
        let legacy = command_run(&state, ALPHA, "/status").await.error.unwrap();

        assert_eq!(legacy.message, UNPERMITTED);
        assert!(
            !catalog(&json!({"token": ALPHA}), &state).unwrap()["operations"]
                .as_array()
                .unwrap()
                .iter()
                .any(|op| op["name"] == "command_run")
        );

        state.config.clients.get_mut("alpha").unwrap().grants = Some(vec![Grant::Commands]);
        state.config.clients.get_mut("beta").unwrap().grants = Some(vec![Grant::Commands]);

        for text in
            ["/model other", "/access standard", "/plugin install x", "hello", "/task cancel 1"]
        {
            let refused = command_run(&state, ALPHA, text).await.error.unwrap();

            assert!(refused.message.starts_with(INVALID), "{text}: {}", refused.message);
        }

        let ungranted = command_run(&state, BETA, "/status").await.error.unwrap();

        assert_eq!(ungranted.message, UNGRANTED);
        assert_eq!(
            command_run(&state, "guess", "/status").await.error.unwrap().message,
            UNAUTHORIZED
        );

        let _ = std::fs::remove_dir_all(&state.home);
    }

    #[test]
    fn only_reading_forms_of_commands_are_readable() {
        for text in [
            "/help",
            "/help model",
            "/status",
            "/model",
            "/model list",
            "/model list gpt",
            "/plugin",
            "/approvals",
            "/task",
            "/task list",
        ] {
            assert!(readable(text), "{text}");
        }

        for text in [
            "/model gpt",
            "/model listed",
            "/task list all",
            "/task approve 1",
            "/plugin remove x",
            "/status now",
            "/new",
            "/access",
            "/krabb nothing",
            "plain text",
        ] {
            assert!(!readable(text), "{text}");
        }
    }

    #[tokio::test]
    async fn a_command_reads_the_conversation_agent_send_started() {
        let mut state = fixture("commands-existing");

        state.config.clients.get_mut("alpha").unwrap().grants =
            Some(vec![Grant::Create, Grant::Commands]);

        start(&state, ALPHA, "request-1").unwrap();

        let response = command_run(&state, ALPHA, "/task list").await;
        let result = response.result.unwrap_or_else(|| panic!("{:?}", response.error));

        assert_eq!(result["handled"], true);
        assert!(result["text"].as_str().unwrap().contains("Plan the trip"), "{result}");

        let _ = std::fs::remove_dir_all(&state.home);
    }

    #[test]
    fn a_client_granted_control_pauses_resumes_and_steers_only_its_own_tasks() {
        let mut state = fixture("control");

        state.config.clients.get_mut("alpha").unwrap().grants =
            Some(vec![Grant::Create, Grant::Control]);
        state.config.clients.get_mut("beta").unwrap().grants = Some(vec![Grant::Control]);

        let id = start(&state, ALPHA, "request-1").unwrap()["task"].as_str().unwrap().to_owned();
        let status = || state.sessions.lock().unwrap().tasks[&id].status;

        assert_eq!(
            run(&state, BETA, "task_pause", json!({"task": id})).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );

        run(&state, ALPHA, "task_pause", json!({"task": id})).unwrap();

        assert_eq!(status(), TaskStatus::Paused);

        run(&state, ALPHA, "task_resume", json!({"task": id})).unwrap();

        assert_eq!(status(), TaskStatus::Queued);

        let steered = json!({"task": id, "instruction": "Only plan the first day."});

        run(&state, ALPHA, "task_steer", steered).unwrap();

        // Steering adds the instruction as a clarification, keeping the original goal.
        let instruction = state.sessions.lock().unwrap().tasks[&id].instruction.clone();

        assert!(
            instruction.ends_with("User clarification:\nOnly plan the first day."),
            "{instruction}"
        );

        let blank = run(&state, ALPHA, "task_steer", json!({"task": id, "instruction": " "}));

        assert!(blank.unwrap_err().to_string().starts_with(INVALID));

        let early = run(&state, ALPHA, "task_resume", json!({"task": id})).unwrap_err().to_string();

        assert!(early.starts_with(REFUSED), "{early}");
        assert_eq!(crate::remote::code(&early), -32002);

        let retried = |instruction: &str| {
            call(
                &json!({"token": ALPHA, "operation": "task_steer", "id": "steer-1",
                    "arguments": {"task": id, "instruction": instruction}}),
                &state,
            )
        };

        retried("Also book a hotel.").unwrap();
        retried("Also book a hotel.").unwrap();

        let instruction = state.sessions.lock().unwrap().tasks[&id].instruction.clone();

        assert_eq!(instruction.matches("Also book a hotel.").count(), 1, "{instruction}");

        state.sessions.lock().unwrap().tasks.get_mut(&id).unwrap().status = TaskStatus::Completed;

        assert_eq!(
            run(&state, ALPHA, "task_pause", json!({"task": id})).unwrap_err().to_string(),
            ENDED
        );
    }

    #[test]
    fn controls_need_their_own_grant() {
        let mut state = fixture("control-grant");
        let id = start(&state, ALPHA, "request-1").unwrap()["task"].as_str().unwrap().to_owned();

        for grants in [None, Some(vec![Grant::Create, Grant::Commands])] {
            state.config.clients.get_mut("alpha").unwrap().grants = grants;

            for operation in ["task_pause", "task_resume", "task_steer"] {
                let refused = run(&state, ALPHA, operation, json!({"task": id}));

                assert_eq!(refused.unwrap_err().to_string(), UNPERMITTED, "{operation}");
            }
        }
    }
}
