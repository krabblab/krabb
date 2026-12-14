#![forbid(unsafe_code)]

#[cfg(test)]
use krabb_log as _;

mod media;
mod outbound;
mod tokens;
mod typing;
mod webhook;

#[cfg(test)]
mod tests;

use krabb_core::types::{Request, Response};
#[cfg(not(test))]
use krabb_core::{
    plugin::serve_with,
    types::{Capability, Hello, Protocol},
};

use krabb_webhook::{Inbox, Limits};
use serde_json::json;
use std::{path::PathBuf, sync::Arc};
use tokio::{sync::Mutex, time::Duration};

use tokens::Tokens;

const API: &str = "https://api.line.me";
const DATA_API: &str = "https://api-data.line.me";
const RESPONSE_LIMIT: usize = 64 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// Where the Messaging API lives; tests point it at a loopback fixture.
#[derive(Clone)]
struct Api {
    base: String,
    data: String,
}

impl Default for Api {
    fn default() -> Self {
        Self { base: API.into(), data: DATA_API.into() }
    }
}

#[derive(Clone)]
struct App {
    client: reqwest::Client,
    queue: Arc<Mutex<Inbox>>,
    tokens: Arc<Tokens>,
    api: Api,
}

#[cfg(not(test))]
#[tokio::main]
async fn main() -> std::process::ExitCode {
    krabb_log::run_plugin("line", plugin_main()).await
}

#[cfg(not(test))]
async fn plugin_main() -> krabb_core::Result<()> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|error| krabb_core::Error::Denied(format!("LINE client failed: {error}.")))?;

    let app = App {
        client,
        queue: Arc::new(Mutex::new(Inbox::load("LINE", inbox_path())?)),
        tokens: Arc::default(),
        api: Api::default(),
    };

    // Only channel intake polls, so a connection test never takes the running plugin's port.
    let listener = Arc::new(tokio::sync::OnceCell::new());

    serve_with(
        Hello {
            formats: vec!["markdown".into()],
            protocol: Protocol::CURRENT,
            id: "line".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            capabilities: vec![Capability::Channel],
            commands: vec![],
        },
        move |request| {
            let app = app.clone();
            let listener = Arc::clone(&listener);

            async move {
                if matches!(&request, Request::Call { method, .. } if method == "poll") {
                    listener.get_or_try_init(|| webhook::listen(app.clone())).await?;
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
        "poll" => json!({"events": app.queue.lock().await.events(id)?}),

        "ack" => {
            let sequence = params["sequence"]
                .as_u64()
                .ok_or_else(|| krabb_core::Error::Denied("ack.sequence is required.".into()))?;

            app.queue.lock().await.acknowledge(sequence)?;
            json!({"acknowledged": true})
        }

        "check" => {
            check(app, &token()?).await?;
            json!({})
        }

        "send" => outbound::send(app, &params, &token()?).await?,
        "typing" => typing::send(app, &params, &token()?).await?,

        "media" => {
            let uri = params["uri"]
                .as_str()
                .ok_or_else(|| krabb_core::Error::Denied("media.uri is required.".into()))?;

            media::fetch(app, uri, &token()?, &media::root()?).await?
        }

        _ => return Ok(None),
    };

    Ok(Some(Response::ok(id, result)))
}

/// Confirms the Messaging API accepts TOKEN, without sending anything.
async fn check(app: &App, token: &str) -> krabb_core::Result<()> {
    let request = app.client.get(format!("{}/v2/bot/info", app.api.base)).bearer_auth(token);

    krabb_http::accepted(request, "LINE").await
}

fn limits() -> Limits {
    Limits { time: REQUEST_TIMEOUT, ..Limits::default() }
}

#[cfg_attr(test, allow(dead_code))]
fn inbox_path() -> Option<PathBuf> {
    let home = std::env::var_os("KRABB_HOME")?;

    Some(krabb_file::location(
        &PathBuf::from(home),
        "data/plugins/line/inbox.json",
        "line-inbox.json",
    ))
}

fn token() -> krabb_core::Result<String> {
    env("KRABB_LINE_TOKEN")
}

fn secret() -> krabb_core::Result<String> {
    env("KRABB_LINE_SECRET")
}

fn env(name: &str) -> krabb_core::Result<String> {
    std::env::var(name)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| krabb_core::Error::Denied(format!("{name} is required.")))
}
