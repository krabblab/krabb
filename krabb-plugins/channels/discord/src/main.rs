#![forbid(unsafe_code)]

#[cfg(test)]
use krabb_log as _;

use krabb_core::reply::Reply;

mod events;
mod formatting;
mod gateway;
mod media;
mod operation;
mod outbound;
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
const APPROVAL_LIMIT: usize = 16 * 1024;
const MEDIA_LIMIT: usize = 4 * 1024 * 1024;
const ATTACHMENTS: usize = 256;
const MEDIA_CACHE_LIMIT: u64 = 64 * 1024 * 1024;
const PREVIEW_WAIT: Duration = Duration::from_secs(2);
const ATTACHMENT_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const PENDING_DISPATCHES: usize = 256;
const PENDING_DISPATCH_BYTES: usize = 16 * 1024 * 1024;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async, tungstenite::Message};

use events::*;
use gateway::*;
use media::*;
use operation::*;
use outbound::*;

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
            let markdown = params["markdown"].as_str();
            let mut body = approval_request(&text, markdown, &approve, &deny)?;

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

#[cfg(test)]
mod tests;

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
