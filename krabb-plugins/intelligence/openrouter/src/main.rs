#![forbid(unsafe_code)]

mod catalog;
mod context;
mod continuation;
mod model;
mod search;

mod history;
use history::messages;

use krabb_core::{
    plugin::{Emitter, serve_events_concurrent},
    types::{
        Capability, Content, Event, Hello, ModelReply, ModelRequest, Protocol, Request, Response,
        Role,
    },
};

use futures_util::{Stream, StreamExt};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use tokio::time::Duration;

const BODY_LIMIT: usize = krabb_core::jsonl::MAX / 2;
const TOOL_CALLS: usize = 16;
const TEXT_EVENTS: usize = 256;

#[tokio::main]
async fn main() -> std::process::ExitCode {
    krabb_log::run_plugin("openrouter", plugin_main()).await
}

async fn plugin_main() -> krabb_core::Result<()> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(krabb_core::limits::reply_time(Duration::from_secs(120)))
        .build()
        .map_err(|error| {
            krabb_core::Error::Denied(format!("OpenRouter client failed: {error}."))
        })?;

    serve_events_concurrent(
        Hello {
            formats: vec![],
            protocol: Protocol::CURRENT,
            id: "openrouter".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            capabilities: vec![Capability::Model, Capability::Vision, Capability::Context],
            commands: vec![krabb_http::models::command("openrouter", "OpenRouter")],
        },
        move |request, emitter| {
            let client = client.clone();
            async move { generate(&client, request, emitter).await }
        },
    )
    .await
}

async fn generate(
    client: &reqwest::Client,
    request: Request,
    mut emitter: Emitter,
) -> krabb_core::Result<Option<Response>> {
    let (id, method, params) = match request {
        Request::Call { id, method, params, .. } => (id, method, params),
        Request::Note { .. } => return Ok(None),
    };

    if method == "command" {
        krabb_http::models::asked(&params, "openrouter", "OpenRouter")?;

        let listed = catalog::list(client, &credential()?, &base_url()?).await?;

        return Ok(Some(Response::ok(id, listed)));
    }

    if method == "check" {
        let request = client.get(format!("{}/key", base_url()?)).bearer_auth(credential()?);

        krabb_http::accepted(request, "OpenRouter").await?;

        return Ok(Some(Response::ok(id, json!({}))));
    }

    if method == "model.info" {
        let model = model::resolve(
            params["model"].as_str().unwrap_or("default"),
            std::env::var("KRABB_OPENROUTER_MODEL").ok().as_deref(),
        );

        let profile = context::profile(client, &model, &credential()?, &base_url()?).await?;

        return Ok(Some(Response::ok(id, serde_json::to_value(profile)?)));
    }

    if method != "generate" {
        return Ok(None);
    }

    let input: ModelRequest = serde_json::from_value(params)?;
    let key = credential()?;

    let model =
        model::resolve(&input.model, std::env::var("KRABB_OPENROUTER_MODEL").ok().as_deref());

    let base = base_url()?;
    let request = ModelRequest { model, ..input };

    if request.stream {
        stream(client, id, request, &key, &base, &mut emitter).await
    } else {
        complete(client, id, request, &key, &base).await
    }
}

fn base_url() -> krabb_core::Result<String> {
    let value = std::env::var("KRABB_OPENROUTER_BASE_URL")
        .unwrap_or_else(|_| "https://openrouter.ai/api/v1".into());

    validate_base_url(&value)
}

fn validate_base_url(value: &str) -> krabb_core::Result<String> {
    let url = reqwest::Url::parse(value)
        .map_err(|_| krabb_core::Error::Denied("OpenRouter base URL is invalid.".into()))?;

    let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));

    if !(url.scheme() == "https" || url.scheme() == "http" && local)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(krabb_core::Error::Denied(
            "OpenRouter base URL must use HTTPS outside loopback.".into(),
        ));
    }

    Ok(value.trim_end_matches('/').into())
}

fn request_body(input: &ModelRequest, stream: bool) -> krabb_core::Result<serde_json::Value> {
    let mut body = json!({
        "model": model::resolve(&input.model, None),
        "messages": messages(input)?,
        "stream": stream,
        "tools": tools(input),
    });

    model::configure(&mut body);

    if let Some(generation) = input.generation {
        body["max_tokens"] = generation.output.into();

        if generation.summary {
            body["tools"] = json!([]);
        }
    }

    Ok(body)
}

async fn complete(
    client: &reqwest::Client,
    id: u64,
    input: ModelRequest,
    key: &str,
    base: &str,
) -> krabb_core::Result<Option<Response>> {
    let mut body = request_body(&input, false)?;

    search::configure(client, &input, &mut body, key, base).await?;

    let response = client
        .post(format!("{base}/chat/completions"))
        .headers(headers()?)
        .bearer_auth(key)
        .json(&body)
        .send()
        .await
        .map_err(|error| krabb_http::transport(&error, "OpenRouter"))?;

    if !response.status().is_success() {
        return Err(krabb_http::rejected(response, "OpenRouter").await);
    }

    let body = collect(response.bytes_stream()).await?;

    response_model(id, serde_json::from_slice(&body)?, &model::resolve(&input.model, None))
}

async fn stream(
    client: &reqwest::Client,
    id: u64,
    input: ModelRequest,
    key: &str,
    base: &str,
    emitter: &mut Emitter,
) -> krabb_core::Result<Option<Response>> {
    let mut body = request_body(&input, true)?;

    search::configure(client, &input, &mut body, key, base).await?;

    let response = client
        .post(format!("{base}/chat/completions"))
        .headers(headers()?)
        .bearer_auth(key)
        .json(&body)
        .send()
        .await
        .map_err(|error| krabb_http::transport(&error, "OpenRouter"))?;

    if !response.status().is_success() {
        return Err(krabb_http::rejected(response, "OpenRouter").await);
    }

    stream_model(id, response.bytes_stream(), emitter, &model::resolve(&input.model, None)).await
}

fn headers() -> krabb_core::Result<reqwest::header::HeaderMap> {
    headers_with(
        std::env::var("KRABB_OPENROUTER_REFERER").ok().as_deref(),
        std::env::var("KRABB_OPENROUTER_TITLE").ok().as_deref(),
    )
}

fn headers_with(
    referer: Option<&str>,
    title: Option<&str>,
) -> krabb_core::Result<reqwest::header::HeaderMap> {
    let mut headers = reqwest::header::HeaderMap::new();

    if let Some(value) = referer.filter(|value| !value.is_empty()) {
        headers.insert(
            "HTTP-Referer",
            value
                .parse()
                .map_err(|_| krabb_core::Error::Denied("OpenRouter referer is invalid.".into()))?,
        );
    }

    if let Some(value) = title.filter(|value| !value.is_empty()) {
        headers.insert(
            "X-Title",
            value
                .parse()
                .map_err(|_| krabb_core::Error::Denied("OpenRouter title is invalid.".into()))?,
        );
    }

    Ok(headers)
}

async fn collect<S, C, E>(mut stream: S) -> krabb_core::Result<Vec<u8>>
where
    S: Stream<Item = Result<C, E>> + Unpin,
    C: AsRef<[u8]>,
    E: std::fmt::Display,
{
    let mut bytes = Vec::new();

    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| {
            krabb_core::failure::Failure::new(krabb_core::failure::Kind::Transient)
                .error(format!("OpenRouter response failed: {error}."))
        })?;

        if chunk.as_ref().len() > BODY_LIMIT.saturating_sub(bytes.len()) {
            return Err(krabb_core::Error::Denied(
                "OpenRouter response exceeded the frame budget.".into(),
            ));
        }

        bytes.extend_from_slice(chunk.as_ref());
    }

    Ok(bytes)
}

fn image(uri: &str) -> krabb_core::Result<&str> {
    if uri.starts_with("https://") || uri.starts_with("data:image/") {
        Ok(uri)
    } else {
        Err(krabb_core::Error::Denied("OpenRouter received an unsupported image reference.".into()))
    }
}

fn tools(input: &ModelRequest) -> Vec<Value> {
    input
        .tools
        .iter()
        .map(|tool| {
            json!({
                "type": "function",
                "function": {
                    "name": tool.name,
                    "description": tool.description,
                    "parameters": tool.schema,
                },
            })
        })
        .collect()
}

async fn stream_model<S, C, E>(
    id: u64,
    mut stream: S,
    emitter: &mut Emitter,
    model: &str,
) -> krabb_core::Result<Option<Response>>
where
    S: Stream<Item = Result<C, E>> + Unpin,
    C: AsRef<[u8]>,
    E: std::fmt::Display,
{
    let mut buffer = Vec::new();

    let mut text = String::new();
    let mut pending = String::new();
    let mut calls = BTreeMap::<usize, (String, String, String)>::new();
    let mut bytes: usize = 0;
    let mut emitted = 0;
    let mut complete = false;
    let mut reasoning = continuation::Reasoning::default();

    'stream: while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| {
            krabb_core::failure::Failure::new(krabb_core::failure::Kind::interrupted(emitted))
                .error(format!("OpenRouter stream failed: {error}."))
        })?;

        bytes = bytes.saturating_add(chunk.as_ref().len());

        if bytes > BODY_LIMIT {
            return Err(krabb_core::Error::Denied(
                "OpenRouter stream exceeded the frame budget.".into(),
            ));
        }

        buffer.extend_from_slice(chunk.as_ref());

        while let Some(end) = buffer.iter().position(|byte| *byte == b'\n') {
            let line = buffer.drain(..=end).collect::<Vec<_>>();

            if stream_reasoning(&line, &mut text, &mut pending, &mut calls, &mut reasoning)
                .map_err(|error| interrupted(error, emitted))?
            {
                complete = true;
                buffer.clear();
                break 'stream;
            }

            if pending.len() >= 128 {
                emit(&mut pending, &mut emitted, emitter).await?;
            }
        }
    }

    if !buffer.is_empty() {
        complete = stream_reasoning(&buffer, &mut text, &mut pending, &mut calls, &mut reasoning)
            .map_err(|error| interrupted(error, emitted))?;
    }

    if !complete {
        return Err(krabb_core::failure::Failure::new(krabb_core::failure::Kind::interrupted(
            emitted,
        ))
        .error("OpenRouter stream ended before its completion marker."));
    }

    emit(&mut pending, &mut emitted, emitter).await?;
    let mut events = calls
        .into_values()
        .map(|(name, args, call_id)| {
            let args = if args.is_empty() { json!({}) } else { serde_json::from_str(&args)? };

            if name.is_empty() || !args.is_object() {
                return Err(krabb_core::Error::Denied(
                    "OpenRouter returned an invalid tool call.".into(),
                ));
            }

            Ok(Event::Tool {
                name,
                args,
                id: (!call_id.is_empty()).then_some(call_id),
                thought_signature: None,
            })
        })
        .collect::<krabb_core::Result<Vec<_>>>()?;

    if text.is_empty() && events.is_empty() {
        return Err(krabb_core::Error::Denied(
            "OpenRouter stream contained no text or tools.".into(),
        ));
    }

    reasoning.attach(model, &mut events)?;

    response(
        id,
        serde_json::to_value(ModelReply {
            timing: None,
            text,
            stop: "stream".into(),
            input: None,
            output: None,
            context_usage: None,
            events,
        })?,
    )
}

/// Whether a stream error event reports a busy upstream rather than a refused request.
fn overloaded(error: &Value) -> bool {
    let busy = |kind: &Value| match kind {
        Value::String(kind) => {
            kind.contains("overloaded") || kind == "server_error" || kind == "service_unavailable"
        }

        kind => matches!(kind.as_u64(), Some(502 | 503 | 529)),
    };

    busy(&error["type"]) || busy(&error["code"])
}

/// A transient failure after text reached the person is uncertain, since a replay repeats it.
fn interrupted(error: krabb_core::Error, emitted: usize) -> krabb_core::Error {
    match error {
        krabb_core::Error::Failed { message, failure }
            if failure.kind == krabb_core::failure::Kind::Transient =>
        {
            krabb_core::failure::Failure::new(krabb_core::failure::Kind::interrupted(emitted))
                .error(message)
        }

        error => error,
    }
}

fn stream_reasoning(
    line: &[u8],
    text: &mut String,
    pending: &mut String,
    calls: &mut BTreeMap<usize, (String, String, String)>,
    reasoning: &mut continuation::Reasoning,
) -> krabb_core::Result<bool> {
    let line = std::str::from_utf8(line)
        .map_err(|_| krabb_core::Error::Denied("OpenRouter stream was not UTF-8.".into()))?;

    let Some(data) = line.trim().strip_prefix("data:") else { return Ok(false) };

    let data = data.trim();

    if data == "[DONE]" {
        return Ok(true);
    }

    let value: Value = serde_json::from_str(data)?;

    if overloaded(&value["error"]) {
        return Err(krabb_core::failure::Failure::new(krabb_core::failure::Kind::Transient)
            .error("OpenRouter is overloaded."));
    }

    if value.get("error").is_some() {
        return Err(krabb_core::Error::Denied("OpenRouter stream returned an error event.".into()));
    }

    let delta = &value["choices"][0]["delta"];

    reasoning.collect(delta)?;

    if let Some(value) = delta["content"].as_str() {
        text.push_str(value);
        pending.push_str(value);
    }

    for link in search::citations(delta) {
        if !text.contains(&link) {
            let citation = format!(" {link}");
            text.push_str(&citation);
            pending.push_str(&citation);
        }
    }

    if let Some(values) = delta["tool_calls"].as_array() {
        for value in values {
            let index = value["index"]
                .as_u64()
                .and_then(|value| usize::try_from(value).ok())
                .filter(|value| *value < TOOL_CALLS)
                .ok_or_else(|| {
                    krabb_core::Error::Denied(
                        "OpenRouter stream exceeded the tool-call limit.".into(),
                    )
                })?;

            let entry =
                calls.entry(index).or_insert_with(|| (String::new(), String::new(), String::new()));

            if let Some(id) = value["id"].as_str() {
                entry.2.push_str(id);
            }

            if let Some(value) = value["function"]["name"].as_str() {
                entry.0.push_str(value);
            }

            if let Some(value) = value["function"]["arguments"].as_str() {
                entry.1.push_str(value);
            }
        }
    }

    Ok(false)
}

async fn emit(
    pending: &mut String,
    emitted: &mut usize,
    emitter: &mut Emitter,
) -> krabb_core::Result<()> {
    if !pending.is_empty() && *emitted < TEXT_EVENTS {
        emitter.event(json!({"kind":"text","text":std::mem::take(pending)})).await?;
        *emitted += 1;
    }

    pending.clear();
    Ok(())
}

fn response_model(id: u64, body: Value, model: &str) -> krabb_core::Result<Option<Response>> {
    let choice = body["choices"].as_array().and_then(|values| values.first()).ok_or_else(|| {
        krabb_core::Error::Denied("OpenRouter response contained no choices.".into())
    })?;

    let mut text = choice["message"]["content"].as_str().unwrap_or_default().to_owned();

    for link in search::citations(&choice["message"]) {
        text.push(' ');
        text.push_str(&link);
    }

    let mut events = Vec::new();

    for value in choice["message"]["tool_calls"].as_array().into_iter().flatten() {
        let name = value["function"]["name"].as_str().filter(|name| !name.is_empty()).ok_or_else(
            || krabb_core::Error::Denied("OpenRouter returned a tool call without a name.".into()),
        )?;
        let args = match value["function"]["arguments"].as_str() {
            Some(args) => serde_json::from_str(args)?,
            None => value["function"]["arguments"].clone(),
        };

        if !args.is_object() || events.len() >= TOOL_CALLS {
            return Err(krabb_core::Error::Denied(
                "OpenRouter returned invalid or too many tool calls.".into(),
            ));
        }

        events.push(Event::Tool {
            name: name.into(),
            args,
            id: value["id"].as_str().map(str::to_owned),
            thought_signature: None,
        });
    }

    if text.is_empty() && events.is_empty() {
        return Err(krabb_core::Error::Denied(
            "OpenRouter response contained no text or tools.".into(),
        ));
    }

    let mut reasoning = continuation::Reasoning::default();

    reasoning.collect(&choice["message"])?;
    reasoning.attach(model, &mut events)?;

    response(
        id,
        serde_json::to_value(ModelReply {
            timing: None,
            text,
            stop: choice["finish_reason"].as_str().unwrap_or("stop").into(),
            input: body["usage"]["prompt_tokens"].as_u64(),
            output: body["usage"]["completion_tokens"].as_u64(),
            context_usage: None,
            events,
        })?,
    )
}

#[cfg(test)]
async fn stream_body<S, C, E>(
    id: u64,
    stream: S,
    emitter: &mut Emitter,
) -> krabb_core::Result<Option<Response>>
where
    S: Stream<Item = Result<C, E>> + Unpin,
    C: AsRef<[u8]>,
    E: std::fmt::Display,
{
    stream_model(id, stream, emitter, "fixture").await
}

#[cfg(test)]
fn stream_line(
    line: &[u8],
    text: &mut String,
    pending: &mut String,
    calls: &mut BTreeMap<usize, (String, String, String)>,
) -> krabb_core::Result<bool> {
    stream_reasoning(line, text, pending, calls, &mut continuation::Reasoning::default())
}

#[cfg(test)]
fn response_body(id: u64, body: Value) -> krabb_core::Result<Option<Response>> {
    response_model(id, body, "fixture")
}

fn response(id: u64, result: Value) -> krabb_core::Result<Option<Response>> {
    let response = Response::ok(id, result);

    if serde_json::to_vec(&response)?.len().saturating_add(1) > krabb_core::jsonl::MAX {
        return Err(krabb_core::Error::Denied(
            "OpenRouter response exceeds the protocol frame limit.".into(),
        ));
    }

    Ok(Some(response))
}

fn credential() -> krabb_core::Result<String> {
    if let Ok(value) = std::env::var("KRABB_OPENROUTER_KEY")
        && !value.trim().is_empty()
    {
        return Ok(value);
    }

    Err(krabb_core::Error::Denied("KRABB_OPENROUTER_KEY is not configured.".into()))
}

#[cfg(test)]
mod tests {
    mod streaming;

    use super::{
        BODY_LIMIT, TOOL_CALLS, base_url, collect, credential, generate, headers, headers_with,
        image, messages, response, response_body, stream_body, stream_line, tools,
        validate_base_url,
    };

    use futures_util::stream;
    use krabb_core::types::{Content, Message, ModelRequest, Request, Role, ToolSpec};
    use serde_json::{Value, json};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn loopback_listener() -> Option<tokio::net::TcpListener> {
        match tokio::net::TcpListener::bind("127.0.0.1:0").await {
            Ok(listener) => Some(listener),
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => None,
            Err(error) => panic!("Could not bind the OpenRouter test listener: {error}."),
        }
    }

    fn model() -> ModelRequest {
        ModelRequest {
            generation: None,
            model: "test/model".into(),
            workspace: None,
            messages: vec![
                Message {
                    id: "system".into(),
                    session: "session".into(),
                    role: Role::System,
                    sender: None,
                    content: vec![Content::Text { text: "rules".into() }],
                },
                Message {
                    id: "user".into(),
                    session: "session".into(),
                    role: Role::User,
                    sender: None,
                    content: vec![
                        Content::Text { text: "hello".into() },
                        Content::Image { uri: "https://cdn.example/image.png".into(), alt: None },
                    ],
                },
            ],
            stream: false,
            tools: vec![ToolSpec {
                name: "read".into(),
                description: Some("Read a file.".into()),
                schema: json!({"type":"object"}),
            }],
        }
    }

    #[test]
    fn builds_messages_tools_and_images() {
        let input = model();

        let values = messages(&input).unwrap();

        assert_eq!(values[0], json!({"role":"system","content":"rules"}));
        assert_eq!(values[1]["content"][1]["type"], "image_url");
        assert_eq!(tools(&input).len(), 1);
        assert!(image("file:///outside").is_err());
        assert!(image("data:image/png;base64,abc").is_ok());
        let mut tool = input.clone();
        tool.messages.push(Message {
            id: "tool".into(),
            session: "session".into(),
            role: Role::Tool,
            sender: None,
            content: vec![Content::Text { text: "result".into() }],
        });

        assert_eq!(messages(&tool).unwrap().last().unwrap()["role"], "user");

        let mut catalog = input;
        catalog.tools = (0..TOOL_CALLS + 2)
            .map(|index| ToolSpec {
                name: format!("tool-{index}"),
                description: None,
                schema: json!({"type":"object"}),
            })
            .collect();

        let definitions = tools(&catalog);

        assert_eq!(definitions.len(), catalog.tools.len());

        for (definition, tool) in definitions.iter().zip(&catalog.tools) {
            assert_eq!(definition["function"]["name"], tool.name);
            assert_eq!(definition["function"]["parameters"], tool.schema);
        }
    }

    #[test]
    fn maps_assistant_and_mixed_content_for_the_provider() {
        let mut input = model();

        input.messages = vec![
            Message {
                id: "assistant".into(),
                session: "session".into(),
                role: Role::Assistant,
                sender: None,
                content: vec![Content::Text { text: "answer".into() }],
            },
            Message {
                id: "system-image".into(),
                session: "session".into(),
                role: Role::System,
                sender: None,
                content: vec![Content::Image {
                    uri: "file:///not-forwarded".into(),
                    alt: Some("diagram".into()),
                }],
            },
            Message {
                id: "attachments".into(),
                session: "session".into(),
                role: Role::User,
                sender: None,
                content: vec![
                    Content::File {
                        uri: "file:///notes.txt".into(),
                        name: "notes.txt".into(),
                        mime: Some("text/plain".into()),
                    },
                    Content::Audio { uri: "file:///voice.ogg".into(), mime: None },
                    Content::Image { uri: "https://cdn.example/attachment.png".into(), alt: None },
                ],
            },
        ];

        let values = messages(&input).unwrap();

        assert_eq!(values[0], json!({"role":"assistant","content":"answer"}));
        assert_eq!(values[1]["content"], "diagram");

        assert_eq!(
            values[2]["content"],
            json!([
                {"type":"text","text":"[File: notes.txt]"},
                {"type":"text","text":"[Audio attachment.]"},
                {"type":"image_url","image_url":{"url":"https://cdn.example/attachment.png"}}
            ])
        );

        input.messages[2].content[2] = Content::Image { uri: "file:///bad.png".into(), alt: None };

        assert!(messages(&input).is_err());

        input.messages[2].content[0] = Content::ToolCall {
            name: "read".into(),
            args: json!({"path":"README.md"}),
            id: None,
            thought_signature: None,
        };

        input.messages[2].content[2] =
            Content::Image { uri: "https://cdn.example/attachment.png".into(), alt: None };

        assert!(messages(&input).unwrap()[2]["content"].to_string().contains("[Tool call read]"));
    }

    #[test]
    fn bounds_and_validates_tool_definitions_and_image_references() {
        let mut input = model();
        input.tools[0].description = None;

        assert_eq!(tools(&input)[0]["function"]["description"], Value::Null);
        assert!(image("data:text/plain;base64,abc").is_err());
        assert!(image("https://cdn.example/image.png").is_ok());
    }

    #[tokio::test]
    async fn ignores_notes_and_unknown_calls_without_provider_access() {
        let (output, _) = tokio::sync::mpsc::channel(1);
        let emitter = krabb_core::plugin::Emitter::new(output);

        assert!(
            generate(
                &reqwest::Client::new(),
                Request::Note { jsonrpc: "2.0".into(), method: "note".into(), params: json!({}) },
                emitter,
            )
            .await
            .unwrap()
            .is_none()
        );

        let (output, _) = tokio::sync::mpsc::channel(1);
        let emitter = krabb_core::plugin::Emitter::new(output);

        assert!(
            generate(&reqwest::Client::new(), Request::call(1, "other", json!({})), emitter,)
                .await
                .unwrap()
                .is_none()
        );

        let (output, _) = tokio::sync::mpsc::channel(1);
        let emitter = krabb_core::plugin::Emitter::new(output);

        assert!(
            generate(&reqwest::Client::new(), Request::call(1, "generate", json!({})), emitter,)
                .await
                .is_err()
        );
    }

    #[test]
    fn validates_provider_configuration_and_protocol_size() {
        assert!(base_url().is_ok());
        assert_eq!(
            validate_base_url("http://localhost:8080/v1").unwrap(),
            "http://localhost:8080/v1"
        );

        assert_eq!(validate_base_url("https://api.example/v1/").unwrap(), "https://api.example/v1");
        assert!(validate_base_url("not a URL").is_err());
        assert!(validate_base_url("http://api.example/v1").is_err());
        assert!(credential().is_err());
        assert!(headers().is_ok());
        assert!(headers_with(Some("not a header\n"), None).is_err());
        assert!(headers_with(None, Some("not a header\n")).is_err());

        let headers = headers_with(Some("https://example.test"), Some("Krabb")).unwrap();

        assert_eq!(headers["HTTP-Referer"], "https://example.test");
        assert_eq!(headers["X-Title"], "Krabb");
        assert!(response(1, json!({"ok": true})).unwrap().is_some());
        assert!(response_body(1, json!({"choices": []})).is_err());
    }

    #[test]
    fn parses_complete_and_tool_replies() {
        let response = response_body(
            1,
            json!({"choices":[{"message":{"content":"done","tool_calls":[{"function":{"name":"read","arguments":"{\"path\":\"note\"}"}}]},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":2,"completion_tokens":3}}),
        ).unwrap().unwrap();

        assert_eq!(response.result.as_ref().unwrap()["text"], "done");
        assert_eq!(response.result.as_ref().unwrap()["events"][0]["name"], "read");
        assert!(response_body(1, json!({})).is_err());
        assert!(response_body(
            1,
            json!({"choices":[{"message":{"tool_calls":[{"function":{"name":"read","arguments":"not-json"}}]}}]}),
        ).is_err());

        assert!(response_body(1, json!({"choices":[{"message":{}}]})).is_err());

        let default_stop =
            response_body(2, json!({"choices":[{"message":{"content":"ok"}}]})).unwrap().unwrap();

        assert_eq!(default_stop.result.unwrap()["stop"], "stop");
    }

    #[tokio::test]
    async fn handles_sparse_and_malformed_stream_deltas() {
        let mut text = String::new();
        let mut pending = String::new();
        let mut calls = std::collections::BTreeMap::new();

        assert!(!stream_line(b"event: ping\n", &mut text, &mut pending, &mut calls).unwrap());
        assert!(!stream_line(b"data: {}\n", &mut text, &mut pending, &mut calls).unwrap());
        assert!(stream_line(
            br#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{"}}]}}]}"#,
            &mut text,
            &mut pending,
            &mut calls,
        )
        .is_ok());

        let (output, _) = tokio::sync::mpsc::channel(1);
        let mut emitter = krabb_core::plugin::Emitter::new(output);
        let incomplete = stream::iter(vec![Ok::<_, std::io::Error>(
            br#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{"}}]}}]}
data: [DONE]
"#.to_vec(),
        )]);

        assert!(stream_body(3, incomplete, &mut emitter).await.is_err());
    }

    #[tokio::test]
    async fn completes_streams_beyond_the_notification_budget() {
        for (fragment, count) in [("x".to_owned(), 600), ("x".repeat(128), 300)] {
            let line = format!("data: {}\n", json!({"choices":[{"delta":{"content":fragment}}]}));

            let chunks = stream::iter(
                (0..count)
                    .map(|_| Ok::<_, std::io::Error>(line.as_bytes().to_vec()))
                    .chain(std::iter::once(Ok(b"data: [DONE]\n".to_vec()))),
            );

            let (output, mut events) = tokio::sync::mpsc::channel(256);
            let mut emitter = krabb_core::plugin::Emitter::new(output);
            let response = stream_body(2, chunks, &mut emitter).await.unwrap().unwrap();
            let expected = fragment.repeat(count);

            assert_eq!(response.result.unwrap()["text"], expected);

            let mut notifications = 0;
            let mut streamed = String::new();

            while let Ok(event) = events.try_recv() {
                notifications += 1;
                streamed.push_str(event["params"]["event"]["text"].as_str().unwrap());
            }

            assert!(notifications > 0 && notifications <= 256);
            assert!(notifications < count);
            assert!(expected.starts_with(&streamed));

            if fragment.len() == 1 {
                assert_eq!(streamed, expected);
            } else {
                assert_eq!(notifications, 256);
                assert!(streamed.len() < expected.len());
            }
        }
    }

    #[tokio::test]
    async fn bounds_and_parses_streams() {
        let chunks = stream::iter(vec![
            Ok::<_, std::io::Error>(
                b"data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n".to_vec(),
            ),
            Ok(b"data: [DONE]\n".to_vec()),
        ]);

        let (output, mut events) = tokio::sync::mpsc::channel(4);
        let mut emitter = krabb_core::plugin::Emitter::new(output);
        let response = stream_body(2, chunks, &mut emitter).await.unwrap().unwrap();

        assert_eq!(response.result.unwrap()["text"], "ok");
        assert_eq!(events.recv().await.unwrap()["params"]["event"]["text"], "ok");

        let mut text = String::new();
        let mut pending = String::new();
        let mut calls = std::collections::BTreeMap::new();

        assert!(stream_line(b"data: [DONE]\n", &mut text, &mut pending, &mut calls).unwrap());
        assert!(stream_line(b"data: nope\n", &mut text, &mut pending, &mut calls).is_err());
        let chunks = stream::iter(vec![Ok::<_, std::io::Error>(vec![b'x'; BODY_LIMIT + 1])]);

        assert!(collect(chunks).await.is_err());
        let mut text = String::new();
        let mut pending = String::new();
        let mut calls = std::collections::BTreeMap::new();

        assert!(stream_line(
            br#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":"read","arguments":"{\"path\":\"note\"}"}}]}}]}"#,
            &mut text,
            &mut pending,
            &mut calls,
        )
        .is_ok());

        assert_eq!(calls[&0].0, "read");
        let tool_delta = br#"data: {"choices":[{"delta":{"content":"!","tool_calls":[{"index":0,"function":{"name":"File","arguments":"}"}}]}}]}"#;

        assert!(stream_line(tool_delta, &mut text, &mut pending, &mut calls).is_ok());
        assert_eq!(text, "!");
        assert_eq!(calls[&0].0, "readFile");
        assert!(stream_line(b"invalid", &mut text, &mut pending, &mut calls).is_ok());
        assert!(stream_line(&[0xff], &mut text, &mut pending, &mut calls).is_err());
        assert!(stream_line(b"data: {", &mut text, &mut pending, &mut calls).is_err());
        assert!(
            stream_line(
                br#"data: {"choices":[{"delta":{"tool_calls":[{"index":16}]}}]}"#,
                &mut text,
                &mut pending,
                &mut calls,
            )
            .is_err()
        );

        let (output, _) = tokio::sync::mpsc::channel(1);
        let mut emitter = krabb_core::plugin::Emitter::new(output);
        let chunks = stream::iter(vec![Ok::<_, std::io::Error>(b"data: nope\n".to_vec())]);

        assert!(stream_body(2, chunks, &mut emitter).await.is_err());

        let (output, _) = tokio::sync::mpsc::channel(4);
        let mut emitter = krabb_core::plugin::Emitter::new(output);
        let chunks = stream::iter(vec![Ok::<_, std::io::Error>(
            br#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":"read","arguments":"{\"path\":\"x\"}"}}]}}]}
data: [DONE]
"#.to_vec(),
        )]);
        let response = stream_body(3, chunks, &mut emitter).await.unwrap().unwrap();

        assert_eq!(response.result.unwrap()["events"][0]["name"], "read");

        let kind = |result: krabb_core::Result<Option<krabb_core::types::Response>>| match result {
            Err(krabb_core::Error::Failed { failure, .. }) => failure.kind,
            other => panic!("Unexpected stream outcome: {other:?}"),
        };

        let reset = || std::io::Error::from(std::io::ErrorKind::ConnectionReset);
        let (output, _keep) = tokio::sync::mpsc::channel(4);
        let mut emitter = krabb_core::plugin::Emitter::new(output);
        let chunks = stream::iter(vec![Err::<Vec<u8>, _>(reset())]);

        assert_eq!(
            kind(stream_body(4, chunks, &mut emitter).await),
            krabb_core::failure::Kind::Transient
        );

        let shown =
            format!("data: {}\n", json!({"choices":[{"delta":{"content":"x".repeat(128)}}]}));

        let (output, _keep) = tokio::sync::mpsc::channel(4);
        let mut emitter = krabb_core::plugin::Emitter::new(output);
        let chunks = stream::iter(vec![Ok(shown.into_bytes()), Err(reset())]);

        assert_eq!(
            kind(stream_body(5, chunks, &mut emitter).await),
            krabb_core::failure::Kind::Uncertain
        );
    }

    #[tokio::test]
    async fn completes_against_a_bounded_http_response() {
        let Some(listener) = loopback_listener().await else {
            return;
        };

        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 4096];
            let _ = stream.read(&mut request).await.unwrap();
            let body = br#"{"choices":[{"message":{"content":"done"},"finish_reason":"stop"}]}"#;
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(header.as_bytes()).await.unwrap();
            stream.write_all(body).await.unwrap();
        });

        let result = super::complete(
            &reqwest::Client::new(),
            1,
            model(),
            "key",
            &format!("http://{address}"),
        )
        .await
        .unwrap()
        .unwrap();

        assert_eq!(result.result.unwrap()["text"], "done");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn streams_against_a_bounded_http_response() {
        let Some(listener) = loopback_listener().await else {
            return;
        };

        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 4096];
            let _ = stream.read(&mut request).await.unwrap();
            let body =
                b"data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: [DONE]\n\n";
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(header.as_bytes()).await.unwrap();
            stream.write_all(body).await.unwrap();
        });

        let (output, mut events) = tokio::sync::mpsc::channel(4);
        let mut emitter = krabb_core::plugin::Emitter::new(output);
        let mut input = model();
        input.stream = true;
        let response = super::stream(
            &reqwest::Client::new(),
            1,
            input,
            "key",
            &format!("http://{address}"),
            &mut emitter,
        )
        .await
        .unwrap()
        .unwrap();

        assert_eq!(response.result.unwrap()["text"], "ok");
        assert_eq!(events.recv().await.unwrap()["params"]["event"]["text"], "ok");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn rejects_provider_failures_and_oversized_results() {
        let Some(listener) = loopback_listener().await else {
            return;
        };

        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = [0_u8; 4096];
                let _ = stream.read(&mut request).await.unwrap();
                let body = br#"{"error":{"message":"nope"}}"#;

                let header = format!(
                    "HTTP/1.1 500 Internal Server Error\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );

                stream.write_all(header.as_bytes()).await.unwrap();
                stream.write_all(body).await.unwrap();
            }
        });

        let client = reqwest::Client::new();
        let base = format!("http://{address}");

        assert!(super::complete(&client, 1, model(), "key", &base).await.is_err());

        let (output, _) = tokio::sync::mpsc::channel(1);
        let mut emitter = krabb_core::plugin::Emitter::new(output);
        let mut input = model();
        input.stream = true;

        assert!(super::stream(&client, 2, input, "key", &base, &mut emitter).await.is_err());

        assert!(collect(stream::iter(vec![Err::<Vec<u8>, _>("broken")])).await.is_err());
        assert!(response(1, json!({"payload": "x".repeat(krabb_core::jsonl::MAX)})).is_err());
        server.await.unwrap();
    }

    #[test]
    fn renders_non_image_content_and_rejects_invalid_configuration() {
        let mut input = model();
        input.messages[1].content = vec![
            Content::Image {
                uri: "https://cdn.example/image.png".into(),
                alt: Some("diagram".into()),
            },
            Content::ToolCall {
                name: "read".into(),
                args: json!({"path": "README.md"}),
                id: Some("call-1".into()),
                thought_signature: None,
            },
        ];

        let values = messages(&input).unwrap();

        assert_eq!(values[1]["content"][0]["type"], "image_url");
        assert_eq!(values[1]["content"][1]["text"], "[Tool call read]: {\"path\":\"README.md\"}");
        assert!(base_url().is_ok());
        assert!(credential().is_err());
    }
}

#[cfg(test)]
#[path = "tests/hardening.rs"]
mod hardening;

#[cfg(test)]
mod defaults;
