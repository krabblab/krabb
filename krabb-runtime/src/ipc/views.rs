//! Session, delivery, and message values that clients receive.

use super::*;

/// A fingerprint of the saved session, so a client that polls `session.get` with the
/// revision it last saw receives the conversation again only after it changes.
pub(super) fn revision(session: &crate::state::Session) -> String {
    use std::hash::Hasher as _;

    struct Fingerprint(std::collections::hash_map::DefaultHasher);

    impl std::io::Write for Fingerprint {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.write(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let mut fingerprint = Fingerprint(std::collections::hash_map::DefaultHasher::new());
    let _ = serde_json::to_writer(&mut fingerprint, session);

    format!("{:016x}", fingerprint.0.finish())
}

pub(crate) fn summary(session: &crate::state::Session) -> Value {
    let short =
        |value: Option<&String>| value.map(|value| crate::clip(value.clone(), SUMMARY_LIMIT));

    json!({
        "id": crate::clip(session.id.clone(), SUMMARY_LIMIT),
        "model": crate::clip(session.model.clone(), SUMMARY_LIMIT),
        "pinned": session.pinned,
        "channel": short(session.channel.as_ref()),
        "chat": short(session.chat.as_ref()),
        "thread": short(session.thread.as_ref()),
        "private": session.private,
        "archived": session.archived,
        "context_usage": session.context_usage,
        "status": crate::clip(session.status.clone(), SUMMARY_LIMIT),
        "messages": session.messages.len(),
        "queued": session.queued.len(),
        "inflight": session.inflight.is_some(),
        "created": session.created,
        "updated": session.updated,
    })
}

pub(crate) fn delivery(item: &crate::state::Delivery) -> Value {
    json!({
        "id": crate::clip(item.id.clone(), SUMMARY_LIMIT),
        "channel": crate::clip(item.channel.clone(), SUMMARY_LIMIT),
        "chat": crate::clip(item.chat.clone(), SUMMARY_LIMIT),
        "thread": item.thread.as_ref().map(|value| crate::clip(value.clone(), SUMMARY_LIMIT)),
        "message_id": item.message_id.as_ref().map(|value| crate::clip(value.clone(), SUMMARY_LIMIT)),
        "status": format!("{:?}", item.status).to_lowercase(),
        "attempts": item.attempts,
        "error": item.last_error.as_ref().map(|value| crate::clip(value.clone(), SUMMARY_LIMIT)),
        "created": item.created,
        "updated": item.updated,
    })
}

pub(crate) fn detail(session: &crate::state::Session) -> Value {
    view(session, None)
}

/// SESSION with the text of the message ID whole, for the person who opened that one.
pub(crate) fn detail_around(session: &crate::state::Session, id: &str) -> Value {
    view(session, Some(id))
}

fn view(session: &crate::state::Session, whole: Option<&str>) -> Value {
    let mut messages = Vec::new();
    let mut truncated = false;
    let queue = queue::view(session);
    let reserved =
        serde_json::to_vec(&queue).map_or(FRAME, |bytes| bytes.len()).saturating_add(DETAIL_LIMIT);

    for item in session.messages.iter().rev() {
        let limit =
            if whole == Some(item.id.as_str()) { crate::search::WHOLE } else { DETAIL_LIMIT };

        let item = message_text(item, limit);
        messages.push(item);

        if serde_json::to_vec(&messages)
            .map_or(true, |bytes| bytes.len().saturating_add(reserved) > FRAME)
        {
            messages.pop();

            truncated = true;
            break;
        }
    }

    messages.reverse();
    let mut value = summary(session);
    value["messages"] = Value::Array(messages);
    value["queue"] = queue;
    value["workspace"] =
        session.workspace.as_ref().map_or(Value::Null, |path| Value::String(path.clone()));

    value["truncated"] = Value::Bool(truncated);
    value
}

pub(super) fn message_value(message: &Message) -> Value {
    message_text(message, DETAIL_LIMIT)
}

/// MESSAGE as clients read it, each of its texts cut to LIMIT bytes.
fn message_text(message: &Message, limit: usize) -> Value {
    let role = match message.role {
        Role::System => "system",
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::Tool => "tool",
    };

    let content = message
        .content
        .iter()
        .filter_map(|item| {
            Some(match item {
                Content::Context { .. } => return None,
                Content::Text { text } => json!({
                    "kind": "text",
                    "text": crate::clip(text.clone(), limit),
                }),

                Content::Image { uri, alt } => json!({
                    "kind": "image",
                    "uri": crate::clip(uri.clone(), DETAIL_LIMIT),
                    "alt": alt.as_ref().map(|value| crate::clip(value.clone(), DETAIL_LIMIT)),
                }),

                Content::File { uri, name, mime } => json!({
                    "kind": "file",
                    "uri": crate::clip(uri.clone(), DETAIL_LIMIT),
                    "name": crate::clip(name.clone(), DETAIL_LIMIT),
                    "mime": mime.as_ref().map(|value| crate::clip(value.clone(), DETAIL_LIMIT)),
                }),

                Content::Audio { uri, mime } => json!({
                    "kind": "audio",
                    "uri": crate::clip(uri.clone(), DETAIL_LIMIT),
                    "mime": mime.as_ref().map(|value| crate::clip(value.clone(), DETAIL_LIMIT)),
                }),

                Content::ToolCall { name, args, id, thought_signature } => json!({
                    "kind": "tool_call",
                    "name": crate::clip(name.clone(), DETAIL_LIMIT),
                    "args": args,
                    "id": id.as_ref().map(|value| crate::clip(value.clone(), SUMMARY_LIMIT)),
                    "thought_signature": thought_signature
                        .as_ref()
                        .map(|value| crate::clip(value.clone(), DETAIL_LIMIT)),
                }),
            })
        })
        .collect::<Vec<_>>();

    json!({
        "id": crate::clip(message.id.clone(), SUMMARY_LIMIT),
        "session": crate::clip(message.session.clone(), SUMMARY_LIMIT),
        "role": role,
        "sender": message.sender.as_ref().map(|value| crate::clip(value.clone(), SUMMARY_LIMIT)),
        "content": content,
    })
}
