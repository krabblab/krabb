//! Saved messages as the transcript shows them, with their roles and times.

use super::*;

pub(super) fn display_model(model: &str, model_available: bool) -> String {
    if model_available { model.into() } else { "unset".into() }
}

/// The text of CONTENT as shown. An attachment the text already names, as in `[Image #1]`, is
/// left out together with its label, since the reader sees it where they placed it.
pub(super) fn message_body(content: &[krabb_core::types::Content]) -> String {
    use krabb_core::types::Content;

    let typed = match content.first() {
        Some(Content::Text { text }) => text.as_str(),
        _ => "",
    };

    let mut parts = Vec::new();
    let mut hiding = false;

    for (index, item) in content.iter().enumerate() {
        // An attachment may arrive as several items, so everything up to the next label is its.
        if let Content::Text { text } = item
            && index > 0
            && is_label(text)
        {
            hiding = typed.contains(text.as_str());
        }

        let text = item.render();

        if !hiding && !text.is_empty() {
            parts.push(text);
        }
    }

    parts.join("\n")
}

/// Whether TEXT is an attachment label such as `[Image #1]`.
pub(super) fn is_label(text: &str) -> bool {
    let Some((kind, number)) = text.strip_prefix('[').and_then(|rest| rest.split_once(" #")) else {
        return false;
    };

    matches!(kind, "Image" | "File" | "Audio")
        && number.strip_suffix(']').is_some_and(|number| number.parse::<usize>().is_ok())
}

pub(super) fn render_messages(messages: &[Message], name: &str) -> String {
    let mut transcript = String::new();

    for message in messages {
        let timestamp = message_timestamp(&message.id);
        let terminal_system = message.id.starts_with("tui-system-")
            || message.sender.as_deref() == Some(krabb_core::types::SYSTEM);
        let label = match &message.role {
            Role::Assistant if terminal_system => format_role_label("System", timestamp.as_deref()),
            Role::User => format_role_label("You", timestamp.as_deref()),
            Role::Assistant => format_role_label(name, timestamp.as_deref()),

            Role::Tool => {
                format_role_label(message.sender.as_deref().unwrap_or("Tool"), timestamp.as_deref())
            }

            Role::System => format_role_label("System", timestamp.as_deref()),
        };

        let body = message_body(&message.content);

        if body.is_empty() {
            continue;
        }

        let body = transcript::shield(&format!("{body}\n"), name, true);
        let body = body.trim_end_matches('\n');

        transcript.push_str(&label);
        transcript.push('\n');
        transcript.push_str(body);
        transcript.push_str("\n\n");
    }

    transcript
}

pub(super) fn format_role_label(label: &str, timestamp: Option<&str>) -> String {
    timestamp.map_or_else(|| label.to_owned(), |timestamp| format!("{label} | {timestamp}"))
}

pub(super) fn message_timestamp(id: &str) -> Option<String> {
    let parts = id.split('-').collect::<Vec<_>>();
    let timestamp = match parts.as_slice() {
        ["tui", "user", timestamp, ..]
        | ["tui", "assistant", timestamp, ..]
        | ["schedule", "user", timestamp, ..]
        | ["schedule", "assistant", timestamp, ..] => *timestamp,
        ["tui", "system", "command", timestamp, ..]
        | ["tui", "system", "assistant", timestamp, ..]
        | ["tui", "interaction", "user", timestamp, ..]
        | ["tui", "interaction", "assistant", timestamp, ..] => *timestamp,
        ["tui", "system", "interaction", "assistant", timestamp, ..]
        | ["tui", "system", "notice", timestamp, ..]
        | ["schedule", "notice", "at", timestamp, ..]
        | ["task", "notice", "at", timestamp, ..]
        | ["job", "notice", "at", timestamp, ..]
        | ["progress", "at", timestamp, ..] => *timestamp,
        _ => return None,
    };

    let digits = timestamp.len();

    if digits < 13 || !timestamp.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }

    let timestamp = timestamp.parse::<u128>().ok()?;

    let seconds = match digits {
        19.. => timestamp / 1_000_000_000,
        16..=18 => timestamp / 1_000_000,
        13..=15 => timestamp / 1_000,
        _ => return None,
    };

    super::super::date::format_datetime(u64::try_from(seconds).ok()?)
}

pub(super) fn current_timestamp() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs());

    super::super::date::format_datetime(seconds).unwrap_or_else(|| "time unavailable".into())
}
