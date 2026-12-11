#![forbid(unsafe_code)]

#[cfg(test)]
use krabb_log as _;

use krabb_core::reply::Reply;

mod cli;
mod events;
mod inbox;
mod media;
mod outbound;
mod receive;
mod typing;

use krabb_core::types::Request;
use krabb_core::types::Response;
#[cfg(not(test))]
use krabb_core::{
    plugin::serve_with,
    types::{Capability, Hello, Protocol},
};

use serde_json::{Value, json};

use std::{
    fs,
    fs::OpenOptions,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
    process::Output,
    process::Stdio,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};

use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

use cli::*;
use events::*;
use inbox::*;
use media::*;
use outbound::*;
use receive::*;

const OUTPUT_LIMIT: usize = krabb_core::jsonl::MAX / 2;
const MEDIA_LIMIT: usize = 4 * 1024 * 1024;
const MEDIA_CACHE_LIMIT: u64 = 64 * 1024 * 1024;
const MEDIA_CACHE_FILES: usize = 256;
const MEDIA_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const INBOX_BYTES_LIMIT: usize = 16 * 1024 * 1024;
const QUEUE_LIMIT: usize = 4096;
const RECEIVE_LIMIT: usize = 32;
#[derive(Clone, serde::Deserialize, serde::Serialize)]
struct Pending {
    sequence: u64,
    event: Value,
}

#[derive(Clone, serde::Deserialize, serde::Serialize)]
struct Inbox {
    #[serde(default = "inbox_version")]
    version: u8,
    #[serde(default = "first_sequence")]
    next_sequence: u64,
    #[serde(default)]
    pending: Vec<Pending>,
}

impl Default for Inbox {
    fn default() -> Self {
        Self { version: inbox_version(), next_sequence: first_sequence(), pending: Vec::new() }
    }
}

#[cfg(not(test))]
#[tokio::main]
async fn main() -> std::process::ExitCode {
    krabb_log::run_plugin("signal", plugin_main()).await
}

#[cfg(not(test))]
async fn plugin_main() -> krabb_core::Result<()> {
    if inbox_path().is_none() {
        return Err(krabb_core::Error::Denied(
            "KRABB_HOME is required for the Signal inbox.".into(),
        ));
    }

    let inbox = Arc::new(Mutex::new(load_inbox()?));

    serve_with(
        Hello {
            formats: vec!["markdown".into()],
            protocol: Protocol::CURRENT,
            id: "signal".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            capabilities: vec![Capability::Channel],
            commands: Vec::new(),
        },
        move |request| {
            let inbox = Arc::clone(&inbox);
            async move { call(&inbox, request).await }
        },
    )
    .await
}

async fn call(inbox: &Arc<Mutex<Inbox>>, request: Request) -> krabb_core::Result<Option<Response>> {
    let (id, method, params) = match request {
        Request::Call { id, method, params, .. } => (id, method, params),
        Request::Note { .. } => return Ok(None),
    };

    let account = std::env::var("KRABB_SIGNAL_ACCOUNT")
        .map_err(|_| krabb_core::Error::Denied("KRABB_SIGNAL_ACCOUNT is not configured.".into()))?;

    if account.trim().is_empty() {
        return Err(krabb_core::Error::Denied("KRABB_SIGNAL_ACCOUNT is not configured.".into()));
    }

    let result = match method.as_str() {
        "poll" => {
            let mut inbox = inbox.lock().await;
            clear_redundant_receive_spool(&inbox)?;
            let mut events = inbox.events(id)?;

            if events.is_empty() {
                let value = poll(&account).await?;
                let polled = value["events"].as_array().cloned().unwrap_or_default();
                inbox.stage(polled)?;
                clear_receive_spool()?;
                events = inbox.events(id)?;
            }

            json!({"events": events})
        }

        "ack" => {
            let sequence = params["sequence"]
                .as_u64()
                .ok_or_else(|| krabb_core::Error::Denied("ack.sequence is required.".into()))?;
            inbox.lock().await.acknowledge(sequence)?;
            json!({"acknowledged": true})
        }

        "send" => send(&account, &params).await?,

        "typing" => {
            let command =
                std::env::var("KRABB_SIGNAL_COMMAND").unwrap_or_else(|_| "signal-cli".into());

            typing::send(&account, &params, &command, &[]).await?
        }

        "media" => media(&account, &params).await?,
        "info" => json!({"account": account}),
        "check" => check(&account).await?,
        _ => return Ok(None),
    };

    Ok(Some(Response::ok(id, result)))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[tokio::test]
async fn rejects_invalid_delivery_before_spawning_a_process() {
    for params in [
        json!({"chat": "--note-to-self", "text": "hello"}),
        json!({"chat": "", "text": "hello"}),
        json!({"chat": "+1000", "text": "x".repeat(256 * 1024 + 1)}),
        json!({"chat": "+1000", "text": "hello", "content": vec![json!({"uri": "file:///fixture"}); 9]}),
    ] {
        let error = send_with("+1000", &params, "/nonexistent/fixture", &[]).await.unwrap_err();

        assert!(!error.to_string().contains("No such file"));
    }
}

#[cfg(all(test, unix))]
#[tokio::test]
async fn external_process_errors_do_not_disclose_stderr() {
    let error = run_with("sh", &["-c".into(), "printf 'private fixture text' >&2; exit 3".into()])
        .await
        .unwrap_err()
        .to_string();

    assert!(error.contains("code Some(3)"));
    assert!(!error.contains("private fixture text"));
}
