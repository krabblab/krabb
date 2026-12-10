//! How input is queued, announced, and turned into tasks.

use super::*;

async fn enqueue_input<C, F>(
    home: &str,
    session: &str,
    plugin: &str,
    input: &str,
    sequence: &mut u64,
    host: C,
) -> EngineEvent
where
    C: Fn(String, String, Value) -> F,
    F: Future<Output = krabb_core::Result<Value>>,
{
    *sequence = sequence.saturating_add(1);
    let result = host(
        home.into(),
        "session.enqueue".into(),
        serde_json::json!({
            "session":session, "client":client::TUI, "plugin":plugin,
            "id":message_id("queued", *sequence), "text":input,
        }),
    )
    .await;

    match result {
        Ok(value) if value["task"].as_str().is_some() => EngineEvent::InputQueued {
            input: input.into(),
            receipt: format!("Request saved as {}.", value["task"].as_str().unwrap()),
        },

        Ok(_) => EngineEvent::InputRejected {
            input: input.into(),
            reason: "The daemon returned an invalid admission receipt.\nCheck task status before \
                    retrying."
                .into(),
        },

        Err(error) => EngineEvent::InputRejected {
            input: input.into(),
            reason: format!("Could not confirm that the request was saved: {error}"),
        },
    }
}

pub(super) const DETACHED: &str =
    "The turn keeps running in Krabb, and its reply is saved in the session.\n";

/// Queues a message typed while the session is busy, as a chat channel would, or passes it to
/// the running work on a daemon without a queue.
#[allow(clippy::too_many_arguments)]
pub(super) async fn queue_input<C, F>(
    home: &str,
    session: &str,
    plugin: &str,
    input: &str,
    sequence: &mut u64,
    events: Option<&mpsc::UnboundedSender<EngineEvent>>,
    once: bool,
    host: C,
) -> EngineEvent
where
    C: Fn(String, String, Value) -> F,
    F: Future<Output = krabb_core::Result<Value>>,
{
    // A one-shot run exits after its message, so no window would start it from the queue; the
    // daemon task runs it on its own instead.
    if once {
        return enqueue_input(home, session, plugin, input, sequence, host).await;
    }

    *sequence = sequence.saturating_add(1);

    match queue::add(home, session, queue::request(*sequence), input, &host).await {
        queue::Added::Queued { position, queue } => {
            if let Some(events) = events {
                let _ = events.send(EngineEvent::Queue(queue));
            }

            EngineEvent::InputQueued { input: input.into(), receipt: queue::receipt(position) }
        }

        queue::Added::Full => {
            EngineEvent::InputRejected { input: input.into(), reason: queue::FULL.into() }
        }

        queue::Added::Unsupported => {
            enqueue_input(home, session, plugin, input, sequence, host).await
        }

        queue::Added::Failed(reason) => EngineEvent::InputRejected {
            input: input.into(),
            reason: format!(
                "Krabb could not confirm the message was queued: {reason}.\nCheck /queue before \
                 sending it again."
            ),
        },
    }
}

/// Lists or cancels queued messages, leaving other text unhandled.
pub(super) async fn queue_command<C, F>(
    home: &str,
    session: &str,
    command: &str,
    events: Option<&mpsc::UnboundedSender<EngineEvent>>,
    host: C,
) -> Option<String>
where
    C: Fn(String, String, Value) -> F + Copy,
    F: Future<Output = krabb_core::Result<Value>>,
{
    let (text, queue) = if command == "/queue" {
        queue::list(home, session, host).await
    } else {
        let position = command
            .strip_prefix("/unqueue")
            .filter(|rest| rest.is_empty() || rest.starts_with(' '))?;

        queue::remove(home, session, position, host).await
    };

    if let (Some(events), Some(queue)) = (events, queue) {
        let _ = events.send(EngineEvent::Queue(queue));
    }

    Some(text)
}

fn printable(event: &EngineEvent) -> &str {
    match event {
        EngineEvent::InputQueued { receipt, .. } => receipt,
        EngineEvent::InputRejected { reason, .. } => reason,
        EngineEvent::ControlNotice(text) => text,
        _ => "",
    }
}

/// Sends an event to the interface, or prints its text followed by `end` without one.
pub(super) async fn announce<W: AsyncWrite + Unpin>(
    events: Option<&mpsc::UnboundedSender<EngineEvent>>,
    output: &mut W,
    event: EngineEvent,
    end: &str,
) -> std::io::Result<()> {
    if let Some(events) = events {
        let _ = events.send(event);
        return Ok(());
    }

    output.write_all(format!("{}{end}", printable(&event)).as_bytes()).await?;
    output.flush().await
}

pub(super) async fn task_message<C, F>(
    home: &str,
    session: &str,
    text: &str,
    sequence: &mut u64,
    host: C,
) -> Option<krabb_core::Result<String>>
where
    C: Fn(String, String, Value) -> F,
    F: Future<Output = krabb_core::Result<Value>>,
{
    if !krabb_core::task::command(text) {
        return None;
    }

    *sequence = sequence.saturating_add(1);
    let params = serde_json::json!({"session":session, "client":client::TUI,
        "id":message_id("control", *sequence), "text":text});

    let response = host(home.into(), "task.message".into(), params).await;

    if response.as_ref().is_ok_and(|value| value["handled"] != true) {
        return None;
    }

    Some(response.and_then(|value| {
        value["text"].as_str().map(str::to_owned).ok_or_else(|| {
            krabb_core::Error::Protocol(
                "The daemon returned an invalid task control receipt.".into(),
            )
        })
    }))
}

pub(super) fn control_text(result: krabb_core::Result<String>) -> String {
    result.unwrap_or_else(|error| {
        format!("Could not confirm the task control: {error}\nCheck the task status.")
    })
}

pub(super) fn message_id(role: &str, sequence: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();

    format!("tui-{role}-{now}-{sequence}")
}

#[cfg(test)]
pub(super) fn saveable_reply(text: &str) -> (String, bool) {
    if text.len() <= SAVED_REPLY_LIMIT {
        return (text.to_owned(), false);
    }

    let mut end = SAVED_REPLY_LIMIT;

    while !text.is_char_boundary(end) {
        end -= 1;
    }

    (text[..end].to_owned(), true)
}

#[cfg(test)]
pub(super) fn stream_text(request: Request) -> Option<String> {
    let Request::Note { method, params, .. } = request else {
        return None;
    };

    if method != "event" || params["event"]["kind"] != "text" {
        return None;
    }

    params["event"]["text"].as_str().map(str::to_owned)
}
