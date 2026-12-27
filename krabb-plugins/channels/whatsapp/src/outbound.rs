//! Sends WhatsApp text and media messages through the Graph API.

use super::*;

pub(super) async fn send(app: &App, params: &Value) -> krabb_core::Result<Value> {
    let chat = params["chat"]
        .as_str()
        .filter(|value| value.len() <= 64)
        .ok_or_else(|| krabb_core::Error::Denied("send.chat is invalid.".into()))?;

    let text = params["text"].as_str().unwrap_or_default();
    let token = token()?;
    let base = graph_url()?;
    let mut result = Value::Null;
    let mut references = Vec::new();

    let parts =
        if params["format"] == "markdown" { formatted_parts(text) } else { chunks(text, 4_000) };

    for part in parts {
        if part.is_empty() {
            continue;
        }

        result = graph(
            app,
            &format!("{base}/{}/messages", phone()?),
            &token,
            json!({"messaging_product":"whatsapp","to":chat,"type":"text","text":{"body":part}}),
        )
        .await?;

        if let Some(reply) =
            Reply::from_parts(&result["messages"][0]["id"], &Value::Null, Some(&part))
        {
            references.push(reply);
        }
    }

    if let Some(values) = params["content"].as_array() {
        for value in values {
            let item: Content = serde_json::from_value(value.clone())
                .map_err(|_| krabb_core::Error::Denied("send.content is invalid.".into()))?;

            let rendered = item.render();

            result = match item {
                Content::Context { .. } => continue,

                Content::Text { text } => {
                    graph(
                        app,
                        &format!("{base}/{}/messages", phone()?),
                        &token,
                        json!({"messaging_product":"whatsapp","to":chat,"type":"text","text":{"body":text}}),
                    )
                    .await?
                }

                Content::Image { uri, alt } => {
                    send_media(app, &base, &token, chat, &uri, "image", None, alt.as_deref()).await?
                }

                Content::Audio { uri, mime } => {
                    send_media(app, &base, &token, chat, &uri, "audio", mime.as_deref(), None).await?
                }

                Content::File { uri, name, mime } => {
                    send_media(app, &base, &token, chat, &uri, "document", mime.as_deref(), Some(&name)).await?
                }

                Content::ToolCall { .. } => graph(
                    app,
                    &format!("{base}/{}/messages", phone()?),
                    &token,
                    json!({
                        "messaging_product": "whatsapp",
                        "to": chat,
                        "type": "text",
                        "text": {"body": item.render()}
                    }),
                )
                .await?,
            };

            if let Some(reply) =
                Reply::from_parts(&result["messages"][0]["id"], &Value::Null, Some(&rendered))
            {
                references.push(reply);
            }
        }
    }

    if result.is_null() {
        return Err(krabb_core::Error::Denied("send.text is required.".into()));
    }

    if result.is_object() {
        result["references"] = json!(references);
    }

    Ok(result)
}

#[allow(clippy::too_many_arguments)]
async fn send_media(
    app: &App,
    base: &str,
    token: &str,
    chat: &str,
    uri: &str,
    kind: &str,
    mime: Option<&str>,
    name: Option<&str>,
) -> krabb_core::Result<Value> {
    let root = media_root()?;
    let phone = phone()?;

    send_media_at(app, base, token, chat, uri, kind, mime, name, &phone, &root).await
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn send_media_at(
    app: &App,
    base: &str,
    token: &str,
    chat: &str,
    uri: &str,
    kind: &str,
    mime: Option<&str>,
    name: Option<&str>,
    phone: &str,
    root: &std::path::Path,
) -> krabb_core::Result<Value> {
    let path = local_media_at(uri, root)?;

    let bytes = fs::read(&path).map_err(|error| {
        krabb_core::Error::Denied(format!("WhatsApp attachment could not be read: {error}."))
    })?;

    if bytes.len() > krabb_core::limits::attachment() {
        return Err(krabb_core::Error::Denied("WhatsApp attachment is too large.".into()));
    }

    let filename = name
        .and_then(|value| {
            PathBuf::from(value).file_name().and_then(|value| value.to_str()).map(str::to_owned)
        })
        .unwrap_or_else(|| "attachment.bin".into());

    let mut part = reqwest::multipart::Part::bytes(bytes).file_name(filename.clone());

    if let Some(mime) = mime {
        part = part.mime_str(mime).map_err(|_| {
            krabb_core::Error::Denied("WhatsApp attachment MIME type is invalid.".into())
        })?;
    }

    let upload = app
        .client
        .post(format!("{base}/{phone}/media"))
        .bearer_auth(token)
        .multipart(
            reqwest::multipart::Form::new()
                .text("messaging_product", "whatsapp")
                .part("file", part),
        )
        .send()
        .await
        .map_err(|error| krabb_core::Error::Denied(format!("WhatsApp upload failed: {error}.")))?;

    let body = collect(upload.bytes_stream(), BODY_LIMIT, "WhatsApp upload response").await?;

    let media: Value = serde_json::from_slice(&body).map_err(|error| {
        krabb_core::Error::Denied(format!("WhatsApp upload response failed: {error}."))
    })?;

    let id = media["id"]
        .as_str()
        .ok_or_else(|| krabb_core::Error::Denied("WhatsApp upload returned no media ID.".into()))?;

    let body = match kind {
        "image" => {
            json!({"messaging_product":"whatsapp","to":chat,"type":"image","image":{"id":id}})
        }

        "audio" => {
            json!({"messaging_product":"whatsapp","to":chat,"type":"audio","audio":{"id":id}})
        }

        "document" => {
            json!({"messaging_product":"whatsapp","to":chat,"type":"document","document":{"id":id,"filename":filename}})
        }

        _ => {
            return Err(krabb_core::Error::Denied("WhatsApp attachment type is invalid.".into()));
        }
    };

    graph(app, &format!("{base}/{phone}/messages"), token, body).await
}

pub(super) async fn graph(
    app: &App,
    url: &str,
    token: &str,
    body: Value,
) -> krabb_core::Result<Value> {
    for attempt in 0..=2 {
        let response =
            app.client.post(url).bearer_auth(token).json(&body).send().await.map_err(sent)?;

        let status = response.status();

        let retry_after = krabb_http::retry_after(response.headers());

        let response_bytes =
            collect(response.bytes_stream(), BODY_LIMIT, "WhatsApp response").await?;

        let parsed = serde_json::from_slice::<Value>(&response_bytes);
        let value = parsed.as_ref().ok().cloned().unwrap_or(Value::Null);

        if attempt < 2
            && let Some(delay) = retry_delay(status, &value, retry_after)
        {
            tokio::time::sleep(delay).await;
            continue;
        }

        let body = parsed.map_err(|error| {
            krabb_core::Error::Denied(format!("WhatsApp response failed: {error}."))
        })?;

        if !status.is_success() || body.get("error").is_some() {
            return Err(krabb_core::Error::Denied("WhatsApp rejected the request.".into()));
        }

        return Ok(body);
    }

    unreachable!("the final attempt returns its result")
}

/// A send that may have reached WhatsApp is uncertain, so the host does not repeat it.
fn sent(error: reqwest::Error) -> krabb_core::Error {
    let connected = !error.is_connect();

    match krabb_http::transport(&error, "WhatsApp") {
        krabb_core::Error::Failed { failure, message } if failure.kind.retryable() && connected => {
            krabb_core::failure::Failure::new(krabb_core::failure::Kind::Uncertain)
                .error(format!("{message} Delivery may be uncertain."))
        }

        error => error,
    }
}

pub(super) fn retry_delay(
    status: reqwest::StatusCode,
    body: &Value,
    header: Option<u64>,
) -> Option<Duration> {
    if body["messages"].as_array().is_some_and(|messages| !messages.is_empty()) {
        return None;
    }

    let code = body["error"]["code"].as_u64();

    if status != reqwest::StatusCode::TOO_MANY_REQUESTS
        && !(status.is_client_error() && matches!(code, Some(130429 | 131056)))
    {
        return None;
    }

    let seconds = header.unwrap_or(if code == Some(131056) { 6 } else { 1 });

    (seconds <= 6).then(|| Duration::from_secs(seconds))
}

pub(super) fn formatted_parts(source: &str) -> Vec<String> {
    let syntax = krabb_text::Syntax {
        bold: "*",
        italic: "_",
        strike: "~",
        escape: false,
        links: false,
        headings: false,
        language: false,
    };

    syntax.chunks(&krabb_text::Document::parse(source, false), 4000)
}

pub(super) fn chunks(value: &str, limit: usize) -> Vec<String> {
    let mut output = Vec::new();
    let mut current = String::new();

    for value in value.chars() {
        current.push(value);

        if current.chars().count() == limit {
            output.push(std::mem::take(&mut current));
        }
    }

    if !current.is_empty() || output.is_empty() {
        output.push(current);
    }

    output
}
