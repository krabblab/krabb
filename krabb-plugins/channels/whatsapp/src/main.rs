#![forbid(unsafe_code)]

#[cfg(test)]
use krabb_log as _;

use krabb_core::reply::Reply;

mod inbox;
mod media;
mod outbound;
mod typing;
mod webhook;

use krabb_core::types::{Content, Request, Response};
#[cfg(not(test))]
use krabb_core::{
    plugin::serve_with,
    types::{Capability, Hello, Protocol},
};

use futures_util::StreamExt;
use ring::hmac;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use std::{
    fs,
    net::IpAddr,
    path::{Path, PathBuf},
    sync::Arc,
};

use tokio::{
    io::AsyncReadExt,
    sync::Mutex,
    time::{Duration, timeout},
};

#[cfg(not(test))]
use tokio::{io::AsyncWriteExt, net::TcpListener, sync::Semaphore};

use inbox::*;
use media::*;
use outbound::*;
use webhook::*;

const BODY_LIMIT: usize = krabb_core::jsonl::MAX / 2;
const HEADER_LIMIT: usize = 16 * 1024;
const MEDIA_LIMIT: usize = 4 * 1024 * 1024;
const QUEUE_LIMIT: usize = 256;
const MESSAGE_ID_LIMIT: usize = 1024;
const INBOX_BYTES_LIMIT: usize = 16 * 1024 * 1024;
const MEDIA_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const MEDIA_CACHE_LIMIT: u64 = 64 * 1024 * 1024;
const MEDIA_CACHE_FILES: usize = 256;
#[cfg(not(test))]
const CONNECTION_LIMIT: usize = 64;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
#[derive(Debug)]
enum HttpError {
    Invalid(String),
    Retryable(String),
}

impl From<&str> for HttpError {
    fn from(error: &str) -> Self {
        Self::Invalid(error.into())
    }
}

impl From<String> for HttpError {
    fn from(error: String) -> Self {
        Self::Invalid(error)
    }
}

fn http_error_response(error: HttpError) -> (u16, String) {
    match error {
        HttpError::Invalid(error) => (400, error),
        HttpError::Retryable(error) => (503, error),
    }
}

#[derive(Clone)]
struct App {
    client: reqwest::Client,
    queue: Arc<Mutex<Inbox>>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Pending {
    sequence: u64,
    event: Value,
}

#[derive(Clone, Deserialize, Serialize)]
struct Inbox {
    #[serde(default = "inbox_version")]
    version: u8,
    #[serde(default = "first_sequence")]
    next_sequence: u64,
    #[serde(default)]
    pending: Vec<Pending>,
    #[serde(default)]
    message_ids: Vec<String>,
}

impl Default for Inbox {
    fn default() -> Self {
        Self {
            version: inbox_version(),
            next_sequence: first_sequence(),
            pending: Vec::new(),
            message_ids: Vec::new(),
        }
    }
}

#[cfg(not(test))]
#[tokio::main]
async fn main() -> std::process::ExitCode {
    krabb_log::run_plugin("whatsapp", plugin_main()).await
}

#[cfg(not(test))]
async fn plugin_main() -> krabb_core::Result<()> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|error| krabb_core::Error::Denied(format!("WhatsApp client failed: {error}.")))?;

    let inbox = load_inbox()?;
    let app = App { client, queue: Arc::new(Mutex::new(inbox)) };

    // Only channel intake polls, so a connection test never takes the running plugin's port.
    let webhook = Arc::new(tokio::sync::OnceCell::new());

    serve_with(
        Hello {
            formats: vec!["markdown".into()],
            protocol: Protocol::CURRENT,
            id: "whatsapp".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            capabilities: vec![Capability::Channel],
            commands: vec![],
        },
        move |request| {
            let app = app.clone();
            let webhook = Arc::clone(&webhook);

            async move {
                if matches!(&request, Request::Call { method, .. } if method == "poll") {
                    webhook.get_or_try_init(|| listen_for_webhooks(app.clone())).await?;
                }

                call(&app, request).await
            }
        },
    )
    .await
}

async fn call(app: &App, request: Request) -> krabb_core::Result<Option<Response>> {
    let (id, method, params) = match request {
        Request::Call { id, method, params, .. } => (id, method, params),
        Request::Note { .. } => return Ok(None),
    };

    let result = match method.as_str() {
        "poll" => {
            let mut queue = app.queue.lock().await;
            let events = queue.events(id)?;
            json!({"events": events})
        }

        "ack" => {
            let sequence = params["sequence"]
                .as_u64()
                .ok_or_else(|| krabb_core::Error::Denied("ack.sequence is required.".into()))?;
            app.queue.lock().await.acknowledge(sequence)?;
            json!({"acknowledged": true})
        }

        "check" => {
            check_with(&app.client, &graph_url()?, &phone()?, &token()?).await?;

            json!({})
        }

        "send" => send(app, &params).await?,
        "typing" => typing::send(app, &params, &token()?, &graph_url()?, &phone()?).await?,

        "media" => {
            media(
                app,
                params["uri"]
                    .as_str()
                    .ok_or_else(|| krabb_core::Error::Denied("media.uri is required.".into()))?,
            )
            .await?
        }

        _ => return Ok(None),
    };

    Ok(Some(Response::ok(id, result)))
}

/// Confirms the Graph API accepts TOKEN for the phone number ID, without sending anything.
async fn check_with(
    client: &reqwest::Client,
    graph: &str,
    phone: &str,
    token: &str,
) -> krabb_core::Result<()> {
    let request = client
        .get(format!("{}/{phone}", graph.trim_end_matches('/')))
        .query(&[("fields", "id")])
        .bearer_auth(token);

    krabb_http::accepted(request, "WhatsApp").await
}

#[cfg(not(test))]
async fn listen_for_webhooks(app: App) -> krabb_core::Result<()> {
    let listener = TcpListener::bind(listen()).await.map_err(|error| {
        krabb_core::Error::Denied(format!("WhatsApp webhook listener failed: {error}."))
    })?;

    tokio::spawn(async move { webhook_loop(listener, app).await });

    Ok(())
}

#[cfg(not(test))]
fn listen() -> String {
    std::env::var("KRABB_WHATSAPP_LISTEN").unwrap_or_else(|_| "127.0.0.1:8787".into())
}

fn token() -> krabb_core::Result<String> {
    env("KRABB_WHATSAPP_TOKEN")
}

#[cfg(not(test))]
fn app_secret() -> Result<String, String> {
    env("KRABB_WHATSAPP_APP_SECRET").map_err(|error| error.to_string())
}

#[cfg(not(test))]
fn verify_token() -> Result<String, String> {
    env("KRABB_WHATSAPP_VERIFY").map_err(|error| error.to_string())
}

fn phone() -> krabb_core::Result<String> {
    env("KRABB_WHATSAPP_PHONE")
}

fn graph_url() -> krabb_core::Result<String> {
    let value = env("KRABB_WHATSAPP_GRAPH_URL")?;

    validate_graph_url(&value)
}

fn validate_graph_url(value: &str) -> krabb_core::Result<String> {
    let url = reqwest::Url::parse(value)
        .map_err(|_| krabb_core::Error::Denied("KRABB_WHATSAPP_GRAPH_URL is invalid.".into()))?;

    let host = url.host_str().ok_or_else(|| {
        krabb_core::Error::Denied("KRABB_WHATSAPP_GRAPH_URL must include a host.".into())
    })?;

    let host = host.strip_prefix('[').and_then(|value| value.strip_suffix(']')).unwrap_or(host);

    let loopback =
        host == "localhost" || host.parse::<IpAddr>().is_ok_and(|address| address.is_loopback());

    if url.scheme() != "https" && !(url.scheme() == "http" && loopback) {
        return Err(krabb_core::Error::Denied("KRABB_WHATSAPP_GRAPH_URL must use HTTPS.".into()));
    }

    if !url.username().is_empty() || url.password().is_some() {
        return Err(krabb_core::Error::Denied(
            "KRABB_WHATSAPP_GRAPH_URL must not include credentials.".into(),
        ));
    }

    if url.query().is_some() || url.fragment().is_some() {
        return Err(krabb_core::Error::Denied(
            "KRABB_WHATSAPP_GRAPH_URL must not include a query or fragment.".into(),
        ));
    }

    Ok(url.to_string())
}

fn env(name: &str) -> krabb_core::Result<String> {
    std::env::var(name)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| krabb_core::Error::Denied(format!("{name} is not configured.")))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[test]
fn media_cache_reserves_space_and_fails_closed() {
    krabb_test::cache::check(reserve_media);
}

#[cfg(test)]
#[tokio::test]
async fn graph_error_cannot_acknowledge_delivery_on_http_success() {
    use tokio::io::AsyncWriteExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("loopback required");
    let base = format!("http://{}", listener.local_addr().unwrap());

    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();

        loop {
            let mut chunk = [0; 1024];
            let count = socket.read(&mut chunk).await.unwrap();

            assert!(count > 0, "Request ended before its body");
            request.extend_from_slice(&chunk[..count]);

            assert!(request.len() <= 16 * 1024);

            if let Some(end) = request.windows(4).position(|value| value == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&request[..end]);
                let length = headers
                    .lines()
                    .filter_map(|line| line.split_once(':'))
                    .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                    .map_or(0, |(_, value)| value.trim().parse::<usize>().unwrap());

                if request.len() >= end + 4 + length {
                    break;
                }
            }
        }

        let body = r#"{"error":{"message":"private upstream detail"}}"#;
        socket
            .write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            )
            .await
            .unwrap();
    });

    let app = App {
        client: reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap(),
        queue: Arc::new(Mutex::new(Inbox::default())),
    };

    let error = graph(&app, &base, "fixture", json!({})).await.unwrap_err().to_string();

    assert!(error.contains("WhatsApp rejected the request."));
    assert!(!error.contains("private upstream detail"));

    server.await.unwrap();
}
