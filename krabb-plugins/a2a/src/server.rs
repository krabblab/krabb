//! `krabb a2a serve`: Krabb's named agents as A2A agents on a loopback address.
//!
//! Each agent has a public card and a JSON-RPC endpoint. Every request carries the remote
//! client's bearer token, which this plugin passes to the host unread: the host decides which
//! client it is, which agents it may reach, and which tasks are its own.

use super::*;

use std::{
    hash::{DefaultHasher, Hash, Hasher},
    net::SocketAddr,
    sync::Arc,
};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::Semaphore,
};

const DEFAULT_LISTEN: &str = "127.0.0.1:8788";
const HEADER_LIMIT: usize = 16 * 1024;
const REQUEST_LIMIT: usize = 256 * 1024;

/// How long a caller may take to send its request, kept short so slow callers cannot hold the
/// few connection slots.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// How long one call to the host may take before the caller gets an error.
const HOST_TIMEOUT: Duration = Duration::from_secs(30);

/// Connections served at once; others get 503 rather than queueing without bound.
const CONNECTIONS: usize = 8;

/// How long a blocking SendMessage waits for its task before answering with its current state.
const BLOCKING_LIMIT: Duration = Duration::from_secs(60);
const POLL_INTERVAL: Duration = Duration::from_millis(500);

/// The extension that pauses and resumes a task with `PauseTask` and `ResumeTask`.
pub(crate) const PAUSE_EXTENSION: &str =
    "https://github.com/krabblab/krabb/blob/main/krabb-plugins/a2a/README.md#pause-and-resume";

/// The extension that makes a repeated `SendMessage` with the same `messageId` return the same
/// task, so a caller that lost a reply can safely send it again.
pub(crate) const START_EXTENSION: &str =
    "https://github.com/krabblab/krabb/blob/main/krabb-plugins/a2a/README.md#idempotent-start";

/// A2A's error codes.
const TASK_NOT_FOUND: i64 = -32001;
const TASK_NOT_CANCELABLE: i64 = -32002;
const UNSUPPORTED: i64 = -32004;

/// The JSON-RPC code that goes with a 401 or 403, apart from A2A's own codes.
const REFUSED: i64 = -32600;

const UNAUTHORIZED: &str = "A valid bearer token is required.";

/// Leads a blocked task's message, before the reason, since a caller may clip a long one.
const BLOCKED: &str = "This task is blocked and usually needs its owner to act in Krabb. It \
    takes no follow-up messages.";

pub(crate) async fn run(args: &[Value], emitter: &mut Emitter) -> krabb_core::Result<Value> {
    let options = Options::parse(args)?;

    let listener = TcpListener::bind(options.listen).await.map_err(|error| {
        krabb_core::Error::Denied(format!(
            "A2A could not listen on {}: {error}.\nChoose another address with --listen.",
            options.listen
        ))
    })?;

    let bound = listener.local_addr().map_err(|error| {
        krabb_core::Error::Protocol(format!("The A2A listener address failed: {error}."))
    })?;

    let base = options.url.unwrap_or_else(|| format!("http://{bound}"));

    emitter
        .event(json!({"kind": "text", "text": format!(
            "✓ Started the A2A server on http://{bound}.\nEach agent's card is at \
             {base}/agents/<name>/.well-known/agent-card.json.\nGive each remote client a token \
             with `krabb client token <id>`.\n"
        )}))
        .await?;

    // The server stops with its host, so it never keeps the port after the CLI is gone.
    tokio::select! {
        () = serve(listener, Server { emitter: emitter.clone(), base: Arc::from(base) }) => {}

        () = emitter.closed() => {}
    }

    Ok(json!({"stopped": true}))
}

struct Options {
    listen: SocketAddr,
    url: Option<String>,
}

impl Options {
    fn parse(args: &[Value]) -> krabb_core::Result<Self> {
        let mut listen = DEFAULT_LISTEN.to_owned();
        let mut url = None;
        let mut index = 1;

        while index < args.len() {
            let option = args[index].as_str().unwrap_or_default();
            let value = args.get(index + 1).and_then(Value::as_str).unwrap_or_default();

            match option {
                "--listen" => listen = value.to_owned(),
                "--url" => url = Some(public(value)?),

                other => {
                    return Err(krabb_core::Error::Denied(format!(
                        "Unknown option for a2a serve: {other}.\nUse --listen ADDRESS or --url URL."
                    )));
                }
            }

            index += 2;
        }

        let listen: SocketAddr = listen.parse().map_err(|_| {
            krabb_core::Error::Denied(format!(
                "`{listen}` is not an address.\nUse an IP address and port, such as \
                 {DEFAULT_LISTEN}."
            ))
        })?;

        // Exposing the server beyond this machine is the owner's reverse proxy, not this plugin.
        if !listen.ip().is_loopback() {
            return Err(krabb_core::Error::Denied(
                "A2A serves only on a loopback address.\nPut a reverse proxy in front to reach \
                 it from elsewhere, and pass its address with --url."
                    .into(),
            ));
        }

        Ok(Self { listen, url })
    }
}

/// The public address callers use, such as a reverse proxy's, without a trailing slash.
fn public(value: &str) -> krabb_core::Result<String> {
    let url = Url::parse(value).ok().filter(|url| {
        matches!(url.scheme(), "http" | "https")
            && url.host().is_some()
            && url.query().is_none()
            && url.fragment().is_none()
    });

    url.map(|url| url.as_str().trim_end_matches('/').to_owned()).ok_or_else(|| {
        krabb_core::Error::Denied(format!(
            "`{value}` is not a public URL.\nUse an http or https URL, such as \
             https://agents.example."
        ))
    })
}

#[derive(Clone)]
pub(crate) struct Server {
    pub(crate) emitter: Emitter,
    pub(crate) base: Arc<str>,
}

pub(crate) async fn serve(listener: TcpListener, server: Server) {
    let capacity = Arc::new(Semaphore::new(CONNECTIONS));

    loop {
        // A failed accept, such as running out of file handles, passes, so the server keeps
        // serving rather than stopping while its CLI still runs.
        let mut stream = match listener.accept().await {
            Ok((stream, _)) => stream,

            Err(error) => {
                tracing::warn!(%error, "A2A accept failed");
                tokio::time::sleep(Duration::from_millis(250)).await;
                continue;
            }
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
        let request = match tokio::time::timeout(REQUEST_TIMEOUT, read(&mut stream)).await {
            Ok(Ok(request)) => request,

            Ok(Err(Unreadable::Length)) => {
                return respond(&mut stream, 411, &json!({"error": "length required"})).await;
            }

            Ok(Err(Unreadable::Other(error))) => return Err(error),
            Err(_) => return Err(krabb_core::Error::Denied("The A2A request timed out.".into())),
        };

        let path = self.route(&request.path);

        let Some(agent) = agent(&path) else {
            return respond(&mut stream, 404, &json!({"error": "not found"})).await;
        };

        let endpoint = format!("/agents/{agent}");

        if request.method == "GET" && path == format!("{endpoint}/.well-known/agent-card.json") {
            return respond(&mut stream, 200, &card(&agent, &self.base)).await;
        }

        if request.method != "POST" || path != endpoint {
            return respond(&mut stream, 404, &json!({"error": "not found"})).await;
        }

        let Some(token) = request.token else {
            return respond(&mut stream, 401, &rpc_error(Value::Null, REFUSED, UNAUTHORIZED)).await;
        };

        let Ok(call) = serde_json::from_slice::<Value>(&request.body) else {
            let error = rpc_error(Value::Null, -32700, "The request is not valid JSON.");

            return respond(&mut stream, 200, &error).await;
        };

        let id = call["id"].clone();

        let (status, body) = match self.rpc(&agent, &token, &call).await {
            Ok(result) => (200, json!({"jsonrpc": "2.0", "id": id, "result": result})),
            Err(Refusal { status, code, message }) => (status, rpc_error(id, code, &message)),
        };

        respond(&mut stream, status, &body).await
    }

    /// The request path without a query, and without the `--url` path a proxy may pass along.
    fn route(&self, target: &str) -> String {
        let path = target.split('?').next().unwrap_or_default();
        let prefix = Url::parse(&self.base).map(|url| url.path().trim_end_matches('/').to_owned());

        match prefix {
            Ok(prefix) if !prefix.is_empty() => path.strip_prefix(&prefix).unwrap_or(path),
            _ => path,
        }
        .to_owned()
    }

    async fn rpc(&self, agent: &str, token: &str, call: &Value) -> Result<Value, Refusal> {
        let params = &call["params"];

        match call["method"].as_str().unwrap_or_default() {
            "SendMessage" => self.send(agent, token, params).await,
            "GetTask" => self.task(token, identifier(&params["id"])?).await,
            "CancelTask" => self.cancel(token, identifier(&params["id"])?).await,
            "PauseTask" => self.control(token, identifier(&params["id"])?, "task_pause").await,
            "ResumeTask" => self.control(token, identifier(&params["id"])?, "task_resume").await,
            _ => Err(Refusal::rpc(-32601, "This A2A method is not supported.")),
        }
    }

    async fn send(&self, agent: &str, token: &str, params: &Value) -> Result<Value, Refusal> {
        let message = &params["message"];

        // Krabb tasks take no follow-up input, so a message for an earlier task is refused.
        if !message["taskId"].is_null() {
            return Err(Refusal::rpc(
                UNSUPPORTED,
                "Krabb tasks take no follow-up messages. Send a new message in the same context.",
            ));
        }

        let context = match &message["contextId"] {
            Value::Null => None,
            Value::String(context) if context.is_empty() => None,
            Value::String(context) => Some(context.clone()),
            _ => return Err(Refusal::rpc(-32602, "The contextId must be a string.")),
        };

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
                token,
                "agent_send",
                json!({"agent": agent, "context": context, "text": text}),
                Some(identifier(&message["messageId"])?),
            )
            .await?;

        let task = identifier(&started["task"])?.to_owned();
        let blocking = params["configuration"]["returnImmediately"] != true;
        let deadline = tokio::time::Instant::now() + BLOCKING_LIMIT;

        loop {
            let current = self.task(token, &task).await?;

            if !blocking || settled(&current) || tokio::time::Instant::now() >= deadline {
                return Ok(json!({"task": current}));
            }

            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    async fn task(&self, token: &str, task: &str) -> Result<Value, Refusal> {
        let current = self.host(token, "task_read", json!({"task": task}), None).await?;

        Ok(a2a_task(&current))
    }

    async fn cancel(&self, token: &str, task: &str) -> Result<Value, Refusal> {
        self.control(token, task, "task_cancel").await
    }

    /// Runs one of Krabb's task controls, such as a pause, and answers with the task.
    async fn control(&self, token: &str, task: &str, operation: &str) -> Result<Value, Refusal> {
        let current = self.host(token, operation, json!({"task": task}), None).await?;

        Ok(a2a_task(&current))
    }

    /// Runs one of Krabb's remote operations, which checks the caller's token and grants.
    async fn host(
        &self,
        token: &str,
        operation: &str,
        arguments: Value,
        id: Option<&str>,
    ) -> Result<Value, Refusal> {
        let params =
            json!({"token": token, "operation": operation, "arguments": arguments, "id": id});

        let response =
            tokio::time::timeout(HOST_TIMEOUT, self.emitter.call("host/remote.call", params))
                .await
                .map_err(|_| Refusal::rpc(-32603, "Krabb took too long to answer."))?
                .map_err(|error| {
                    Refusal::rpc(-32603, &format!("Krabb could not answer: {error}."))
                })?;

        if let Some(error) = response.error {
            return Err(match error.code {
                -32001 => Refusal { status: 401, code: REFUSED, message: UNAUTHORIZED.into() },
                -32003 | -32005 => Refusal { status: 403, code: REFUSED, message: error.message },
                -32004 => Refusal::rpc(TASK_NOT_FOUND, "Task not found."),
                -32602 => Refusal::rpc(-32602, &error.message),
                -32002 => Refusal::rpc(TASK_NOT_CANCELABLE, &error.message),
                _ => Refusal::rpc(-32603, &error.message),
            });
        }

        Ok(response.result.unwrap_or(Value::Null))
    }
}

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
fn card(agent: &str, base: &str) -> Value {
    json!({
        "name": agent,
        "description": format!("The Krabb agent {agent}."),
        "version": env!("CARGO_PKG_VERSION"),
        "supportedInterfaces": [{"protocolBinding": "JSONRPC", "url": format!("{base}/agents/{agent}"),
            "protocolVersion": "1.0"}],
        "capabilities": {"streaming": false, "extensions": [
            {"uri": PAUSE_EXTENSION, "required": false,
                "description": "PauseTask and ResumeTask pause a task and continue it later."},
            {"uri": START_EXTENSION, "required": false,
                "description": "A repeated messageId returns the same task instead of a new one."}
        ]},
        "defaultInputModes": ["text/plain"],
        "defaultOutputModes": ["text/plain"],
        "securitySchemes": {"bearer": {"httpAuthSecurityScheme": {"scheme": "Bearer"}}},
        "securityRequirements": [{"schemes": {"bearer": {"list": []}}}],
        "skills": [{"id": agent, "name": agent, "description": format!("Ask {agent}."),
            "tags": ["krabb"]}]
    })
}

/// Whether to stop waiting for TASK: it ended, or it is blocked and may stay so for long.
fn settled(task: &Value) -> bool {
    matches!(
        task["status"]["state"].as_str(),
        Some(
            "TASK_STATE_COMPLETED"
                | "TASK_STATE_FAILED"
                | "TASK_STATE_CANCELED"
                | "TASK_STATE_INPUT_REQUIRED"
        )
    )
}

/// The A2A view of a Krabb task. A blocked task needs input rather than failed, since its owner
/// can still resume it and A2A callers stop following a failed task.
fn a2a_task(current: &Value) -> Value {
    let state = match current["state"].as_str().unwrap_or_default() {
        "queued" => "TASK_STATE_SUBMITTED",
        "completed" | "reporting" => "TASK_STATE_COMPLETED",
        "failed" => "TASK_STATE_FAILED",
        "cancelled" | "cancelling" => "TASK_STATE_CANCELED",
        "blocked" => "TASK_STATE_INPUT_REQUIRED",
        _ => "TASK_STATE_WORKING",
    };

    let id = current["task"].as_str().unwrap_or_default();
    let mut status = json!({"state": state});

    if let Some((kind, text)) = message(current) {
        status["message"] = json!({"messageId": format!("{id}-{kind}"), "role": "ROLE_AGENT",
            "parts": [{"text": text}]});
    }

    let mut task = json!({"id": id, "contextId": current["context"], "status": status});

    // A2A has no paused state, so a paused task reads as working and says so under the
    // extension that paused it.
    if matches!(current["state"].as_str(), Some("paused" | "pausing")) {
        task["metadata"] = json!({PAUSE_EXTENSION: {"paused": true}});
    }

    task
}

/// What a task tells its caller, with the kind that names the message: its result, or why it
/// stopped without one.
fn message(current: &Value) -> Option<(String, String)> {
    if let Some(text) = current["text"].as_str() {
        return Some(("result".into(), text.to_owned()));
    }

    let reason = current["reason"].as_str();

    match current["state"].as_str()? {
        "failed" => reason.map(|reason| ("failure".into(), reason.to_owned())),

        "blocked" => {
            let approval = current["approval"]["text"].as_str();

            let detail = match (approval, reason) {
                (Some(action), _) => format!("\nWaiting for approval: {action}"),
                (None, Some(reason)) => format!("\nReason: {reason}"),
                (None, None) => String::new(),
            };

            // A task can block again for another reason, which a caller that skips message IDs it
            // has seen would miss under the same ID.
            let mut hasher = DefaultHasher::new();

            detail.hash(&mut hasher);

            Some((format!("blocked-{:x}", hasher.finish()), format!("{BLOCKED}{detail}")))
        }

        _ => None,
    }
}

enum Unreadable {
    /// A body without Content-Length, such as a chunked one, which this server does not read.
    Length,
    Other(krabb_core::Error),
}

impl From<std::io::Error> for Unreadable {
    fn from(error: std::io::Error) -> Self {
        Self::Other(error.into())
    }
}

fn protocol(text: &str) -> Unreadable {
    Unreadable::Other(krabb_core::Error::Protocol(text.into()))
}

async fn read(stream: &mut TcpStream) -> Result<Incoming, Unreadable> {
    let mut bytes = Vec::with_capacity(1024);
    let mut buffer = [0_u8; 4096];

    let header_end = loop {
        let count = stream.read(&mut buffer).await?;

        if count == 0 {
            return Err(protocol("The A2A request ended early."));
        }

        bytes.extend_from_slice(&buffer[..count]);

        if let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            break end + 4;
        }

        if bytes.len() > HEADER_LIMIT {
            return Err(protocol("The A2A request headers are too large."));
        }
    };

    let header = String::from_utf8_lossy(&bytes[..header_end]).into_owned();
    let mut lines = header.lines();
    let mut first = lines.next().unwrap_or_default().split_whitespace();
    let method = first.next().unwrap_or_default().to_owned();
    let path = first.next().unwrap_or_default().to_owned();
    let mut length = None;
    let mut token = None;
    let mut continuing = false;

    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };

        let value = value.trim();

        if name.eq_ignore_ascii_case("content-length") {
            length = Some(value.parse::<usize>().map_err(|_| protocol("Bad Content-Length."))?);
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            return Err(Unreadable::Length);
        } else if name.eq_ignore_ascii_case("expect") {
            continuing = value.eq_ignore_ascii_case("100-continue");
        } else if name.eq_ignore_ascii_case("authorization") {
            token = bearer(value);
        }
    }

    // Only a POST carries a body here, so other methods need no length.
    let length = match (method.as_str(), length) {
        ("POST", None) => return Err(Unreadable::Length),
        (_, length) => length.unwrap_or(0),
    };

    if length > REQUEST_LIMIT {
        return Err(protocol("The A2A request body is too large."));
    }

    // A client that waits for permission to send its body gets it.
    if continuing && length > 0 {
        stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").await?;
    }

    let mut body = bytes[header_end..].to_vec();

    while body.len() < length {
        let count = stream.read(&mut buffer).await?;

        if count == 0 {
            return Err(protocol("The A2A request ended early."));
        }

        body.extend_from_slice(&buffer[..count]);
    }

    body.truncate(length);

    Ok(Incoming { method, path, token, body })
}

/// The token of a Bearer authorization, whose scheme name is case-insensitive.
fn bearer(value: &str) -> Option<String> {
    let (scheme, token) = value.split_once(' ')?;
    let token = token.trim();

    (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty()).then(|| token.to_owned())
}

async fn respond(stream: &mut TcpStream, status: u16, body: &Value) -> krabb_core::Result<()> {
    let reason = match status {
        200 => "OK",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        411 => "Length Required",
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

    fn options(args: &[&str]) -> krabb_core::Result<Options> {
        let args = std::iter::once("serve").chain(args.iter().copied()).map(Value::from);

        Options::parse(&args.collect::<Vec<_>>())
    }

    #[test]
    fn only_loopback_addresses_are_served() {
        assert_eq!(options(&[]).unwrap().listen.to_string(), DEFAULT_LISTEN);
        assert!(options(&["--listen", "[::1]:9000"]).is_ok());

        for address in ["0.0.0.0:8788", "192.168.1.2:8788", "host"] {
            assert!(options(&["--listen", address]).is_err(), "{address}");
        }

        assert!(options(&["--stdio"]).is_err());
    }

    #[test]
    fn a_public_url_is_an_http_base_without_a_trailing_slash() {
        let parsed = options(&["--url", "https://agents.example/krabb/"]).unwrap();

        assert_eq!(parsed.url.as_deref(), Some("https://agents.example/krabb"));

        for url in ["ftp://agents.example", "not a url", "https://agents.example/?q=1"] {
            assert!(options(&["--url", url]).is_err(), "{url}");
        }
    }

    #[test]
    fn a_krabb_client_accepts_the_card_this_server_publishes() {
        let card = card("travel", "http://127.0.0.1:8788");
        let endpoint = crate::rpc_endpoint(&card).unwrap();

        assert_eq!(endpoint.as_str(), "http://127.0.0.1:8788/agents/travel");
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
    fn a_proxy_prefix_and_a_query_do_not_change_the_route() {
        let (output, _events) = tokio::sync::mpsc::channel(1);
        let emitter = Emitter::new(output);

        let proxied = Server { emitter: emitter.clone(), base: Arc::from("https://host/krabb") };

        assert_eq!(proxied.route("/krabb/agents/travel?x=1"), "/agents/travel");
        assert_eq!(proxied.route("/agents/travel"), "/agents/travel");

        let direct = Server { emitter, base: Arc::from("http://127.0.0.1:8788") };

        assert_eq!(
            direct.route("/agents/travel/.well-known/agent-card.json"),
            "/agents/travel/.well-known/agent-card.json"
        );
    }

    #[test]
    fn the_bearer_scheme_is_case_insensitive() {
        assert_eq!(bearer("Bearer abc").as_deref(), Some("abc"));
        assert_eq!(bearer("bearer  abc ").as_deref(), Some("abc"));
        assert_eq!(bearer("Basic abc"), None);
        assert_eq!(bearer("Bearer "), None);
    }

    #[test]
    fn krabb_task_states_map_to_a2a_states() {
        for (state, expected) in [
            ("queued", "TASK_STATE_SUBMITTED"),
            ("running", "TASK_STATE_WORKING"),
            ("blocked", "TASK_STATE_INPUT_REQUIRED"),
            ("completed", "TASK_STATE_COMPLETED"),
            ("failed", "TASK_STATE_FAILED"),
            ("cancelling", "TASK_STATE_CANCELED"),
        ] {
            let task = a2a_task(&json!({"task": "t", "state": state}));

            assert_eq!(task["status"]["state"], expected, "{state}");
        }

        let done = a2a_task(&json!({"task": "t", "state": "completed", "text": "Done.",
            "context": "trip"}));

        assert_eq!(done["contextId"], "trip");
        assert_eq!(done["status"]["message"]["parts"][0]["text"], "Done.");
        assert!(settled(&done));
    }

    #[test]
    fn a_task_that_stopped_tells_the_caller_why() {
        let text = |task: Value| {
            a2a_task(&task)["status"]["message"]["parts"][0]["text"].as_str().map(str::to_owned)
        };

        let reason = "The model requested unavailable tool `search`.";

        assert_eq!(
            text(json!({"task": "t", "state": "blocked", "reason": reason})),
            Some(format!("{BLOCKED}\nReason: {reason}"))
        );

        assert_eq!(
            text(json!({"task": "t", "state": "blocked", "reason": null,
                "approval": {"id": "a", "tool": "file_write", "text": "Write trip.md."}})),
            Some(format!("{BLOCKED}\nWaiting for approval: Write trip.md."))
        );

        assert_eq!(text(json!({"task": "t", "state": "blocked"})).as_deref(), Some(BLOCKED));

        assert_eq!(
            text(json!({"task": "t", "state": "failed", "reason": reason})).as_deref(),
            Some(reason)
        );

        let identifier = |reason: &str| {
            a2a_task(&json!({"task": "t", "state": "blocked", "reason": reason}))["status"]
                ["message"]["messageId"]
                .clone()
        };

        assert_eq!(identifier("One."), identifier("One."));
        assert_ne!(identifier("One."), identifier("Two."));

        for state in ["failed", "running", "paused"] {
            assert_eq!(text(json!({"task": "t", "state": state})), None, "{state}");
        }
    }
}
