//! Serves the WhatsApp webhook, verifies its requests, and normalizes their messages.

use super::*;

#[cfg(not(test))]
pub(super) async fn webhook_loop(listener: TcpListener, app: App) {
    let connections = Arc::new(Semaphore::new(CONNECTION_LIMIT));

    loop {
        let Ok((mut stream, _)) = listener.accept().await else { continue };

        let Ok(permit) = connections.clone().try_acquire_owned() else {
            continue;
        };

        let app = app.clone();

        tokio::spawn(async move {
            let _permit = permit;
            let secret = app_secret().ok();
            let verify = verify_token().ok();
            let response =
                handle_http_with(&mut stream, &app, secret.as_deref(), verify.as_deref())
                    .await
                    .unwrap_or_else(http_error_response);

            let body = response.1.as_bytes();
            let header = format!(
                "HTTP/1.1 {}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                response.0,
                body.len()
            );

            let _ = timeout(REQUEST_TIMEOUT, async {
                stream.write_all(header.as_bytes()).await?;
                stream.write_all(body).await
            })
            .await;
        });
    }
}

pub(super) async fn handle_http_with(
    stream: &mut (impl tokio::io::AsyncRead + Unpin),
    app: &App,
    secret: Option<&str>,
    verify: Option<&str>,
) -> Result<(u16, String), HttpError> {
    timeout(REQUEST_TIMEOUT, handle_http_inner(stream, app, secret, verify))
        .await
        .map_err(|_| HttpError::Invalid("Webhook request timed out.".into()))?
}

async fn handle_http_inner(
    stream: &mut (impl tokio::io::AsyncRead + Unpin),
    app: &App,
    secret: Option<&str>,
    verify: Option<&str>,
) -> Result<(u16, String), HttpError> {
    let mut bytes = Vec::new();

    let mut buffer = [0_u8; 4096];
    let header_end;

    loop {
        let count = stream.read(&mut buffer).await.map_err(|error| error.to_string())?;

        if count == 0 {
            return Err("Webhook request was incomplete.".into());
        }

        bytes.extend_from_slice(&buffer[..count]);

        if let Some(position) = bytes.windows(4).position(|value| value == b"\r\n\r\n") {
            header_end = position + 4;

            if header_end > HEADER_LIMIT {
                return Err("Webhook headers were too large.".into());
            }

            break;
        }

        if bytes.len() > HEADER_LIMIT {
            return Err("Webhook headers were too large.".into());
        }
    }

    let header =
        std::str::from_utf8(&bytes[..header_end]).map_err(|_| "Webhook headers were invalid.")?;

    let mut lines = header.split("\r\n");
    let request = lines.next().ok_or("Webhook request was invalid.")?.to_owned();
    let mut length = 0_usize;
    let mut signature = None;

    for line in lines {
        let Some((name, value)) = line.split_once(':') else { continue };

        if name.eq_ignore_ascii_case("Content-Length") {
            length = value.trim().parse().map_err(|_| "Webhook length was invalid.")?;
        } else if name.eq_ignore_ascii_case("X-Hub-Signature-256") {
            signature = Some(value.trim().to_owned());
        }
    }

    let request_end = header_end.checked_add(length).ok_or("Webhook request was too large.")?;

    if request_end > BODY_LIMIT {
        return Err("Webhook request was too large.".into());
    }

    while bytes.len() < request_end {
        let remaining = request_end - bytes.len();
        let read_limit = remaining.min(buffer.len());

        let count =
            stream.read(&mut buffer[..read_limit]).await.map_err(|error| error.to_string())?;

        if count == 0 {
            return Err("Webhook body was incomplete.".into());
        }

        bytes.extend_from_slice(&buffer[..count]);
    }

    let body = &bytes[header_end..header_end + length];

    if request.starts_with("GET ") {
        return challenge_with(&request, verify.ok_or("Webhook verification token is missing.")?)
            .map_err(HttpError::from);
    }

    if !request.starts_with("POST ") {
        return Err("Webhook method is not supported.".into());
    }

    verify_with(body, signature.as_deref(), secret.ok_or("Webhook secret is missing.")?)?;

    let value: Value = serde_json::from_slice(body).map_err(|_| "Webhook JSON was invalid.")?;
    let events = normalize(&value);
    let mut queue = app.queue.lock().await;

    match queue.stage(events) {
        Ok(()) => {}

        Err(InboxStageError::TooLarge) => {
            return Err(HttpError::Invalid("Webhook event exceeds the JSONL frame limit.".into()));
        }

        Err(InboxStageError::Full) => {
            return Err(HttpError::Retryable("WhatsApp webhook queue is full.".into()));
        }

        Err(InboxStageError::Store(error)) => {
            return Err(HttpError::Retryable(error.to_string()));
        }
    }

    Ok((200, "OK".into()))
}

pub(super) fn challenge_with(request: &str, expected: &str) -> Result<(u16, String), String> {
    let path = request.split_whitespace().nth(1).ok_or("Webhook path was invalid.")?;
    let mut mode = None;
    let mut token = None;
    let mut challenge = None;

    let url = reqwest::Url::parse(&format!("http://localhost{path}"))
        .map_err(|_| "Webhook path was invalid.")?;

    for (key, value) in url.query_pairs() {
        let key = key.as_ref();

        match key {
            "hub.mode" => mode = Some(value.into_owned()),
            "hub.verify_token" => token = Some(value.into_owned()),
            "hub.challenge" => challenge = Some(value.into_owned()),

            _ => {}
        }
    }

    // Compared in constant time, like the signature: anyone can call this, and guess.
    let matches = token.is_some_and(|token| constant_time(token.as_bytes(), expected.as_bytes()));

    if mode.as_deref() == Some("subscribe") && matches {
        return Ok((200, challenge.unwrap_or_default()));
    }

    Err("Webhook verification failed.".into())
}

pub(super) fn verify_with(
    body: &[u8],
    signature: Option<&str>,
    secret: &str,
) -> Result<(), String> {
    let signature = signature.ok_or("Webhook signature is missing.")?;
    let encoded = signature.strip_prefix("sha256=").ok_or("Webhook signature is invalid.")?;
    let expected = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes()), body);
    let expected = hex(expected.as_ref());

    if !constant_time(expected.as_bytes(), encoded.as_bytes()) {
        return Err("Webhook signature is invalid.".into());
    }

    Ok(())
}

pub(super) fn constant_time(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }

    left.iter().zip(right).fold(0_u8, |value, (left, right)| value | (left ^ right)) == 0
}

pub(super) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(super) fn normalize(value: &Value) -> Vec<Value> {
    let mut events = Vec::new();
    let Some(entries) = value["entry"].as_array() else { return events };

    for entry in entries {
        let Some(changes) = entry["changes"].as_array() else { continue };

        for change in changes {
            let Some(messages) = change["value"]["messages"].as_array() else { continue };

            for message in messages {
                let Some(id) = message["id"].as_str().filter(|value| !value.is_empty()) else {
                    continue;
                };

                let Some(sender) = message["from"].as_str().filter(|value| !value.is_empty())
                else {
                    continue;
                };

                let mut content = Vec::new();
                let mut text = String::new();

                match message["type"].as_str().unwrap_or_default() {
                    "text" => text = message["text"]["body"].as_str().unwrap_or_default().into(),

                    "image" => {
                        let Some(uri) = media_ref(&message["image"]["id"]) else { continue };

                        content.push(json!({"kind":"image","uri":uri,"alt":message["image"]["caption"].as_str()}));
                    }

                    "audio" => {
                        let Some(uri) = media_ref(&message["audio"]["id"]) else { continue };

                        content.push(json!({"kind":"audio","uri":uri,"mime":message["audio"]["mime_type"].as_str()}));
                    }

                    "sticker" => {
                        let Some(uri) = media_ref(&message["sticker"]["id"]) else { continue };

                        content.push(json!({"kind":"image","uri":uri,"alt":"Sticker"}));
                    }

                    "video" => {
                        let Some(uri) = media_ref(&message["video"]["id"]) else { continue };

                        let mime = message["video"]["mime_type"].as_str().unwrap_or("video/mp4");

                        content.push(json!({"kind":"file","uri":uri,"name":"video","mime":mime}));
                        text = message["video"]["caption"].as_str().unwrap_or_default().into();
                    }

                    "document" => {
                        let Some(uri) = media_ref(&message["document"]["id"]) else { continue };

                        content.push(json!({"kind":"file","uri":uri,"name":message["document"]["filename"].as_str().unwrap_or("attachment"),"mime":message["document"]["mime_type"].as_str()}));
                        text = message["document"]["caption"].as_str().unwrap_or_default().into();
                    }

                    _ => continue,
                }

                if !text.is_empty() {
                    content.insert(0, json!({"kind":"text","text":text}));
                }

                if content.is_empty() {
                    continue;
                }

                events.push(json!({"id":id,"reply":Reply::from_parts(&message["context"]["id"], &message["context"]["from"], None),"chat":sender,"private":true,"sender":sender,"text":text,"content":content}));
            }
        }
    }

    events
}

pub(super) fn media_ref(value: &Value) -> Option<String> {
    let id = value.as_str().filter(|value| {
        !value.is_empty()
            && value.len() <= 256
            && value
                .bytes()
                .all(|value| value.is_ascii_alphanumeric() || value == b'-' || value == b'_')
    })?;

    Some(format!("whatsapp://media/{id}"))
}
