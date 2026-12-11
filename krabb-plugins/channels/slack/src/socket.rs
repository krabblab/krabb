//! Receives Socket Mode events and slash commands and acknowledges them.

use super::*;

async fn acknowledge_envelope(stream: &mut Socket, envelope: &str) -> krabb_core::Result<()> {
    stream.send(Message::Text(json!({"envelope_id": envelope}).to_string().into())).await.map_err(
        |error| {
            krabb_core::Error::Denied(format!("Slack Socket Mode acknowledgement failed: {error}."))
        },
    )
}

/// Answers a `/krabb` command privately at once; its reply follows as a normal message.
async fn acknowledge_command(
    stream: &mut Socket,
    envelope: &str,
    text: &str,
) -> krabb_core::Result<()> {
    let frame =
        json!({"envelope_id": envelope, "payload": {"response_type": "ephemeral", "text": text}});

    stream.send(Message::Text(frame.to_string().into())).await.map_err(|error| {
        krabb_core::Error::Denied(format!("Slack Socket Mode acknowledgement failed: {error}."))
    })
}

/// Turns Slack's `/krabb <command>` into the same text the host recognizes everywhere.
///
/// Slack reserves short names such as `/status`, so Krabb uses one root command.
pub(super) fn command(payload: &Value, channels: &str) -> Option<Value> {
    if payload["command"] != format!("/{}", krabb_core::slash::ROOT) {
        return None;
    }

    let chat = payload["channel_id"].as_str().filter(|chat| channel_allowed(channels, chat))?;

    let sender = payload["user_id"].as_str().filter(|user| !user.is_empty())?;
    let trigger = payload["trigger_id"].as_str().filter(|id| !id.is_empty() && id.len() <= 128)?;
    let arguments = payload["text"].as_str().unwrap_or_default().trim();

    if arguments.len() > 512 || arguments.chars().any(char::is_control) {
        return None;
    }

    let text = format!("/{} {arguments}", krabb_core::slash::ROOT).trim_end().to_owned();

    Some(json!({
        "id": format!("command-{trigger}"),
        "chat": chat,
        "sender": sender,
        "private": chat.starts_with('D'),
        "text": text,
        "thread": null,
        "addressed": true,
        "content": [{"kind": "text", "text": text}],
    }))
}

pub(super) fn channel_allowed(channels: &str, channel: &str) -> bool {
    channels.split(',').map(str::trim).any(|value| value == channel)
}

pub(super) fn message_supported(value: &Value) -> bool {
    value["hidden"] != true
        && value["bot_id"].is_null()
        && value["bot_profile"].is_null()
        && (value["subtype"].is_null() || value["subtype"] == "file_share")
}

#[cfg(not(test))]
pub(super) async fn socket_poll(
    app: &App,
    token: &str,
    channels: &str,
    wait: Duration,
) -> krabb_core::Result<Option<Vec<Value>>> {
    socket_poll_at(app, token, channels, "https://slack.com/api", wait).await
}

/// Reads one Socket Mode envelope. A full wait without traffic means the socket is stale, so it
/// reconnects; a shorter wait, used while a turn runs, just reports no events.
pub(super) async fn socket_poll_at(
    app: &App,
    token: &str,
    channels: &str,
    base: &str,
    wait: Duration,
) -> krabb_core::Result<Option<Vec<Value>>> {
    let mut socket = app.socket.lock().await;

    if socket.is_none() {
        let value = api_at(&app.client, token, "apps.connections.open", json!({}), base).await?;

        let url = value["url"].as_str().ok_or_else(|| {
            krabb_core::Error::Denied("Slack Socket Mode did not return a URL.".into())
        })?;

        *socket = Some(
            connect_async(url)
                .await
                .map_err(|error| {
                    krabb_core::Error::Denied(format!(
                        "Slack Socket Mode connection failed: {error}."
                    ))
                })?
                .0,
        );
    }

    let pending = app.inbox.lock().await.pending.first().cloned();

    if let Some(pending) = pending {
        let stream = socket.as_mut().expect("socket was initialized");

        if let Some(envelope) = pending.envelope.as_deref() {
            acknowledge_envelope(stream, envelope).await?;

            let mut inbox = app.inbox.lock().await;

            if let Some(item) =
                inbox.pending.iter_mut().find(|item| item.sequence == pending.sequence)
            {
                item.envelope = None;

                save_inbox(&inbox)?;
            }
        }

        let mut event = pending.event;

        event["gateway_sequence"] = json!(pending.sequence);
        return Ok(Some(vec![event]));
    }

    let message = {
        let stream = socket.as_mut().expect("socket was initialized");

        match tokio::time::timeout(wait, stream.next()).await {
            Ok(message) => message,
            Err(_) if wait < SOCKET_WAIT => return Ok(Some(Vec::new())),

            Err(_) => {
                return Err(krabb_core::Error::Denied(
                    "Slack Socket Mode polling timed out.".into(),
                ));
            }
        }
    };

    let message = match message {
        None => {
            *socket = None;
            return Ok(None);
        }

        Some(Ok(message)) => message,

        Some(Err(error)) => {
            *socket = None;
            return Err(krabb_core::Error::Denied(format!("Slack Socket Mode failed: {error}.")));
        }
    };

    if let Message::Close(_) = &message {
        *socket = None;
        return Ok(None);
    }

    let Message::Text(text) = message else {
        if !matches!(&message, &Message::Ping(_) | &Message::Pong(_)) {
            *socket = None;
            return Ok(None);
        }

        return Ok(Some(Vec::new()));
    };

    let value: Value = serde_json::from_str(&text).map_err(|error| {
        krabb_core::Error::Denied(format!("Slack Socket Mode event was invalid: {error}."))
    })?;

    if value["type"] == "disconnect" || value["payload"]["type"] == "disconnect" {
        *socket = None;
        return Ok(None);
    }

    let stream = socket.as_mut().expect("socket was initialized");
    let envelope = value["envelope_id"].as_str().map(str::to_owned);

    if value["type"] == "slash_commands" {
        let Some(envelope) = envelope else {
            return Ok(Some(Vec::new()));
        };

        let Some(event) = command(&value["payload"], channels) else {
            acknowledge_command(stream, &envelope, "Krabb is not enabled in this conversation.")
                .await?;

            return Ok(Some(Vec::new()));
        };

        let chat = event["chat"].as_str().map(str::to_owned);
        let attachments = app.attachments.lock().await.clone();

        app.inbox.lock().await.stage_socket([(event, chat, None, None)], &attachments, "")?;
        acknowledge_command(stream, &envelope, "Received.").await?;

        return Ok(app.inbox.lock().await.pending_event().map(|event| vec![event]));
    }

    if let Some(envelope) = envelope.as_deref()
        && (value["payload"]["event"]["type"] != "message"
            || !message_supported(&value["payload"]["event"]))
    {
        acknowledge_envelope(stream, envelope).await?;
    }

    let event = &value["payload"]["event"];

    if event["type"] != "message" || !message_supported(event) {
        return Ok(Some(Vec::new()));
    }

    let Some(chat) = event["channel"].as_str() else {
        if let Some(envelope) = envelope.as_deref() {
            acknowledge_envelope(stream, envelope).await?;
        }

        return Ok(Some(Vec::new()));
    };

    if !channel_allowed(channels, chat) {
        if let Some(envelope) = envelope.as_deref() {
            acknowledge_envelope(stream, envelope).await?;
        }

        return Ok(Some(Vec::new()));
    }

    let Some(timestamp) = event["ts"].as_str().filter(|value| !value.is_empty()) else {
        if let Some(envelope) = envelope.as_deref() {
            acknowledge_envelope(stream, envelope).await?;
        }

        return Ok(Some(Vec::new()));
    };

    let text = event["text"].as_str().unwrap_or_default();
    let content = remember_files(event, &app.attachments).await;

    if text.is_empty() && content.is_empty() {
        if let Some(envelope) = envelope.as_deref() {
            acknowledge_envelope(stream, envelope).await?;
        }

        return Ok(Some(Vec::new()));
    }

    let reply = thread_reply(app, token, chat, event, base).await;

    let event = json!({
        "id": timestamp,
        "chat": chat,
        "sender": event["user"].as_str().unwrap_or_default(),
        "private": chat.starts_with('D'),
        "text": text,
        "thread": event["thread_ts"].as_str(),
        "reply": reply,
        "content": content,
    });

    let attachments = app.attachments.lock().await.clone();

    app.inbox.lock().await.stage_socket(
        [(event, Some(chat.to_owned()), Some(timestamp.to_owned()), envelope.clone())],
        &attachments,
        "",
    )?;

    if let Some(envelope) = envelope {
        acknowledge_envelope(stream, &envelope).await?;

        let mut inbox = app.inbox.lock().await;

        if let Some(item) = inbox.pending.last_mut() {
            item.envelope = None;
            save_inbox(&inbox)?;
        }
    }

    Ok(app.inbox.lock().await.pending_event().map(|event| vec![event]))
}

pub(super) async fn remember_files(
    value: &Value,
    attachments: &Arc<Mutex<BTreeMap<String, Attachment>>>,
) -> Vec<Value> {
    let mut content = Vec::new();

    if let Some(text) = value["text"].as_str().filter(|text| !text.is_empty()) {
        content.push(json!({"kind": "text", "text": text}));
    }

    let mut stored = attachments.lock().await;

    for (index, url) in gifs(value).into_iter().take(4).enumerate() {
        let stamp = value["ts"].as_str().unwrap_or_default().replace('.', "-");
        let id = format!("giphy-{stamp}-{index}");

        if !safe_id(&id) {
            continue;
        }

        let attachment = Attachment {
            url: url.to_owned(),
            name: "giphy.gif".into(),
            mime: Some("image/gif".into()),
            size: None,
        };

        stored.insert(id.clone(), attachment);
        content.push(json!({"kind": "image", "uri": format!("slack://file/{id}"), "alt": "GIF, first frame only"}));
    }

    let Some(files) = value["files"].as_array() else { return content };

    for file in files.iter().take(8) {
        let Some(id) = file["id"].as_str().filter(|value| safe_id(value)) else { continue };

        let Some(url) =
            file["url_private_download"].as_str().or_else(|| file["url_private"].as_str())
        else {
            continue;
        };

        if !allowed_url(url) {
            continue;
        }

        let name = file["name"].as_str().unwrap_or("attachment").to_owned();
        let mime = file["mimetype"].as_str().map(str::to_owned);
        let size = file["size"].as_u64().and_then(|value| usize::try_from(value).ok());
        stored.insert(
            id.to_owned(),
            Attachment { url: url.to_owned(), name: name.clone(), mime: mime.clone(), size },
        );
        let uri = format!("slack://file/{id}");
        let kind = if mime.as_deref().is_some_and(|value| value.starts_with("audio/")) {
            "audio"
        } else if mime.as_deref().is_some_and(|value| value.starts_with("image/")) {
            "image"
        } else {
            "file"
        };

        if kind == "image" {
            content.push(json!({"kind": kind, "uri": uri, "alt": name}));
        } else if kind == "audio" {
            content.push(json!({"kind": kind, "uri": uri, "mime": mime}));
        } else {
            content.push(json!({"kind": kind, "uri": uri, "name": name, "mime": mime}));
        }
    }

    content
}
