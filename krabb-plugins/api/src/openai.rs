//! The OpenAI-compatible routes, for clients that only take a base URL and a key: each named
//! agent is a model, and each client keeps one conversation per agent unless it names another.
//!
//! Krabb keeps its own history, so only the request's last user message is sent; a client that
//! resends the whole chat every time does not duplicate it. Its own system messages are not
//! used, because Krabb's personality and charter decide how it answers.

use super::*;

use crate::{
    http::{Events, Fault, Incoming},
    serve::Context,
    task::{HEARTBEAT, Stage},
};

use tokio::{net::TcpStream, time::Instant};

/// The conversation used when the request names none.
const CONVERSATION: &str = "openai";

/// `GET /v1/models`: the agents the client may reach, as models.
pub(crate) async fn models(
    stream: &mut TcpStream,
    context: &Context,
    token: &str,
) -> std::io::Result<()> {
    let agents = match agents(context, token).await {
        Ok(agents) => agents,
        Err(fault) => return http::fault(stream, &fault).await,
    };

    let data = agents
        .iter()
        .map(|agent| json!({"id": agent, "object": "model", "created": 0, "owned_by": "krabb"}))
        .collect::<Vec<_>>();

    http::reply(stream, 200, &json!({"object": "list", "data": data})).await
}

async fn agents(context: &Context, token: &str) -> Result<Vec<String>, Fault> {
    let listed = host::operation(&context.emitter, token, "agents_list", json!({}), None).await?;

    let agents = listed["agents"].as_array().into_iter().flatten().filter_map(Value::as_str);

    Ok(agents.map(str::to_owned).collect())
}

/// `POST /v1/chat/completions`, streamed or not.
pub(crate) async fn complete(
    stream: &mut TcpStream,
    context: &Context,
    request: &Incoming,
    token: &str,
) -> std::io::Result<()> {
    let body = match request.json() {
        Ok(body) => body,
        Err(fault) => return http::fault(stream, &fault).await,
    };

    let _slot = match context.waiting() {
        Ok(slot) => slot,
        Err(fault) => return http::fault(stream, &fault).await,
    };

    let (model, started) = match start(context, request, &body, token).await {
        Ok(started) => started,
        Err(fault) => return http::fault(stream, &fault).await,
    };

    let task = started["task"].as_str().unwrap_or_default().to_owned();
    let streaming = body["stream"] == true;
    let deadline = Instant::now() + context.wait;

    if streaming {
        return follow(stream, context, token, &model, &task, deadline).await;
    }

    let settled = match task::settle(&context.emitter, token, &task, deadline).await {
        Ok(settled) => settled,
        Err(fault) => return http::fault(stream, &fault).await,
    };

    match answer(settled.as_ref(), &task) {
        Ok(text) => http::reply(stream, 200, &completion(&task, &model, &text)).await,
        Err(fault) => http::fault(stream, &fault).await,
    }
}

async fn start(
    context: &Context,
    request: &Incoming,
    body: &Value,
    token: &str,
) -> Result<(String, Value), Fault> {
    let text = last(&body["messages"])
        .ok_or_else(|| Fault::new(400, "Send at least one user message with text."))?;

    let model = agent(context, token, body["model"].as_str().unwrap_or_default()).await?;

    let conversation = request
        .conversation
        .as_deref()
        .or_else(|| body["user"].as_str())
        .filter(|conversation| !conversation.is_empty())
        .unwrap_or(CONVERSATION);

    let arguments = json!({"agent": model, "text": text, "context": conversation});
    let id = request.idempotency.clone().unwrap_or_else(host::unique);

    let started =
        host::operation(&context.emitter, token, "agent_send", arguments, Some(&id)).await?;

    Ok((model, started))
}

/// The agent a request's MODEL names. Devices often send a fixed model name, so a client that
/// may reach exactly one agent always gets that agent.
async fn agent(context: &Context, token: &str, model: &str) -> Result<String, Fault> {
    let agents = agents(context, token).await?;

    if agents.iter().any(|agent| agent == model) {
        return Ok(model.to_owned());
    }

    match agents.as_slice() {
        [only] => Ok(only.clone()),
        [] => Err(Fault::new(403, "This client may not reach any agent.")),

        _ => Err(Fault::new(
            404,
            format!(
                "The model `{model}` is not an agent this client may reach. Use one of: {}.",
                agents.join(", ")
            ),
        )),
    }
}

/// The text of the last user message, whether its content is a string or a list of parts.
fn last(messages: &Value) -> Option<String> {
    let message = messages.as_array()?.iter().rev().find(|message| message["role"] == "user")?;

    let text = match &message["content"] {
        Value::String(text) => text.clone(),

        Value::Array(parts) => parts
            .iter()
            .filter(|part| part["type"] == "text")
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),

        _ => String::new(),
    };

    (!text.trim().is_empty()).then_some(text)
}

/// The assistant text for a settled task, or why there is none. An approval is never answered
/// here: the reply names it, so the person approves it on purpose.
fn answer(settled: Option<&Value>, task: &str) -> Result<String, Fault> {
    let Some(read) = settled else {
        return Err(Fault::new(
            504,
            format!(
                "Krabb is still working on task {task}. Its reply will appear in this \
                 conversation, or read it at GET /v1/tasks/{task}."
            ),
        ));
    };

    match task::stage(read) {
        Stage::Replied => Ok(read["text"].as_str().unwrap_or_default().to_owned()),
        Stage::Approval => Ok(approval(read, task)),

        _ => Err(Fault::new(502, ended(read, task))),
    }
}

fn ended(read: &Value, task: &str) -> String {
    let state = read["state"].as_str().unwrap_or("unknown");

    match read["reason"].as_str() {
        Some(reason) => {
            let end = if reason.ends_with(['.', '!', '?']) { "" } else { "." };

            format!("Krabb's task {task} stopped without a reply ({state}): {reason}{end}")
        }

        None => format!("Krabb's task {task} ended without a reply ({state})."),
    }
}

/// The reply for a task that waits on an approval. Sending the message again would start a
/// second task, so it says where the result appears once someone decides.
fn approval(read: &Value, task: &str) -> String {
    let action = read["approval"]["text"].as_str().unwrap_or("an action");
    let id = read["approval"]["id"].as_str().unwrap_or_default();

    format!(
        "I need your approval before I continue: {action}\nApprove it with POST \
         /v1/tasks/{task}/approve, or deny it with POST /v1/tasks/{task}/deny, sending \
         {{\"approval\": \"{id}\"}}. My reply then appears in this conversation, or at GET \
         /v1/tasks/{task}."
    )
}

fn completion(task: &str, model: &str, text: &str) -> Value {
    json!({
        "id": format!("chatcmpl-{task}"),
        "object": "chat.completion",
        "created": now(),
        "model": model,
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": text},
            "finish_reason": "stop"
        }],
        "usage": {"prompt_tokens": 0, "completion_tokens": 0, "total_tokens": 0}
    })
}

fn chunk(task: &str, model: &str, delta: Value, finish: Option<&str>) -> Value {
    json!({
        "id": format!("chatcmpl-{task}"),
        "object": "chat.completion.chunk",
        "created": now(),
        "model": model,
        "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]
    })
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or_default()
}

/// Streams a completion: the assistant role at once, comments while Krabb works, then the
/// reply and `[DONE]`.
async fn follow(
    stream: &mut TcpStream,
    context: &Context,
    token: &str,
    model: &str,
    task: &str,
    deadline: Instant,
) -> std::io::Result<()> {
    let mut events = Events::start(stream).await?;
    let opening = chunk(task, model, json!({"role": "assistant"}), None);

    events.send(None, &opening.to_string()).await?;

    let settled = loop {
        let until = (Instant::now() + HEARTBEAT).min(deadline);

        match task::settle(&context.emitter, token, task, until).await {
            Ok(None) if Instant::now() < deadline => events.wait().await?,
            Ok(settled) => break Ok(settled),
            Err(fault) => break Err(fault),
        }
    };

    let ending = match settled.and_then(|settled| answer(settled.as_ref(), task)) {
        Ok(text) => {
            let content = chunk(task, model, json!({"content": text}), None);

            events.send(None, &content.to_string()).await?;

            chunk(task, model, json!({}), Some("stop"))
        }

        Err(fault) => fault.body(),
    };

    events.send(None, &ending.to_string()).await?;
    events.send(None, "[DONE]").await?;
    events.finish().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_last_user_message_is_sent() {
        let messages = json!([
            {"role": "system", "content": "Be terse."},
            {"role": "user", "content": "Hello."},
            {"role": "assistant", "content": "Hi."},
            {"role": "user", "content": [
                {"type": "text", "text": "What's the weather?"},
                {"type": "image_url", "image_url": {"url": "data:"}},
                {"type": "text", "text": "In Rome."}
            ]}
        ]);

        assert_eq!(last(&messages).as_deref(), Some("What's the weather?\nIn Rome."));
        assert_eq!(last(&json!([{"role": "user", "content": "  "}])), None);
        assert_eq!(last(&json!([{"role": "system", "content": "x"}])), None);
        assert_eq!(last(&json!("x")), None);
    }

    #[test]
    fn a_settled_task_becomes_a_reply_an_approval_request_or_an_error() {
        let replied = json!({"state": "completed", "text": "Sunny.", "approval": null});

        assert_eq!(answer(Some(&replied), "task-1").unwrap(), "Sunny.");

        let waiting = json!({"state": "blocked", "text": null,
            "approval": {"id": "approval-1", "tool": "web_fetch", "text": "Fetch the forecast."}});

        let asked = answer(Some(&waiting), "task-1").unwrap();

        assert!(asked.contains("Fetch the forecast."));
        assert!(asked.contains("/v1/tasks/task-1/approve"));
        assert!(asked.contains("{\"approval\": \"approval-1\"}"));

        let failed = json!({"state": "failed", "text": null, "approval": null});

        assert_eq!(answer(Some(&failed), "task-1").unwrap_err().status, 502);
        assert_eq!(answer(None, "task-1").unwrap_err().status, 504);

        let stopped = json!({"state": "blocked", "text": null, "approval": null,
            "reason": "The turn exceeds the model's input budget."});
        let fault = answer(Some(&stopped), "task-1").unwrap_err();

        assert_eq!(fault.status, 502);
        assert!(fault.message.ends_with("(blocked): The turn exceeds the model's input budget."));
    }

    #[test]
    fn completions_have_the_openai_shape() {
        let body = completion("task-1", "research", "Sunny.");

        assert_eq!(body["object"], "chat.completion");
        assert_eq!(body["choices"][0]["message"]["content"], "Sunny.");
        assert_eq!(body["choices"][0]["finish_reason"], "stop");

        let part = chunk("task-1", "research", json!({"content": "Sun"}), None);

        assert_eq!(part["object"], "chat.completion.chunk");
        assert_eq!(part["choices"][0]["delta"]["content"], "Sun");
        assert!(part["choices"][0]["finish_reason"].is_null());
    }
}
