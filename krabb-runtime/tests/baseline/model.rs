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

use super::fixture::{LEDGER, PACE, Pace, now};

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

    match phase {
        "classify" => Ok(json!({"text":"", "stop":"tool", "events":[{"kind":"tool",
        "name":"task_classify", "args":{
            "kind":"background",
            "message":"I will run this in the background.",
            "instruction":format!("Run {label} to completion.")
        }}]})),

        "answer" => {
            tokio::time::sleep(Duration::from_millis(pace.answer)).await;

            Ok(json!({"text":format!("Answered {label}."), "stop":"stop"}))
        }

        "work" => {
            tokio::time::sleep(Duration::from_millis(pace.step)).await;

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

fn record(home: &Path, label: &str, phase: &str) -> std::io::Result<()> {
    let mut ledger = fs::OpenOptions::new().create(true).append(true).open(home.join(LEDGER))?;

    writeln!(ledger, "{}", json!({"at":now(), "label":label, "phase":phase}))
}
