use krabb_core::{
    plugin::{Emitter, serve_events_concurrent},
    types::{Capability, Hello, ModelRequest, Protocol, Request, Response, Role},
};

use serde_json::{Value, json};

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

use super::fixture::{LEDGER, Local, PACE, Pace, now};

/// Tokens a local model may write per reply: enough for real work, short enough that a soak
/// measures many replies.
const TOKENS: u32 = 64;

/// A model whose replies take fixed times, so waits measure the host rather than inference.
/// It answers calls in parallel, as every provider plugin does.
pub async fn serve() -> krabb_core::Result<()> {
    serve_events_concurrent(
        Hello {
            formats: Vec::new(),
            protocol: Protocol::CURRENT,
            id: "fixture".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            capabilities: vec![Capability::Model],
            commands: Vec::new(),
        },
        |request, _: Emitter| async move {
            let Request::Call { id, method, params, .. } = request else { return Ok(None) };

            if method != "generate" {
                return Ok(None);
            }

            let home = PathBuf::from(std::env::var_os("KRABB_HOME").unwrap());
            let pace: Pace = serde_json::from_slice(&fs::read(home.join(PACE))?)?;
            let request: ModelRequest = serde_json::from_value(params)?;
            let reply = answer(&home, &pace, &request).await?;

            Ok(Some(Response::ok(id, reply)))
        },
    )
    .await
}

async fn answer(home: &Path, pace: &Pace, request: &ModelRequest) -> krabb_core::Result<Value> {
    // The host's context mentions other tasks, so only the request itself names the work.
    let text = request
        .messages
        .iter()
        .rev()
        .find(|message| message.role == Role::User)
        .map(|message| message.content.iter().map(|content| content.render()).collect::<String>())
        .unwrap_or_default();

    let label = label(&text).unwrap_or_default();

    let interactive = request.tools.iter().any(|tool| tool.name == "task_classify");
    let answered = request.messages.last().is_some_and(|message| message.role == Role::Tool);

    let phase = match (interactive, answered, label.starts_with("background-")) {
        (true, true, _) => "ack",
        (true, false, true) => "classify",
        (true, false, false) => "answer",
        (false, _, _) => "work",
    };

    record(home, &label, phase)?;

    if let Some(local) = &pace.local
        && matches!(phase, "answer" | "work")
    {
        infer(home, local, &label, &text).await?;
    }

    match phase {
        "classify" => Ok(json!({"text":"", "stop":"tool", "events":[{"kind":"tool",
        "name":"task_classify", "args":{
            "kind":"background",
            "message":"I will run this in the background.",
            "instruction":format!("Run {label} to completion.")
        }}]})),

        "answer" => {
            if pace.local.is_none() {
                tokio::time::sleep(Duration::from_millis(pace.answer)).await;
            }

            Ok(json!({"text":format!("Answered {label}."), "stop":"stop"}))
        }

        "work" => {
            if pace.local.is_none() {
                tokio::time::sleep(Duration::from_millis(pace.step)).await;
            }

            Ok(json!({"text":"", "stop":"tool", "events":[{"kind":"tool",
            "name":"task_checkpoint", "args":{
                "state":"complete",
                "summary":format!("Finished {label}."),
                "message":format!("Finished {label}.")
            }}]}))
        }

        _ => Ok(json!({"text":"Started in the background.", "stop":"stop"})),
    }
}

/// The workload's request label, such as `background-3`, found in the prompt.
fn label(text: &str) -> Option<String> {
    ["background-", "foreground-"].iter().find_map(|prefix| {
        let start = text.find(prefix)?;

        let digits = text[start + prefix.len()..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>();

        (!digits.is_empty()).then(|| format!("{prefix}{digits}"))
    })
}

/// Asks the local model for a real reply and records how long it took; the workload keeps its
/// scripted outcome, so only the time is real.
async fn infer(home: &Path, local: &Local, label: &str, text: &str) -> krabb_core::Result<()> {
    let started = std::time::Instant::now();

    let response = reqwest::Client::new()
        .post(format!("{}/chat/completions", local.url.trim_end_matches('/')))
        .timeout(Duration::from_secs(600))
        .json(&json!({"model":local.model, "max_tokens":TOKENS,
            "messages":[{"role":"user", "content":text}]}))
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|error| krabb_core::Error::Protocol(format!("Local model failed: {error}")))?;

    // The whole body must arrive, since a streamed or partial reply would undercount.
    response.bytes().await.map_err(|error| krabb_core::Error::Protocol(error.to_string()))?;

    let took = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);

    entry(home, json!({"at":now(), "label":label, "phase":"inferred", "took":took}))
}

fn record(home: &Path, label: &str, phase: &str) -> std::io::Result<()> {
    entry(home, json!({"at":now(), "label":label, "phase":phase})).map_err(std::io::Error::other)
}

fn entry(home: &Path, line: Value) -> krabb_core::Result<()> {
    let mut ledger = fs::OpenOptions::new().create(true).append(true).open(home.join(LEDGER))?;

    writeln!(ledger, "{line}")?;

    Ok(())
}
