#![forbid(unsafe_code)]

#[cfg(test)]
use krabb_log as _;

use krabb_core::reply::Reply;

mod formatting;
mod typing;

use krabb_core::types::{Content, Request, Response};
#[cfg(not(test))]
use krabb_core::{
    plugin::serve_with,
    types::{Capability, Hello, Protocol},
};

use futures_util::{SinkExt, Stream, StreamExt};
use krabb_file::{load as load_file, save as save_file};
use reqwest::header::{AUTHORIZATION, HeaderValue};
use serde_json::{Value, json};
#[cfg(not(test))]
use std::sync::Arc;

use std::{
    collections::{BTreeMap, VecDeque},
    fs,
    path::{Path, PathBuf},
};

use tokio::{
    net::TcpStream,
    sync::Mutex as AsyncMutex,
    time::{Duration, Instant, timeout},
};

/// Pause before registering application commands again after a failure.
const MENU_RETRY: Duration = Duration::from_secs(300);
const BODY_LIMIT: usize = krabb_core::jsonl::MAX / 2;
const TEXT_LIMIT: usize = 256 * 1024;
const MEDIA_LIMIT: usize = 4 * 1024 * 1024;
const ATTACHMENTS: usize = 256;
const MEDIA_CACHE_LIMIT: u64 = 64 * 1024 * 1024;
const PREVIEW_WAIT: Duration = Duration::from_secs(2);
const ATTACHMENT_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const PENDING_DISPATCHES: usize = 256;
const PENDING_DISPATCH_BYTES: usize = 16 * 1024 * 1024;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async, tungstenite::Message};

struct GatewayState {
    socket: Option<WebSocketStream<MaybeTlsStream<TcpStream>>>,
    interval: Duration,
    next_heartbeat: Instant,
    heartbeat_pending: bool,
    sequence: Option<u64>,
    session_id: Option<String>,
    pending_sequence: Option<u64>,
    pending_event: Option<Value>,
    queued_dispatches: VecDeque<Value>,
    pending_from_queue: bool,
    interactions: BTreeMap<String, Interaction>,
    attachments: BTreeMap<String, Attachment>,
}

#[derive(Clone)]
struct Interaction {
    token: String,
    expires: Instant,
}

#[derive(Clone)]
struct Attachment {
    url: String,
    name: String,
    mime: Option<String>,
    size: Option<usize>,
    expires: Instant,
}

#[derive(serde::Deserialize, serde::Serialize)]
struct Cursor {
    #[serde(default = "cursor_version")]
    version: u8,
    sequence: Option<u64>,
    session_id: Option<String>,
}

fn cursor_version() -> u8 {
    1
}

impl Default for GatewayState {
    fn default() -> Self {
        let (sequence, session_id) = load_cursor();

        Self {
            socket: None,
            interval: Duration::from_secs(45),
            next_heartbeat: Instant::now(),
            heartbeat_pending: false,
            sequence,
            session_id,
            pending_sequence: None,
            pending_event: None,
            queued_dispatches: load_dispatches(),
            pending_from_queue: false,
            interactions: Default::default(),
            attachments: Default::default(),
        }
    }
}

#[cfg(not(test))]
#[tokio::main]
async fn main() -> std::process::ExitCode {
    krabb_log::run_plugin("discord", plugin_main()).await
}

#[cfg(not(test))]
async fn plugin_main() -> krabb_core::Result<()> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|error| krabb_core::Error::Denied(format!("Discord client failed: {error}.")))?;

    let gateway = Arc::new(AsyncMutex::new(GatewayState::default()));

    serve_with(
        Hello {
            formats: vec!["markdown".into()],
            protocol: Protocol::CURRENT,
            id: "discord".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            capabilities: vec![Capability::Channel],
            commands: vec![],
        },
        move |request| {
            let client = client.clone();
            let gateway = Arc::clone(&gateway);
            async move { call_state(&client, &gateway, request).await }
        },
    )
    .await
}

#[cfg(test)]
async fn call(client: &reqwest::Client, request: Request) -> krabb_core::Result<Option<Response>> {
    let gateway = AsyncMutex::new(GatewayState::default());

    call_state(client, &gateway, request).await
}

async fn call_state(
    client: &reqwest::Client,
    gateway: &AsyncMutex<GatewayState>,
    request: Request,
) -> krabb_core::Result<Option<Response>> {
    let (id, method, params) = match request {
        Request::Call { id, method, params, .. } => (id, method, params),
        Request::Note { .. } => return Ok(None),
    };

    let token = credential()?;
    let base = "https://discord.com/api/v10";

    if method == "poll" {
        register(client, &token, base).await;
    }

    call_with_state(client, gateway, id, method, params, &token, base).await
}

/// Publishes the shared commands as Discord application commands once per process.
///
/// Failures are logged and retried after a pause; typed commands work without the menu.
async fn register(client: &reqwest::Client, token: &str, base: &str) {
    static REGISTERED: tokio::sync::OnceCell<()> = tokio::sync::OnceCell::const_new();
    static RETRY: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

    if REGISTERED.get().is_none()
        && RETRY
            .lock()
            .ok()
            .and_then(|retry| *retry)
            .is_some_and(|at| at > std::time::Instant::now())
    {
        return;
    }

    let result = REGISTERED
        .get_or_try_init(|| async {
            let me = message(
                client,
                reqwest::Method::GET,
                format!("{base}/oauth2/applications/@me"),
                token,
                Value::Null,
            )
            .await?;

            let application = me["id"].as_str().filter(|id| snowflake(id)).ok_or_else(|| {
                krabb_core::Error::Denied("Discord did not report the application ID.".into())
            })?;

            message(
                client,
                reqwest::Method::PUT,
                format!("{base}/applications/{application}/commands"),
                token,
                menu(),
            )
            .await
            .map(|_| ())
        })
        .await;

    if let Err(error) = result {
        eprintln!("Discord application commands are not registered yet: {error}");

        if let Ok(mut retry) = RETRY.lock() {
            *retry = Some(std::time::Instant::now() + MENU_RETRY);
        }
    }
}

fn menu() -> Value {
    let commands = krabb_core::slash::SPECS
        .iter()
        .filter(|spec| spec.channel())
        .map(|spec| {
            let arguments = spec.arguments(100);

            // Discord rejects the whole menu when an option's description is empty, so a
            // command without arguments offers no option.
            let options = if arguments.is_empty() {
                json!([])
            } else {
                json!([{
                    "type": 3,
                    "name": "arguments",
                    "description": arguments,
                    "required": false,
                    "max_length": 512
                }])
            };

            json!({
                "name": spec.name,
                "description": spec.summary,
                "type": 1,
                "options": options
            })
        })
        .collect::<Vec<_>>();

    Value::Array(commands)
}

/// Answers native commands privately at once, since Discord expires them after three seconds.
///
/// The command's real reply follows as an ordinary channel message.
async fn receipts(
    client: &reqwest::Client,
    gateway: &AsyncMutex<GatewayState>,
    result: &Value,
    base: &str,
) {
    let sends = result["events"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|event| event["command"] == true)
        .filter_map(|event| {
            let id = event["callback_id"].as_str()?;
            let name = event["text"].as_str().and_then(|text| text.split_whitespace().next());
            let content = format!("Received {}.", name.unwrap_or("the command"));

            Some(respond(
                client,
                gateway,
                id,
                json!({"type": 4, "data": {"content": content, "flags": 64}}),
                base,
            ))
        });

    for sent in futures_util::future::join_all(sends).await {
        if sent.is_err() {
            eprintln!("Discord command receipt was not accepted.");
        }
    }
}

fn credential() -> krabb_core::Result<String> {
    let name = "KRABB_DISCORD_TOKEN";

    if let Ok(value) = std::env::var(name)
        && !value.trim().is_empty()
    {
        return Ok(value);
    }

    if let Some(value) = keyring("discord") {
        return Ok(value);
    }

    let Some(path) = std::env::var_os("KRABB_CREDENTIALS") else {
        return Err(krabb_core::Error::Denied("KRABB_DISCORD_TOKEN is not configured.".into()));
    };

    krabb_file::private(&path)?;

    let text = std::fs::read_to_string(path).map_err(|error| {
        krabb_core::Error::Denied(format!("Credentials could not be read: {error}."))
    })?;

    let value: serde_json::Value = serde_json::from_str(&text)
        .map_err(|error| krabb_core::Error::Denied(format!("Credentials are invalid: {error}.")))?;

    value["KRABB_DISCORD_TOKEN"]
        .as_str()
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
        .ok_or_else(|| krabb_core::Error::Denied("KRABB_DISCORD_TOKEN is not configured.".into()))
}

fn keyring(name: &str) -> Option<String> {
    if std::env::var("KRABB_KEYRING").ok().as_deref() != Some("1") {
        return None;
    }

    keyring::Entry::new("it.airscript.krabb", name)
        .ok()?
        .get_password()
        .ok()
        .filter(|value| !value.trim().is_empty())
}

#[cfg(test)]
async fn call_with(
    client: &reqwest::Client,
    id: u64,
    method: String,
    params: serde_json::Value,
    token: &str,
    base: &str,
) -> krabb_core::Result<Option<Response>> {
    let gateway = AsyncMutex::new(GatewayState::default());

    call_with_state(client, &gateway, id, method, params, token, base).await
}

async fn call_with_state(
    client: &reqwest::Client,
    gateway_state: &AsyncMutex<GatewayState>,
    id: u64,
    method: String,
    params: serde_json::Value,
    token: &str,
    base: &str,
) -> krabb_core::Result<Option<Response>> {
    let Some(operation) = operation(&method, &params)? else {
        return Ok(None);
    };

    let result = match operation {
        Operation::Check => {
            let me = message(
                client,
                reqwest::Method::GET,
                format!("{base}/users/@me"),
                token,
                Value::Null,
            )
            .await?;

            match me["username"].as_str() {
                Some(username) => json!({"account": username}),
                None => json!({}),
            }
        }

        Operation::Typing(channel) => typing::send(client, &channel, token, base).await?,

        Operation::Send { channel, text, content } => {
            if params["format"] == "markdown" {
                let mut result = Value::Null;
                let mut references = Vec::new();

                for body in formatting::parts(&text, params["draft"] == true) {
                    if body["content"] != "" {
                        let sent_text = body["content"].as_str().unwrap_or_default().to_owned();
                        result = message(
                            client,
                            reqwest::Method::POST,
                            format!("{base}/channels/{channel}/messages"),
                            token,
                            body,
                        )
                        .await?;

                        if let Some(reply) =
                            Reply::from_parts(&result["id"], &Value::Null, Some(&sent_text))
                        {
                            references.push(reply);
                        }
                    }
                }

                if !content.is_empty() {
                    result = send_content(client, &channel, "", &content, token, base).await?;

                    let sent = serde_json::from_value::<Vec<Reply>>(result["references"].take());

                    references.extend(sent.unwrap_or_default());
                }

                if result.is_object() {
                    result["references"] = json!(references);
                }

                result
            } else {
                send_content(client, &channel, &text, &content, token, base).await?
            }
        }

        Operation::Approval { channel, text, approve, deny, always } => {
            let mut body = approval_request(&text, &approve, &deny)?;

            if let Some(always) = always {
                let button =
                    json!({"type": 2, "style": 2, "label": "Always allow", "custom_id": always});

                if let Some(row) = body["components"][0]["components"].as_array_mut() {
                    row.insert(1, button);
                }
            }

            message(
                client,
                reqwest::Method::POST,
                format!("{base}/channels/{channel}/messages"),
                token,
                body,
            )
            .await?
        }

        Operation::Edit { channel, message_id, text } => {
            let mut results = Vec::new();

            let requests = if params["format"] == "markdown" {
                formatting::parts(&text, params["draft"] == true)
                    .into_iter()
                    .enumerate()
                    .map(|(index, body)| {
                        if index == 0 {
                            (
                                reqwest::Method::PATCH,
                                format!("{base}/channels/{channel}/messages/{message_id}"),
                                body,
                            )
                        } else {
                            (
                                reqwest::Method::POST,
                                format!("{base}/channels/{channel}/messages"),
                                body,
                            )
                        }
                    })
                    .collect()
            } else {
                edit_requests(base, &channel, &message_id, &text)?
            };

            for (method, url, body) in requests {
                results.push(message(client, method, url, token, body).await?);
            }

            let edited = results.remove(0);
            json!({"edited": edited, "sent": results})
        }

        Operation::Poll(timeout) => {
            let result = gateway(gateway_state, token, timeout, base).await?;

            receipts(client, gateway_state, &result, base).await;
            result
        }

        Operation::Ack(sequence) => acknowledge(gateway_state, sequence).await?,

        Operation::Callback { id, text } => {
            callback(client, gateway_state, &id, &text, base).await?
        }

        Operation::Media(uri) => media(client, gateway_state, &uri, token, base).await?,
    };

    let response = Response::ok(id, result);

    if serde_json::to_vec(&response)?.len().saturating_add(1) > krabb_core::jsonl::MAX {
        return Err(krabb_core::Error::Denied(
            "Discord response exceeds the protocol frame limit.".into(),
        ));
    }

    Ok(Some(response))
}

async fn read(response: reqwest::Response) -> krabb_core::Result<String> {
    let bytes = collect(response.bytes_stream()).await?;

    String::from_utf8(bytes)
        .map_err(|_| krabb_core::Error::Denied("Discord response failed.".into()))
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
            krabb_core::Error::Denied(format!("Discord response failed: {error}."))
        })?;

        if chunk.as_ref().len() > BODY_LIMIT.saturating_sub(bytes.len()) {
            return Err(krabb_core::Error::Denied("Discord response was too large.".into()));
        }

        bytes.extend_from_slice(chunk.as_ref());
    }

    Ok(bytes)
}

enum Operation {
    Check,
    Typing(String),
    Send {
        channel: String,
        text: String,
        content: Vec<Content>,
    },
    Edit {
        channel: String,
        message_id: String,
        text: String,
    },
    Approval {
        channel: String,
        text: String,
        approve: String,
        deny: String,
        always: Option<String>,
    },
    Callback {
        id: String,
        text: String,
    },
    Poll(u64),
    Ack(u64),
    Media(String),
}

fn operation(method: &str, params: &serde_json::Value) -> krabb_core::Result<Option<Operation>> {
    match method {
        "check" => Ok(Some(Operation::Check)),
        "typing" => Ok(Some(Operation::Typing(
            params["channel"]
                .as_str()
                .filter(|value| snowflake(value))
                .ok_or_else(|| krabb_core::Error::Denied("typing.channel is invalid.".into()))?
                .into(),
        ))),

        "send" => {
            let channel: String = params["channel"]
                .as_str()
                .filter(|value| snowflake(value))
                .ok_or_else(|| krabb_core::Error::Denied("send.channel is invalid.".into()))?
                .into();

            let text: String = params["text"].as_str().unwrap_or_default().into();
            let content = parse_content(&params["content"])?;

            if text.is_empty() && content.is_empty() {
                return Err(krabb_core::Error::Denied(
                    "send.text or send.content is required.".into(),
                ));
            }

            Ok(Some(Operation::Send { channel, text, content }))
        }

        "edit" => Ok(Some(Operation::Edit {
            channel: params["channel"]
                .as_str()
                .filter(|value| snowflake(value))
                .ok_or_else(|| krabb_core::Error::Denied("edit.channel is invalid.".into()))?
                .into(),
            message_id: params["message"]
                .as_str()
                .filter(|value| snowflake(value))
                .ok_or_else(|| krabb_core::Error::Denied("edit.message is invalid.".into()))?
                .into(),
            text: params["text"]
                .as_str()
                .filter(|value| !value.is_empty() && value.len() <= TEXT_LIMIT)
                .ok_or_else(|| {
                    krabb_core::Error::Denied(
                        "edit.text is empty or exceeds the Discord limit.".into(),
                    )
                })?
                .into(),
        })),

        "approval" => Ok(Some(Operation::Approval {
            channel: params["channel"]
                .as_str()
                .filter(|value| snowflake(value))
                .ok_or_else(|| krabb_core::Error::Denied("approval.channel is invalid.".into()))?
                .into(),
            text: params["text"]
                .as_str()
                .filter(|value| !value.is_empty() && value.len() <= 2_000)
                .ok_or_else(|| {
                    krabb_core::Error::Denied(
                        "approval.text is empty or exceeds the Discord limit.".into(),
                    )
                })?
                .into(),
            approve: params["approve"]
                .as_str()
                .filter(|value| custom_id(value))
                .ok_or_else(|| krabb_core::Error::Denied("approval.approve is invalid.".into()))?
                .into(),
            deny: params["deny"]
                .as_str()
                .filter(|value| custom_id(value))
                .ok_or_else(|| krabb_core::Error::Denied("approval.deny is invalid.".into()))?
                .into(),
            always: match params["always"].as_str() {
                Some(value) if custom_id(value) => Some(value.into()),

                Some(_) => {
                    return Err(krabb_core::Error::Denied("approval.always is invalid.".into()));
                }

                None => None,
            },
        })),

        "callback" => Ok(Some(Operation::Callback {
            id: params["id"]
                .as_str()
                .filter(|value| snowflake(value))
                .ok_or_else(|| krabb_core::Error::Denied("callback.id is invalid.".into()))?
                .into(),
            text: params["text"]
                .as_str()
                .filter(|value| value.len() <= 2_000)
                .unwrap_or_default()
                .into(),
        })),

        "poll" => {
            let wait = params["wait_seconds"].as_u64().or_else(|| params["timeout"].as_u64());

            Ok(Some(Operation::Poll(wait.unwrap_or(25).min(25))))
        }

        "ack" => Ok(Some(Operation::Ack(
            params["sequence"]
                .as_u64()
                .ok_or_else(|| krabb_core::Error::Denied("ack.sequence is required.".into()))?,
        ))),
        "media" => Ok(Some(Operation::Media(
            params["uri"]
                .as_str()
                .ok_or_else(|| krabb_core::Error::Denied("media.uri is required.".into()))?
                .into(),
        ))),
        _ => Ok(None),
    }
}

fn parse_content(value: &serde_json::Value) -> krabb_core::Result<Vec<Content>> {
    let Some(items) = value.as_array() else {
        return Ok(Vec::new());
    };

    if items.len() > 8 {
        return Err(krabb_core::Error::Denied("send.content has too many items.".into()));
    }

    items
        .iter()
        .cloned()
        .map(|value| {
            serde_json::from_value(value).map_err(|_| {
                krabb_core::Error::Denied("send.content contains an invalid item.".into())
            })
        })
        .collect()
}

async fn send_content(
    client: &reqwest::Client,
    channel: &str,
    text: &str,
    content: &[Content],
    token: &str,
    base: &str,
) -> krabb_core::Result<Value> {
    let mut result = Value::Null;

    let mut references = Vec::new();

    for part in chunks(text, 2_000) {
        if part.is_empty() {
            continue;
        }

        result = message(
            client,
            reqwest::Method::POST,
            format!("{base}/channels/{channel}/messages"),
            token,
            json!({"content": part}),
        )
        .await?;

        references.extend(Reply::from_parts(&result["id"], &Value::Null, Some(&part)));
    }

    for item in content {
        match item {
            Content::Text { text } => {
                if !text.is_empty() {
                    for part in chunks(text, 2_000) {
                        result = message(
                            client,
                            reqwest::Method::POST,
                            format!("{base}/channels/{channel}/messages"),
                            token,
                            json!({"content": part}),
                        )
                        .await?;

                        references.extend(Reply::from_parts(
                            &result["id"],
                            &Value::Null,
                            Some(&part),
                        ));
                    }
                }
            }

            Content::Image { uri, alt } => {
                result = upload(
                    client,
                    channel,
                    uri,
                    "image",
                    alt.as_deref().unwrap_or_default(),
                    token,
                    base,
                )
                .await?;
            }

            Content::File { uri, name, mime } => {
                result = upload(client, channel, uri, name, "", token, base).await?;

                let _ = mime;
            }

            Content::Audio { uri, mime } => {
                result = upload(client, channel, uri, "audio", "", token, base).await?;

                let _ = mime;
            }

            Content::Context { .. } => continue,

            Content::ToolCall { .. } => {
                let text = item.render();

                result = message(
                    client,
                    reqwest::Method::POST,
                    format!("{base}/channels/{channel}/messages"),
                    token,
                    json!({"content": text}),
                )
                .await?;
            }
        }

        if !matches!(item, Content::Text { .. }) {
            references.extend(Reply::from_parts(&result["id"], &Value::Null, Some(&item.render())));
        }
    }

    if result.is_null() {
        return Err(krabb_core::Error::Denied("send.text or send.content is required.".into()));
    }

    if result.is_object() {
        result["references"] = json!(references);
    }

    Ok(result)
}

async fn upload(
    client: &reqwest::Client,
    channel: &str,
    uri: &str,
    name: &str,
    caption: &str,
    token: &str,
    base: &str,
) -> krabb_core::Result<Value> {
    let path = local_media(uri)?;

    let bytes = fs::read(&path).map_err(|error| {
        krabb_core::Error::Denied(format!("Discord attachment could not be read: {error}."))
    })?;

    if bytes.len() > MEDIA_LIMIT {
        return Err(krabb_core::Error::Denied("Discord attachment is too large.".into()));
    }

    let filename = safe_name(name).unwrap_or_else(|| "attachment.bin".into());
    let part = reqwest::multipart::Part::bytes(bytes).file_name(filename);
    let payload = json!({"content": caption});

    let response = client
        .post(format!("{base}/channels/{channel}/messages"))
        .header(AUTHORIZATION, format!("Bot {token}"))
        .multipart(
            reqwest::multipart::Form::new()
                .text("payload_json", payload.to_string())
                .part("files[0]", part),
        )
        .send()
        .await
        .map_err(|error| krabb_core::Error::Denied(format!("Discord upload failed: {error}.")))?;

    let status = response.status();
    let body = read(response).await?;

    let body = serde_json::from_str(&body)
        .map_err(|error| krabb_core::Error::Denied(format!("Discord response failed: {error}.")))?;

    response_body(status, body)
}

async fn media(
    client: &reqwest::Client,
    gateway: &AsyncMutex<GatewayState>,
    uri: &str,
    token: &str,
    base: &str,
) -> krabb_core::Result<Value> {
    let reference = uri
        .strip_prefix("discord://attachment/")
        .ok_or_else(|| krabb_core::Error::Denied("Discord media URI is invalid.".into()))?;

    let parts = reference.split('/').collect::<Vec<_>>();

    let (channel, message, id) = match parts.as_slice() {
        [id] if snowflake(id) => (None, None, (*id).to_owned()),

        [channel, message, id] if snowflake(channel) && snowflake(message) && snowflake(id) => {
            (Some(*channel), Some(*message), (*id).to_owned())
        }

        [channel, message, id] if snowflake(channel) && snowflake(message) && embed(id) => {
            (Some(*channel), Some(*message), format!("{message}-{id}"))
        }

        _ => {
            return Err(krabb_core::Error::Denied("Discord media URI is invalid.".into()));
        }
    };

    let attachment = {
        let mut state = gateway.lock().await;
        state.attachments.retain(|_, value| value.expires > Instant::now());
        state.attachments.get(&id).cloned()
    };

    let attachment = match attachment {
        Some(attachment) => attachment,

        None => match (channel, message) {
            (Some(channel), Some(message)) => {
                refresh_attachment(client, gateway, channel, message, &id, token, base).await?
            }

            _ => {
                return Err(krabb_core::Error::Denied(
                    "Discord attachment is no longer available.".into(),
                ));
            }
        },
    };

    if !discord_media_url(&attachment.url) {
        return Err(krabb_core::Error::Denied("Discord attachment URL is not allowed.".into()));
    }

    if attachment.size.is_some_and(|size| size > MEDIA_LIMIT) {
        return Err(krabb_core::Error::Denied("Discord attachment is too large.".into()));
    }

    let bytes = download(client, &attachment.url, token).await?;

    let root = media_root()?;

    cache_media(&root, &id, &attachment, bytes)
}

fn cache_media(
    root: &Path,
    id: &str,
    attachment: &Attachment,
    bytes: Vec<u8>,
) -> krabb_core::Result<Value> {
    reserve_media(root, bytes.len() as u64)?;

    fs::create_dir_all(root).map_err(|error| {
        krabb_core::Error::Denied(format!("Discord media directory failed: {error}."))
    })?;

    let destination = root.join(format!("{id}.bin"));

    krabb_file::save(&destination, bytes).map_err(|error| {
        krabb_core::Error::Denied(format!("Discord media storage failed: {error}."))
    })?;

    Ok(json!({
        "uri": format!("file://{}", destination.display()),
        "name": attachment.name,
        "mime": attachment.mime,
    }))
}

async fn download(client: &reqwest::Client, url: &str, token: &str) -> krabb_core::Result<Vec<u8>> {
    let mut request = client.get(url);

    if !proxied(url) {
        request = request.header(AUTHORIZATION, format!("Bot {token}"));
    }

    let response = request
        .send()
        .await
        .map_err(|error| krabb_core::Error::Denied(format!("Discord media failed: {error}.")))?;

    let status = response.status();
    let bytes = collect(response.bytes_stream()).await?;

    if !status.is_success() || bytes.len() > MEDIA_LIMIT {
        return Err(krabb_core::Error::Denied("Discord media download failed.".into()));
    }

    Ok(bytes)
}

async fn refresh_attachment(
    client: &reqwest::Client,
    gateway: &AsyncMutex<GatewayState>,
    channel: &str,
    message_id: &str,
    id: &str,
    token: &str,
    base: &str,
) -> krabb_core::Result<Attachment> {
    let url = format!("{base}/channels/{channel}/messages/{message_id}");
    let mut value = message(client, reqwest::Method::GET, url.clone(), token, Value::Null).await?;

    // Discord builds link previews after the message arrives, so give a GIF link one more look.
    if id.contains("-e") && previews(&value).is_empty() {
        tokio::time::sleep(PREVIEW_WAIT).await;
        value = message(client, reqwest::Method::GET, url, token, Value::Null).await?;
    }

    if value["id"].as_str() != Some(message_id) || value["channel_id"].as_str() != Some(channel) {
        return Err(krabb_core::Error::Denied(
            "Discord attachment message does not match its reference.".into(),
        ));
    }

    let mut attachments = BTreeMap::new();

    remember_attachments(&value, &mut attachments);

    let attachment = attachments
        .remove(id)
        .ok_or_else(|| krabb_core::Error::Denied("Discord attachment is unavailable.".into()))?;

    gateway.lock().await.attachments.insert(id.into(), attachment.clone());

    Ok(attachment)
}

fn local_media(uri: &str) -> krabb_core::Result<PathBuf> {
    let path = uri
        .strip_prefix("file://")
        .map(PathBuf::from)
        .ok_or_else(|| krabb_core::Error::Denied("Discord attachment URI is invalid.".into()))?;

    let root = media_root()?;

    let root = fs::canonicalize(root)
        .map_err(|_| krabb_core::Error::Denied("Discord media root is unavailable.".into()))?;

    let path = fs::canonicalize(path)
        .map_err(|_| krabb_core::Error::Denied("Discord attachment is unavailable.".into()))?;

    if !path.starts_with(root) {
        return Err(krabb_core::Error::Denied("Discord attachment leaves the media root.".into()));
    }

    Ok(path)
}

fn media_root() -> krabb_core::Result<PathBuf> {
    std::env::var_os("KRABB_MEDIA")
        .or_else(|| {
            std::env::var_os("KRABB_HOME").map(|value| {
                krabb_file::location(&PathBuf::from(value), "data/media", "media").into_os_string()
            })
        })
        .map(PathBuf::from)
        .ok_or_else(|| krabb_core::Error::Denied("KRABB_MEDIA or KRABB_HOME is required.".into()))
}

fn reserve_media(root: &Path, incoming: u64) -> krabb_core::Result<()> {
    krabb_file::trim(
        root,
        MEDIA_CACHE_LIMIT.saturating_sub(incoming),
        ATTACHMENTS - 1,
        ATTACHMENT_TTL,
    )
    .map_err(|_| krabb_core::Error::Denied("Discord media cache is unavailable.".into()))
}

fn discord_media_url(value: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(value) else {
        return false;
    };

    if url.scheme() != "https" {
        return false;
    }

    matches!(url.host_str(), Some("cdn.discordapp.com" | "media.discordapp.net")) || proxied(value)
}

/// Discord's proxy for embedded link previews; it serves public images and never gets the token.
fn proxied(value: &str) -> bool {
    reqwest::Url::parse(value).is_ok_and(|url| {
        url.scheme() == "https"
            && url.host_str().is_some_and(|host| {
                host.strip_prefix("images-ext-")
                    .and_then(|rest| rest.strip_suffix(".discordapp.net"))
                    .is_some_and(|number| {
                        !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
                    })
            })
    })
}

fn embed(value: &str) -> bool {
    value
        .strip_prefix('e')
        .is_some_and(|index| index.len() == 1 && index.as_bytes()[0].is_ascii_digit())
}

fn sticker(value: &Value) -> Option<(&str, &str, &'static str)> {
    let id = value["id"].as_str().filter(|id| snowflake(id))?;
    let name = value["name"].as_str().unwrap_or("sticker");

    let extension = match value["format_type"].as_u64() {
        Some(1 | 2) => "png",
        Some(4) => "gif",
        _ => return None,
    };

    Some((id, name, extension))
}

/// Preview images of a message's embeds, numbered in order so `e0` is always the first.
fn previews(value: &Value) -> Vec<&str> {
    value["embeds"].as_array().into_iter().flatten().filter_map(preview).take(10).collect()
}

fn preview(value: &Value) -> Option<&str> {
    let image = if value["image"].is_object() { &value["image"] } else { &value["thumbnail"] };

    image["proxy_url"]
        .as_str()
        .or_else(|| image["url"].as_str())
        .filter(|url| discord_media_url(url))
}

fn gif_link(text: &str) -> bool {
    text.split_whitespace().any(|word| {
        ["https://tenor.com/", "https://giphy.com/", "https://media.giphy.com/"]
            .iter()
            .any(|prefix| word.starts_with(prefix))
    })
}

fn safe_name(value: &str) -> Option<String> {
    let value = Path::new(value).file_name()?.to_str()?;

    if value.is_empty() || value.len() > 255 || value == "." || value == ".." {
        return None;
    }

    Some(value.into())
}

fn snowflake(value: &str) -> bool {
    !value.is_empty() && value.len() <= 20 && value.bytes().all(|byte| byte.is_ascii_digit())
}

fn custom_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 100
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._:-".contains(&byte))
}

/// TEXT with Discord's Markdown characters escaped, so an approval shows exactly what runs.
fn literal(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());

    for character in text.chars() {
        if matches!(
            character,
            '\\' | '*' | '_' | '~' | '|' | '`' | '>' | '#' | '-' | '[' | ']' | '<' | '@'
        ) {
            shown.push('\\');
        }

        shown.push(character);
    }

    shown
}

fn approval_request(text: &str, approve: &str, deny: &str) -> krabb_core::Result<Value> {
    if approve == deny || !custom_id(approve) || !custom_id(deny) {
        return Err(krabb_core::Error::Denied("Approval callback data is invalid.".into()));
    }

    let content = match literal(text) {
        content if content.chars().count() <= 2_000 => content,
        _ if !text.contains("```") && text.chars().count() <= 1_992 => format!("```\n{text}\n```"),

        _ => {
            return Err(krabb_core::Error::Denied(
                "The approval does not fit in one Discord message.".into(),
            ));
        }
    };

    Ok(json!({
        "content": content,
        "allowed_mentions": {"parse": []},
        "components": [{
            "type": 1,
            "components": [
                {"type": 2, "style": 3, "label": "Approve", "custom_id": approve},
                {"type": 2, "style": 4, "label": "Deny", "custom_id": deny}
            ]
        }]
    }))
}

async fn callback(
    client: &reqwest::Client,
    gateway: &AsyncMutex<GatewayState>,
    id: &str,
    text: &str,
    base: &str,
) -> krabb_core::Result<Value> {
    respond(
        client,
        gateway,
        id,
        json!({"type": 7, "data": {"content": text, "components": []}}),
        base,
    )
    .await?;

    Ok(json!({"acknowledged": true}))
}

/// Answers a stored interaction once with `body`; expired interactions are dropped first.
async fn respond(
    client: &reqwest::Client,
    gateway: &AsyncMutex<GatewayState>,
    id: &str,
    body: Value,
    base: &str,
) -> krabb_core::Result<()> {
    let token = {
        let mut gateway = gateway.lock().await;
        gateway.interactions.retain(|_, value| value.expires > Instant::now());
        gateway.interactions.remove(id).map(|interaction| interaction.token).ok_or_else(|| {
            krabb_core::Error::Denied("Discord interaction is missing or expired.".into())
        })?
    };

    let response = client
        .post(format!("{base}/interactions/{id}/{token}/callback"))
        .json(&body)
        .send()
        .await
        .map_err(|_| {
            krabb_core::Error::Denied("Discord interaction acknowledgement failed.".into())
        })?;

    if !response.status().is_success() {
        return Err(krabb_core::Error::Denied(
            "Discord interaction acknowledgement was rejected.".into(),
        ));
    }

    Ok(())
}

fn edit_request(
    base: &str,
    channel: &str,
    message_id: &str,
    text: &str,
) -> (reqwest::Method, String, Value) {
    (
        reqwest::Method::PATCH,
        format!("{base}/channels/{channel}/messages/{message_id}"),
        json!({"content": text}),
    )
}

fn edit_requests(
    base: &str,
    channel: &str,
    message_id: &str,
    text: &str,
) -> krabb_core::Result<Vec<(reqwest::Method, String, Value)>> {
    let mut parts = chunks(text, 2_000).into_iter();

    let first = parts
        .next()
        .filter(|part| !part.is_empty())
        .ok_or_else(|| krabb_core::Error::Denied("edit.text is required.".into()))?;

    let mut requests = vec![edit_request(base, channel, message_id, &first)];

    requests.extend(parts.map(|part| {
        (
            reqwest::Method::POST,
            format!("{base}/channels/{channel}/messages"),
            json!({"content": part}),
        )
    }));

    Ok(requests)
}

async fn message(
    client: &reqwest::Client,
    method: reqwest::Method,
    url: String,
    token: &str,
    body: Value,
) -> krabb_core::Result<Value> {
    for attempt in 0..=2 {
        let request = client.request(method.clone(), &url).header(
            AUTHORIZATION,
            HeaderValue::from_str(&format!("Bot {token}")).map_err(|error| {
                krabb_core::Error::Denied(format!("Discord token is invalid: {error}."))
            })?,
        );

        let request = if body.is_null() { request } else { request.json(&body) };

        let response = request.send().await.map_err(|error| {
            let sent = !error.is_connect() && method != reqwest::Method::GET;

            match krabb_http::transport(&error, "Discord") {
                krabb_core::Error::Failed { failure, message }
                    if failure.kind.retryable() && sent =>
                {
                    krabb_core::failure::Failure::new(krabb_core::failure::Kind::Uncertain)
                        .error(format!("{message} Delivery may be uncertain."))
                }

                error => error,
            }
        })?;

        let status = response.status();

        let retry_after = response
            .headers()
            .get("retry-after")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<f64>().ok())
            .or_else(|| {
                krabb_http::retry_after(response.headers())
                    .and_then(|seconds| u32::try_from(seconds).ok())
                    .map(f64::from)
            });

        let response_text = read(response).await?;

        let value: Value = match serde_json::from_str(&response_text) {
            Ok(value) => value,
            Err(_) if !status.is_success() => Value::Null,
            Err(_) => return Err(krabb_core::Error::Denied("Discord response failed.".into())),
        };

        if attempt < 2
            && let Some(delay) = retry_delay(status, &value, retry_after)
        {
            tokio::time::sleep(delay).await;
            continue;
        }

        return response_body(status, value);
    }

    unreachable!("the final attempt returns its result")
}

fn retry_delay(status: reqwest::StatusCode, body: &Value, header: Option<f64>) -> Option<Duration> {
    if status != reqwest::StatusCode::TOO_MANY_REQUESTS {
        return None;
    }

    body["retry_after"]
        .as_f64()
        .or(header)
        .filter(|seconds| seconds.is_finite() && (0.0..=5.0).contains(seconds))
        .map(Duration::from_secs_f64)
}

async fn gateway(
    gateway_state: &AsyncMutex<GatewayState>,
    token: &str,
    seconds: u64,
    base: &str,
) -> krabb_core::Result<serde_json::Value> {
    let url = std::env::var("KRABB_DISCORD_GATEWAY_URL").unwrap_or_else(|_| gateway_url(base));

    let mut state = gateway_state.lock().await;

    let awaiting_acknowledgement = state.pending_sequence.is_some();

    if !awaiting_acknowledgement && let Some(event) = queued_dispatch(&mut state, save_cursor)? {
        state.pending_from_queue = true;
        state.pending_event = Some(event.clone());

        return Ok(json!({"events": [event]}));
    }

    if state.socket.is_none() {
        let (mut socket, _) = timeout(Duration::from_secs(10), connect_async(&url))
            .await
            .map_err(|_| krabb_core::Error::Denied("Discord Gateway connection timed out.".into()))?
            .map_err(|error| {
                krabb_core::Error::Denied(format!("Discord Gateway failed: {error}."))
            })?;

        let hello = timeout(Duration::from_secs(10), socket.next())
            .await
            .map_err(|_| krabb_core::Error::Denied("Discord Gateway hello timed out.".into()))?
            .ok_or_else(|| {
                krabb_core::Error::Denied("Discord Gateway closed before hello.".into())
            })?
            .map_err(|error| {
                krabb_core::Error::Denied(format!("Discord Gateway read failed: {error}."))
            })?;

        state.interval = Duration::from_millis(heartbeat(&hello)?);

        let payload = state.session_id.as_deref().map_or_else(
            || json!({
                "op": 2,
                "d": {
                    "token": token,
                    "intents": intents(),
                    "properties": {"os": "linux", "browser": "krabb", "device": "krabb"}
                }
            }),

            |session_id| json!({"op": 6, "d": {"token": token, "session_id": session_id, "seq": state.sequence}}),
        );

        socket.send(Message::Text(payload.to_string().into())).await.map_err(|error| {
            krabb_core::Error::Denied(format!("Discord Gateway identify failed: {error}."))
        })?;

        state.heartbeat_pending = false;
        state.next_heartbeat = Instant::now() + state.interval;
        state.socket = Some(socket);
    }

    let mut next_heartbeat = state.next_heartbeat;
    let mut heartbeat_pending = state.heartbeat_pending;
    let interval = state.interval;
    let mut sequence = state.sequence;
    let committed_sequence = state.sequence;
    let mut session_id = state.session_id.clone();
    let mut pending_sequence = state.pending_sequence;
    let mut pending_event = state.pending_event.clone();
    let mut closed = false;
    let mut interactions = state.interactions.clone();

    interactions.retain(|_, value| value.expires > Instant::now());

    let mut attachments = state.attachments.clone();

    attachments.retain(|_, value| value.expires > Instant::now());

    let mut queued_dispatches = std::mem::take(&mut state.queued_dispatches);
    let socket = state.socket.as_mut().expect("gateway socket is initialized");
    let mut events = Vec::new();
    let deadline = Duration::from_secs(seconds.clamp(1, 30));

    let result = timeout(deadline, async {
        loop {
            tokio::select! {
                _ = tokio::time::sleep_until(next_heartbeat) => {
                    if heartbeat_pending {
                        return Err(krabb_core::Error::Denied("Discord Gateway heartbeat was not acknowledged.".into()));
                    }

                    heartbeat_pending = true;
                    socket.send(Message::Text(json!({"op": 1, "d": sequence}).to_string().into())).await
                        .map_err(|error| krabb_core::Error::Denied(format!("Discord Gateway heartbeat failed: {error}.")))?;
                    next_heartbeat = Instant::now() + interval;
                }

                message = socket.next() => {
                    let Some(message) = message else { closed = true; break; };

                    let message = message.map_err(|error| krabb_core::Error::Denied(format!("Discord Gateway read failed: {error}.")))?;
                    let Some(value) = message.into_text().ok().and_then(|text| serde_json::from_str::<serde_json::Value>(text.as_ref()).ok()) else { continue; };

                    if value["t"] == "MESSAGE_CREATE" {
                        remember_attachments(&value["d"], &mut attachments);
                    }

                    if value["op"] == 11 {
                        heartbeat_pending = false;
                    }

                    let pending_before_message = pending_sequence;

                    match prepare_gateway_value(
                        &value,
                        &mut sequence,
                        &mut session_id,
                        committed_sequence,
                        &mut pending_sequence,
                    )? {
                        Action::Event(Some(mut event)) => {
                            if awaiting_acknowledgement {
                                pending_sequence = pending_before_message;

                                if event["kind"] != "callback" {
                                    if queued_dispatches.len() < PENDING_DISPATCHES {
                                        let mut pending = queued_dispatches.clone();
                                        pending.push_back(value);
                                        save_dispatches(&pending)?;
                                        queued_dispatches = pending;
                                        break;
                                    }

                                    closed = true;
                                    break;
                                }

                                remember_interaction(&mut event, &mut interactions);

                                if let Some(values) = event.as_object_mut() {
                                    values.remove("gateway_sequence");
                                }

                                events.push(event);
                                break;
                            }

                            if event.get("gateway_sequence").is_some() {
                                pending_event = Some(event.clone());
                            }

                            remember_interaction(&mut event, &mut interactions);

                            events.push(event);
                            break;
                        }

                        Action::Event(None) | Action::Ignore => {}

                        Action::Heartbeat(data) => {
                            heartbeat_pending = true;
                            socket.send(Message::Text(json!({"op": 1, "d": sequence.or(data.as_u64())}).to_string().into())).await
                                .map_err(|error| krabb_core::Error::Denied(format!("Discord Gateway heartbeat failed: {error}.")))?;
                            next_heartbeat = Instant::now() + interval;
                        }

                        Action::Reconnect => return Err(krabb_core::Error::Denied("Discord Gateway requested reconnect.".into())),

                        Action::Reject { resumable } => {
                            if !resumable {
                                session_id = None;
                                save_cursor(committed_sequence, None)?;
                            }

                            return Err(krabb_core::Error::Denied("Discord Gateway rejected the session.".into()));
                        }
                    }
                }
            }
        }

        Ok::<(), krabb_core::Error>(())
    })
    .await;

    if let Ok(Err(error)) = result {
        state.queued_dispatches = queued_dispatches;
        state.session_id = session_id;
        state.socket = None;
        return Err(error);
    }

    if events.is_empty() && !awaiting_acknowledgement {
        state.sequence = sequence;
    }

    state.pending_sequence = pending_sequence;
    state.pending_event = pending_event;
    state.queued_dispatches = queued_dispatches;
    state.interactions = interactions;
    state.attachments = attachments;
    state.session_id = session_id;
    state.next_heartbeat = next_heartbeat;
    state.heartbeat_pending = heartbeat_pending;

    if awaiting_acknowledgement && let Some(event) = state.pending_event.clone() {
        events.insert(0, event);
    }

    if closed {
        state.socket = None;
    }

    if let Err(error) = save_cursor(state.sequence, state.session_id.as_deref()) {
        state.socket = None;
        return Err(error);
    }

    Ok(json!({"events": events}))
}

fn remember_interaction(event: &mut Value, interactions: &mut BTreeMap<String, Interaction>) {
    if let Some(token) = event
        .get("callback_token")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty() && value.len() <= 512)
        .map(str::to_owned)
        && let Some(id) = event["callback_id"].as_str()
    {
        interactions.insert(
            id.into(),
            Interaction { token, expires: Instant::now() + Duration::from_secs(300) },
        );

        if let Some(values) = event.as_object_mut() {
            values.remove("callback_token");
        }

        while interactions.len() > 128 {
            let Some(oldest) = interactions
                .iter()
                .min_by_key(|(_, value)| value.expires)
                .map(|(key, _)| key.clone())
            else {
                break;
            };

            interactions.remove(&oldest);
        }
    }
}

fn queued_dispatch(
    state: &mut GatewayState,
    persist_cursor: impl FnOnce(Option<u64>, Option<&str>) -> krabb_core::Result<()>,
) -> krabb_core::Result<Option<Value>> {
    let Some(value) = state.queued_dispatches.front().cloned() else {
        return Ok(None);
    };

    let mut sequence = state.sequence;
    let mut session_id = state.session_id.clone();
    let mut pending_sequence = None;

    let Action::Event(Some(event)) = prepare_gateway_value(
        &value,
        &mut sequence,
        &mut session_id,
        state.sequence,
        &mut pending_sequence,
    )?
    else {
        return Err(krabb_core::Error::Denied(
            "Queued Discord Gateway dispatch was invalid.".into(),
        ));
    };

    persist_cursor(state.sequence, session_id.as_deref())?;
    state.pending_sequence = pending_sequence;
    state.session_id = session_id;

    Ok(Some(event))
}

async fn acknowledge(
    gateway_state: &AsyncMutex<GatewayState>,
    sequence: u64,
) -> krabb_core::Result<serde_json::Value> {
    let mut state = gateway_state.lock().await;

    if state.pending_sequence != Some(sequence) {
        if state.sequence == Some(sequence) {
            save_cursor(state.sequence, state.session_id.as_deref())?;

            return Ok(json!({"acknowledged": true}));
        }

        return Err(krabb_core::Error::Denied("Discord Gateway acknowledgement is stale.".into()));
    }

    state.sequence = Some(sequence);
    save_cursor(state.sequence, state.session_id.as_deref())?;
    state.pending_event = None;

    if state.pending_from_queue {
        let mut queued_dispatches = state.queued_dispatches.clone();

        queued_dispatches.pop_front();
        save_dispatches(&queued_dispatches)?;
        state.queued_dispatches = queued_dispatches;
        state.pending_from_queue = false;
    }

    state.pending_sequence = None;
    Ok(json!({"acknowledged": true}))
}

fn stage_event(
    event: Option<Value>,
    sequence: Option<u64>,
    pending: &mut Option<u64>,
) -> krabb_core::Result<Option<Value>> {
    let Some(mut event) = event else {
        return Ok(None);
    };

    let Some(sequence) = sequence else {
        return Err(krabb_core::Error::Denied("Discord Gateway message had no sequence.".into()));
    };

    event["gateway_sequence"] = json!(sequence);
    *pending = Some(sequence);
    Ok(Some(event))
}

fn prepare_gateway_value(
    value: &Value,
    sequence: &mut Option<u64>,
    session_id: &mut Option<String>,
    committed_sequence: Option<u64>,
    pending: &mut Option<u64>,
) -> krabb_core::Result<Action> {
    if let Some(value) = value["s"].as_u64() {
        *sequence = Some(value);
    }

    if value["t"] == "READY" {
        *session_id = value["d"]["session_id"].as_str().map(str::to_owned);
        save_cursor(committed_sequence, session_id.as_deref())?;
    }

    match action(value) {
        Action::Event(event) => Ok(Action::Event(stage_event(event, *sequence, pending)?)),
        action => Ok(action),
    }
}

fn cursor_path() -> Option<PathBuf> {
    std::env::var_os("KRABB_HOME").map(|home| {
        krabb_file::location(
            &PathBuf::from(home),
            "data/plugins/discord/gateway.json",
            "discord-gateway.json",
        )
    })
}

fn dispatches_path() -> Option<PathBuf> {
    std::env::var_os("KRABB_HOME").map(|home| {
        krabb_file::location(
            &PathBuf::from(home),
            "data/plugins/discord/dispatches.json",
            "discord-gateway-dispatches.json",
        )
    })
}

fn load_dispatches() -> VecDeque<Value> {
    let Some(path) = dispatches_path() else {
        return VecDeque::new();
    };

    load_dispatches_at(&path)
}

fn load_dispatches_at(path: &Path) -> VecDeque<Value> {
    let Ok(Some(bytes)) = load_file(path, PENDING_DISPATCH_BYTES as u64) else {
        return VecDeque::new();
    };

    let Ok(dispatches) = serde_json::from_slice::<VecDeque<Value>>(&bytes) else {
        return VecDeque::new();
    };

    if dispatches.len() > PENDING_DISPATCHES
        || serde_json::to_vec(&dispatches).is_ok_and(|bytes| bytes.len() > PENDING_DISPATCH_BYTES)
    {
        return VecDeque::new();
    }

    dispatches
}

fn save_dispatches(dispatches: &VecDeque<Value>) -> krabb_core::Result<()> {
    let Some(path) = dispatches_path() else {
        return Ok(());
    };

    save_dispatches_at(&path, dispatches)
}

fn save_dispatches_at(path: &Path, dispatches: &VecDeque<Value>) -> krabb_core::Result<()> {
    let bytes = serde_json::to_vec(dispatches)?;

    if dispatches.len() > PENDING_DISPATCHES || bytes.len() > PENDING_DISPATCH_BYTES {
        return Err(krabb_core::Error::Denied(
            "Discord Gateway dispatch queue exceeds its storage limit.".into(),
        ));
    }

    save_file(path, bytes).map_err(|error| {
        krabb_core::Error::Denied(format!(
            "Discord Gateway dispatches could not be stored: {error}."
        ))
    })
}

fn load_cursor() -> (Option<u64>, Option<String>) {
    let Some(path) = cursor_path() else {
        return (None, None);
    };

    load_cursor_at(&path)
}

fn load_cursor_at(path: &Path) -> (Option<u64>, Option<String>) {
    let Ok(Some(bytes)) = load_file(path, 4 * 1024) else {
        return (None, None);
    };

    let Ok(value) = serde_json::from_slice::<Cursor>(&bytes) else {
        return (None, None);
    };

    if value.version != 1 {
        return (None, None);
    }

    (value.sequence, value.session_id)
}

fn save_cursor(sequence: Option<u64>, session_id: Option<&str>) -> krabb_core::Result<()> {
    let Some(path) = cursor_path() else {
        return Ok(());
    };

    save_cursor_at(&path, sequence, session_id)
}

fn save_cursor_at(
    path: &Path,
    sequence: Option<u64>,
    session_id: Option<&str>,
) -> krabb_core::Result<()> {
    let value = Cursor { version: 1, sequence, session_id: session_id.map(str::to_owned) };

    save_file(path, serde_json::to_vec(&value)?).map_err(|error| {
        krabb_core::Error::Denied(format!("Discord cursor could not be stored: {error}."))
    })
}

fn heartbeat(value: &Message) -> krabb_core::Result<u64> {
    let value = value
        .to_text()
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
        .ok_or_else(|| krabb_core::Error::Denied("Discord Gateway hello was invalid.".into()))?;

    if value["op"].as_u64() != Some(10) {
        return Err(krabb_core::Error::Denied("Discord Gateway hello was invalid.".into()));
    }

    let interval =
        value["d"]["heartbeat_interval"].as_u64().filter(|interval| *interval > 0).ok_or_else(
            || krabb_core::Error::Denied("Discord Gateway heartbeat was invalid.".into()),
        )?;

    Ok(interval)
}

fn intents() -> u64 {
    std::env::var("KRABB_DISCORD_INTENTS")
        .ok()
        .and_then(|value| value.parse().ok())
        // GUILDS (1) + GUILD_MESSAGES (512) + DIRECT_MESSAGES (4,096) + MESSAGE_CONTENT (32,768).
        .unwrap_or(37_377)
}

fn gateway_url(base: &str) -> String {
    if base == "https://discord.com/api/v10" {
        return "wss://gateway.discord.gg/?v=10&encoding=json".into();
    }

    if let Some(host) = base.strip_prefix("https://") {
        return format!("wss://{host}");
    }

    if let Some(host) = base.strip_prefix("http://") {
        return format!("ws://{host}");
    }

    base.into()
}

fn chunks(text: &str, limit: usize) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut current = String::new();

    for character in text.chars() {
        current.push(character);

        if current.chars().count() == limit {
            chunks.push(std::mem::take(&mut current));
        }
    }

    if !current.is_empty() || chunks.is_empty() {
        chunks.push(current);
    }

    chunks
}

/// The `message_reference.type` of a forwarded message, which is not a reply.
const FORWARD: u64 = 1;

/// The message a reply references; one from another conversation keeps only its identity.
fn reference(value: &Value, channel: &str) -> Option<Reply> {
    let reference = &value["message_reference"];
    let referenced = &value["referenced_message"];
    let local = |item: &Value| item["channel_id"].as_str().is_none_or(|id| id == channel);

    if local(reference) && local(referenced) {
        Reply::from_parts(
            &reference["message_id"],
            &referenced["author"]["id"],
            referenced["content"].as_str(),
        )
    } else {
        Reply::from_parts(
            &reference["message_id"],
            &Value::Null,
            Some("[Referenced message is outside this conversation.]"),
        )
    }
}

fn normalize(value: &serde_json::Value) -> Option<serde_json::Value> {
    if value["author"]["bot"].as_bool() == Some(true) {
        return None;
    }

    let message_id = value["id"].as_str()?;
    let channel = value["channel_id"].as_str()?;
    let forwarded = value["message_reference"]["type"].as_u64() == Some(FORWARD);

    let text = value["content"]
        .as_str()
        .filter(|text| !text.is_empty())
        .or_else(|| {
            forwarded
                .then(|| value["message_snapshots"][0]["message"]["content"].as_str())
                .flatten()
        })
        .unwrap_or_default();

    let mut content = Vec::new();

    if !text.is_empty() {
        content.push(json!({"kind": "text", "text": text}));
    }

    if let Some(attachments) = value["attachments"].as_array() {
        for attachment in attachments {
            let Some(id) = attachment["id"].as_str().filter(|value| snowflake(value)) else {
                continue;
            };

            let uri = format!("discord://attachment/{channel}/{message_id}/{id}");
            let mime = attachment["content_type"].as_str();
            let voice = attachment["flags"].as_u64().is_some_and(|flags| flags & (1 << 13) != 0);

            let kind = if voice || mime.is_some_and(|value| value.starts_with("audio/")) {
                "audio"
            } else if mime.is_some_and(|value| value.starts_with("image/")) {
                "image"
            } else {
                "file"
            };

            if kind == "image" {
                content.push(
                    json!({"kind": kind, "uri": uri, "alt": attachment["description"].as_str()}),
                );
            } else if kind == "audio" {
                content.push(json!({"kind": kind, "uri": uri, "mime": mime}));
            } else {
                content.push(json!({"kind": kind, "uri": uri, "name": attachment["filename"].as_str().unwrap_or("attachment"), "mime": mime}));
            }
        }
    }

    for item in value["sticker_items"].as_array().into_iter().flatten().take(3) {
        let name = item["name"].as_str().unwrap_or("sticker");

        match sticker(item) {
            Some((id, ..)) => content.push(json!({"kind": "image", "uri": format!("discord://attachment/{channel}/{message_id}/{id}"), "alt": format!("Sticker {name}")})),
            None => content.push(json!({"kind": "text", "text": format!("[Sticker {name} omitted because animated Lottie stickers are not read.]")})),
        }
    }

    let previews = previews(value).len();

    for index in 0..previews {
        content.push(json!({"kind": "image", "uri": format!("discord://attachment/{channel}/{message_id}/e{index}"), "alt": "Link preview"}));
    }

    if previews == 0 && gif_link(text) {
        content.push(json!({"kind": "image", "uri": format!("discord://attachment/{channel}/{message_id}/e0"), "alt": "GIF, first frame only"}));
    }

    if content.is_empty() {
        return None;
    }

    let thread = value["thread_id"]
        .as_str()
        .or_else(|| value["thread"]["id"].as_str())
        .or_else(|| matches!(value["channel_type"].as_u64(), Some(10..=12)).then_some(channel))
        .or_else(|| matches!(value["type"].as_u64(), Some(11 | 12)).then(|| channel));

    Some(json!({
        "id": message_id,
        "reply": if forwarded { None } else { reference(value, channel) },
        "chat": channel,
        "kind": if value["guild_id"].is_string() { "guild" } else { "private" },
        "private": !value["guild_id"].is_string(),
        "thread": thread,
        "topic": thread,
        "sender": value["author"]["id"],
        "roles": value["member"]["roles"],
        "text": text,
        "content": content,
    }))
}

fn remember_attachments(value: &Value, attachments: &mut BTreeMap<String, Attachment>) {
    let expires = Instant::now() + ATTACHMENT_TTL;

    for item in value["sticker_items"].as_array().into_iter().flatten() {
        if let Some((id, name, extension)) = sticker(item) {
            let url = format!("https://media.discordapp.net/stickers/{id}.{extension}");

            let name =
                safe_name(&format!("{name}.{extension}")).unwrap_or_else(|| "sticker".into());

            let mime = Some(format!("image/{extension}"));

            attachments.insert(id.into(), Attachment { url, name, mime, size: None, expires });
        }
    }

    if let Some(message) = value["id"].as_str() {
        for (index, url) in previews(value).into_iter().enumerate() {
            let attachment = Attachment {
                url: url.into(),
                name: "preview.bin".into(),
                mime: None,
                size: None,
                expires,
            };

            attachments.insert(format!("{message}-e{index}"), attachment);
        }
    }

    let Some(values) = value["attachments"].as_array() else {
        prune(attachments);
        return;
    };

    for value in values {
        let Some(id) = value["id"].as_str().filter(|value| snowflake(value)) else {
            continue;
        };

        let Some(url) = value["url"].as_str().filter(|value| discord_media_url(value)) else {
            continue;
        };

        let name = value["filename"]
            .as_str()
            .and_then(safe_name)
            .unwrap_or_else(|| "attachment.bin".into());

        let mime = value["content_type"].as_str().map(str::to_owned);
        let size = value["size"].as_u64().and_then(|value| usize::try_from(value).ok());

        attachments.insert(id.into(), Attachment { url: url.into(), name, mime, size, expires });
    }

    prune(attachments);
}

fn prune(attachments: &mut BTreeMap<String, Attachment>) {
    while attachments.len() > ATTACHMENTS {
        let Some(oldest) =
            attachments.iter().min_by_key(|(_, value)| value.expires).map(|(id, _)| id.clone())
        else {
            break;
        };

        attachments.remove(&oldest);
    }
}

/// Turns a native application command into the same text a user could type.
fn command(value: &Value) -> Option<Value> {
    let id = value["id"].as_str().filter(|id| snowflake(id))?;
    let channel = value["channel_id"].as_str().filter(|id| snowflake(id))?;
    let name = value["data"]["name"].as_str().and_then(krabb_core::slash::find)?.name;
    let token = value["token"].as_str().filter(|token| interaction_token(token))?;
    let sender = value["member"]["user"]["id"].as_str().or_else(|| value["user"]["id"].as_str())?;

    let arguments = value["data"]["options"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|option| option["name"] == "arguments")
        .and_then(|option| option["value"].as_str())
        .filter(|text| text.len() <= 512 && !text.chars().any(char::is_control))
        .unwrap_or_default();

    let text =
        if arguments.is_empty() { format!("/{name}") } else { format!("/{name} {arguments}") };

    // Match the message path so a command in a thread reaches that thread's conversation.
    let thread = matches!(value["channel"]["type"].as_u64(), Some(10..=12)).then_some(channel);

    Some(json!({
        "id": id,
        "chat": channel,
        "kind": if value["guild_id"].is_string() { "guild" } else { "private" },
        "private": !value["guild_id"].is_string(),
        "thread": thread,
        "topic": thread,
        "sender": sender,
        "roles": value["member"]["roles"],
        "text": text,
        "content": [{"kind": "text", "text": text}],
        "addressed": true,
        "command": true,
        "callback_id": id,
        "callback_token": token,
    }))
}

fn interaction_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= 512
        && token.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._~-".contains(&byte))
}

fn normalize_interaction(value: &Value) -> Option<Value> {
    if value["type"].as_u64() == Some(2) {
        return command(value);
    }

    if value["type"].as_u64() != Some(3) {
        return None;
    }

    let id = value["id"].as_str()?;

    let channel = value["channel_id"].as_str()?;

    if !snowflake(id) || !snowflake(channel) {
        return None;
    }

    let data = value["data"]["custom_id"].as_str()?;

    if !custom_id(data) {
        return None;
    }

    let token = value["token"].as_str().filter(|token| interaction_token(token))?;

    let sender = value["member"]["user"]["id"].as_str().or_else(|| value["user"]["id"].as_str())?;

    let roles = value["member"]["roles"].as_array().cloned().unwrap_or_default();

    Some(json!({
        "id": id,
        "kind": "callback",
        "chat": channel,
        "private": value["guild_id"].is_null(),
        "thread": null,
        "topic": null,
        "sender": sender,
        "roles": roles,
        "text": "",
        "content": [],
        "callback_id": id,
        "data": data,
        "callback_token": token,
    }))
}

enum Action {
    Event(Option<Value>),
    Heartbeat(Value),
    Reconnect,
    Reject { resumable: bool },
    Ignore,
}

fn action(value: &Value) -> Action {
    match value["op"].as_u64() {
        Some(0) if value["t"] == "MESSAGE_CREATE" => Action::Event(normalize(&value["d"])),

        Some(0) if value["t"] == "INTERACTION_CREATE" => {
            Action::Event(normalize_interaction(&value["d"]))
        }

        Some(1) => Action::Heartbeat(value["d"].clone()),
        Some(7) => Action::Reconnect,
        Some(9) => Action::Reject { resumable: value["d"].as_bool().unwrap_or(false) },
        _ => Action::Ignore,
    }
}

fn response_body(
    status: reqwest::StatusCode,
    body: serde_json::Value,
) -> krabb_core::Result<serde_json::Value> {
    if !status.is_success() {
        return Err(krabb_core::Error::Denied(format!(
            "Discord rejected the request: {}.",
            body["message"].as_str().unwrap_or("unknown error")
        )));
    }

    Ok(body)
}

#[cfg(test)]
mod tests {
    #[test]
    fn media_cache_reserves_bytes_and_files_preserving_pinned_images() {
        krabb_test::cache::check(super::reserve_media);
    }

    mod logging;

    mod recovery;

    mod delivery;

    mod replies;

    use super::{
        Action, BODY_LIMIT, GatewayState, Operation, acknowledge, action, approval_request, call,
        call_with, chunks, collect, custom_id, discord_media_url, edit_request, edit_requests,
        gateway_url, heartbeat, intents, load_cursor_at, load_dispatches_at, local_media,
        media_root, normalize, normalize_interaction, operation, prepare_gateway_value,
        queued_dispatch, remember_attachments, response_body, safe_name, save_cursor_at,
        save_dispatches_at, snowflake, stage_event,
    };

    use futures_util::{SinkExt, StreamExt};
    use krabb_core::types::Request;
    use serde_json::json;

    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
        sync::Mutex as AsyncMutex,
        time::{Duration, Instant},
    };

    use tokio_tungstenite::tungstenite::Message;
    use tokio_tungstenite::{WebSocketStream, accept_async};

    async fn loopback_listener() -> Option<TcpListener> {
        match TcpListener::bind("127.0.0.1:0").await {
            Ok(listener) => Some(listener),
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => None,
            Err(error) => panic!("Could not bind the Discord test listener: {error}."),
        }
    }

    #[test]
    fn parses_provider_responses() {
        assert_eq!(response_body(reqwest::StatusCode::OK, json!({"id": "1"})).unwrap()["id"], "1");
        assert!(response_body(reqwest::StatusCode::UNAUTHORIZED, json!({"message":"no"})).is_err());
        assert!(super::credential().is_err());
        assert!(super::keyring("discord").is_none());
    }

    #[test]
    fn normalizes_stickers_and_link_previews() {
        let message = json!({
            "id": "1",
            "channel_id": "2",
            "content": "",
            "author": {"id": "3", "bot": false},
            "sticker_items": [
                {"id": "5", "name": "wave", "format_type": 1},
                {"id": "6", "name": "dance", "format_type": 3}
            ],
            "embeds": [
                {"type": "rich"},
                {"type": "gifv", "thumbnail": {"url": "https://media.tenor.com/a.png", "proxy_url": "https://images-ext-1.discordapp.net/external/a.png"}}
            ]
        });

        assert_eq!(
            normalize(&message).unwrap()["content"],
            json!([
                {"kind": "image", "uri": "discord://attachment/2/1/5", "alt": "Sticker wave"},
                {"kind": "text", "text": "[Sticker dance omitted because animated Lottie stickers are not read.]"},
                {"kind": "image", "uri": "discord://attachment/2/1/e0", "alt": "Link preview"}
            ])
        );

        let mut attachments = std::collections::BTreeMap::new();

        remember_attachments(&message, &mut attachments);

        assert_eq!(attachments["5"].url, "https://media.discordapp.net/stickers/5.png");
        assert_eq!(attachments["1-e0"].url, "https://images-ext-1.discordapp.net/external/a.png");
        assert!(!attachments.contains_key("6"));

        let link = json!({"id":"7","channel_id":"2","content":"https://tenor.com/view/peak-123","author":{"id":"3","bot":false}});

        assert_eq!(
            normalize(&link).unwrap()["content"][1],
            json!({"kind": "image", "uri": "discord://attachment/2/7/e0", "alt": "GIF, first frame only"})
        );

        assert!(super::proxied("https://images-ext-2.discordapp.net/external/a.png"));
        assert!(!super::proxied("https://images-ext-.discordapp.net/a.png"));
        assert!(!super::proxied("https://images-ext-1.discordapp.net.evil.com/a.png"));
        assert!(!super::proxied("http://images-ext-1.discordapp.net/a.png"));
        assert!(!super::proxied("https://cdn.discordapp.com/a.png"));

        assert!(super::embed("e0") && !super::embed("e10") && !super::embed("e"));
    }

    #[test]
    fn normalizes_gateway_messages() {
        let message =
            json!({"id":"1","channel_id":"2","content":"hello","author":{"id":"3","bot":false}});

        assert_eq!(normalize(&message).unwrap()["chat"], "2");

        let attachment = json!({"id":"1","channel_id":"2","content":"","attachments":[{"id":"4","url":"https://cdn.discordapp.com/a.png","content_type":"image/png","filename":"a.png"}],"author":{"id":"3","bot":false}});

        assert_eq!(normalize(&attachment).unwrap()["content"][0]["kind"], "image");

        assert_eq!(
            normalize(&attachment).unwrap()["content"][0]["uri"],
            "discord://attachment/2/1/4"
        );

        let file = json!({"id":"2","channel_id":"2","guild_id":"9","content":"","thread":{"id":"thread"},"attachments":[{"id":"5","url":"https://cdn.discordapp.com/a.txt","content_type":"text/plain","filename":"a.txt"}],"author":{"id":"3","bot":false}});
        let normalized = normalize(&file).unwrap();

        assert_eq!(normalized["kind"], "guild");
        assert_eq!(normalized["private"], false);
        assert_eq!(normalized["thread"], "thread");
        assert_eq!(normalized["topic"], "thread");
        assert_eq!(normalized["content"][0]["kind"], "file");

        let voice = json!({"id":"6","channel_id":"2","content":"","attachments":[{"id":"7","url":"https://cdn.discordapp.com/a.ogg","content_type":"audio/ogg","filename":"a.ogg"}],"author":{"id":"3","bot":false}});

        assert_eq!(normalize(&voice).unwrap()["content"][0]["kind"], "audio");

        let thread = json!({"id":"3","channel_id":"thread","channel_type":11,"content":"inside","guild_id":"9","author":{"id":"3","bot":false}});

        assert_eq!(normalize(&thread).unwrap()["thread"], "thread");
        assert!(normalize(&json!({"channel_id":"2","content":"hi"})).is_none());

        assert!(
            normalize(&json!({"id":"1","channel_id":"2","content":"hello","author":{"bot":true}}))
                .is_none()
        );

        assert!(normalize(&json!({"id":"1","channel_id":"2","content":""})).is_none());
        assert_eq!(intents(), 37_377);

        assert_eq!(
            gateway_url("https://discord.com/api/v10"),
            "wss://gateway.discord.gg/?v=10&encoding=json"
        );

        assert_eq!(gateway_url("https://example.test"), "wss://example.test");
        assert_eq!(gateway_url("http://127.0.0.1:1"), "ws://127.0.0.1:1");
    }

    #[test]
    fn classifies_gateway_events() {
        assert!(matches!(
            action(
                &json!({"op":0,"t":"MESSAGE_CREATE","d":{"id":"1","channel_id":"2","content":"hi","author":{"id":"3"}}})
            ),
            Action::Event(Some(_))
        ));

        assert!(matches!(
            action(&json!({"op":0,"t":"MESSAGE_CREATE","d":{}})),
            Action::Event(None)
        ));

        assert!(matches!(
            action(
                &json!({"op":0,"t":"INTERACTION_CREATE","d":{"type":3,"id":"1","channel_id":"2","token":"token","data":{"custom_id":"allow"},"user":{"id":"3"}}})
            ),
            Action::Event(Some(_))
        ));

        assert!(matches!(
            action(&json!({"op":1,"d":null})),
            Action::Heartbeat(serde_json::Value::Null)
        ));

        assert!(matches!(action(&json!({"op":7})), Action::Reconnect));
        assert!(matches!(action(&json!({"op":9,"d":true})), Action::Reject { resumable: true }));
        assert!(matches!(action(&json!({"op":9,"d":false})), Action::Reject { resumable: false }));
        assert!(matches!(action(&json!({"op":11})), Action::Ignore));
    }

    #[test]
    fn prepares_channel_operations() {
        assert!(matches!(
            operation("send", &json!({"channel": "1", "text": "hello"})).unwrap(),
            Some(Operation::Send { channel, text, content })

                if channel == "1" && text == "hello" && content.is_empty()
        ));

        assert!(matches!(
            operation("edit", &json!({"channel": "1", "message": "2", "text": "hello"}))
                .unwrap(),
            Some(Operation::Edit { channel, message_id, text })

                if channel == "1" && message_id == "2" && text == "hello"
        ));

        assert!(matches!(
            operation(
                "approval",
                &json!({"channel": "1", "text": "Approve write?", "approve": "allow", "deny": "deny"})
            )
            .unwrap(),
            Some(Operation::Approval { channel, text, approve, deny, always: None })

                if channel == "1" && text == "Approve write?" && approve == "allow" && deny == "deny"
        ));

        let lasting =
            json!({"channel": "1", "text": "Run?", "approve": "a", "deny": "d", "always": "l"});

        assert!(matches!(
            operation("approval", &lasting).unwrap(),
            Some(Operation::Approval { always: Some(always), .. }) if always == "l"
        ));

        let spaced =
            json!({"channel": "1", "text": "Run?", "approve": "a", "deny": "d", "always": "a b"});

        assert!(operation("approval", &spaced).is_err());

        assert!(matches!(
            operation("callback", &json!({"id": "1", "text": "Denied."})).unwrap(),
            Some(Operation::Callback { id, text }) if id == "1" && text == "Denied."
        ));

        assert!(matches!(operation("poll", &json!({})).unwrap(), Some(Operation::Poll(25))));

        assert!(matches!(
            operation("poll", &json!({"wait_seconds": 1})).unwrap(),
            Some(Operation::Poll(1))
        ));

        assert!(matches!(
            operation("ack", &json!({"sequence": 7})).unwrap(),
            Some(Operation::Ack(7))
        ));

        assert!(operation("send", &json!({})).is_err());
        assert!(operation("send", &json!({"channel": "1"})).is_err());
        assert!(operation("edit", &json!({"channel": "x", "message": "2", "text": "hi"})).is_err());
        assert!(operation("edit", &json!({"channel": "1", "message": "2", "text": ""})).is_err());

        assert!(
            operation("edit", &json!({"channel": "1", "message": "2", "text": "x".repeat(2_001)}))
                .is_ok()
        );

        assert!(operation("ack", &json!({})).is_err());

        assert!(operation(
            "approval",
            &json!({"channel": "1", "text": "Approve?", "approve": "x".repeat(101), "deny": "deny"})
        )
        .is_err());

        assert!(operation("callback", &json!({"id": "invalid"})).is_err());
        assert!(operation("unknown", &json!({})).unwrap().is_none());
    }

    #[test]
    fn approvals_show_text_literally_without_mentions_and_fit_one_message() {
        let body = approval_request("Reason: @everyone *now*\nrm -rf ||x||", "a", "d").unwrap();

        assert_eq!(body["content"], "Reason: \\@everyone \\*now\\*\nrm \\-rf \\|\\|x\\|\\|");
        assert_eq!(body["allowed_mentions"], json!({"parse": []}));

        let dashes = "-".repeat(1_500);
        let fenced = approval_request(&dashes, "a", "d").unwrap();

        assert_eq!(fenced["content"], format!("```\n{dashes}\n```"));
        assert!(approval_request(&"-".repeat(1_995), "a", "d").is_err());
        assert!(approval_request(&format!("```{}", "-".repeat(1_100)), "a", "d").is_err());
    }

    #[test]
    fn prepares_approval_controls_and_normalizes_interactions() {
        let body = approval_request("Approve write?", "approve-token", "deny-token").unwrap();

        assert_eq!(body["content"], "Approve write?");
        assert_eq!(body["components"][0]["type"], 1);
        assert_eq!(body["components"][0]["components"][0]["label"], "Approve");
        assert_eq!(body["components"][0]["components"][0]["custom_id"], "approve-token");
        assert_eq!(body["components"][0]["components"][1]["label"], "Deny");
        assert_eq!(body["components"][0]["components"][1]["custom_id"], "deny-token");
        assert!(approval_request("Approve?", "same", "same").is_err());

        let event = normalize_interaction(&json!({
            "type": 3,
            "id": "10",
            "channel_id": "20",
            "guild_id": "30",
            "token": "interaction-secret",
            "data": {"custom_id": "approve-token"},
            "member": {"user": {"id": "40"}, "roles": ["50"]}
        }))
        .unwrap();

        assert_eq!(event["kind"], "callback");
        assert_eq!(event["id"], "10");
        assert_eq!(event["chat"], "20");
        assert_eq!(event["sender"], "40");
        assert_eq!(event["roles"], json!(["50"]));
        assert_eq!(event["data"], "approve-token");
        assert_eq!(event["callback_token"], "interaction-secret");
        assert!(normalize_interaction(&json!({"type": 2})).is_none());

        let command = normalize_interaction(&json!({
            "type": 2,
            "id": "11",
            "channel_id": "21",
            "token": "command-secret",
            "data": {"name": "model", "options": [{"name": "arguments", "type": 3, "value": "list"}]},
            "user": {"id": "41"}
        }))
        .unwrap();

        assert_eq!(
            (command["text"].as_str(), command["sender"].as_str()),
            (Some("/model list"), Some("41"))
        );

        assert_eq!(
            (&command["private"], &command["addressed"], &command["command"]),
            (&json!(true), &json!(true), &json!(true))
        );

        assert_eq!(command["content"][0]["text"], "/model list");
        assert_eq!(command["callback_token"], "command-secret");

        let bare = json!({"type": 2, "id": "12", "channel_id": "22", "guild_id": "32",
            "token": "t", "data": {"name": "status"}, "member": {"user": {"id": "42"}}});

        assert_eq!(normalize_interaction(&bare).unwrap()["text"], "/status");
        assert!(normalize_interaction(&bare).unwrap()["thread"].is_null());

        let threaded = json!({"type": 2, "id": "12", "channel_id": "22", "guild_id": "32",
            "channel": {"id": "22", "type": 11}, "token": "t", "data": {"name": "status"},
            "member": {"user": {"id": "42"}}});

        let threaded = normalize_interaction(&threaded).unwrap();

        assert_eq!((&threaded["thread"], &threaded["topic"]), (&json!("22"), &json!("22")));

        for invalid in [
            json!({"type": 2, "id": "12", "channel_id": "22", "token": "t", "data": {"name": "launch"}, "user": {"id": "42"}}),
            json!({"type": 2, "id": "12", "channel_id": "22", "token": "bad token", "data": {"name": "status"}, "user": {"id": "42"}}),
            json!({"type": 2, "id": "12", "channel_id": "22", "token": "t", "data": {"name": "status"}}),
        ] {
            assert!(normalize_interaction(&invalid).is_none(), "{invalid}");
        }

        let menu = super::menu();

        assert_eq!(
            menu.as_array().unwrap().len(),
            krabb_core::slash::SPECS.iter().filter(|spec| spec.channel()).count()
        );

        assert!(menu.as_array().unwrap().iter().all(|command| command["name"] != "schedule"));

        assert!(menu.as_array().unwrap().iter().all(|command| {
            let options = command["options"].as_array().unwrap();

            command["description"].as_str().unwrap().len() <= 100
                && options.iter().all(|option| {
                    let description = option["description"].as_str().unwrap();

                    (1..=100).contains(&description.len())
                })
        }));

        let status = menu.as_array().unwrap().iter().find(|command| command["name"] == "status");

        assert_eq!(status.unwrap()["options"], json!([]));

        assert!(
            normalize_interaction(&json!({
                "type": 3,
                "id": "10",
                "channel_id": "20",
                "token": "interaction-secret",
                "data": {"custom_id": "invalid custom id"},
                "user": {"id": "40"}
            }))
            .is_none()
        );
    }

    #[test]
    fn prepares_message_edits() {
        let (method, url, body) = edit_request("https://discord.test/api/v10", "1", "2", "hello");

        assert_eq!(method, reqwest::Method::PATCH);
        assert_eq!(url, "https://discord.test/api/v10/channels/1/messages/2");
        assert_eq!(body, json!({"content": "hello"}));

        let requests =
            edit_requests("https://discord.test/api/v10", "1", "2", &"x".repeat(2_001)).unwrap();

        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].0, reqwest::Method::PATCH);
        assert_eq!(requests[0].2["content"].as_str().unwrap().len(), 2_000);
        assert_eq!(requests[1].0, reqwest::Method::POST);
        assert_eq!(requests[1].1, "https://discord.test/api/v10/channels/1/messages");
        assert_eq!(requests[1].2["content"], "x");
        assert!(edit_requests("https://discord.test/api/v10", "1", "2", "").is_err());
    }

    #[test]
    fn persists_gateway_cursor() {
        let path = std::env::temp_dir().join(format!(
            "krabb-discord-cursor-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));

        assert_eq!(load_cursor_at(&path), (None, None));

        std::fs::write(&path, "{}").unwrap();

        assert_eq!(load_cursor_at(&path), (None, None));

        save_cursor_at(&path, Some(7), Some("session")).unwrap();

        assert_eq!(load_cursor_at(&path), (Some(7), Some("session".into())));

        std::fs::write(&path, "not json").unwrap();

        assert_eq!(load_cursor_at(&path), (None, None));

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn persists_queued_gateway_dispatches() {
        let path = std::env::temp_dir().join(format!(
            "krabb-discord-dispatches-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));

        let dispatches = [json!({"op": 0, "t": "MESSAGE_CREATE", "s": 7})].into();

        assert!(load_dispatches_at(&path).is_empty());

        save_dispatches_at(&path, &dispatches).unwrap();

        assert_eq!(load_dispatches_at(&path), dispatches);

        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn keeps_queued_gateway_dispatch_when_cursor_persistence_fails() {
        let dispatch = json!({
            "op": 0,
            "t": "MESSAGE_CREATE",
            "s": 7,
            "d": {
                "id": "1",
                "channel_id": "2",
                "content": "hello",
                "author": {"id": "3", "bot": false}
            }
        });

        let mut state = GatewayState {
            sequence: Some(6),
            session_id: Some("session".into()),
            queued_dispatches: [dispatch.clone()].into(),
            ..Default::default()
        };

        let result = queued_dispatch(&mut state, |sequence, session_id| {
            assert_eq!(sequence, Some(6));
            assert_eq!(session_id, Some("session"));

            Err(krabb_core::Error::Denied("cursor write failed".into()))
        });

        assert!(result.is_err());
        assert_eq!(state.queued_dispatches.front(), Some(&dispatch));
        assert_eq!(state.pending_sequence, None);
        assert_eq!(state.session_id.as_deref(), Some("session"));

        let event = queued_dispatch(&mut state, |_, _| Ok(())).unwrap().unwrap();

        assert_eq!(event["gateway_sequence"], 7);
        assert_eq!(state.queued_dispatches.front(), Some(&dispatch));
        assert_eq!(state.pending_sequence, Some(7));
    }

    #[tokio::test]
    async fn acknowledges_only_the_pending_gateway_event() {
        let state = AsyncMutex::new(GatewayState {
            socket: None,
            interval: Duration::from_secs(45),
            next_heartbeat: Instant::now(),
            heartbeat_pending: false,
            sequence: Some(6),
            session_id: Some("session".into()),
            pending_sequence: Some(7),
            pending_event: None,
            queued_dispatches: Default::default(),
            pending_from_queue: false,
            interactions: Default::default(),
            attachments: Default::default(),
        });

        assert_eq!(acknowledge(&state, 7).await.unwrap()["acknowledged"], true);
        assert_eq!(acknowledge(&state, 7).await.unwrap()["acknowledged"], true);
        assert!(acknowledge(&state, 6).await.is_err());
    }

    #[test]
    fn stages_gateway_sequences_for_host_acknowledgement() {
        let mut pending = None;
        let event = stage_event(Some(json!({"id": "1"})), Some(2), &mut pending).unwrap().unwrap();

        assert_eq!(event["gateway_sequence"], 2);
        assert_eq!(pending, Some(2));
        assert!(stage_event(None, Some(3), &mut pending).unwrap().is_none());
        assert!(stage_event(Some(json!({"id": "1"})), None, &mut pending).is_err());
    }

    #[test]
    fn records_gateway_ready_and_sequences() {
        let mut sequence = None;
        let mut session_id = None;
        let mut pending = None;
        let ready = json!({"op": 0, "t": "READY", "s": 1, "d": {"session_id": "session"}});

        assert!(matches!(
            prepare_gateway_value(&ready, &mut sequence, &mut session_id, None, &mut pending)
                .unwrap(),
            Action::Ignore
        ));

        assert_eq!(sequence, Some(1));
        assert_eq!(session_id.as_deref(), Some("session"));

        let message = json!({
            "op": 0,
            "t": "MESSAGE_CREATE",
            "s": 2,
            "d": {"id": "1", "channel_id": "2", "content": "hi", "author": {"id": "3"}}
        });

        assert!(matches!(
            prepare_gateway_value(&message, &mut sequence, &mut session_id, None, &mut pending)
                .unwrap(),
            Action::Event(Some(_))
        ));

        assert_eq!(pending, Some(2));
    }

    #[test]
    fn validates_gateway_hello() {
        // Discord heartbeat interval: 45,000 milliseconds (45 seconds).
        let message =
            Message::Text(json!({"op":10,"d":{"heartbeat_interval":45000}}).to_string().into());

        assert_eq!(heartbeat(&message).unwrap(), 45000);

        let bad = Message::Text(json!({"op":0,"d":{}}).to_string().into());

        assert!(heartbeat(&bad).is_err());

        let zero = Message::Text(json!({"op":10,"d":{"heartbeat_interval":0}}).to_string().into());

        assert!(heartbeat(&zero).is_err());

        let invalid = Message::Text("not json".into());

        assert!(heartbeat(&invalid).is_err());
    }

    #[test]
    fn covers_gateway_helpers_and_control_actions() {
        assert_eq!(super::cursor_version(), 1);

        assert_eq!(
            gateway_url("https://discord.com/api/v10"),
            "wss://gateway.discord.gg/?v=10&encoding=json"
        );

        assert_eq!(gateway_url("https://gateway.example"), "wss://gateway.example");
        assert_eq!(gateway_url("http://gateway.example"), "ws://gateway.example");
        assert_eq!(gateway_url("gateway.example"), "gateway.example");

        assert!(matches!(
            action(&json!({"op": 1, "d": {"heartbeat": true}})),
            Action::Heartbeat(_)
        ));

        assert!(matches!(action(&json!({"op": 7})), Action::Reconnect));
        assert!(matches!(action(&json!({"op": 9, "d": true})), Action::Reject { resumable: true }));
        assert!(matches!(action(&json!({"op": 42})), Action::Ignore));
        assert_eq!(chunks("𝄞ab", 2), vec!["𝄞a", "b"]);
    }

    #[tokio::test]
    async fn validates_channel_calls() {
        let client = reqwest::Client::new();

        assert!(
            call_with(&client, 1, "unknown".into(), json!({}), "secret", "http://127.0.0.1:1")
                .await
                .unwrap()
                .is_none()
        );

        assert!(
            call_with(&client, 1, "poll".into(), json!({}), "secret", "http://127.0.0.1:1")
                .await
                .is_err()
        );

        assert!(
            call_with(&client, 1, "send".into(), json!({}), "secret", "http://127.0.0.1:1")
                .await
                .is_err()
        );

        assert!(
            call_with(
                &client,
                1,
                "send".into(),
                json!({"channel":"1"}),
                "secret",
                "http://127.0.0.1:1"
            )
            .await
            .is_err()
        );

        assert!(
            call_with(
                &client,
                1,
                "send".into(),
                json!({"channel":"1","text":"hi"}),
                "bad\nvalue",
                "http://127.0.0.1:1"
            )
            .await
            .is_err()
        );

        let note =
            Request::Note { jsonrpc: "2.0".into(), method: "send".into(), params: json!({}) };

        assert!(call(&client, note).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn receives_and_acknowledges_a_gateway_event() {
        let Some(listener) = loopback_listener().await else {
            return;
        };

        let address = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket: WebSocketStream<_> = accept_async(stream).await.unwrap();
            socket
                .send(Message::Text(
                    json!({"op":10,"d":{"heartbeat_interval":1000}}).to_string().into(),
                ))
                .await
                .unwrap();
            let _ = socket.next().await.unwrap().unwrap();
            socket
                .send(Message::Text(
                    json!({
                        "op":0,
                        "t":"MESSAGE_CREATE",
                        "s":1,
                        "d":{"id":"10","channel_id":"20","content":"hello","author":{"id":"30","bot":false}}
                    })
                    .to_string()
                    .into(),
                ))
                .await
                .unwrap();
        });

        let state = AsyncMutex::new(GatewayState::default());

        let events =
            super::gateway(&state, "token", 2, &format!("http://{address}")).await.unwrap();

        assert_eq!(events["events"][0]["text"], "hello");
        assert_eq!(events["events"][0]["gateway_sequence"], 1);
        assert_eq!(acknowledge(&state, 1).await.unwrap()["acknowledged"], true);

        server.await.unwrap();
    }

    #[tokio::test]
    async fn receives_approval_callbacks_while_a_gateway_event_is_pending() {
        let Some(listener) = loopback_listener().await else {
            return;
        };

        let address = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket: WebSocketStream<_> = accept_async(stream).await.unwrap();
            socket
                .send(Message::Text(
                    json!({"op":10,"d":{"heartbeat_interval":1000}}).to_string().into(),
                ))
                .await
                .unwrap();

            let _ = socket.next().await.unwrap().unwrap();
            socket
                .send(Message::Text(
                    json!({
                        "op":0,
                        "t":"MESSAGE_CREATE",
                        "s":7,
                        "d":{"id":"10","channel_id":"20","content":"pending","author":{"id":"30","bot":false}}
                    })
                    .to_string()
                    .into(),
                ))
                .await
                .unwrap();
            socket
                .send(Message::Text(
                    json!({
                        "op":0,
                        "t":"INTERACTION_CREATE",
                        "s":8,
                        "d":{"type":3,"id":"11","channel_id":"20","token":"interaction-token","data":{"custom_id":"approve-token"},"user":{"id":"30"}}
                    })
                    .to_string()
                    .into(),
                ))
                .await
                .unwrap();
            socket
                .send(Message::Text(
                    json!({
                        "op":0,
                        "t":"MESSAGE_CREATE",
                        "s":9,
                        "d":{"id":"12","channel_id":"20","content":"queued","author":{"id":"30","bot":false}}
                    })
                    .to_string()
                    .into(),
                ))
                .await
                .unwrap();
        });

        let state = AsyncMutex::new(GatewayState::default());
        let base = format!("http://{address}");
        let pending = super::gateway(&state, "token", 2, &base).await.unwrap();

        assert_eq!(pending["events"][0]["gateway_sequence"], 7);

        let callback = super::gateway(&state, "token", 2, &base).await.unwrap();

        assert_eq!(callback["events"][0]["text"], "pending");
        assert_eq!(callback["events"][0]["gateway_sequence"], 7);
        assert_eq!(callback["events"][1]["kind"], "callback");
        assert!(callback["events"][1].get("gateway_sequence").is_none());

        let queued = super::gateway(&state, "token", 2, &base).await.unwrap();

        assert_eq!(queued["events"][0]["text"], "pending");

        {
            let state = state.lock().await;

            assert_eq!(state.sequence, None);
            assert_eq!(state.pending_sequence, Some(7));
            assert_eq!(state.queued_dispatches.len(), 1);
        }

        assert_eq!(super::acknowledge(&state, 7).await.unwrap()["acknowledged"], true);

        let queued = super::gateway(&state, "token", 2, &base).await.unwrap();

        assert_eq!(queued["events"][0]["text"], "queued");
        assert_eq!(queued["events"][0]["gateway_sequence"], 9);

        server.await.unwrap();
    }

    #[tokio::test]
    async fn receives_approval_callbacks_when_the_dispatch_queue_is_full() {
        let Some(listener) = loopback_listener().await else {
            return;
        };

        let address = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket: WebSocketStream<_> = accept_async(stream).await.unwrap();
            socket
                .send(Message::Text(
                    json!({"op":10,"d":{"heartbeat_interval":100}}).to_string().into(),
                ))
                .await
                .unwrap();

            let _ = socket.next().await.unwrap().unwrap();
            let heartbeat = socket.next().await.unwrap().unwrap();

            assert_eq!(
                serde_json::from_str::<serde_json::Value>(heartbeat.to_text().unwrap()).unwrap()["op"],
                1
            );

            socket.send(Message::Text(json!({"op": 11}).to_string().into())).await.unwrap();

            socket
                .send(Message::Text(
                    json!({
                        "op":0,
                        "t":"INTERACTION_CREATE",
                        "s":8,
                        "d":{"type":3,"id":"11","channel_id":"20","token":"interaction-token","data":{"custom_id":"approve-token"},"user":{"id":"30"}}
                    })
                    .to_string()
                    .into(),
                ))
                .await
                .unwrap();
        });

        let gateway_state = super::GatewayState {
            sequence: Some(6),
            pending_sequence: Some(7),
            queued_dispatches: (0..super::PENDING_DISPATCHES)
                .map(|_| json!({"op":0,"t":"MESSAGE_CREATE"}))
                .collect(),
            ..Default::default()
        };

        let state = AsyncMutex::new(gateway_state);
        let base = format!("http://{address}");
        let callback = super::gateway(&state, "token", 2, &base).await.unwrap();

        assert_eq!(callback["events"][0]["kind"], "callback");
        assert_eq!(callback["events"][0]["callback_id"], "11");
        assert!(callback["events"][0].get("callback_token").is_none());

        let state = state.lock().await;

        assert_eq!(state.pending_sequence, Some(7));
        assert_eq!(state.queued_dispatches.len(), super::PENDING_DISPATCHES);
        assert_eq!(state.interactions["11"].token, "interaction-token");

        drop(state);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn reconnects_from_the_committed_cursor_when_the_dispatch_queue_is_full() {
        let Some(listener) = loopback_listener().await else {
            return;
        };

        let address = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket: WebSocketStream<_> = accept_async(stream).await.unwrap();
            socket
                .send(Message::Text(
                    json!({"op":10,"d":{"heartbeat_interval":1000}}).to_string().into(),
                ))
                .await
                .unwrap();

            let _ = socket.next().await.unwrap().unwrap();
            socket
                .send(Message::Text(
                    json!({
                        "op":0,
                        "t":"MESSAGE_CREATE",
                        "s":8,
                        "d":{"id":"12","channel_id":"20","content":"overflow","author":{"id":"30","bot":false}}
                    })
                    .to_string()
                    .into(),
                ))
                .await
                .unwrap();
        });

        let gateway_state = super::GatewayState {
            sequence: Some(6),
            pending_sequence: Some(7),
            queued_dispatches: (0..super::PENDING_DISPATCHES)
                .map(|_| json!({"op":0,"t":"MESSAGE_CREATE"}))
                .collect(),
            ..Default::default()
        };

        let state = AsyncMutex::new(gateway_state);
        let base = format!("http://{address}");
        let response = super::gateway(&state, "token", 2, &base).await.unwrap();

        assert!(response["events"].as_array().unwrap().is_empty());

        let state = state.lock().await;

        assert_eq!(state.sequence, Some(6));
        assert_eq!(state.pending_sequence, Some(7));
        assert_eq!(state.queued_dispatches.len(), super::PENDING_DISPATCHES);
        assert!(state.socket.is_none());

        drop(state);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn sends_edits_and_acknowledges_approvals() {
        let Some(listener) = loopback_listener().await else {
            return;
        };

        let address = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut reader = tokio::io::BufReader::new(&mut stream);
                let mut header = String::new();
                let mut length = 0;

                loop {
                    let mut line = String::new();
                    tokio::io::AsyncBufReadExt::read_line(&mut reader, &mut line).await.unwrap();

                    if line == "\r\n" {
                        break;
                    }

                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse::<usize>().unwrap();
                    }

                    header.push_str(&line);
                }

                let mut bytes = vec![0; length];
                reader.read_exact(&mut bytes).await.unwrap();
                let payload: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
                drop(reader);

                if payload.get("components").is_none() {
                    assert!(payload["content"].as_str().unwrap().starts_with("**"));
                    assert_eq!(payload["allowed_mentions"]["parse"], json!([]));
                }

                let body = br#"{"id":"1","ok":true}"#;
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all(header.as_bytes()).await.unwrap();
                stream.write_all(body).await.unwrap();
            }
        });

        let client = reqwest::Client::new();
        let base = format!("http://{address}");

        let sent = call_with(
            &client,
            1,
            "send".into(),
            json!({"channel":"1","text":"**hello**","format":"markdown"}),
            "token",
            &base,
        )
        .await
        .unwrap()
        .unwrap();

        assert_eq!(sent.result.unwrap()["ok"], true);

        let edited = call_with(
            &client,
            2,
            "edit".into(),
            json!({"channel":"1","message":"2","text":"**updated**","format":"markdown"}),
            "token",
            &base,
        )
        .await
        .unwrap()
        .unwrap();

        assert_eq!(edited.result.unwrap()["edited"]["ok"], true);

        let approval = call_with(
            &client,
            3,
            "approval".into(),
            json!({"channel":"1","text":"Approve?","approve":"yes","deny":"no"}),
            "token",
            &base,
        )
        .await
        .unwrap()
        .unwrap();

        assert_eq!(approval.result.unwrap()["ok"], true);

        server.await.unwrap();
    }

    #[tokio::test]
    async fn acknowledges_interaction_callbacks_once() {
        let Some(listener) = loopback_listener().await else {
            return;
        };

        let address = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 4096];
            let _ = stream.read(&mut request).await.unwrap();
            stream
                .write_all(
                    b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await
                .unwrap();
        });

        let state = AsyncMutex::new(GatewayState {
            socket: None,
            interval: Duration::from_secs(45),
            next_heartbeat: Instant::now(),
            heartbeat_pending: false,
            sequence: None,
            session_id: None,
            pending_sequence: None,
            pending_event: None,
            queued_dispatches: Default::default(),
            pending_from_queue: false,
            interactions: [(
                "10".into(),
                super::Interaction {
                    token: "secret".into(),
                    expires: Instant::now() + Duration::from_secs(60),
                },
            )]
            .into_iter()
            .collect(),
            attachments: Default::default(),
        });

        let value = super::callback(
            &reqwest::Client::new(),
            &state,
            "10",
            "Thanks.",
            &format!("http://{address}"),
        )
        .await
        .unwrap();

        assert_eq!(value["acknowledged"], true);

        assert!(
            super::callback(
                &reqwest::Client::new(),
                &state,
                "10",
                "Again.",
                &format!("http://{address}"),
            )
            .await
            .is_err()
        );

        server.await.unwrap();
    }

    #[tokio::test]
    async fn downloads_binary_attachments() {
        let Some(listener) = loopback_listener().await else {
            return;
        };

        let address = listener.local_addr().unwrap();
        let image = b"\x89PNG\r\n\x1a\n\xff\x00";

        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            let count = stream.read(&mut request).await.unwrap();
            let request = String::from_utf8_lossy(&request[..count]);

            assert!(request.starts_with("GET /image.png HTTP/1.1\r\n"));
            assert!(request.contains("authorization: Bot fixture-token"));
            let headers = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                image.len()
            );
            stream.write_all(headers.as_bytes()).await.unwrap();
            stream.write_all(image).await.unwrap();
        });

        let bytes = super::download(
            &reqwest::Client::new(),
            &format!("http://{address}/image.png"),
            "fixture-token",
        )
        .await
        .unwrap();

        assert_eq!(bytes, image);

        server.await.unwrap();
    }

    #[test]
    fn incoming_attachments_respect_cache_budgets() {
        let image = b"\x89PNG\r\n\x1a\n\xff\x00";
        let bytes = image.to_vec();

        for case in ["bytes", "files", "protected-bytes", "protected-files"] {
            let fixture = krabb_test::cache::WriteFixture::new(case);

            let attachment = super::Attachment {
                url: "https://cdn.discordapp.com/image.png".into(),
                name: "image.png".into(),
                mime: Some("image/png".into()),
                size: Some(bytes.len()),
                expires: tokio::time::Instant::now() + std::time::Duration::from_secs(60),
            };

            let result = super::cache_media(&fixture.root, "4", &attachment, bytes.clone());

            fixture.verify(result, "4.bin", image);
        }
    }

    #[tokio::test]
    async fn bounds_channel_bodies() {
        use futures_util::stream;

        assert_eq!(
            collect(stream::iter(vec![Ok::<_, std::io::Error>(b"ok".to_vec())])).await.unwrap(),
            b"ok"
        );

        let image = b"\x89PNG\r\n\x1a\n\xff\x00";

        let bytes =
            collect(stream::iter(vec![Ok::<_, std::io::Error>(&image[..5]), Ok(&image[5..])]))
                .await
                .unwrap();

        assert_eq!(bytes, image);

        assert!(
            collect(stream::iter(vec![Ok::<_, std::io::Error>(vec![b'x'; BODY_LIMIT + 1])]))
                .await
                .is_err()
        );
    }

    #[test]
    fn chunks_long_messages() {
        let parts = chunks(&"x".repeat(9), 4);

        assert_eq!(parts, vec!["xxxx", "xxxx", "x"]);
        assert_eq!(chunks("", 4), vec![String::new()]);
    }

    #[test]
    fn validates_media_metadata_and_identifiers() {
        assert!(super::parse_content(&json!({})).unwrap().is_empty());
        assert!(super::parse_content(&json!([{"kind": "unknown"}])).is_err());

        let too_many = (0..9).map(|_| json!({"kind": "text", "text": "x"})).collect::<Vec<_>>();

        assert!(super::parse_content(&json!(too_many)).is_err());
        assert!(discord_media_url("https://cdn.discordapp.com/files/a.png"));
        assert!(discord_media_url("https://media.discordapp.net/files/a.png"));
        assert!(!discord_media_url("http://cdn.discordapp.com/files/a.png"));
        assert!(!discord_media_url("https://example.test/files/a.png"));
        assert_eq!(safe_name("nested/file.txt").as_deref(), Some("file.txt"));
        assert!(safe_name("").is_none());
        assert!(safe_name(&"x".repeat(256)).is_none());
        assert!(snowflake("123456"));
        assert!(!snowflake(""));
        assert!(!snowflake("not-a-snowflake"));
        assert!(custom_id("approve:write"));
        assert!(!custom_id(""));
        assert!(!custom_id("not valid"));

        let mut attachments = std::collections::BTreeMap::new();

        remember_attachments(&json!({}), &mut attachments);

        remember_attachments(
            &json!({
                "attachments": [
                    {"id": "1", "url": "https://cdn.discordapp.com/a.txt", "filename": "a.txt", "content_type": "text/plain", "size": 4},
                    {"id": "invalid", "url": "https://cdn.discordapp.com/b.txt"},
                    {"id": "2", "url": "http://example.test/b.txt"}
                ]
            }),
            &mut attachments,
        );

        assert_eq!(attachments.len(), 1);
        assert_eq!(attachments["1"].name, "a.txt");

        let many = (0..257)
            .map(|id| {
                json!({
                    "id": (id + 10).to_string(),
                    "url": "https://cdn.discordapp.com/a.txt",
                    "filename": "a.txt"
                })
            })
            .collect::<Vec<_>>();

        remember_attachments(&json!({"attachments": many}), &mut attachments);

        assert_eq!(attachments.len(), 256);

        super::reserve_media(std::path::Path::new("/path/that/does/not/exist"), 0).unwrap();

        let content = json!([{"kind":"text","text":"hello"}]);

        assert!(matches!(
            operation("send", &json!({"channel":"1", "content": content})).unwrap(),
            Some(Operation::Send { content, .. }) if content.len() == 1
        ));

        assert!(operation("media", &json!({"uri":"discord://attachment/1"})).is_ok());
        assert!(operation("media", &json!({})).is_err());

        assert!(
            operation("send", &json!({"channel":"1", "content": [{"kind":"unknown"}]})).is_err()
        );

        let too_many =
            serde_json::Value::Array((0..9).map(|_| json!({"kind":"text","text":"x"})).collect());

        assert!(operation("send", &json!({"channel":"1", "content": too_many})).is_err());
        assert!(media_root().is_err());
        assert!(local_media("outside").is_err());
    }

    #[tokio::test]
    async fn refreshes_an_attachment_from_its_message_after_a_restart() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let Some(listener) = loopback_listener().await else {
            return;
        };

        let address = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(stream);
            let mut request = Vec::new();

            loop {
                let mut line = Vec::new();
                let length = reader.read_until(b'\n', &mut line).await.unwrap();

                assert_ne!(length, 0, "request ended before the header block");

                let end_of_headers = line == b"\r\n";
                request.extend_from_slice(&line);

                if end_of_headers {
                    break;
                }
            }

            let mut stream = reader.into_inner();
            let request = String::from_utf8(request).unwrap();

            assert!(request.starts_with("GET /channels/2/messages/1 HTTP/1.1\r\n"));
            let authorization = request
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(name, _)| name.eq_ignore_ascii_case("authorization"));

            assert_eq!(authorization.map(|(_, value)| value.trim()), Some("Bot test-token"));

            let body = json!({
                "id": "1",
                "channel_id": "2",
                "attachments": [{
                    "id": "4",
                    "url": "https://cdn.discordapp.com/a.png",
                    "content_type": "image/png",
                    "filename": "a.png"
                }]
            })
            .to_string();
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );

            stream.write_all(response.as_bytes()).await.unwrap();
        });

        let gateway = super::AsyncMutex::new(GatewayState::default());

        let attachment = super::refresh_attachment(
            &reqwest::Client::new(),
            &gateway,
            "2",
            "1",
            "4",
            "test-token",
            &format!("http://{address}"),
        )
        .await
        .unwrap();

        assert_eq!(attachment.url, "https://cdn.discordapp.com/a.png");
        assert_eq!(gateway.lock().await.attachments["4"].name, "a.png");

        server.await.unwrap();
    }

    #[test]
    fn rejects_invalid_interactions_and_cursors() {
        let invalid_token = json!({
            "type": 3,
            "id": "10",
            "channel_id": "20",
            "token": "bad token",
            "data": {"custom_id": "approve"},
            "user": {"id": "40"}
        });

        assert!(normalize_interaction(&invalid_token).is_none());

        let path = std::env::temp_dir().join(format!(
            "krabb-discord-invalid-cursor-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));

        std::fs::write(&path, json!({"version": 2, "sequence": 4}).to_string()).unwrap();

        assert_eq!(load_cursor_at(&path), (None, None));

        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
#[tokio::test]
async fn reconnects_when_gateway_heartbeats_are_not_acknowledged() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("loopback required");
    let base = format!("http://{}", listener.local_addr().unwrap());

    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        socket
            .send(Message::Text(
                json!({"op": 10, "d": {"heartbeat_interval": 20}}).to_string().into(),
            ))
            .await
            .unwrap();
        let _identify = socket.next().await.unwrap().unwrap();
        let heartbeat = socket.next().await.unwrap().unwrap();

        assert_eq!(serde_json::from_str::<Value>(heartbeat.to_text().unwrap()).unwrap()["op"], 1);
        // Keep the connection open, but never acknowledge its heartbeat.
        let _closed = socket.next().await;
    });

    let state = AsyncMutex::new(GatewayState::default());

    let error = timeout(Duration::from_secs(3), gateway(&state, "fixture", 2, &base))
        .await
        .unwrap()
        .unwrap_err();

    assert!(error.to_string().contains("heartbeat was not acknowledged"));
    assert!(state.lock().await.socket.is_none());

    server.await.unwrap();
}

#[cfg(test)]
#[tokio::test]
async fn check_names_the_bot_behind_the_saved_token() {
    let (base, requests) = krabb_test::http::responses(vec![
        (200, r#"{"id":"1","username":"krabb"}"#.into()),
        (401, r#"{"message":"401: Unauthorized","code":0}"#.into()),
    ])
    .await;

    let client =
        reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(3)).build().unwrap();

    let passed =
        call_with(&client, 2, "check".into(), json!({}), "fixture", &base).await.unwrap().unwrap();

    assert_eq!(passed.result.unwrap(), json!({"account": "krabb"}));
    assert!(call_with(&client, 3, "check".into(), json!({}), "fixture", &base).await.is_err());

    for request in requests.await.unwrap() {
        assert!(request.headers.starts_with("GET /users/@me"));
        assert!(request.headers.to_ascii_lowercase().contains("authorization: bot fixture"));
    }
}
