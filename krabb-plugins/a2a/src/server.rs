//! `krabb a2a serve`: Krabb's named agents as A2A agents on a loopback address.
//!
//! Each agent has a public card and a JSON-RPC endpoint. Every request carries the remote
//! client's bearer token, which this plugin passes to the host unread: the host decides which
//! client it is, which agents it may reach, and which tasks are its own.

use super::*;

use std::{collections::VecDeque, net::SocketAddr, sync::Arc};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::Semaphore,
};

const DEFAULT_LISTEN: &str = "127.0.0.1:8788";
const HEADER_LIMIT: usize = 16 * 1024;
const REQUEST_LIMIT: usize = 256 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// Connections served at once; others get 503 rather than queueing without bound.
const CONNECTIONS: usize = 8;

/// How long a blocking SendMessage waits for its task to finish before answering with its state.
const BLOCKING_LIMIT: Duration = Duration::from_secs(60);
const POLL_INTERVAL: Duration = Duration::from_millis(500);

/// The task contexts this server remembers, so GetTask can name a task's context.
const CONTEXT_LIMIT: usize = 1024;

/// A2A's error for a task that does not exist.
const TASK_NOT_FOUND: i64 = -32001;

pub(crate) async fn run(args: &[Value], emitter: &mut Emitter) -> krabb_core::Result<Value> {
    let address = listen(args)?;

    let listener = TcpListener::bind(address).await.map_err(|error| {
        krabb_core::Error::Denied(format!(
            "A2A could not listen on {address}: {error}.\nChoose another address with --listen."
        ))
    })?;

    let bound = listener.local_addr().map_err(|error| {
        krabb_core::Error::Protocol(format!("The A2A listener address failed: {error}."))
    })?;

    emitter
        .event(json!({"kind": "text", "text": format!(
            "✓ Serving A2A agents on http://{bound}/agents/<name>.\nGive each remote client a \
             token with `krabb client token <id>`.\n"
        )}))
        .await?;

    serve(listener, emitter.clone()).await;

    Ok(json!({"stopped": true}))
}

fn listen(args: &[Value]) -> krabb_core::Result<SocketAddr> {
    let mut address = DEFAULT_LISTEN.to_owned();
    let mut index = 1;

    while index < args.len() {
        match args[index].as_str().unwrap_or_default() {
            "--listen" => {
                index += 1;

                address = args.get(index).and_then(Value::as_str).unwrap_or_default().to_owned();
            }

            other => {
                return Err(krabb_core::Error::Denied(format!(
                    "Unknown option for a2a serve: {other}.\nUse --listen ADDRESS."
                )));
            }
        }

        index += 1;
    }

    let address: SocketAddr = address.parse().map_err(|_| {
        krabb_core::Error::Denied(format!(
            "`{address}` is not an address.\nUse an IP address and port, such as {DEFAULT_LISTEN}."
        ))
    })?;

    // Exposing the server beyond this machine is the owner's reverse proxy, not this plugin.
    if !address.ip().is_loopback() {
        return Err(krabb_core::Error::Denied(
            "A2A serves only on a loopback address.\nPut a reverse proxy in front to reach it \
             from elsewhere."
                .into(),
        ));
    }

    Ok(address)
}

#[derive(Clone)]
struct Server {
    emitter: Emitter,
    contexts: Arc<std::sync::Mutex<VecDeque<(String, String)>>>,
}

async fn serve(listener: TcpListener, emitter: Emitter) {
    let capacity = Arc::new(Semaphore::new(CONNECTIONS));

    let server = Server { emitter, contexts: Arc::new(std::sync::Mutex::new(VecDeque::new())) };

    loop {
        let Ok((mut stream, _)) = listener.accept().await else {
            return;
        };

        let Ok(permit) = Arc::clone(&capacity).try_acquire_owned() else {
            let _ = respond(&mut stream, 503, &json!({"error": "busy"})).await;
            continue;
        };

        let server = server.clone();

        tokio::spawn(async move {
            let _permit = permit;

            if let Err(error) = server.connection(stream).await {
                tracing::debug!(%error, "A2A request failed");
            }
        });
    }
}

struct Incoming {
    method: String,
    path: String,
    token: Option<String>,
    body: Vec<u8>,
}

impl Server {
    async fn connection(&self, mut stream: TcpStream) -> krabb_core::Result<()> {
        let request = tokio::time::timeout(REQUEST_TIMEOUT, read(&mut stream))
            .await
            .map_err(|_| krabb_core::Error::Denied("The A2A request timed out.".into()))??;

        let Some(agent) = agent(&request.path) else {
            return respond(&mut stream, 404, &json!({"error": "not found"})).await;
        };

        if request.method == "GET" && request.path.ends_with("/.well-known/agent-card.json") {
            let host = format!("/agents/{agent}");

            return respond(&mut stream, 200, &card(&agent, &host)).await;
        }

        if request.method != "POST" || request.path != format!("/agents/{agent}") {
            return respond(&mut stream, 404, &json!({"error": "not found"})).await;
        }

        let Some(token) = request.token else {
            return respond(&mut stream, 401, &rpc_error(Value::Null, -32001, UNAUTHORIZED)).await;
        };

        let call: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
        let id = call["id"].clone();

        let (status, body) = match self.rpc(&agent, &token, &call).await {
            Ok(result) => (200, json!({"jsonrpc": "2.0", "id": id, "result": result})),
            Err(Refusal { status, code, message }) => (status, rpc_error(id, code, &message)),
        };

        respond(&mut stream, status, &body).await
    }

    async fn rpc(&self, agent: &str, token: &str, call: &Value) -> Result<Value, Refusal> {
        let params = &call["params"];

        match call["method"].as_str().unwrap_or_default() {
            "SendMessage" => self.send(agent, token, params).await,
            "GetTask" => self.task(token, identifier(&params["id"])?).await,

            "CancelTask" => {
                self.host("host/remote.cancel", json!({"token": token, "task": params["id"]}))
                    .await?;

                self.task(token, identifier(&params["id"])?).await
            }

            _ => Err(Refusal::rpc(-32601, "This A2A method is not supported.")),
        }
    }

    async fn send(&self, agent: &str, token: &str, params: &Value) -> Result<Value, Refusal> {
        let message = &params["message"];

        // Krabb tasks take no follow-up input, so a message for an earlier task is refused.
        if !message["taskId"].is_null() {
            return Err(Refusal::rpc(
                -32004,
                "Krabb tasks take no follow-up messages. Send a new message in the same context.",
            ));
        }

        let text = message["parts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n");

        if text.trim().is_empty() {
            return Err(Refusal::rpc(-32602, "The message needs a text part."));
        }

        let started = self
            .host(
                "host/remote.send",
                json!({
                    "token": token,
                    "agent": agent,
                    "context": message["contextId"],
                    "id": owned_identifier(&message["messageId"])?,
                    "text": text,
                }),
            )
            .await?;

        let task = identifier(&started["task"])?.to_owned();

        if let Some(context) = started["context"].as_str() {
            self.remember(&task, context);
        }

        if params["configuration"]["returnImmediately"] == true {
            return self.task(token, &task).await;
        }

        let deadline = tokio::time::Instant::now() + BLOCKING_LIMIT;

        loop {
            let current = self.task(token, &task).await?;

            if final_state(&current) || tokio::time::Instant::now() >= deadline {
                return Ok(current);
            }

            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    async fn task(&self, token: &str, task: &str) -> Result<Value, Refusal> {
        let current = self.host("host/remote.task", json!({"token": token, "task": task})).await?;

        Ok(a2a_task(&current, self.context(task)))
    }

    async fn host(&self, method: &str, params: Value) -> Result<Value, Refusal> {
        let response =
            self.emitter.call(method, params).await.map_err(|error| {
                Refusal::rpc(-32603, &format!("Krabb could not answer: {error}."))
            })?;

        if let Some(error) = response.error {
            return Err(match error.code {
                -32001 => Refusal { status: 401, code: -32001, message: UNAUTHORIZED.into() },
                -32003 => Refusal { status: 403, code: -32003, message: error.message },
                -32004 => Refusal::rpc(TASK_NOT_FOUND, "Task not found."),
                _ => Refusal::rpc(-32603, &error.message),
            });
        }

        Ok(response.result.unwrap_or(Value::Null))
    }

    fn remember(&self, task: &str, context: &str) {
        let mut contexts = self.contexts.lock().unwrap_or_else(std::sync::PoisonError::into_inner);

        if contexts.len() == CONTEXT_LIMIT {
            contexts.pop_front();
        }

        contexts.push_back((task.to_owned(), context.to_owned()));
    }

    fn context(&self, task: &str) -> Option<String> {
        let contexts = self.contexts.lock().unwrap_or_else(std::sync::PoisonError::into_inner);

        contexts.iter().rev().find(|(id, _)| id == task).map(|(_, context)| context.clone())
    }
}

const UNAUTHORIZED: &str = "A valid bearer token is required.";

struct Refusal {
    status: u16,
    code: i64,
    message: String,
}

impl Refusal {
    fn rpc(code: i64, message: &str) -> Self {
        Self { status: 200, code, message: message.into() }
    }
}

fn identifier(value: &Value) -> Result<&str, Refusal> {
    value
        .as_str()
        .filter(|text| !text.is_empty())
        .ok_or_else(|| Refusal::rpc(-32602, "A task or message ID is required."))
}

fn owned_identifier(value: &Value) -> Result<String, Refusal> {
    identifier(value).map(str::to_owned)
}

fn rpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// The agent a path names, when the name is one Krabb could have configured.
fn agent(path: &str) -> Option<String> {
    let name = path.strip_prefix("/agents/")?.split('/').next()?;

    let valid = !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');

    valid.then(|| name.to_owned())
}

/// A public card. It does not say whether the agent exists, so cards reveal no configuration.
fn card(agent: &str, path: &str) -> Value {
    json!({
        "name": agent,
        "description": format!("The Krabb agent {agent}."),
        "version": env!("CARGO_PKG_VERSION"),
        "supportedInterfaces": [{"protocolBinding": "JSONRPC", "url": path,
            "protocolVersion": "1.0"}],
        "capabilities": {"streaming": false},
        "defaultInputModes": ["text/plain"],
        "defaultOutputModes": ["text/plain"],
        "securitySchemes": {"bearer": {"httpAuthSecurityScheme": {"scheme": "Bearer"}}},
        "securityRequirements": [{"schemes": {"bearer": {"list": []}}}],
        "skills": [{"id": agent, "name": agent, "description": format!("Ask {agent}."),
            "tags": ["krabb"]}]
    })
}

fn final_state(task: &Value) -> bool {
    matches!(
        task["status"]["state"].as_str(),
        Some("TASK_STATE_COMPLETED" | "TASK_STATE_FAILED" | "TASK_STATE_CANCELED")
    )
}

/// The A2A view of a Krabb task. A task blocked on its owner is still working to the caller,
/// who cannot act on it.
fn a2a_task(current: &Value, context: Option<String>) -> Value {
    let state = match current["state"].as_str().unwrap_or_default() {
        "queued" => "TASK_STATE_SUBMITTED",
        "completed" | "reporting" => "TASK_STATE_COMPLETED",
        "failed" => "TASK_STATE_FAILED",
        "cancelled" | "cancelling" => "TASK_STATE_CANCELED",
        _ => "TASK_STATE_WORKING",
    };

    let mut status = json!({"state": state});

    if let Some(text) = current["text"].as_str() {
        status["message"] = json!({"messageId": format!("{}-result", current["task"].as_str()
            .unwrap_or_default()), "role": "ROLE_AGENT", "parts": [{"text": text}]});
    }

    let mut task = json!({"id": current["task"], "status": status});

    if let Some(context) = context {
        task["contextId"] = json!(context);
    }

    task
}

async fn read(stream: &mut TcpStream) -> krabb_core::Result<Incoming> {
    let mut bytes = Vec::with_capacity(1024);
    let mut buffer = [0_u8; 4096];

    let header_end = loop {
        let count = stream.read(&mut buffer).await?;

        if count == 0 {
            return Err(krabb_core::Error::Protocol("The A2A request ended early.".into()));
        }

        bytes.extend_from_slice(&buffer[..count]);

        if let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            break end + 4;
        }

        if bytes.len() > HEADER_LIMIT {
            return Err(krabb_core::Error::Limit("The A2A request headers are too large.".into()));
        }
    };

    let header = String::from_utf8_lossy(&bytes[..header_end]).into_owned();
    let mut lines = header.lines();
    let mut first = lines.next().unwrap_or_default().split_whitespace();
    let method = first.next().unwrap_or_default().to_owned();
    let path = first.next().unwrap_or_default().to_owned();
    let mut length = 0;
    let mut token = None;

    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };

        if name.eq_ignore_ascii_case("content-length") {
            length = value.trim().parse::<usize>().map_err(|_| {
                krabb_core::Error::Protocol("The A2A Content-Length is invalid.".into())
            })?;
        } else if name.eq_ignore_ascii_case("authorization") {
            token = value
                .trim()
                .strip_prefix("Bearer ")
                .map(str::trim)
                .filter(|token| !token.is_empty())
                .map(str::to_owned);
        }
    }

    if length > REQUEST_LIMIT {
        return Err(krabb_core::Error::Limit("The A2A request body is too large.".into()));
    }

    let mut body = bytes[header_end..].to_vec();

    while body.len() < length {
        let count = stream.read(&mut buffer).await?;

        if count == 0 {
            return Err(krabb_core::Error::Protocol("The A2A request ended early.".into()));
        }

        body.extend_from_slice(&buffer[..count]);
    }

    body.truncate(length);

    Ok(Incoming { method, path, token, body })
}

async fn respond(stream: &mut TcpStream, status: u16, body: &Value) -> krabb_core::Result<()> {
    let reason = match status {
        200 => "OK",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        _ => "Service Unavailable",
    };

    let body = body.to_string();
    let challenge = if status == 401 { "WWW-Authenticate: Bearer\r\n" } else { "" };

    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\n{challenge}\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );

    stream.write_all(response.as_bytes()).await?;
    stream.shutdown().await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_loopback_addresses_are_served() {
        assert_eq!(listen(&[json!("serve")]).unwrap().to_string(), DEFAULT_LISTEN);
        assert!(listen(&[json!("serve"), json!("--listen"), json!("[::1]:9000")]).is_ok());

        for address in ["0.0.0.0:8788", "192.168.1.2:8788", "host"] {
            assert!(listen(&[json!("serve"), json!("--listen"), json!(address)]).is_err());
        }

        assert!(listen(&[json!("serve"), json!("--stdio")]).is_err());
    }

    #[test]
    fn a_path_names_an_agent_only_with_a_configurable_name() {
        assert_eq!(agent("/agents/research").as_deref(), Some("research"));

        assert_eq!(
            agent("/agents/research/.well-known/agent-card.json").as_deref(),
            Some("research")
        );

        for path in ["/agents/", "/agents/Research", "/agents/../x", "/other/research"] {
            assert!(agent(path).is_none(), "{path}");
        }
    }

    #[test]
    fn krabb_task_states_map_to_a2a_states() {
        for (state, expected) in [
            ("queued", "TASK_STATE_SUBMITTED"),
            ("running", "TASK_STATE_WORKING"),
            ("blocked", "TASK_STATE_WORKING"),
            ("completed", "TASK_STATE_COMPLETED"),
            ("failed", "TASK_STATE_FAILED"),
            ("cancelling", "TASK_STATE_CANCELED"),
        ] {
            let task = a2a_task(&json!({"task": "t", "state": state}), None);

            assert_eq!(task["status"]["state"], expected, "{state}");
        }

        let done = a2a_task(
            &json!({"task": "t", "state": "completed", "text": "Done."}),
            Some("trip".into()),
        );

        assert_eq!(done["contextId"], "trip");
        assert_eq!(done["status"]["message"]["parts"][0]["text"], "Done.");
        assert!(final_state(&done));
    }
}
