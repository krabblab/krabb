//! Serves the WhatsApp webhook, verifies its requests, and normalizes their messages.

use super::*;

/// Meta's webhook: a `hub.challenge` handshake and `X-Hub-Signature-256` signatures, with the
/// secrets it is given.
pub(super) struct Meta {
    pub(super) secret: Option<String>,
    pub(super) verify: Option<String>,
}

impl Provider for Meta {
    fn name(&self) -> &str {
        "WhatsApp"
    }

    fn handshake(&self, request: &krabb_webhook::Request) -> Option<Result<Answer, Rejection>> {
        if request.method != "GET" {
            return None;
        }

        let Some(expected) = self.verify.as_deref() else {
            return Some(Err("Webhook verification token is missing.".into()));
        };

        let line = format!("GET {}", request.target);

        Some(challenge_with(&line, expected).map_err(Rejection::from))
    }

    fn verify(&self, request: &krabb_webhook::Request) -> Result<(), Rejection> {
        let secret = self.secret.as_deref().ok_or("Webhook secret is missing.")?;

        verify_with(&request.body, request.header("X-Hub-Signature-256"), secret)
            .map_err(Rejection::from)
    }

    fn events(&self, payload: &Value) -> Vec<Value> {
        normalize(payload)
    }
}

/// Meta's webhook with the secrets configured when each request arrives, so a rotated secret
/// applies at once.
#[cfg(not(test))]
pub(super) struct Configured;

#[cfg(not(test))]
impl Configured {
    fn now() -> Meta {
        Meta { secret: app_secret().ok(), verify: verify_token().ok() }
    }
}

#[cfg(not(test))]
impl Provider for Configured {
    fn name(&self) -> &str {
        "WhatsApp"
    }

    fn handshake(&self, request: &krabb_webhook::Request) -> Option<Result<Answer, Rejection>> {
        Self::now().handshake(request)
    }

    fn verify(&self, request: &krabb_webhook::Request) -> Result<(), Rejection> {
        Self::now().verify(request)
    }

    fn events(&self, payload: &Value) -> Vec<Value> {
        normalize(payload)
    }
}

#[cfg(test)]
pub(super) async fn handle_http_with(
    stream: &mut (impl tokio::io::AsyncRead + Unpin),
    app: &App,
    secret: Option<&str>,
    verify: Option<&str>,
) -> Answer {
    let provider = Meta { secret: secret.map(str::to_owned), verify: verify.map(str::to_owned) };

    krabb_webhook::handle(stream, &provider, &app.queue, limits()).await
}

pub(super) fn limits() -> Limits {
    Limits { header: HEADER_LIMIT, request: BODY_LIMIT, time: REQUEST_TIMEOUT }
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
    let matches =
        token.is_some_and(|token| signature::constant_time(token.as_bytes(), expected.as_bytes()));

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
    signature::hex_sha256(body, signature, "sha256=", secret)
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
