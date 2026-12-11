#![forbid(unsafe_code)]

#[cfg(test)]
use krabb_log as _;

use krabb_core::reply::Reply;

mod api;
mod formatting;
mod history;
mod inbox;
mod media;
mod messages;
mod socket;
mod typing;

#[cfg(not(test))]
use krabb_core::types::{Request, Response};
#[cfg(not(test))]
use krabb_core::{
    plugin::serve_with,
    types::{Capability, Hello, Protocol},
};

use futures_util::SinkExt;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use tokio::{fs, net::TcpStream, sync::Mutex};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use tokio_tungstenite::{connect_async, tungstenite::Message};

use api::*;
use history::*;
use inbox::*;
use media::*;
use messages::*;
use socket::*;

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
type StagedEvent = (Value, Option<String>, Option<String>, Option<String>);

struct App {
    client: reqwest::Client,
    #[cfg_attr(test, allow(dead_code))]
    socket: Arc<Mutex<Option<Socket>>>,
    attachments: Arc<Mutex<BTreeMap<String, Attachment>>>,
    inbox: Arc<Mutex<Inbox>>,
    history: Arc<Mutex<HistoryPoll>>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Attachment {
    url: String,
    name: String,
    mime: Option<String>,
    size: Option<usize>,
}

const MEDIA_LIMIT: usize = 4 * 1024 * 1024;
const HISTORY_LIMIT: u64 = 15;
const HISTORY_PAGES: usize = 64;
const INBOX_LIMIT: usize = 4_096;
const EVENT_BYTES_LIMIT: usize = krabb_core::jsonl::MAX / 2;
const INBOX_BYTES_LIMIT: usize = 16 * 1024 * 1024;
const HISTORY_INTERVAL: Duration = Duration::from_secs(60);
const MEDIA_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const MEDIA_CACHE_LIMIT: u64 = 64 * 1024 * 1024;
const MEDIA_CACHE_FILES: usize = 256;
const THREAD_LIMIT: usize = 256;
const THREAD_WAIT: Duration = Duration::from_secs(1);
const SOCKET_WAIT: Duration = Duration::from_secs(25);
const THREAD_RETRY: Duration = Duration::from_secs(60);
const THREAD_REFRESH: Duration = Duration::from_secs(10 * 60);
const RATE_LIMIT_MAX: Duration = Duration::from_secs(300);
const RATE_LIMIT_POLL_SLICE: Duration = Duration::from_secs(30);
const SOCKET_EVENT_LIMIT: usize = 4_096;
#[derive(Clone, Deserialize, Serialize)]
struct Pending {
    sequence: u64,
    event: Value,
    #[serde(default = "history_pending")]
    history: bool,
    channel: Option<String>,
    timestamp: Option<String>,
    envelope: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Inbox {
    #[serde(default = "inbox_version")]
    version: u8,
    #[serde(default = "first_sequence")]
    next_sequence: u64,
    #[serde(default)]
    channels: BTreeMap<String, String>,
    #[serde(default)]
    scanned: BTreeMap<String, String>,
    #[serde(default)]
    cursors: BTreeMap<String, String>,
    #[serde(default)]
    socket: BTreeMap<String, BTreeSet<String>>,
    #[serde(default)]
    attachments: BTreeMap<String, Attachment>,
    #[serde(default)]
    pending: Vec<Pending>,
    #[serde(skip)]
    threads: VecDeque<(String, String, Reply, Instant)>,
}

impl Default for Inbox {
    fn default() -> Self {
        Self {
            version: inbox_version(),
            next_sequence: first_sequence(),
            channels: BTreeMap::new(),
            scanned: BTreeMap::new(),
            cursors: BTreeMap::new(),
            socket: BTreeMap::new(),
            attachments: BTreeMap::new(),
            pending: Vec::new(),
            threads: VecDeque::new(),
        }
    }
}

#[derive(Default)]
struct HistoryPoll {
    next: Option<Instant>,
    backoff: Duration,
    next_channel: usize,
}

#[cfg(not(test))]
#[tokio::main]
async fn main() -> std::process::ExitCode {
    krabb_log::run_plugin("slack", plugin_main()).await
}

#[cfg(not(test))]
async fn plugin_main() -> krabb_core::Result<()> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(45))
        .build()
        .map_err(|error| krabb_core::Error::Denied(format!("Slack client failed: {error}.")))?;

    let inbox = load_inbox()?;

    let app = Arc::new(App {
        client,
        socket: Arc::new(Mutex::new(None)),
        attachments: Arc::new(Mutex::new(inbox.attachments.clone())),
        inbox: Arc::new(Mutex::new(inbox)),
        history: Arc::new(Mutex::new(HistoryPoll::default())),
    });

    serve_with(
        Hello {
            formats: vec!["markdown".into()],
            protocol: Protocol::CURRENT,
            id: "slack".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            capabilities: vec![Capability::Channel],
            commands: Vec::new(),
        },
        move |request| {
            let app = Arc::clone(&app);
            async move { call(&app, request).await }
        },
    )
    .await
}

#[cfg(not(test))]
async fn call(app: &App, request: Request) -> krabb_core::Result<Option<Response>> {
    let (id, method, params) = match request {
        Request::Call { id, method, params, .. } => (id, method, params),
        Request::Note { .. } => return Ok(None),
    };

    let token = std::env::var("KRABB_SLACK_BOT_TOKEN").map_err(|_| {
        krabb_core::Error::Denied("KRABB_SLACK_BOT_TOKEN is not configured.".into())
    })?;

    let result = match method.as_str() {
        "poll" => {
            let wait = params["wait_seconds"].as_u64().map_or(SOCKET_WAIT, Duration::from_secs);

            poll(app, &token, wait.min(SOCKET_WAIT)).await?
        }

        "ack" => {
            let sequence = params["sequence"]
                .as_u64()
                .ok_or_else(|| krabb_core::Error::Denied("ack.sequence is required.".into()))?;
            let mut inbox = app.inbox.lock().await;
            inbox.acknowledge(sequence)?;
            let attachments = inbox.attachments.clone();
            drop(inbox);
            *app.attachments.lock().await = attachments;
            json!({"acknowledged": true})
        }

        "send" => send(&app.client, &token, &params).await?,
        "typing" => typing::send(&app.client, &token, &params, "https://slack.com/api/").await?,
        "media" => media(app, &token, &params).await?,
        "info" => json!({"mode": "web_api", "socket_mode": true}),
        "check" => check(&app.client, &token, "https://slack.com/api/").await?,
        _ => return Ok(None),
    };

    Ok(Some(Response::ok(id, result)))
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
async fn unsuccessful_http_status_cannot_acknowledge_delivery() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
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

        let body = r#"{"ok":true,"ts":"7"}"#;
        socket
            .write_all(
                format!(
                    "HTTP/1.1 500 Fixture\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            )
            .await
            .unwrap();
    });

    let client =
        reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(3)).build().unwrap();

    let error = send_at(&client, "fixture", &json!({"chat": "C1", "text": "fixture"}), &base)
        .await
        .unwrap_err();

    assert!(error.to_string().contains("Slack rejected the request."));

    server.await.unwrap();
}
