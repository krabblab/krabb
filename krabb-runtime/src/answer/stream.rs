//! Forwards and merges stream notes, and handles the routing acknowledgement and its preamble.

use super::*;

/// Holds host lines before NOTE's answer text goes out, so none lands inside the answer, and
/// releases them once the model calls a tool after a preamble.
fn hold(pace: &tokio::sync::watch::Sender<progress::Pace>, note: &Request) {
    match stream_event(note.clone()) {
        Some(Event::Text { text } | Event::Done { text }) if !text.is_empty() => {
            progress::Pace::stream(pace, true)
        }

        Some(Event::Tool { .. }) => progress::Pace::stream(pace, false),

        _ => {}
    }
}

/// The note that marks, in stream order, where the routing acknowledgement went out.
const ACKNOWLEDGED: &str = "krabb/acknowledged";

/// How much of each identifier an approved action's message repeats.
const IDENTIFIER: usize = 256;

/// The approved TOOL and the identifiers in ARGS that it acted on. The step that asked ended at
/// the approval, so these are the only record of what the action ran on, such as the browser
/// session the next call must reuse. Other values, such as typed passwords or file bodies, are
/// never repeated into the task's history.
pub(super) fn approved(tool: &str, args: &serde_json::Value) -> String {
    let reusable =
        |key: &str| key == "id" || key.ends_with("_id") || matches!(key, "path" | "url" | "name");

    let identifiers = args
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(key, _)| reusable(key))
        .filter_map(|(key, value)| match value {
            serde_json::Value::String(text) => {
                Some((key.clone(), serde_json::Value::String(clip(text.clone(), IDENTIFIER))))
            }

            serde_json::Value::Number(_) => Some((key.clone(), value.clone())),
            _ => None,
        })
        .collect::<serde_json::Map<_, _>>();

    if identifiers.is_empty() {
        return tool.to_owned();
    }

    format!("{tool} on {}", serde_json::Value::Object(identifiers))
}

pub(super) fn acknowledged() -> Request {
    Request::Note { jsonrpc: "2.0".into(), method: ACKNOWLEDGED.into(), params: Value::Null }
}

pub(super) fn marks_acknowledgement(note: &Request) -> bool {
    matches!(note, Request::Note { method, .. } if method == ACKNOWLEDGED)
}

/// Forwards one stream NOTE and keeps it. At the acknowledgement's mark it instead records
/// how much text came before as PREAMBLE and tells the client that text was a draft, as a
/// tool step does.
pub(super) async fn receive(
    note: Request,
    pace: &tokio::sync::watch::Sender<progress::Pace>,
    delivered: &mut String,
    preamble: &mut usize,
    notices: &tokio::sync::mpsc::Sender<StreamNotice>,
    notes: &mut Vec<Request>,
) -> Result<(), &'static str> {
    if marks_acknowledgement(&note) {
        *preamble = delivered.len();

        return notices
            .send(StreamNotice::Tool(routing::NAME.into()))
            .await
            .map_err(|_| "The channel stream receiver is unavailable.");
    }

    hold(pace, &note);
    forward_stream(&note, delivered, notices).await?;
    notes.push(note);

    Ok(())
}

/// Removes from TEXT what the provider streamed before the routing acknowledgement, the first
/// PREAMBLE bytes of DELIVERED. The acknowledgement already states the plan, so a provider that
/// runs its own tool loop would otherwise say it twice. A reply that is only that text stays,
/// and so does one that merely starts with the same words.
pub(crate) fn drop_preamble(text: &mut String, delivered: &mut String, preamble: usize) {
    let Some(lead) = delivered.get(..preamble).map(str::trim).filter(|lead| !lead.is_empty())
    else {
        return;
    };

    // A reply taken from the stream splits where the stream did. Any other reply repeats the
    // opening as a part of its own, which white space ends.
    let rest = if text == delivered {
        &delivered[preamble..]
    } else {
        let after = text.trim_start().strip_prefix(lead).unwrap_or_default();

        if after.starts_with(char::is_whitespace) { after } else { "" }
    };

    let rest = rest.trim_start();

    if rest.is_empty() {
        return;
    }

    *text = rest.to_owned();

    // The stream's own separator after the opening would keep the reply from continuing it.
    let kept = delivered[preamble..].trim_start().len();

    delivered.drain(..delivered.len() - kept);
}

pub(crate) async fn forward_stream(
    note: &Request,
    delivered: &mut String,
    notices: &tokio::sync::mpsc::Sender<StreamNotice>,
) -> Result<(), &'static str> {
    let notice = match stream_event(note.clone()) {
        Some(Event::Text { text } | Event::Done { text }) => {
            delivered.push_str(&text);

            StreamNotice::Text(text)
        }

        Some(Event::Tool { name, .. }) => StreamNotice::Tool(name),

        Some(Event::Error { .. } | Event::Context { .. }) | None => return Ok(()),
    };

    notices.send(notice).await.map_err(|_| "The channel stream receiver is unavailable.")
}

pub(crate) fn merge_stream(reply: &mut ModelReply, notes: Vec<Request>) {
    let mut text = String::new();

    for event in notes.into_iter().filter_map(stream_event) {
        match event {
            Event::Text { text: part } | Event::Done { text: part } => text.push_str(&part),
            event => reply.events.push(event),
        }
    }

    if reply.text.is_empty() {
        reply.text = text;
    }
}
