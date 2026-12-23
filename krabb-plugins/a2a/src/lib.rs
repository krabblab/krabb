#![forbid(unsafe_code)]

mod oauth;
mod operation;
mod server;

use krabb_core::{
    failure::{Failure, Kind},
    plugin::{Emitter, serve_events},
    types::{Capability, CommandSpec, Hello, Protocol, Request, Response},
};

use futures_util::StreamExt;
use reqwest::Url;
use serde_json::{Value, json};
use std::time::Duration;

const BODY_LIMIT: usize = krabb_core::jsonl::MAX / 2;

/// The remote errors that prove the request had no effect: JSON-RPC's own for one it could not
/// read or accept, and A2A's for a missing task, an unsupported operation, content type, or
/// version, and a missing extension. An internal error proves nothing.
const REJECTIONS: [i64; 9] =
    [-32700, -32600, -32601, -32602, -32001, -32004, -32005, -32008, -32009];

/// The error an agent's 401 produces, which also tells Krabb to drop a kept OAuth token.
const UNAUTHORIZED: &str = "The A2A agent rejected Krabb's credentials with 401 Unauthorized.\n\
    Check the token or the OAuth client credentials.";

const RPC_TIMEOUT: Duration = Duration::from_secs(120);

pub async fn serve() -> krabb_core::Result<()> {
    let client = client()?;

    serve_events(hello(), move |request, emitter| {
        let client = client.clone();
        async move { call(&client, request, emitter).await }
    })
    .await
}

fn client() -> krabb_core::Result<reqwest::Client> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(RPC_TIMEOUT)
        .build()
        .map_err(|error| krabb_core::Error::Denied(format!("A2A client failed: {error}.")))
}

fn hello() -> Hello {
    Hello {
        formats: vec![],
        protocol: Protocol::CURRENT,
        id: "a2a".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        capabilities: vec![Capability::Agent],
        commands: vec![CommandSpec {
            name: "a2a".into(),
            description: "Discover and collaborate with a remote A2A agent.".into(),
            interactive: false,
        }],
    }
}

/// A2A transport for durable operations. The caller owns task admission and receipts.
#[derive(Clone)]
pub struct Backend {
    client: reqwest::Client,
    config: A2aConfig,
}

impl Backend {
    /// Reads the agent card, RPC origin, and token from `{prefix}_AGENT_CARD`,
    /// `{prefix}_RPC_ORIGIN`, and `{prefix}_TOKEN`, which errors also name.
    pub fn from_env(prefix: &'static str) -> krabb_core::Result<Self> {
        Ok(Self { client: client()?, config: A2aConfig::from_env(prefix) })
    }

    pub async fn call(
        &self,
        request: Request,
        mut emitter: Emitter,
    ) -> krabb_core::Result<Option<Response>> {
        let Request::Call { id, method, params, .. } = request else { return Ok(None) };

        if !method.starts_with("operation.") {
            return Ok(None);
        }

        operation::call(&self.client, id, &method, params, &mut emitter, &self.config)
            .await
            .map(Some)
    }
}

async fn call(
    client: &reqwest::Client,
    request: Request,
    mut emitter: Emitter,
) -> krabb_core::Result<Option<Response>> {
    let (id, method, params) = match request {
        Request::Call { id, method, params, .. } => (id, method, params),
        Request::Note { .. } => return Ok(None),
    };

    if method.starts_with("operation.") {
        let config = config();

        return operation::call(client, id, &method, params, &mut emitter, &config).await.map(Some);
    }

    if method != "command" || params["name"] != "a2a" {
        return Ok(None);
    }

    let args = params["args"].as_array().cloned().unwrap_or_default();

    if args.first().and_then(Value::as_str) == Some("serve") {
        return server::run(&args, &mut emitter).await.map(|result| Some(Response::ok(id, result)));
    }

    let request = A2aRequest::parse(&args)?;
    let mut result = execute(client, request, &mut emitter).await?;

    if params["json"] != true
        && let Some(next) = unanswered(&result)
    {
        result["text"] = json!(next);
    }

    Ok(Some(Response::ok(id, result)))
}

/// What to do next about a task that has no answer yet, since its text alone would hide the
/// task to check.
fn unanswered(result: &Value) -> Option<String> {
    let task = result["taskId"].as_str()?;

    let state = result["status"].as_str()?;

    let text = result["text"].as_str()?;

    let state = match state {
        "TASK_STATE_SUBMITTED" if text.is_empty() => "submitted",
        "TASK_STATE_WORKING" if text.is_empty() => "working",
        "TASK_STATE_INPUT_REQUIRED" => "waiting for input",
        "TASK_STATE_AUTH_REQUIRED" => "waiting for authorization",
        _ => return None,
    };

    let mut next =
        format!("Task {task} is {state}.\nCheck it with `krabb a2a status --task {task}`.");

    // Some agents ask the caller a question, which checking alone never answers.
    if state == "waiting for input" {
        next.push_str(&format!(
            "\nIf it asks you something, answer with `krabb a2a send --task {task} ANSWER`."
        ));
    }

    Some(if text.is_empty() { next } else { format!("{text}\n\n{next}") })
}

struct A2aRequest {
    action: String,
    card: Option<String>,
    context: Option<String>,
    task: Option<String>,
    prompt: String,
    stream: Option<bool>,
    return_immediately: bool,
    message: Option<String>,
    endpoint: Option<String>,
}

impl A2aRequest {
    fn parse(args: &[Value]) -> krabb_core::Result<Self> {
        let mut index = 0;

        let action = args
            .first()
            .and_then(Value::as_str)
            .filter(|value| !value.starts_with('-'))
            .unwrap_or("send")
            .to_owned();

        if matches!(action.as_str(), "send" | "discover" | "status" | "cancel")
            && args.first().and_then(Value::as_str) == Some(action.as_str())
        {
            index += 1;
        }

        let mut card = None;

        let mut context = None;
        let mut task = None;
        let mut stream = None;
        let mut return_immediately = false;
        let mut prompt = Vec::new();
        let mut quote = None;

        while index < args.len() {
            let value = args[index].as_str().unwrap_or_default();

            match value {
                "--quote" => {
                    index += 1;

                    quote = Some(
                        args.get(index)
                            .and_then(Value::as_str)
                            .filter(|text| !text.is_empty())
                            .ok_or_else(|| {
                                krabb_core::Error::Denied("--quote requires text.".into())
                            })?
                            .to_owned(),
                    );
                }

                "--card" => {
                    index += 1;
                    card = args.get(index).and_then(Value::as_str).map(str::to_owned);
                }

                "--context" => {
                    index += 1;
                    context = args.get(index).and_then(Value::as_str).map(str::to_owned);
                }

                "--task" => {
                    index += 1;
                    task = args.get(index).and_then(Value::as_str).map(str::to_owned);
                }

                "--stream" => stream = Some(true),
                "--no-stream" => stream = Some(false),
                "--return-immediately" => return_immediately = true,
                value if !value.starts_with('-') => prompt.push(value.to_owned()),

                value => {
                    return Err(krabb_core::Error::Denied(format!("Unknown A2A option: {value}.")));
                }
            }

            index += 1;
        }

        if !matches!(action.as_str(), "send" | "discover" | "status" | "cancel") {
            return Err(krabb_core::Error::Denied(format!("Unknown A2A action: {action}.")));
        }

        let mut prompt = prompt.join(" ").trim().to_owned();

        if action == "send" && prompt.is_empty() {
            return Err(krabb_core::Error::Denied("An A2A message is required.".into()));
        }

        if matches!(action.as_str(), "status" | "cancel")
            && task.as_deref().is_none_or(str::is_empty)
        {
            return Err(krabb_core::Error::Denied("An A2A task ID is required.".into()));
        }

        if quote.is_some() && action != "send" {
            return Err(krabb_core::Error::Denied("--quote is only supported for send.".into()));
        }

        if let Some(text) = quote {
            let reply = krabb_core::reply::Reply::quoted(text).unwrap();

            prompt = reply.before(&prompt);
        }

        Ok(Self {
            action,
            card,
            context,
            task,
            prompt,
            stream,
            return_immediately,
            message: None,
            endpoint: None,
        })
    }
}

const PREFIX: &str = "KRABB_A2A";

#[derive(Clone)]
struct A2aConfig {
    card: Option<String>,
    rpc_origin: Option<String>,
    token: Option<String>,
    token_url: Option<String>,
    client_id: Option<String>,
    client_secret: Option<String>,
    scope: Option<String>,
    prefix: &'static str,
}

impl Default for A2aConfig {
    fn default() -> Self {
        Self {
            card: None,
            rpc_origin: None,
            token: None,
            token_url: None,
            client_id: None,
            client_secret: None,
            scope: None,
            prefix: PREFIX,
        }
    }
}

impl A2aConfig {
    fn from_env(prefix: &'static str) -> Self {
        let variable = |name: &str| std::env::var(format!("{prefix}_{name}")).ok();

        Self {
            card: variable("AGENT_CARD"),
            rpc_origin: variable("RPC_ORIGIN"),
            token: variable("TOKEN"),
            token_url: variable("TOKEN_URL"),
            client_id: variable("CLIENT_ID"),
            client_secret: variable("CLIENT_SECRET"),
            scope: variable("SCOPE"),
            prefix,
        }
    }

    /// The OAuth client credentials, when the token URL, client ID, and secret are all set.
    fn oauth(&self) -> krabb_core::Result<Option<oauth::OAuth>> {
        let set =
            |value: &Option<String>| value.as_deref().is_some_and(|text| !text.trim().is_empty());

        let parts = [&self.token_url, &self.client_id, &self.client_secret];
        let count = parts.iter().filter(|part| set(part)).count();

        if count == 0 {
            return Ok(None);
        }

        let prefix = self.prefix;

        if count < parts.len() {
            return Err(krabb_core::Error::Denied(format!(
                "OAuth needs {prefix}_TOKEN_URL, {prefix}_CLIENT_ID, and {prefix}_CLIENT_SECRET \
                 together.\nSet the missing ones or remove the others."
            )));
        }

        if set(&self.token) {
            return Err(krabb_core::Error::Denied(format!(
                "{prefix}_TOKEN and OAuth client credentials are both set.\nKeep only one of them."
            )));
        }

        Ok(Some(oauth::OAuth {
            token_url: self.token_url.clone().unwrap_or_default(),
            client_id: self.client_id.clone().unwrap_or_default(),
            client_secret: self.client_secret.clone().unwrap_or_default(),
            scope: self.scope.clone(),
        }))
    }

    /// Whether requests carry a credential, which then goes only to the configured card.
    fn credentialed(&self) -> bool {
        let set =
            |value: &Option<String>| value.as_deref().is_some_and(|text| !text.trim().is_empty());

        set(&self.token) || set(&self.token_url) || set(&self.client_id) || set(&self.client_secret)
    }

    /// The bearer for the agent: the static token, or an OAuth access token.
    async fn credential(&self, client: &reqwest::Client) -> krabb_core::Result<Option<String>> {
        if let Some(oauth) = self.oauth()? {
            return oauth.token(client).await.map(Some);
        }

        Ok(self.token.clone().filter(|token| !token.trim().is_empty()))
    }
}

async fn execute(
    client: &reqwest::Client,
    request: A2aRequest,
    emitter: &mut Emitter,
) -> krabb_core::Result<Value> {
    let config = config();

    execute_with(client, request, emitter, &config).await
}

fn config() -> A2aConfig {
    A2aConfig::from_env(PREFIX)
}

async fn execute_with(
    client: &reqwest::Client,
    request: A2aRequest,
    emitter: &mut Emitter,
    config: &A2aConfig,
) -> krabb_core::Result<Value> {
    let card_url = request.card.clone().or_else(|| config.card.clone()).ok_or_else(|| {
        krabb_core::Error::Denied(format!("{}_AGENT_CARD is not configured.", config.prefix))
    })?;

    let card_url = validate_url(&card_url)?;
    let card = discover(client, &card_url).await?;

    if request.action == "discover" {
        return Ok(card);
    }

    dispatch(client, request, &card_url, &card, emitter, config).await
}

/// Runs a request against an agent card the caller already fetched.
async fn dispatch(
    client: &reqwest::Client,
    request: A2aRequest,
    card_url: &reqwest::Url,
    card: &Value,
    emitter: &mut Emitter,
    config: &A2aConfig,
) -> krabb_core::Result<Value> {
    let endpoint = rpc_endpoint(card)?;

    authorize_endpoint(card_url, &endpoint, config)?;

    if request.endpoint.as_ref().is_some_and(|expected| expected != endpoint.as_str()) {
        return Err(krabb_core::Error::Denied(
            "The operation backend endpoint has changed.".into(),
        ));
    }

    let credential = config.credential(client).await?;
    let token = credential.as_deref();

    let result = exchange(client, request, &endpoint, card, token, emitter).await;

    // Only the 401 itself drops the token, never an agent's error text that quotes it.
    let unauthorized = krabb_core::Error::Denied(UNAUTHORIZED.into()).to_string();

    if let Err(error) = &result
        && error.to_string() == unauthorized
        && let Some(oauth) = config.oauth()?
        && let Some(token) = token
    {
        oauth.forget(token).await;
    }

    result
}

async fn exchange(
    client: &reqwest::Client,
    request: A2aRequest,
    endpoint: &Url,
    card: &Value,
    token: Option<&str>,
    emitter: &mut Emitter,
) -> krabb_core::Result<Value> {
    match request.action.as_str() {
        "send" => {
            let streaming = request.stream.unwrap_or(card["capabilities"]["streaming"] == true);

            let mut message = json!({
                "messageId": request.message.unwrap_or_else(unique_id),
                "contextId": request.context,
                "role": "ROLE_USER",
                "parts": [{"text": request.prompt}]
            });

            if message["contextId"].is_null() {
                message.as_object_mut().unwrap().remove("contextId");
            }

            // A message that names a task continues it, such as one waiting for input.
            if let Some(task) = &request.task {
                message["taskId"] = json!(task);
            }

            let params = json!({
                "message": message,
                "configuration": {
                    "acceptedOutputModes": ["text/plain"],
                    "returnImmediately": request.return_immediately
                }
            });

            let result = if streaming {
                stream_message(client, endpoint, params, token, emitter).await?
            } else {
                rpc(client, endpoint, "SendMessage", params, token).await?
            };

            Ok(task_summary(&result))
        }

        "status" => {
            let result =
                rpc(client, endpoint, "GetTask", json!({"id": request.task}), token).await?;

            Ok(task_summary(&result))
        }

        "cancel" => {
            let result =
                rpc(client, endpoint, "CancelTask", json!({"id": request.task}), token).await?;

            Ok(task_summary(&result))
        }

        "pause" | "resume" => {
            let method = if request.action == "pause" { "PauseTask" } else { "ResumeTask" };

            let result = rpc(client, endpoint, method, json!({"id": request.task}), token).await?;

            Ok(task_summary(&result))
        }

        _ => Err(krabb_core::Error::Denied("Unsupported A2A operation.".into())),
    }
}

fn authorize_endpoint(card: &Url, endpoint: &Url, config: &A2aConfig) -> krabb_core::Result<()> {
    let configured_card = config.card.as_deref().map(validate_url).transpose()?;

    let configured_origin = config.rpc_origin.as_deref().map(validate_url).transpose()?;
    let matches_card = configured_card.as_ref().is_some_and(|url| url.origin() == card.origin());
    let trusted = if matches_card { configured_origin.as_ref().unwrap_or(card) } else { card };

    if endpoint.origin() != trusted.origin() {
        return Err(krabb_core::Error::Denied(format!(
            "A2A RPC origin is not trusted. Configure {}_RPC_ORIGIN for the configured agent \
             card.",
            config.prefix
        )));
    }

    if config.credentialed() && !matches_card {
        return Err(krabb_core::Error::Denied(
            "A2A bearer credentials require the configured agent card origin; an unrelated --card \
                override cannot reuse them."
                .into(),
        ));
    }

    Ok(())
}

async fn discover(client: &reqwest::Client, card_url: &Url) -> krabb_core::Result<Value> {
    let url = if card_url.path().ends_with("agent-card.json") {
        card_url.clone()
    } else {
        card_url
            .join("/.well-known/agent-card.json")
            .map_err(|_| krabb_core::Error::Denied("The A2A agent-card URL is invalid.".into()))?
    };

    let response =
        client.get(url).send().await.map_err(|error| {
            krabb_core::Error::Denied(format!("A2A discovery failed: {error}."))
        })?;

    read_json(response, "A2A agent card").await
}

fn rpc_endpoint(card: &Value) -> krabb_core::Result<Url> {
    let interfaces = card["supportedInterfaces"].as_array().ok_or_else(|| {
        krabb_core::Error::Protocol("A2A agent card has no supported interfaces.".into())
    })?;

    let endpoint = interfaces
        .iter()
        .find(|interface| {
            matches!(interface["protocolBinding"].as_str(), Some("JSONRPC" | "JSON-RPC"))
        })
        .and_then(|interface| interface["url"].as_str())
        .ok_or_else(|| {
            krabb_core::Error::Denied("A2A agent does not advertise a JSON-RPC interface.".into())
        })?;

    validate_url(endpoint)
}

fn validate_url(value: &str) -> krabb_core::Result<Url> {
    let url =
        Url::parse(value).map_err(|_| krabb_core::Error::Denied("A2A URL is invalid.".into()))?;

    // The parser keeps the brackets of an IPv6 host.
    let loopback = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));

    if url.username() != "" || url.password().is_some() || url.fragment().is_some() {
        return Err(krabb_core::Error::Denied(
            "A2A URLs cannot contain credentials or fragments.".into(),
        ));
    }

    if url.scheme() != "https" && !(url.scheme() == "http" && loopback) {
        return Err(krabb_core::Error::Denied(
            "A2A endpoints must use HTTPS outside loopback.".into(),
        ));
    }

    Ok(url)
}

async fn rpc(
    client: &reqwest::Client,
    endpoint: &Url,
    method: &str,
    params: Value,
    token: Option<&str>,
) -> krabb_core::Result<Value> {
    let mut request = client
        .post(endpoint.clone())
        .header("A2A-Version", "1.0")
        .json(&json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}));

    if let Some(token) = token.filter(|value| !value.trim().is_empty()) {
        request = request.bearer_auth(token);
    }

    let response = request
        .send()
        .await
        .map_err(|error| krabb_core::Error::Denied(format!("A2A request failed: {error}.")))?;

    if response.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err(krabb_core::Error::Denied(UNAUTHORIZED.into()));
    }

    let value = read_json(response, "A2A response").await?;

    if let Some(error) = value.get("error") {
        let message = error["message"].as_str().unwrap_or("remote request failed");

        // Remote messages often end in their own punctuation, which an added period would double.
        let message = message.trim_end();
        let end = if message.ends_with(['.', '!', '?']) { "" } else { "." };

        let message = format!("A2A {method} failed: {message}{end}");

        if error["code"].as_i64().is_some_and(|code| REJECTIONS.contains(&code)) {
            return Err(Failure::new(Kind::Denied).error(message));
        }

        return Err(krabb_core::Error::Denied(message));
    }

    value
        .get("result")
        .cloned()
        .ok_or_else(|| krabb_core::Error::Protocol("A2A JSON-RPC response had no result.".into()))
}

async fn stream_message(
    client: &reqwest::Client,
    endpoint: &Url,
    params: Value,
    token: Option<&str>,
    emitter: &mut Emitter,
) -> krabb_core::Result<Value> {
    let mut request = client
        .post(endpoint.clone())
        .header("A2A-Version", "1.0")
        .header("Accept", "text/event-stream")
        .json(&json!({"jsonrpc":"2.0","id":1,"method":"SendStreamingMessage","params":params}));

    if let Some(token) = token.filter(|value| !value.trim().is_empty()) {
        request = request.bearer_auth(token);
    }

    let response = request
        .send()
        .await
        .map_err(|error| krabb_core::Error::Denied(format!("A2A stream failed: {error}.")))?;

    if response.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err(krabb_core::Error::Denied(UNAUTHORIZED.into()));
    }

    if !response.status().is_success() {
        return Err(krabb_core::Error::Denied(format!(
            "A2A streaming request was rejected with {}.",
            response.status()
        )));
    }

    let mut stream = response.bytes_stream();
    let mut buffer = Vec::new();
    let mut bytes = 0_usize;
    let mut result = Value::Null;
    let mut pending = String::new();
    let mut emitted = 0_usize;

    while let Some(chunk) = stream.next().await {
        let chunk = chunk
            .map_err(|error| krabb_core::Error::Denied(format!("A2A stream failed: {error}.")))?;

        bytes = bytes.saturating_add(chunk.len());

        if bytes > BODY_LIMIT {
            return Err(krabb_core::Error::Limit("A2A stream exceeded its response limit.".into()));
        }

        buffer.extend_from_slice(&chunk);

        while let Some((end, delimiter)) = event_boundary(&buffer) {
            let event = buffer.drain(..end + delimiter).collect::<Vec<_>>();

            let event = std::str::from_utf8(&event)
                .map_err(|_| krabb_core::Error::Protocol("A2A stream was not UTF-8.".into()))?;

            let data = event
                .lines()
                .filter_map(|line| line.strip_prefix("data:"))
                .map(str::trim)
                .collect::<Vec<_>>()
                .join("\n");

            if !data.is_empty() {
                let value: Value = serde_json::from_str(&data)?;

                if let Some(error) = value.get("error") {
                    return Err(krabb_core::Error::Denied(format!(
                        "A2A stream failed: {}.",
                        error["message"].as_str().unwrap_or("remote request failed")
                    )));
                }

                let event = value.get("result").unwrap_or(&value);

                accumulate_event(&mut result, event);
                emit_stream_event(event, emitter, &mut pending, &mut emitted).await?;
            }
        }
    }

    if result.is_null() {
        return Err(krabb_core::Error::Protocol("A2A stream returned no events.".into()));
    }

    if !pending.is_empty() {
        emitter.event(json!({"kind":"text","text":pending})).await?;
    }

    Ok(result)
}

fn accumulate_event(result: &mut Value, event: &Value) {
    let Some(update) = event.get("statusUpdate").or_else(|| event.get("artifactUpdate")) else {
        *result = event.get("task").or_else(|| event.get("message")).unwrap_or(event).clone();
        return;
    };

    if !result.is_object() {
        *result = json!({});
    }

    result["id"] = update["taskId"].clone();
    result["contextId"] = update["contextId"].clone();

    if event.get("statusUpdate").is_some() {
        result["status"] = update["status"].clone();
        return;
    }

    let artifact = &update["artifact"];

    if !result["artifacts"].is_array() {
        result["artifacts"] = json!([]);
    }

    let artifacts = result["artifacts"].as_array_mut().unwrap();

    if let Some(previous) = artifacts.iter_mut().find(|previous| {
        artifact["artifactId"].is_string() && previous["artifactId"] == artifact["artifactId"]
    }) {
        if update["append"] == true {
            if !previous["parts"].is_array() {
                previous["parts"] = json!([]);
            }

            previous["parts"]
                .as_array_mut()
                .unwrap()
                .extend(artifact["parts"].as_array().into_iter().flatten().cloned());
        } else {
            *previous = artifact.clone();
        }
    } else {
        artifacts.push(artifact.clone());
    }
}

async fn read_json(response: reqwest::Response, label: &str) -> krabb_core::Result<Value> {
    let status = response.status();
    let bytes = read_bytes(response, label).await?;

    if !status.is_success() {
        return Err(krabb_core::Error::Denied(format!("{label} was rejected with {status}.")));
    }

    serde_json::from_slice(&bytes)
        .map_err(|error| krabb_core::Error::Protocol(format!("{label} was invalid JSON: {error}.")))
}

/// A bounded JSON body read at any status, so an error response can still be inspected.
async fn read_body(response: reqwest::Response, label: &str) -> krabb_core::Result<Value> {
    let status = response.status();

    let bytes = read_bytes(response, label).await?;

    match serde_json::from_slice(&bytes) {
        Ok(value) => Ok(value),
        Err(_) if !status.is_success() => Ok(Value::Null),

        Err(error) => {
            Err(krabb_core::Error::Protocol(format!("{label} was invalid JSON: {error}.")))
        }
    }
}

async fn read_bytes(response: reqwest::Response, label: &str) -> krabb_core::Result<Vec<u8>> {
    let mut stream = response.bytes_stream();
    let mut bytes = Vec::new();

    while let Some(chunk) = stream.next().await {
        let chunk = chunk
            .map_err(|error| krabb_core::Error::Denied(format!("{label} read failed: {error}.")))?;

        if chunk.len() > BODY_LIMIT.saturating_sub(bytes.len()) {
            return Err(krabb_core::Error::Limit(format!("{label} exceeded its response limit.")));
        }

        bytes.extend_from_slice(&chunk);
    }

    Ok(bytes)
}

async fn emit_stream_event(
    event: &Value,
    emitter: &mut Emitter,
    pending: &mut String,
    emitted: &mut usize,
) -> krabb_core::Result<()> {
    let status = &event["statusUpdate"]["status"];

    let task = event.get("task").unwrap_or(event);

    if let Some(text) = task_text(task) {
        pending.push_str(&text);
    }

    if let Some(state) = status["state"].as_str() {
        pending.push_str(&format!("[A2A task: {state}]"));
    }

    if !pending.is_empty() && *emitted < 255 {
        emitter.event(json!({"kind":"text","text":std::mem::take(pending)})).await?;
        *emitted += 1;
    }

    Ok(())
}

fn task_text(value: &Value) -> Option<String> {
    let mut parts = Vec::new();

    value["parts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|part| part["text"].as_str().map(str::to_owned))
        .for_each(|text| parts.push(text));

    for artifact in value["artifacts"].as_array().into_iter().flatten() {
        if let Some(text) = artifact_text(artifact) {
            parts.push(text);
        }
    }

    value["status"]["message"]["parts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|part| part["text"].as_str().map(str::to_owned))
        .for_each(|text| parts.push(text));

    value["statusUpdate"]["status"]["message"]["parts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|part| part["text"].as_str().map(str::to_owned))
        .for_each(|text| parts.push(text));

    if let Some(text) = artifact_text(&value["artifactUpdate"]["artifact"]) {
        parts.push(text);
    }

    (!parts.is_empty()).then(|| parts.join("\n"))
}

fn artifact_text(value: &Value) -> Option<String> {
    value["parts"]
        .as_array()?
        .iter()
        .filter_map(|part| part["text"].as_str())
        .map(str::to_owned)
        .reduce(|mut output, text| {
            output.push_str(&text);

            output
        })
}

fn task_summary(value: &Value) -> Value {
    if let Some(update) = value.get("statusUpdate") {
        return json!({
            "taskId": update["taskId"],
            "contextId": update["contextId"],
            "status": update["status"]["state"],
            "text": task_text(value).unwrap_or_default()
        });
    }

    let task = value.get("task").or_else(|| value.get("message")).unwrap_or(value);

    if task["id"].is_null() && task["status"].is_null() {
        return json!({
            "taskId": null,
            "contextId": task["contextId"],
            "status": "message",
            "text": task_text(task).unwrap_or_default()
        });
    }

    json!({
        "taskId": task["id"],
        "contextId": task["contextId"],
        "status": task["status"]["state"],
        "text": task_text(task).unwrap_or_default()
    })
}

fn unique_id() -> String {
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());

    format!("krabb-{time}-{}", std::process::id())
}

fn event_boundary(buffer: &[u8]) -> Option<(usize, usize)> {
    let lf = buffer.windows(2).position(|window| window == b"\n\n");
    let crlf = buffer.windows(4).position(|window| window == b"\r\n\r\n");

    match (lf, crlf) {
        (Some(lf), Some(crlf)) if crlf <= lf => Some((crlf, 4)),
        (Some(lf), _) => Some((lf, 2)),
        (None, Some(crlf)) => Some((crlf, 4)),
        (None, None) => None,
    }
}

#[cfg(test)]
mod tests {
    mod credentials;
    mod operations;
    mod replies;
    mod serving;

    use super::{
        A2aConfig, A2aRequest, artifact_text, execute_with, rpc_endpoint, task_summary, task_text,
        validate_url,
    };

    use serde_json::{Value, json};

    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
    };

    fn client() -> reqwest::Client {
        reqwest::Client::builder()
            .no_proxy()
            .timeout(super::Duration::from_secs(2))
            .build()
            .unwrap()
    }

    async fn mock_server(
        responses: Vec<(String, String)>,
    ) -> (String, tokio::task::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();

        let address = listener.local_addr().unwrap();

        let handle = tokio::spawn(async move {
            let mut requests = Vec::new();

            for (content_type, body) in responses {
                let (mut stream, _) =
                    tokio::time::timeout(super::Duration::from_secs(5), listener.accept())
                        .await
                        .unwrap()
                        .unwrap();
                requests.push(
                    tokio::time::timeout(
                        super::Duration::from_secs(5),
                        read_http_request(&mut stream),
                    )
                    .await
                    .unwrap(),
                );
                let body = body.replace("MOCK_ENDPOINT", &format!("http://{address}"));

                // A leading status code, as in "401 application/json", sets the response status.
                let (status, content_type) = match content_type.split_once(' ') {
                    Some((code, rest)) if code.parse::<u16>().is_ok() => (code.to_owned(), rest),
                    _ => ("200".to_owned(), content_type.as_str()),
                };

                let response = format!(
                    "HTTP/1.1 {status} Fixture\r\nContent-Type: {content_type}\r\nContent-Length: \
                        {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).await.unwrap();
            }

            requests
        });

        (format!("http://{address}"), handle)
    }

    async fn read_http_request(stream: &mut TcpStream) -> String {
        let mut bytes = Vec::new();
        let mut buffer = [0_u8; 2048];
        let header_end;

        loop {
            let count = stream.read(&mut buffer).await.unwrap();

            assert_ne!(count, 0);

            bytes.extend_from_slice(&buffer[..count]);

            if let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
                header_end = end + 4;
                break;
            }
        }

        let header = String::from_utf8_lossy(&bytes[..header_end]);

        let content_length = header
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().unwrap())
            })
            .unwrap_or_default();

        let remaining = header_end + content_length - bytes.len();

        if remaining > 0 {
            let start = bytes.len();

            bytes.resize(start + remaining, 0);
            stream.read_exact(&mut bytes[start..]).await.unwrap();
        }

        String::from_utf8_lossy(&bytes).into_owned()
    }

    fn card(endpoint: &str, streaming: bool) -> String {
        json!({
            "name":"fixture",
            "capabilities":{"streaming":streaming},
            "supportedInterfaces":[{"protocolBinding":"JSONRPC","url":format!("{endpoint}/rpc")}]
        })
        .to_string()
    }

    fn task() -> String {
        json!({
            "jsonrpc":"2.0",
            "id":1,
            "result":{
                "id":"task-1",
                "contextId":"context-1",
                "status":{"state":"TASK_STATE_COMPLETED","message":{"parts":[{"text":"answer"}]}},
                "artifacts":[]
            }
        })
        .to_string()
    }

    fn action_args(action: &str, stream: bool) -> Vec<Value> {
        if action == "send" {
            vec![
                json!("send"),
                json!(if stream { "--stream" } else { "--no-stream" }),
                json!("private fixture prompt"),
            ]
        } else {
            vec![json!(action), json!("--task"), json!("private-task")]
        }
    }

    #[tokio::test]
    async fn rejects_untrusted_rpc_origins_before_sending_credentials_or_content() {
        for (action, stream) in
            [("send", false), ("send", true), ("status", false), ("cancel", false)]
        {
            for token in [None, Some("dummy-fixture-token".to_owned())] {
                let recipient = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let rpc = format!("http://{}", recipient.local_addr().unwrap());
                let (discovery, server) =
                    mock_server(vec![("application/json".into(), card(&rpc, stream))]).await;
                let config = A2aConfig { card: Some(discovery), token, ..Default::default() };
                let client = client();
                let (output, _events) = tokio::sync::mpsc::channel(8);
                let mut emitter = krabb_core::plugin::Emitter::new(output);
                let request = A2aRequest::parse(&action_args(action, stream)).unwrap();
                let error =
                    execute_with(&client, request, &mut emitter, &config).await.unwrap_err();

                assert!(error.to_string().contains("RPC origin is not trusted"));
                assert!(
                    tokio::time::timeout(super::Duration::from_millis(20), recipient.accept())
                        .await
                        .is_err()
                );
                let requests = server.await.unwrap();

                assert_eq!(requests.len(), 1);
                assert!(!requests[0].to_ascii_lowercase().contains("authorization:"));
                assert!(!requests[0].contains("private fixture prompt"));
            }
        }
    }

    #[tokio::test]
    async fn unrelated_card_overrides_cannot_reuse_configured_credentials_or_rpc_mapping() {
        for (action, stream) in
            [("send", false), ("send", true), ("status", false), ("cancel", false)]
        {
            let (discovery, server) =
                mock_server(vec![("application/json".into(), card("MOCK_ENDPOINT", stream))]).await;
            let config = A2aConfig {
                card: Some("https://configured.example/agent-card.json".into()),
                rpc_origin: Some(discovery.clone()),
                token: Some("dummy-fixture-token".into()),
                ..Default::default()
            };

            let mut args = action_args(action, stream);
            args.extend([json!("--card"), json!(discovery)]);
            let request = A2aRequest::parse(&args).unwrap();
            let client = client();
            let (output, _events) = tokio::sync::mpsc::channel(8);
            let mut emitter = krabb_core::plugin::Emitter::new(output);
            let error = execute_with(&client, request, &mut emitter, &config).await.unwrap_err();

            assert!(error.to_string().contains("unrelated --card override"));
            let requests = server.await.unwrap();

            assert_eq!(requests.len(), 1);
            assert!(!requests[0].to_ascii_lowercase().contains("authorization:"));
        }
    }

    #[tokio::test]
    async fn explicit_rpc_mapping_preserves_authenticated_operations() {
        for (action, stream, method) in [
            ("send", false, "SendMessage"),
            ("send", true, "SendStreamingMessage"),
            ("status", false, "GetTask"),
            ("cancel", false, "CancelTask"),
        ] {
            let reply = if stream {
                ("text/event-stream".into(), format!("data: {}\n\n", task()))
            } else {
                ("application/json".into(), task())
            };

            let (rpc, recipient) = mock_server(vec![reply]).await;
            let (discovery, server) =
                mock_server(vec![("application/json".into(), card(&rpc, stream))]).await;
            let config = A2aConfig {
                card: Some(discovery),
                rpc_origin: Some(rpc),
                token: Some("dummy-fixture-token".into()),
                ..Default::default()
            };

            let client = client();
            let (output, _events) = tokio::sync::mpsc::channel(8);
            let mut emitter = krabb_core::plugin::Emitter::new(output);
            let request = A2aRequest::parse(&action_args(action, stream)).unwrap();
            let result = execute_with(&client, request, &mut emitter, &config).await.unwrap();

            assert_eq!(result["text"], "answer");
            assert!(!server.await.unwrap()[0].to_ascii_lowercase().contains("authorization:"));
            let requests = recipient.await.unwrap();

            assert_eq!(requests.len(), 1);
            assert!(
                requests[0]
                    .to_ascii_lowercase()
                    .contains("authorization: bearer dummy-fixture-token")
            );

            assert!(requests[0].contains(method));
        }
    }

    #[test]
    fn plain_http_is_accepted_only_on_this_machine() {
        for local in ["http://localhost:9000/a", "http://127.0.0.1:9000/a", "http://[::1]:9000/a"] {
            assert!(validate_url(local).is_ok(), "{local}");
        }

        for remote in
            ["http://agent.example/a", "http://[2001:db8::1]:9000/a", "http://[::ffff:127.0.0.1]/a"]
        {
            assert!(validate_url(remote).is_err(), "{remote}");
        }
    }

    #[test]
    fn configuration_errors_name_the_plugin_variables() {
        let config = A2aConfig { prefix: "KRABB_RUNNER", ..Default::default() };

        let card = validate_url("https://agent.example/card").unwrap();
        let endpoint = validate_url("https://elsewhere.example/rpc").unwrap();

        let error = super::authorize_endpoint(&card, &endpoint, &config).unwrap_err().to_string();

        assert!(error.contains("KRABB_RUNNER_RPC_ORIGIN"), "{error}");
        assert_eq!(A2aConfig::default().prefix, "KRABB_A2A");
    }

    #[test]
    fn credentials_are_bound_to_normalized_scheme_host_and_port() {
        let config = A2aConfig {
            card: Some("https://agent.example/agent-card.json".into()),
            token: Some("dummy-fixture-token".into()),
            ..Default::default()
        };

        let card = validate_url(config.card.as_deref().unwrap()).unwrap();

        assert!(
            super::authorize_endpoint(
                &card,
                &validate_url("https://AGENT.example:443/rpc").unwrap(),
                &config
            )
            .is_ok()
        );

        assert!(
            super::authorize_endpoint(
                &card,
                &validate_url("https://agent.example:444/rpc").unwrap(),
                &config
            )
            .is_err()
        );

        assert!(
            super::authorize_endpoint(
                &card,
                &validate_url("https://other.example/rpc").unwrap(),
                &config
            )
            .is_err()
        );

        assert!(validate_url("ftp://localhost/file").is_err());
        assert!(validate_url("https://agent.example/rpc#fragment").is_err());
    }

    #[test]
    fn rejects_discovery_origin_token_rebinding_and_invalid_configuration() {
        let card = validate_url("https://discovery.example/agent-card.json").unwrap();
        let rpc = validate_url("https://rpc.example/rpc").unwrap();

        let mut config = A2aConfig {
            card: Some(card.to_string()),
            rpc_origin: Some(rpc.to_string()),
            token: Some("dummy-fixture-token".into()),
            ..Default::default()
        };

        assert!(super::authorize_endpoint(&card, &rpc, &config).is_ok());
        assert!(super::authorize_endpoint(&rpc, &rpc, &config).is_err());
        assert!(super::authorize_endpoint(&rpc, &card, &config).is_err());

        config.card = None;

        assert!(super::authorize_endpoint(&card, &card, &config).is_err());

        config.token = Some(" ".into());

        assert!(super::authorize_endpoint(&card, &card, &config).is_ok());
        assert!(super::authorize_endpoint(&card, &rpc, &config).is_err());

        config.card = Some("invalid".into());

        assert!(super::authorize_endpoint(&card, &card, &config).is_err());

        config.card = Some(card.to_string());
        config.rpc_origin = Some("invalid".into());

        assert!(super::authorize_endpoint(&card, &rpc, &config).is_err());
    }

    #[test]
    fn parses_send_status_cancel_and_discovery_actions() {
        let send = A2aRequest::parse(&[
            json!("send"),
            json!("--return-immediately"),
            json!("check"),
            json!("this"),
        ])
        .unwrap();

        assert_eq!(send.action, "send");
        assert_eq!(send.prompt, "check this");
        assert!(send.return_immediately);

        let status =
            A2aRequest::parse(&[json!("status"), json!("--task"), json!("task-1")]).unwrap();

        assert_eq!(status.task.as_deref(), Some("task-1"));
        assert!(A2aRequest::parse(&[json!("send")]).is_err());
        assert!(A2aRequest::parse(&[json!("cancel")]).is_err());
    }

    #[test]
    fn validates_supported_agent_url_and_json_rpc_binding() {
        assert!(validate_url("https://agent.example/a2a").is_ok());
        assert!(validate_url("http://127.0.0.1:9000/a2a").is_ok());
        assert!(validate_url("http://agent.example/a2a").is_err());
        assert!(validate_url("https://user:pass@agent.example/a2a").is_err());

        let card = json!({"supportedInterfaces":[
            {"protocolBinding":"HTTP+JSON","url":"https://agent.example/rest"},
            {"protocolBinding":"JSONRPC","url":"https://agent.example/rpc"}
        ]});

        assert_eq!(rpc_endpoint(&card).unwrap().as_str(), "https://agent.example/rpc");
    }

    #[test]
    fn extracts_task_text_and_status_without_assuming_optional_fields() {
        let task = json!({
            "id":"task-1",
            "contextId":"context-1",
            "status":{"state":"TASK_STATE_COMPLETED","message":{"parts":[{"text":"done"}]}},
            "artifacts":[{"parts":[{"text":"result"}]}]
        });

        assert_eq!(task_text(&task).as_deref(), Some("result\ndone"));

        assert_eq!(
            artifact_text(&json!({"parts":[{"text":"a"},{"text":"b"}]})).as_deref(),
            Some("ab")
        );

        let summary = task_summary(&task);

        assert_eq!(summary["taskId"], "task-1");
        assert_eq!(summary["status"], "TASK_STATE_COMPLETED");

        let message = json!({"contextId":"context-2","parts":[{"text":"instant"}]});
        let summary = task_summary(&message);

        assert!(summary["taskId"].is_null());
        assert_eq!(summary["contextId"], "context-2");
        assert_eq!(summary["status"], "message");
        assert_eq!(summary["text"], "instant");

        let update = json!({
            "statusUpdate": {
                "taskId":"task-2",
                "contextId":"context-3",
                "status":{"state":"TASK_STATE_WORKING","message":{"parts":[{"text":"working"}]}}
            }
        });

        let summary = task_summary(&update);

        assert_eq!(summary["taskId"], "task-2");
        assert_eq!(summary["contextId"], "context-3");
        assert_eq!(summary["status"], "TASK_STATE_WORKING");
        assert_eq!(summary["text"], "working");
    }

    #[tokio::test]
    async fn discovers_and_sends_to_a_json_rpc_agent() {
        let task = task();

        let (endpoint, server) = mock_server(vec![
            ("application/json".into(), card("MOCK_ENDPOINT", false)),
            ("application/json".into(), card("MOCK_ENDPOINT", false)),
            ("application/json".into(), task),
        ])
        .await;

        let client = client();
        let (output, _events) = tokio::sync::mpsc::channel(8);
        let mut emitter = krabb_core::plugin::Emitter::new(output);

        let discovery =
            A2aRequest::parse(&[json!("discover"), json!("--card"), json!(endpoint)]).unwrap();

        let found =
            execute_with(&client, discovery, &mut emitter, &A2aConfig::default()).await.unwrap();

        assert_eq!(found["name"], "fixture");

        let send = A2aRequest::parse(&[
            json!("send"),
            json!("--card"),
            json!(endpoint),
            json!("--no-stream"),
            json!("--return-immediately"),
            json!("hello"),
        ])
        .unwrap();

        let result =
            execute_with(&client, send, &mut emitter, &A2aConfig::default()).await.unwrap();

        assert_eq!(result["taskId"], "task-1");
        assert_eq!(result["text"], "answer");

        let requests = server.await.unwrap();

        assert!(requests[0].starts_with("GET /.well-known/agent-card.json"));
        assert!(requests[2].contains("\"method\":\"SendMessage\""));
        assert!(requests[2].contains("\"returnImmediately\":true"));
        assert!(requests[2].to_ascii_lowercase().contains("a2a-version: 1.0"));
    }

    #[tokio::test]
    async fn coalesces_external_updates_without_losing_artifact_text() {
        let (output, mut events) = tokio::sync::mpsc::channel(256);
        let mut emitter = krabb_core::plugin::Emitter::new(output);
        let mut pending = String::new();
        let mut emitted = 0;

        for _ in 0..300 {
            super::emit_stream_event(
                &json!({"artifactUpdate":{"artifact":{"parts":[{"text":"piece"}]}}}),
                &mut emitter,
                &mut pending,
                &mut emitted,
            )
            .await
            .unwrap();
        }

        emitter.event(json!({"kind":"text","text":pending})).await.unwrap();

        let mut text = String::new();
        let mut count = 0;

        while let Ok(event) = events.try_recv() {
            text.push_str(event["params"]["event"]["text"].as_str().unwrap());
            count += 1;
        }

        assert_eq!(count, 256);
        assert_eq!(text, "piece".repeat(300));
    }

    #[tokio::test]
    async fn streams_agent_task_updates_as_normalized_text_events() {
        let event = format!("data: {}\n\n", task());

        let (endpoint, server) = mock_server(vec![
            ("application/json".into(), card("MOCK_ENDPOINT", true)),
            ("text/event-stream".into(), event),
        ])
        .await;

        let client = client();
        let (output, mut events) = tokio::sync::mpsc::channel(8);
        let mut emitter = krabb_core::plugin::Emitter::new(output);

        let request =
            A2aRequest::parse(&[json!("send"), json!("--card"), json!(endpoint), json!("hello")])
                .unwrap();

        let result =
            execute_with(&client, request, &mut emitter, &A2aConfig::default()).await.unwrap();

        assert_eq!(result["text"], "answer");
        assert_eq!(events.recv().await.unwrap()["params"]["event"]["text"], "answer");
        assert!(server.await.unwrap()[1].contains("SendStreamingMessage"));
    }

    #[tokio::test]
    async fn retains_streamed_artifacts_in_the_final_summary() {
        let updates = [
            json!({"artifactUpdate":{
                "taskId":"task-1", "contextId":"context-1",
                "artifact":{"artifactId":"answer", "parts":[{"text":"answer"}]}
            }}),
            json!({"statusUpdate":{
                "taskId":"task-1", "contextId":"context-1",
                "status":{"state":"TASK_STATE_COMPLETED"}
            }}),
        ];

        let body = updates
            .into_iter()
            .map(|result| format!("data: {}\n\n", json!({"jsonrpc":"2.0","id":1,"result":result})))
            .collect::<String>();

        let (endpoint, server) = mock_server(vec![
            ("application/json".into(), card("MOCK_ENDPOINT", true)),
            ("text/event-stream".into(), body),
        ])
        .await;

        let client = client();
        let (output, mut events) = tokio::sync::mpsc::channel(8);
        let mut emitter = krabb_core::plugin::Emitter::new(output);

        let request =
            A2aRequest::parse(&[json!("send"), json!("--card"), json!(endpoint), json!("hello")])
                .unwrap();

        let result =
            execute_with(&client, request, &mut emitter, &A2aConfig::default()).await.unwrap();

        assert_eq!(
            result,
            json!({
                "taskId":"task-1", "contextId":"context-1",
                "status":"TASK_STATE_COMPLETED", "text":"answer"
            })
        );

        assert_eq!(events.recv().await.unwrap()["params"]["event"]["text"], "answer");

        assert_eq!(
            events.recv().await.unwrap()["params"]["event"]["text"],
            "[A2A task: TASK_STATE_COMPLETED]"
        );

        assert!(events.try_recv().is_err());
        assert!(server.await.unwrap()[1].contains("SendStreamingMessage"));
    }

    #[test]
    fn a_task_without_an_answer_says_how_to_check_it() {
        let working = json!({"taskId": "task-1", "status": "TASK_STATE_WORKING", "text": ""});

        assert_eq!(
            super::unanswered(&working).unwrap(),
            "Task task-1 is working.\nCheck it with `krabb a2a status --task task-1`."
        );

        let answered = json!({"taskId": "task-1", "status": "TASK_STATE_WORKING", "text": "Hi"});
        let ended = json!({"taskId": "task-1", "status": "TASK_STATE_FAILED", "text": ""});
        let message = json!({"taskId": null, "status": "message", "text": ""});

        assert_eq!(super::unanswered(&answered), None);
        assert_eq!(super::unanswered(&ended), None);
        assert_eq!(super::unanswered(&message), None);

        let waiting = |text: &str| {
            super::unanswered(&json!({"taskId": "task-1", "status": "TASK_STATE_INPUT_REQUIRED",
                "text": text}))
            .unwrap()
        };

        let next = "Task task-1 is waiting for input.\n\
            Check it with `krabb a2a status --task task-1`.\n\
            If it asks you something, answer with `krabb a2a send --task task-1 ANSWER`.";

        assert_eq!(waiting(""), next);
        assert_eq!(waiting("Which date?"), format!("Which date?\n\n{next}"));

        let login = json!({"taskId": "task-1", "status": "TASK_STATE_AUTH_REQUIRED", "text": ""});

        assert_eq!(
            super::unanswered(&login).unwrap(),
            "Task task-1 is waiting for authorization.\n\
            Check it with `krabb a2a status --task task-1`."
        );
    }

    #[test]
    fn accumulates_task_status_and_artifact_replacements_and_appends() {
        let mut result = serde_json::Value::Null;

        super::accumulate_event(
            &mut result,
            &json!({"task":{
                "id":"task-1", "contextId":"context-1",
                "status":{"state":"TASK_STATE_WORKING"},
                "artifacts":[{"artifactId":"answer", "parts":[{"text":"draft"}]}]
            }}),
        );

        for (id, text, append) in [
            ("answer", " discarded", true),
            ("other", "second", true),
            ("answer", "final", false),
            ("answer", " answer", true),
        ] {
            super::accumulate_event(
                &mut result,
                &json!({"artifactUpdate":{
                    "taskId":"task-1", "contextId":"context-1", "append":append,
                    "artifact":{"artifactId":id, "parts":[{"text":text}]}
                }}),
            );
        }

        super::accumulate_event(
            &mut result,
            &json!({"statusUpdate":{
                "taskId":"task-1", "contextId":"context-1",
                "status":{"state":"TASK_STATE_COMPLETED"}
            }}),
        );

        assert_eq!(
            task_summary(&result),
            json!({
                "taskId":"task-1", "contextId":"context-1",
                "status":"TASK_STATE_COMPLETED", "text":"final answer\nsecond"
            })
        );

        super::accumulate_event(
            &mut result,
            &json!({"task":{
                "id":"task-1", "contextId":"context-1",
                "status":{"state":"TASK_STATE_COMPLETED"},
                "artifacts":[{"artifactId":"answer", "parts":[{"text":"snapshot"}]}]
            }}),
        );

        assert_eq!(task_summary(&result)["text"], "snapshot");

        super::accumulate_event(
            &mut result,
            &json!({"message":{
                "contextId":"context-2", "parts":[{"text":"instant"}]
            }}),
        );

        assert_eq!(task_summary(&result)["text"], "instant");
        assert_eq!(task_summary(&result)["status"], "message");
    }

    #[tokio::test]
    async fn reads_and_cancels_remote_tasks() {
        let task = task();

        let (endpoint, server) = mock_server(vec![
            ("application/json".into(), card("MOCK_ENDPOINT", false)),
            ("application/json".into(), task.clone()),
            ("application/json".into(), card("MOCK_ENDPOINT", false)),
            ("application/json".into(), task),
        ])
        .await;

        let client = client();
        let (output, _events) = tokio::sync::mpsc::channel(8);
        let mut emitter = krabb_core::plugin::Emitter::new(output);

        for action in ["status", "cancel"] {
            let request = A2aRequest::parse(&[
                json!(action),
                json!("--card"),
                json!(endpoint),
                json!("--task"),
                json!("task-1"),
            ])
            .unwrap();

            let result =
                execute_with(&client, request, &mut emitter, &A2aConfig::default()).await.unwrap();

            assert_eq!(result["taskId"], "task-1");
        }

        let requests = server.await.unwrap();

        assert!(requests[1].contains("GetTask"));
        assert!(requests[3].contains("CancelTask"));
    }
}
