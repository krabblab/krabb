//! Normalizes gateway messages, attachments, commands, and interactions for the host.

use super::*;

/// The `message_reference.type` of a forwarded message, which is not a reply.
const FORWARD: u64 = 1;

/// The message a reply references; one from another conversation keeps only its identity.
fn reference(value: &Value, channel: &str) -> Option<Reply> {
    let reference = &value["message_reference"];
    let referenced = &value["referenced_message"];
    let local = |item: &Value| item["channel_id"].as_str().is_none_or(|id| id == channel);

    if local(reference) && local(referenced) {
        Reply::from_parts(
            &reference["message_id"],
            &referenced["author"]["id"],
            referenced["content"].as_str(),
        )
    } else {
        Reply::from_parts(
            &reference["message_id"],
            &Value::Null,
            Some("[Referenced message is outside this conversation.]"),
        )
    }
}

pub(super) fn normalize(value: &serde_json::Value) -> Option<serde_json::Value> {
    if value["author"]["bot"].as_bool() == Some(true) {
        return None;
    }

    let message_id = value["id"].as_str()?;
    let channel = value["channel_id"].as_str()?;
    let forwarded = value["message_reference"]["type"].as_u64() == Some(FORWARD);

    let text = value["content"]
        .as_str()
        .filter(|text| !text.is_empty())
        .or_else(|| {
            forwarded
                .then(|| value["message_snapshots"][0]["message"]["content"].as_str())
                .flatten()
        })
        .unwrap_or_default();

    let mut content = Vec::new();

    if !text.is_empty() {
        content.push(json!({"kind": "text", "text": text}));
    }

    if let Some(attachments) = value["attachments"].as_array() {
        for attachment in attachments {
            let Some(id) = attachment["id"].as_str().filter(|value| snowflake(value)) else {
                continue;
            };

            let uri = format!("discord://attachment/{channel}/{message_id}/{id}");
            let mime = attachment["content_type"].as_str();
            let voice = attachment["flags"].as_u64().is_some_and(|flags| flags & (1 << 13) != 0);

            let kind = if voice || mime.is_some_and(|value| value.starts_with("audio/")) {
                "audio"
            } else if mime.is_some_and(|value| value.starts_with("image/")) {
                "image"
            } else {
                "file"
            };

            if kind == "image" {
                content.push(
                    json!({"kind": kind, "uri": uri, "alt": attachment["description"].as_str()}),
                );
            } else if kind == "audio" {
                content.push(json!({"kind": kind, "uri": uri, "mime": mime}));
            } else {
                content.push(json!({"kind": kind, "uri": uri, "name": attachment["filename"].as_str().unwrap_or("attachment"), "mime": mime}));
            }
        }
    }

    for item in value["sticker_items"].as_array().into_iter().flatten().take(3) {
        let name = item["name"].as_str().unwrap_or("sticker");

        match sticker(item) {
            Some((id, ..)) => content.push(json!({"kind": "image", "uri": format!("discord://attachment/{channel}/{message_id}/{id}"), "alt": format!("Sticker {name}")})),
            None => content.push(json!({"kind": "text", "text": format!("[Sticker {name} omitted because animated Lottie stickers are not read.]")})),
        }
    }

    let previews = previews(value).len();

    for index in 0..previews {
        content.push(json!({"kind": "image", "uri": format!("discord://attachment/{channel}/{message_id}/e{index}"), "alt": "Link preview"}));
    }

    if previews == 0 && gif_link(text) {
        content.push(json!({"kind": "image", "uri": format!("discord://attachment/{channel}/{message_id}/e0"), "alt": "GIF, first frame only"}));
    }

    if content.is_empty() {
        return None;
    }

    let thread = value["thread_id"]
        .as_str()
        .or_else(|| value["thread"]["id"].as_str())
        .or_else(|| matches!(value["channel_type"].as_u64(), Some(10..=12)).then_some(channel))
        .or_else(|| matches!(value["type"].as_u64(), Some(11 | 12)).then(|| channel));

    Some(json!({
        "id": message_id,
        "reply": if forwarded { None } else { reference(value, channel) },
        "chat": channel,
        "kind": if value["guild_id"].is_string() { "guild" } else { "private" },
        "private": !value["guild_id"].is_string(),
        "thread": thread,
        "topic": thread,
        "sender": value["author"]["id"],
        "roles": value["member"]["roles"],
        "text": text,
        "content": content,
    }))
}

pub(super) fn remember_attachments(value: &Value, attachments: &mut BTreeMap<String, Attachment>) {
    let expires = Instant::now() + ATTACHMENT_TTL;

    for item in value["sticker_items"].as_array().into_iter().flatten() {
        if let Some((id, name, extension)) = sticker(item) {
            let url = format!("https://media.discordapp.net/stickers/{id}.{extension}");

            let name =
                safe_name(&format!("{name}.{extension}")).unwrap_or_else(|| "sticker".into());

            let mime = Some(format!("image/{extension}"));

            attachments.insert(id.into(), Attachment { url, name, mime, size: None, expires });
        }
    }

    if let Some(message) = value["id"].as_str() {
        for (index, url) in previews(value).into_iter().enumerate() {
            let attachment = Attachment {
                url: url.into(),
                name: "preview.bin".into(),
                mime: None,
                size: None,
                expires,
            };

            attachments.insert(format!("{message}-e{index}"), attachment);
        }
    }

    let Some(values) = value["attachments"].as_array() else {
        prune(attachments);
        return;
    };

    for value in values {
        let Some(id) = value["id"].as_str().filter(|value| snowflake(value)) else {
            continue;
        };

        let Some(url) = value["url"].as_str().filter(|value| discord_media_url(value)) else {
            continue;
        };

        let name = value["filename"]
            .as_str()
            .and_then(safe_name)
            .unwrap_or_else(|| "attachment.bin".into());

        let mime = value["content_type"].as_str().map(str::to_owned);
        let size = value["size"].as_u64().and_then(|value| usize::try_from(value).ok());

        attachments.insert(id.into(), Attachment { url: url.into(), name, mime, size, expires });
    }

    prune(attachments);
}

fn prune(attachments: &mut BTreeMap<String, Attachment>) {
    while attachments.len() > ATTACHMENTS {
        let Some(oldest) =
            attachments.iter().min_by_key(|(_, value)| value.expires).map(|(id, _)| id.clone())
        else {
            break;
        };

        attachments.remove(&oldest);
    }
}

/// Turns a native application command into the same text a user could type.
fn command(value: &Value) -> Option<Value> {
    let id = value["id"].as_str().filter(|id| snowflake(id))?;
    let channel = value["channel_id"].as_str().filter(|id| snowflake(id))?;
    let name = value["data"]["name"].as_str().and_then(krabb_core::slash::find)?.name;
    let token = value["token"].as_str().filter(|token| interaction_token(token))?;
    let sender = value["member"]["user"]["id"].as_str().or_else(|| value["user"]["id"].as_str())?;

    let arguments = value["data"]["options"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|option| option["name"] == "arguments")
        .and_then(|option| option["value"].as_str())
        .filter(|text| text.len() <= 512 && !text.chars().any(char::is_control))
        .unwrap_or_default();

    let text =
        if arguments.is_empty() { format!("/{name}") } else { format!("/{name} {arguments}") };

    // Match the message path so a command in a thread reaches that thread's conversation.
    let thread = matches!(value["channel"]["type"].as_u64(), Some(10..=12)).then_some(channel);

    Some(json!({
        "id": id,
        "chat": channel,
        "kind": if value["guild_id"].is_string() { "guild" } else { "private" },
        "private": !value["guild_id"].is_string(),
        "thread": thread,
        "topic": thread,
        "sender": sender,
        "roles": value["member"]["roles"],
        "text": text,
        "content": [{"kind": "text", "text": text}],
        "addressed": true,
        "command": true,
        "callback_id": id,
        "callback_token": token,
    }))
}

fn interaction_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= 512
        && token.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._~-".contains(&byte))
}

pub(super) fn normalize_interaction(value: &Value) -> Option<Value> {
    if value["type"].as_u64() == Some(2) {
        return command(value);
    }

    if value["type"].as_u64() != Some(3) {
        return None;
    }

    let id = value["id"].as_str()?;

    let channel = value["channel_id"].as_str()?;

    if !snowflake(id) || !snowflake(channel) {
        return None;
    }

    let data = value["data"]["custom_id"].as_str()?;

    if !custom_id(data) {
        return None;
    }

    let token = value["token"].as_str().filter(|token| interaction_token(token))?;

    let sender = value["member"]["user"]["id"].as_str().or_else(|| value["user"]["id"].as_str())?;

    let roles = value["member"]["roles"].as_array().cloned().unwrap_or_default();

    Some(json!({
        "id": id,
        "kind": "callback",
        "chat": channel,
        "private": value["guild_id"].is_null(),
        "thread": null,
        "topic": null,
        "sender": sender,
        "roles": roles,
        "text": "",
        "content": [],
        "callback_id": id,
        "data": data,
        "callback_token": token,
    }))
}

pub(super) enum Action {
    Event(Option<Value>),
    Heartbeat(Value),
    Reconnect,
    Reject { resumable: bool },
    Ignore,
}

pub(super) fn action(value: &Value) -> Action {
    match value["op"].as_u64() {
        Some(0) if value["t"] == "MESSAGE_CREATE" => Action::Event(normalize(&value["d"])),

        Some(0) if value["t"] == "INTERACTION_CREATE" => {
            Action::Event(normalize_interaction(&value["d"]))
        }

        Some(1) => Action::Heartbeat(value["d"].clone()),
        Some(7) => Action::Reconnect,
        Some(9) => Action::Reject { resumable: value["d"].as_bool().unwrap_or(false) },
        _ => Action::Ignore,
    }
}

pub(super) fn response_body(
    status: reqwest::StatusCode,
    body: serde_json::Value,
) -> krabb_core::Result<serde_json::Value> {
    if !status.is_success() {
        return Err(krabb_core::Error::Denied(format!(
            "Discord rejected the request: {}.",
            body["message"].as_str().unwrap_or("unknown error")
        )));
    }

    Ok(body)
}
