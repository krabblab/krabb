//! `krabb mcp serve`: Krabb's named agents as an MCP server, over Streamable HTTP on a loopback
//! address or over the CLI's own input and output.
//!
//! The server offers four tools that reach the host's remote-client methods with the caller's
//! bearer token, which this plugin passes on unread: the host decides which client it is, which
//! agents it may reach, and which tasks are its own.

use super::*;

use krabb_core::plugin::Emitter;

use std::{
    net::SocketAddr,
    sync::{Arc, Mutex, OnceLock},
};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt as _},
    net::{TcpListener, TcpStream},
    sync::{Semaphore, mpsc},
};

const DEFAULT_LISTEN: &str = "127.0.0.1:8789";
const HEADER_LIMIT: usize = 16 * 1024;
const REQUEST_LIMIT: usize = 256 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const HOST_TIMEOUT: Duration = Duration::from_secs(30);
const CONNECTIONS: usize = 8;

/// The most client lines kept before the stdio server starts reading them.
const PENDING_LIMIT: usize = 64;

/// Where relayed client lines go: to a running stdio server, or held until one starts, since
/// the first line can arrive before the command that starts it.
#[derive(Default)]
struct Relay {
    sender: Option<mpsc::UnboundedSender<Value>>,
    pending: Vec<Value>,
}

fn relay() -> std::sync::MutexGuard<'static, Relay> {
    static RELAY: OnceLock<Mutex<Relay>> = OnceLock::new();

    RELAY
        .get_or_init(|| Mutex::new(Relay::default()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Passes one relayed `stdin` note to the stdio server, or holds it until the server starts.
pub(crate) fn stdin(params: &Value) {
    let mut relay = relay();

    match relay.sender.as_ref() {
        Some(sender) => {
            let _ = sender.send(params.clone());
        }

        None if relay.pending.len() < PENDING_LIMIT => relay.pending.push(params.clone()),

        None => {}
    }
}

pub(crate) async fn run(params: &Value, emitter: &mut Emitter) -> krabb_core::Result<Value> {
    let args = params["args"].as_array().cloned().unwrap_or_default();
    let args = args.iter().filter_map(Value::as_str).collect::<Vec<_>>();

    match args.as_slice() {
        ["serve", "--stdio"] => stdio(params["token"].as_str(), emitter).await,
        ["serve"] => http(DEFAULT_LISTEN, emitter).await,
        ["serve", "--listen", address] => http(address, emitter).await,

        _ => Err(denied(
            "That is not a way to serve MCP.\nRun `krabb mcp serve --listen 127.0.0.1:8789` or \
             `krabb mcp serve --stdio`",
        )),
    }
}

async fn stdio(token: Option<&str>, emitter: &mut Emitter) -> krabb_core::Result<Value> {
    let token = token.filter(|token| !token.is_empty()).ok_or_else(|| {
        denied(
            "A stdio MCP client needs its Krabb token.\nSet KRABB_MCP_TOKEN to the token from \
             `krabb client token <id>`",
        )
    })?;

    // A wrong token stops here, before the client's first message gets an answer.
    match host(emitter, "host/remote.catalog", json!({"token": token})).await {
        Ok(_) => {}

        Err(Refusal::Unauthorized) => {
            return Err(denied(
                "The Krabb client token is not valid.\nSet KRABB_MCP_TOKEN to the token from \
                 `krabb client token <id>`",
            ));
        }

        Err(refusal) => return Err(denied(refusal.message())),
    }

    let (sender, mut lines) = mpsc::unbounded_channel();

    {
        let mut relay = relay();

        for held in relay.pending.drain(..) {
            let _ = sender.send(held);
        }

        relay.sender = Some(sender);
    }

    let served = serve_lines(&mut lines, token, emitter).await;

    // The next serve must not inherit this one's channel, whatever ended this one.
    relay().sender = None;

    served.map(|()| json!({"stopped": true}))
}

async fn serve_lines(
    lines: &mut mpsc::UnboundedReceiver<Value>,
    token: &str,
    emitter: &mut Emitter,
) -> krabb_core::Result<()> {
    // Output is the MCP stream itself, so nothing but its messages is written there.
    while let Some(note) = tokio::select! {
        note = lines.recv() => note,
        () = emitter.closed() => None,
    } {
        if note["closed"] == true {
            break;
        }

        // The CLI marks a line it could not pass on, which still gets its answer.
        if note["oversize"] == true || note["invalid"] == true {
            let (code, text) = if note["oversize"] == true {
                (-32600, "The message is larger than Krabb reads.")
            } else {
                (-32700, "The message is not valid UTF-8.")
            };

            let reply = error(&Value::Null, code, text);

            emitter.stream_event(json!({"kind": "text", "text": format!("{reply}\n")})).await?;
            continue;
        }

        let Some(line) = note["line"].as_str().filter(|line| !line.trim().is_empty()) else {
            continue;
        };

        let reply = match serde_json::from_str::<Value>(line) {
            Ok(message) => answer(&message, token, emitter).await.unwrap_or_else(|refusal| {
                Some(error(&message["id"], refusal.code(), &refusal.message()))
            }),

            Err(_) => Some(error(&Value::Null, -32700, "The message is not valid JSON.")),
        };

        // A session sends a reply per request for as long as it lasts, so replies are not
        // counted as a command's events are.
        if let Some(reply) = reply {
            emitter.stream_event(json!({"kind": "text", "text": format!("{reply}\n")})).await?;
        }
    }

    Ok(())
}

async fn http(address: &str, emitter: &mut Emitter) -> krabb_core::Result<Value> {
    let address: SocketAddr = address.parse().map_err(|_| {
        denied(format!(
            "`{address}` is not an address.\nUse an IP address and port, such as {DEFAULT_LISTEN}"
        ))
    })?;

    // Exposing the server beyond this machine is the owner's reverse proxy, not this plugin.
    if !address.ip().is_loopback() {
        return Err(denied(
            "MCP serves only on a loopback address.\nPut a reverse proxy in front to reach it from \
             elsewhere",
        ));
    }

    let listener = TcpListener::bind(address).await.map_err(|error| {
        denied(format!(
            "MCP could not listen on {address}: {error}.\nChoose another address with --listen"
        ))
    })?;

    let bound = listener.local_addr()?;

    emitter
        .event(json!({"kind": "text", "text": format!(
            "✓ Started the MCP server on http://{bound}/mcp.\nGive each remote client a token \
             with `krabb client token <id>`.\n"
        )}))
        .await?;

    tokio::select! {
        () = listen(listener, emitter.clone()) => {}

        () = emitter.closed() => {}
    }

    Ok(json!({"stopped": true}))
}

async fn listen(listener: TcpListener, emitter: Emitter) {
    let capacity = Arc::new(Semaphore::new(CONNECTIONS));

    loop {
        let mut stream = match listener.accept().await {
            Ok((stream, _)) => stream,

            Err(error) => {
                tracing::warn!(%error, "MCP accept failed");
                tokio::time::sleep(Duration::from_millis(250)).await;
                continue;
            }
        };

        let Ok(permit) = Arc::clone(&capacity).try_acquire_owned() else {
            let _ = write(&mut stream, 503, None).await;
            continue;
        };

        let emitter = emitter.clone();

        tokio::spawn(async move {
            let _permit = permit;

            if let Err(error) = connection(stream, emitter).await {
                tracing::debug!(%error, "MCP request failed");
            }
        });
    }
}

async fn connection(mut stream: TcpStream, mut emitter: Emitter) -> krabb_core::Result<()> {
    let request = tokio::time::timeout(REQUEST_TIMEOUT, read(&mut stream))
        .await
        .map_err(|_| denied("The MCP request timed out"))??;

    if request.path.split('?').next() != Some("/mcp") {
        return write(&mut stream, 404, None).await;
    }

    // A browser page on another site must not reach the server through the person's machine.
    if request.origin.as_deref().is_some_and(|origin| !loopback(origin)) {
        return write(&mut stream, 403, None).await;
    }

    if request.method != "POST" {
        return write(&mut stream, 405, None).await;
    }

    if request.chunked {
        return write(&mut stream, 411, None).await;
    }

    // After initialization, a client names the version it uses, and only this one is served.
    if request.version.as_deref().is_some_and(|version| version != VERSION) {
        return write(
            &mut stream,
            400,
            Some(&error(&Value::Null, -32600, "Unsupported MCP version.")),
        )
        .await;
    }

    let Some(token) = request.token else {
        return write(&mut stream, 401, None).await;
    };

    // Every request proves its token, so a wrong one is refused whatever it asks, and one Krabb
    // cannot check is refused too.
    match host(&emitter, "host/remote.catalog", json!({"token": token})).await {
        Ok(_) => {}
        Err(Refusal::Unauthorized) => return write(&mut stream, 401, None).await,

        Err(refusal) => {
            let reply = error(&Value::Null, refusal.code(), &refusal.message());

            return write(&mut stream, 503, Some(&reply)).await;
        }
    }

    let Ok(message) = serde_json::from_slice::<Value>(&request.body) else {
        return write(&mut stream, 400, Some(&error(&Value::Null, -32700, "Invalid JSON."))).await;
    };

    match answer(&message, &token, &mut emitter).await {
        Ok(Some(reply)) => write(&mut stream, 200, Some(&reply)).await,
        Ok(None) => write(&mut stream, 202, None).await,
        Err(Refusal::Unauthorized) => write(&mut stream, 401, None).await,

        Err(refusal) => {
            let reply = error(&message["id"], refusal.code(), &refusal.message());

            write(&mut stream, 200, Some(&reply)).await
        }
    }
}

fn loopback(origin: &str) -> bool {
    reqwest::Url::parse(origin)
        .is_ok_and(|url| matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")))
}

#[derive(Debug)]
enum Refusal {
    Unauthorized,
    Rpc(i64, String),
}

impl Refusal {
    fn code(&self) -> i64 {
        match self {
            Self::Unauthorized => -32001,
            Self::Rpc(code, _) => *code,
        }
    }

    fn message(&self) -> String {
        match self {
            Self::Unauthorized => "A valid Krabb client token is required.".into(),
            Self::Rpc(_, message) => message.clone(),
        }
    }
}

fn error(id: &Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// The reply to one MCP message, or nothing for a notification.
async fn answer(
    message: &Value,
    token: &str,
    emitter: &mut Emitter,
) -> Result<Option<Value>, Refusal> {
    // MCP's current version sends no batches, so one is refused rather than taken for a
    // notification.
    if message.is_array() {
        return Err(Refusal::Rpc(-32600, "Batches are not supported.".into()));
    }

    // Notifications, and the client's own responses, take no reply.
    let Some(id) = message.get("id").filter(|id| !id.is_null()) else {
        return Ok(None);
    };

    if message.get("method").is_none() {
        return Ok(None);
    }

    let result = match message["method"].as_str().unwrap_or_default() {
        "initialize" => json!({
            "protocolVersion": VERSION,
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "krabb", "version": env!("CARGO_PKG_VERSION")}
        }),

        "ping" => json!({}),
        "tools/list" => tools(token, emitter).await?,
        "tools/call" => call(&message["params"], token, emitter).await?,
        _ => return Err(Refusal::Rpc(-32601, "This MCP method is not supported.".into())),
    };

    Ok(Some(json!({"jsonrpc": "2.0", "id": id, "result": result})))
}

/// The tools this client's grants allow, from Krabb's catalog, so the server never decides
/// what a client may do.
async fn tools(token: &str, emitter: &Emitter) -> Result<Value, Refusal> {
    let catalog = host(emitter, "host/remote.catalog", json!({"token": token})).await?;

    let tools = catalog["operations"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|operation| {
            json!({
                "name": operation["name"],
                "description": operation["description"],
                "inputSchema": operation["input"],
                "annotations": {"readOnlyHint": operation["mutates"] == false},
            })
        })
        .collect::<Vec<_>>();

    Ok(json!({"tools": tools}))
}

/// Runs one tool as a Krabb operation. A refusal the caller can act on is a tool error, which
/// the client's model sees; only a bad token or an unknown tool refuses the request itself.
async fn call(params: &Value, token: &str, emitter: &mut Emitter) -> Result<Value, Refusal> {
    let Some(name) = params["name"].as_str() else {
        return Err(Refusal::Rpc(-32602, "The tool name is missing.".into()));
    };

    let request = json!({
        "token": token,
        "operation": name,
        "arguments": params["arguments"],
        "id": format!("mcp-{}", unique()),
    });

    match host(emitter, "host/remote.call", request).await {
        Ok(value) => {
            // MCP requires structured content to be an object.
            let structured = if value.is_object() { value } else { json!({"result": value}) };

            Ok(json!({"content": [{"type": "text", "text": structured.to_string()}],
                "structuredContent": structured}))
        }

        Err(Refusal::Rpc(-32602, message)) => Err(Refusal::Rpc(-32602, message)),

        Err(Refusal::Rpc(_, message)) => {
            Ok(json!({"content": [{"type": "text", "text": message}], "isError": true}))
        }

        Err(refusal) => Err(refusal),
    }
}

async fn host(emitter: &Emitter, method: &str, params: Value) -> Result<Value, Refusal> {
    let response = tokio::time::timeout(HOST_TIMEOUT, emitter.call(method, params))
        .await
        .map_err(|_| Refusal::Rpc(-32603, "Krabb took too long to answer.".into()))?
        .map_err(|error| Refusal::Rpc(-32603, format!("Krabb could not answer: {error}.")))?;

    match response.error {
        Some(error) if error.code == -32001 => Err(Refusal::Unauthorized),
        Some(error) => Err(Refusal::Rpc(error.code, error.message)),
        None => Ok(response.result.unwrap_or(Value::Null)),
    }
}

/// A request ID no earlier message from this server used.
fn unique() -> String {
    static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or_default();

    let count = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);

    format!("{now}-{}-{count}", std::process::id())
}

struct Incoming {
    method: String,
    path: String,
    token: Option<String>,
    origin: Option<String>,
    version: Option<String>,
    chunked: bool,
    body: Vec<u8>,
}

async fn read(stream: &mut TcpStream) -> krabb_core::Result<Incoming> {
    let mut bytes = Vec::with_capacity(1024);
    let mut buffer = [0_u8; 4096];

    let header_end = loop {
        let count = stream.read(&mut buffer).await?;

        if count == 0 {
            return Err(denied("The MCP request ended early"));
        }

        bytes.extend_from_slice(&buffer[..count]);

        if let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            break end + 4;
        }

        if bytes.len() > HEADER_LIMIT {
            return Err(denied("The MCP request headers are too large"));
        }
    };

    let header = String::from_utf8_lossy(&bytes[..header_end]).into_owned();
    let mut lines = header.lines();
    let mut first = lines.next().unwrap_or_default().split_whitespace();
    let method = first.next().unwrap_or_default().to_owned();
    let path = first.next().unwrap_or_default().to_owned();
    let mut length = 0;
    let mut token = None;
    let mut origin = None;
    let mut version = None;
    let mut chunked = false;

    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };

        let value = value.trim();

        if name.eq_ignore_ascii_case("content-length") {
            length = value.parse::<usize>().map_err(|_| denied("Bad Content-Length"))?;
        } else if name.eq_ignore_ascii_case("origin") {
            origin = Some(value.to_owned());
        } else if name.eq_ignore_ascii_case("mcp-protocol-version") {
            version = Some(value.to_owned());
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            chunked = true;
        } else if name.eq_ignore_ascii_case("authorization")
            && let Some((scheme, rest)) = value.split_once(' ')
            && scheme.eq_ignore_ascii_case("bearer")
            && !rest.trim().is_empty()
        {
            token = Some(rest.trim().to_owned());
        }
    }

    if length > REQUEST_LIMIT {
        return Err(denied("The MCP request body is too large"));
    }

    let mut body = bytes[header_end..].to_vec();

    while body.len() < length {
        let count = stream.read(&mut buffer).await?;

        if count == 0 {
            return Err(denied("The MCP request ended early"));
        }

        body.extend_from_slice(&buffer[..count]);
    }

    body.truncate(length);

    Ok(Incoming { method, path, token, origin, version, chunked, body })
}

async fn write(
    stream: &mut TcpStream,
    status: u16,
    body: Option<&Value>,
) -> krabb_core::Result<()> {
    let reason = match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        411 => "Length Required",
        _ => "Service Unavailable",
    };

    let body = body.map(Value::to_string).unwrap_or_default();
    let extra = match status {
        401 => "WWW-Authenticate: Bearer\r\n",
        405 => "Allow: POST\r\n",
        _ => "",
    };

    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\n{extra}Content-Length: \
         {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );

    stream.write_all(response.as_bytes()).await?;
    stream.shutdown().await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "partner-token";

    /// A client granted only `read`.
    const READER: &str = "reader-token";

    fn operation(name: &str, mutates: bool) -> Value {
        json!({"name": name, "description": format!("Run {name}."),
            "input": {"type": "object", "properties": {}}, "mutates": mutates})
    }

    /// A host with one client, one agent, and one finished task.
    fn answers(method: &str, params: &Value) -> krabb_test::host::Answer {
        if params["token"] != TOKEN && params["token"] != READER {
            return Err((-32001, "The remote client token is not valid.".into()));
        }

        let mut operations = vec![operation("agents_list", false), operation("task_read", false)];

        if params["token"] == TOKEN {
            operations.extend([operation("agent_send", true), operation("task_cancel", true)]);
        }

        let arguments = &params["arguments"];

        match (method, params["operation"].as_str().unwrap_or_default()) {
            ("host/remote.catalog", _) => {
                Ok(json!({"client": "partner", "agents": ["travel"], "operations": operations}))
            }

            (_, "agents_list") => Ok(json!({"client": "partner", "agents": ["travel"]})),

            (_, "agent_send" | "task_cancel") if params["token"] == READER => {
                Err((-32005, "This client is not granted that operation.".into()))
            }

            (_, "agent_send") if arguments["agent"] == "travel" => {
                Ok(json!({"task": "task-1", "status": "queued", "context": arguments["context"]}))
            }

            (_, "agent_send") => Err((-32003, "This client may not reach that agent.".into())),

            (_, "task_read") if arguments["task"] == "task-1" => {
                Ok(json!({"task": "task-1", "state": "completed", "text": "Take the train."}))
            }

            (_, "task_cancel") => Err((-32002, "The task has already ended.".into())),
            (_, "task_read") => Err((-32004, "Task not found.".into())),
            _ => Err((-32602, "This operation does not exist.".into())),
        }
    }

    async fn emitter() -> Emitter {
        krabb_test::host::emitter(crate::hello(), answers).await
    }

    fn call_tool(name: &str, arguments: Value) -> Value {
        json!({"jsonrpc": "2.0", "id": 9, "method": "tools/call",
            "params": {"name": name, "arguments": arguments}})
    }

    #[tokio::test]
    async fn mcp_messages_reach_only_what_the_host_grants() {
        let mut emitter = emitter().await;

        let initialized = answer(
            &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize"}),
            TOKEN,
            &mut emitter,
        )
        .await
        .unwrap()
        .unwrap();

        assert_eq!(initialized["result"]["protocolVersion"], VERSION);

        let note = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});

        assert!(answer(&note, TOKEN, &mut emitter).await.unwrap().is_none());

        let sent = answer(
            &call_tool("agent_send", json!({"agent": "travel", "text": "Hi"})),
            TOKEN,
            &mut emitter,
        )
        .await
        .unwrap()
        .unwrap();

        assert_eq!(sent["result"]["structuredContent"]["task"], "task-1");

        for (name, arguments, text) in [
            ("agent_send", json!({"agent": "private", "text": "x"}), "may not reach"),
            ("task_read", json!({"task": "task-9"}), "not found"),
            ("task_cancel", json!({"task": "task-1"}), "already ended"),
        ] {
            let refused = answer(&call_tool(name, arguments), TOKEN, &mut emitter).await.unwrap();
            let result = &refused.unwrap()["result"];

            assert_eq!(result["isError"], true, "{name}");
            assert!(result["content"][0]["text"].as_str().unwrap().contains(text), "{name}");
        }

        let guessed = answer(&call_tool("agents_list", json!({})), "guess", &mut emitter).await;

        assert!(matches!(guessed, Err(Refusal::Unauthorized)));

        let unknown = json!({"jsonrpc": "2.0", "id": 2, "method": "prompts/list"});

        assert_eq!(answer(&unknown, TOKEN, &mut emitter).await.unwrap_err().code(), -32601);

        let missing = answer(&call_tool("missing", json!({})), TOKEN, &mut emitter).await;

        assert_eq!(missing.unwrap_err().code(), -32602);
    }

    #[tokio::test]
    async fn the_tools_a_client_sees_and_runs_follow_its_krabb_grants() {
        let mut emitter = emitter().await;
        let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});

        let listed = |reply: Option<Value>| {
            reply.unwrap()["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|tool| (tool["name"].clone(), tool["annotations"]["readOnlyHint"].clone()))
                .collect::<Vec<_>>()
        };

        let everything = listed(answer(&list, TOKEN, &mut emitter).await.unwrap());

        assert_eq!(everything.len(), 4);
        assert!(everything.contains(&(json!("agent_send"), json!(false))));

        let reading = listed(answer(&list, READER, &mut emitter).await.unwrap());

        assert_eq!(
            reading,
            [(json!("agents_list"), json!(true)), (json!("task_read"), json!(true))]
        );

        let sent = call_tool("agent_send", json!({"agent": "travel", "text": "Hi"}));
        let refused = answer(&sent, READER, &mut emitter).await.unwrap().unwrap();

        assert_eq!(refused["result"]["isError"], true);
        assert!(refused["result"]["content"][0]["text"].as_str().unwrap().contains("not granted"));

        let read = call_tool("task_read", json!({"task": "task-1"}));
        let reply = answer(&read, READER, &mut emitter).await.unwrap().unwrap();

        assert_eq!(reply["result"]["structuredContent"]["text"], "Take the train.");
    }

    #[tokio::test]
    async fn the_http_server_checks_tokens_origins_and_methods() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();

        tokio::spawn(listen(listener, emitter().await));

        let request = |method: &str, path: &str, headers: &str, body: &str| {
            format!(
                "{method} {path} HTTP/1.1\r\nHost: x\r\n{headers}Content-Length: {}\r\n\r\n{body}",
                body.len()
            )
        };

        let exchange = |text: String| {
            let address = address.clone();

            async move {
                let mut stream = TcpStream::connect(&address).await.unwrap();

                stream.write_all(text.as_bytes()).await.unwrap();

                let mut response = String::new();

                stream.read_to_string(&mut response).await.unwrap();

                response.split_whitespace().nth(1).unwrap().parse::<u16>().unwrap()
            }
        };

        let bearer = format!("Authorization: Bearer {TOKEN}\r\n");
        let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}).to_string();
        let note = json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string();

        assert_eq!(exchange(request("POST", "/mcp", &bearer, &list)).await, 200);
        assert_eq!(exchange(request("POST", "/mcp", &bearer, &note)).await, 202);
        assert_eq!(exchange(request("POST", "/mcp", "", &list)).await, 401);
        assert_eq!(exchange(request("GET", "/mcp", &bearer, "")).await, 405);
        assert_eq!(exchange(request("POST", "/other", &bearer, &list)).await, 404);
        assert_eq!(exchange(request("POST", "/mcp", &bearer, "not json")).await, 400);

        let foreign = format!("{bearer}Origin: https://evil.example\r\n");

        assert_eq!(exchange(request("POST", "/mcp", &foreign, &list)).await, 403);

        let guessed = "Authorization: Bearer guess\r\n";
        let tool = call_tool("agents_list", json!({})).to_string();

        assert_eq!(exchange(request("POST", "/mcp", guessed, &tool)).await, 401);
        assert_eq!(exchange(request("POST", "/mcp", guessed, &list)).await, 401);

        let old = format!("{bearer}MCP-Protocol-Version: 2024-11-05\r\n");

        assert_eq!(exchange(request("POST", "/mcp", &old, &list)).await, 400);

        let chunked = format!("{bearer}Transfer-Encoding: chunked\r\n");

        assert_eq!(exchange(request("POST", "/mcp", &chunked, "")).await, 411);
    }

    #[tokio::test]
    async fn a_stdio_server_answers_lines_including_ones_sent_before_it_started() {
        let (mut emitter, mut events) =
            krabb_test::host::emitter_with_events(crate::hello(), answers).await;

        let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}).to_string();

        stdin(&json!({"line": list}));
        stdin(&json!({"line": "not json"}));
        stdin(&json!({"line": "  "}));
        stdin(&json!({"line": "[{\"jsonrpc\": \"2.0\", \"id\": 2, \"method\": \"ping\"}]"}));
        stdin(&json!({"line": "{\"jsonrpc\": \"2.0\", \"id\": 3, \"result\": {}}"}));
        stdin(&json!({"oversize": true}));
        stdin(&json!({"invalid": true}));
        stdin(&json!({"closed": true}));

        let params = json!({"args": ["serve", "--stdio"], "token": TOKEN});
        let stopped = run(&params, &mut emitter).await.unwrap();

        assert_eq!(stopped["stopped"], true);

        let replies = [
            events.recv().await.unwrap(),
            events.recv().await.unwrap(),
            events.recv().await.unwrap(),
        ];

        let parsed = replies
            .iter()
            .map(|event| serde_json::from_str::<Value>(event["text"].as_str().unwrap()).unwrap())
            .collect::<Vec<_>>();

        assert_eq!(parsed[0]["result"]["tools"][0]["name"], "agents_list");
        assert_eq!(parsed[1]["error"]["code"], -32700);
        assert_eq!(parsed[2]["error"]["code"], -32600);

        for code in [-32600, -32700] {
            let marked = events.recv().await.unwrap();
            let marked = serde_json::from_str::<Value>(marked["text"].as_str().unwrap()).unwrap();

            assert_eq!(marked["error"]["code"], code);
        }

        assert!(events.try_recv().is_err(), "a client's response gets no reply");

        let wrong =
            run(&json!({"args": ["serve", "--stdio"], "token": "guess"}), &mut emitter).await;

        assert!(wrong.unwrap_err().to_string().contains("KRABB_MCP_TOKEN"));

        let without = run(&json!({"args": ["serve", "--stdio"]}), &mut emitter).await;

        assert!(without.unwrap_err().to_string().contains("KRABB_MCP_TOKEN"));

        for wrong in [json!(["serve", "--listen", "0.0.0.0:1"]), json!(["serve", "--x"])] {
            assert!(run(&json!({"args": wrong}), &mut emitter).await.is_err());
        }

        assert!(loopback("http://localhost:3000") && !loopback("https://evil.example"));
    }
}
