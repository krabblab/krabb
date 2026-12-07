//! Krabb's own HTTP shape: send a message and wait for, stream, or later read its task; answer
//! approvals; and read conversations.

use super::*;

use crate::{
    http::{Events, Fault, Incoming},
    serve::Context,
    task::Stage,
};

use crate::task::HEARTBEAT;

use tokio::{net::TcpStream, time::Instant};

/// Answers a route that maps one to one onto a Krabb operation.
pub(crate) async fn pass(
    stream: &mut TcpStream,
    context: &Context,
    token: &str,
    operation: &str,
    arguments: Value,
) -> std::io::Result<()> {
    match host::operation(&context.emitter, token, operation, arguments, None).await {
        Ok(value) => http::reply(stream, 200, &value).await,
        Err(fault) => http::fault(stream, &fault).await,
    }
}

/// Runs a read-only conversation command, such as `/status`, and answers with its reply as
/// text and as data, so an app can draw it the way channels show it.
pub(crate) async fn command(
    stream: &mut TcpStream,
    context: &Context,
    request: &Incoming,
    token: &str,
) -> std::io::Result<()> {
    let body = match request.json() {
        Ok(body) => body,
        Err(fault) => return http::fault(stream, &fault).await,
    };

    let (Some(agent), Some(text)) = (body["agent"].as_str(), body["text"].as_str()) else {
        return http::fault(stream, &Fault::new(400, "Send an agent and a command text.")).await;
    };

    let mut arguments = json!({"agent": agent, "text": text});

    if let Some(conversation) = body["context"].as_str() {
        arguments["context"] = json!(conversation);
    }

    pass(stream, context, token, "command_run", arguments).await
}

/// Gives a task a new instruction, sent as `instruction`, and answers with the task.
pub(crate) async fn steer(
    stream: &mut TcpStream,
    context: &Context,
    request: &Incoming,
    token: &str,
    task: &str,
) -> std::io::Result<()> {
    let body = match request.json() {
        Ok(body) => body,
        Err(fault) => return http::fault(stream, &fault).await,
    };

    let Some(instruction) = body["instruction"].as_str() else {
        return http::fault(stream, &Fault::new(400, "Send the new instruction.")).await;
    };

    let arguments = json!({"task": task, "instruction": instruction});

    // An Idempotency-Key makes a retried steer add its instruction only once.
    let id = request.idempotency.clone().unwrap_or_else(host::unique);

    match host::operation(&context.emitter, token, "task_steer", arguments, Some(&id)).await {
        Ok(value) => http::reply(stream, 200, &value).await,
        Err(fault) => http::fault(stream, &fault).await,
    }
}

/// Approves or denies the approval a task waits on, named by the ID the caller read, then
/// answers with the task.
pub(crate) async fn decide(
    stream: &mut TcpStream,
    context: &Context,
    request: &Incoming,
    token: &str,
    task: &str,
    approve: bool,
) -> std::io::Result<()> {
    let body = match request.json() {
        Ok(body) => body,
        Err(fault) => return http::fault(stream, &fault).await,
    };

    let Some(approval) = body["approval"].as_str() else {
        let fault = Fault::new(400, "Send the approval ID that the task shows.");

        return http::fault(stream, &fault).await;
    };

    let operation = if approve { "task_approve" } else { "task_deny" };

    let arguments = json!({"task": task, "approval": approval});

    pass(stream, context, token, operation, arguments).await
}

/// `POST /v1/messages`: starts a task with one of the client's agents, then waits for its
/// reply, streams its progress, or answers at once when the caller asks not to wait.
pub(crate) async fn message(
    stream: &mut TcpStream,
    context: &Context,
    request: &Incoming,
    token: &str,
) -> std::io::Result<()> {
    let body = match request.json() {
        Ok(body) => body,
        Err(fault) => return http::fault(stream, &fault).await,
    };

    let waits = body["stream"] == true || body["wait"] != false;

    // Only requests that wait hold a slot of the smaller pool, so waiting replies never keep
    // a client from reaching the routes that would let them finish, such as an approval.
    let slot = match waits.then(|| context.waiting()).transpose() {
        Ok(slot) => slot,
        Err(fault) => return http::fault(stream, &fault).await,
    };

    let started = match start(context, request, &body, token).await {
        Ok(started) => started,
        Err(fault) => return http::fault(stream, &fault).await,
    };

    let task = started["task"].as_str().unwrap_or_default().to_owned();

    if body["stream"] == true {
        return follow(stream, context, token, &task, &started).await;
    }

    if slot.is_none() {
        return http::reply(stream, 202, &started).await;
    }

    let deadline = Instant::now() + context.wait;

    let settled = match task::settle(&context.emitter, token, &task, deadline).await {
        Ok(Some(read)) => Ok(read),
        Ok(None) => task::read(&context.emitter, token, &task).await,
        Err(fault) => Err(fault),
    };

    let settled = match settled {
        Ok(settled) => settled,
        Err(fault) => return http::fault(stream, &fault).await,
    };

    let status = if task::stage(&settled) == Stage::Replied { 200 } else { 202 };

    http::reply(stream, status, &settled).await
}

async fn start(
    context: &Context,
    request: &Incoming,
    body: &Value,
    token: &str,
) -> Result<Value, Fault> {
    let (Some(agent), Some(text)) = (body["agent"].as_str(), body["text"].as_str()) else {
        return Err(Fault::new(400, "Send an agent and a text."));
    };

    let mut arguments = json!({"agent": agent, "text": text});

    if let Some(conversation) = body["context"].as_str() {
        arguments["context"] = json!(conversation);
    }

    // A caller's Idempotency-Key makes a retried request replay its task instead of starting
    // another.
    let id = request.idempotency.clone().unwrap_or_else(host::unique);

    host::operation(&context.emitter, token, "agent_send", arguments, Some(&id)).await
}

/// Streams a task as server-sent events: `task` when it starts, `state` as it changes,
/// `approval` when it waits on one, then `message` with the reply and `done`.
async fn follow(
    stream: &mut TcpStream,
    context: &Context,
    token: &str,
    task: &str,
    started: &Value,
) -> std::io::Result<()> {
    let mut events = Events::start(stream).await?;
    let deadline = Instant::now() + context.wait;
    let mut seen = Value::Null;

    events.send(Some("task"), &started.to_string()).await?;

    loop {
        let until = (Instant::now() + HEARTBEAT).min(deadline);

        let current = match task::next(&context.emitter, token, task, &seen, until).await {
            Ok(Some(current)) => current,

            Ok(None) if Instant::now() < deadline => {
                events.wait().await?;
                continue;
            }

            Ok(None) => {
                events.send(Some("timeout"), &seen.to_string()).await?;
                break;
            }

            Err(fault) => {
                events.send(Some("error"), &fault.body().to_string()).await?;
                break;
            }
        };

        match task::stage(&current) {
            Stage::Working => events.send(Some("state"), &current.to_string()).await?,
            Stage::Approval => events.send(Some("approval"), &current.to_string()).await?,

            Stage::Replied => {
                let text = json!({"text": current["text"]}).to_string();

                events.send(Some("message"), &text).await?;
                events.send(Some("done"), &current.to_string()).await?;
                break;
            }

            Stage::Ended => {
                events.send(Some("done"), &current.to_string()).await?;
                break;
            }
        }

        seen = current;
    }

    events.finish().await
}
