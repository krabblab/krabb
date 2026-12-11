//! Normalizes received Signal messages, stickers, and attachment references.

use super::*;

pub(super) fn normalize(value: &Value) -> Option<Value> {
    let envelope = value.get("envelope")?;

    let data = envelope.get("dataMessage")?;
    let source = envelope["sourceNumber"].as_str().or_else(|| envelope["source"].as_str())?;
    let timestamp = envelope["timestamp"].as_i64().unwrap_or_default();
    let group_id = data["groupInfo"]["groupId"].as_str();
    let group = group_id.unwrap_or(source);
    let text = data["message"].as_str().unwrap_or_default();

    if text.is_empty()
        && data["attachments"].as_array().is_none()
        && sticker(&data["sticker"]).is_none()
    {
        return None;
    }

    let content = content(data, group_id.map_or("recipient", |_| "group"), group);

    Some(json!({
        "id": format!("{source}:{group}:{timestamp}"),
        "message": timestamp.to_string(),
        "reply": Reply::from_parts(&data["quote"]["id"], &data["quote"]["author"], data["quote"]["text"].as_str()),
        "chat": group,
        "sender": source,
        "private": data["groupInfo"].is_null(),
        "text": text,
        "content": content,
    }))
}

fn content(data: &Value, origin_kind: &str, origin: &str) -> Vec<Value> {
    let mut items = Vec::new();

    if let Some(text) = data["message"].as_str().filter(|text| !text.is_empty()) {
        items.push(json!({"kind": "text", "text": text}));
    }

    for attachment in data["attachments"].as_array().into_iter().flatten().take(8) {
        let id = attachment["id"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| attachment["id"].as_i64().map(|value| value.to_string()));

        let Some(id) = id.filter(|id| !id.is_empty() && id.len() <= 128) else { continue };

        let Some(uri) = attachment_uri(&id, origin_kind, origin) else { continue };

        let mime = attachment["contentType"].as_str();
        let name = attachment["filename"].as_str().unwrap_or("attachment");

        let kind = if mime.is_some_and(|value| value.starts_with("audio/")) {
            "audio"
        } else if mime.is_some_and(|value| value.starts_with("image/")) {
            "image"
        } else {
            "file"
        };

        if kind == "image" {
            items.push(json!({"kind": kind, "uri": uri, "alt": name}));
        } else if kind == "audio" {
            items.push(json!({"kind": kind, "uri": uri, "mime": mime}));
        } else {
            items.push(json!({"kind": kind, "uri": uri, "name": name, "mime": mime}));
        }
    }

    if let Some((pack, sticker)) = sticker(&data["sticker"]) {
        items.push(json!({"kind": "image", "uri": format!("signal://sticker/{pack}/{sticker}"), "alt": "Sticker"}));
    }

    items
}

fn sticker(value: &Value) -> Option<(&str, u64)> {
    let pack = value["packId"].as_str()?;
    let id = value["stickerId"].as_u64()?;

    valid_sticker(pack, id).then_some((pack, id))
}

pub(super) fn valid_sticker(pack: &str, id: u64) -> bool {
    !pack.is_empty()
        && pack.len() <= 64
        && pack.bytes().all(|byte| byte.is_ascii_hexdigit())
        && id <= u64::from(u16::MAX)
}

fn attachment_uri(id: &str, origin_kind: &str, origin: &str) -> Option<String> {
    if id.is_empty()
        || id.len() > 128
        || id.chars().any(|character| character.is_control() || matches!(character, '?' | '#'))
        || origin.is_empty()
        || origin.len() > 128
        || origin.chars().any(char::is_control)
    {
        return None;
    }

    Some(format!("signal://attachment/{id}?{origin_kind}={}", URL_SAFE_NO_PAD.encode(origin)))
}

pub(super) enum AttachmentOrigin {
    Recipient(String),
    Group(String),
}

pub(super) fn attachment_origin(query: &str) -> krabb_core::Result<AttachmentOrigin> {
    let (kind, encoded) = query
        .split_once('=')
        .ok_or_else(|| krabb_core::Error::Denied("Signal attachment origin is missing.".into()))?;

    let origin = URL_SAFE_NO_PAD
        .decode(encoded)
        .map_err(|_| krabb_core::Error::Denied("Signal attachment origin is invalid.".into()))?;

    let origin = String::from_utf8(origin)
        .map_err(|_| krabb_core::Error::Denied("Signal attachment origin is invalid.".into()))?;

    if origin.is_empty() || origin.len() > 128 || origin.chars().any(char::is_control) {
        return Err(krabb_core::Error::Denied("Signal attachment origin is invalid.".into()));
    }

    match kind {
        "recipient" => Ok(AttachmentOrigin::Recipient(origin)),
        "group" => Ok(AttachmentOrigin::Group(origin)),
        _ => Err(krabb_core::Error::Denied("Signal attachment origin is invalid.".into())),
    }
}
