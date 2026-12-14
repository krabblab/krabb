//! Turns LINE webhook deliveries into channel events through the shared listener.

use std::{sync::Arc, time::Instant};

use krabb_core::reply::Reply;
use krabb_webhook::{Provider, Rejection, Request, signature};
use serde_json::{Value, json};

use super::*;

/// LINE's webhook: `x-line-signature` signs the body with the channel secret.
pub(crate) struct Line {
    pub(crate) tokens: Arc<Tokens>,
    /// The channel secret for tests; None reads the configured one per request, so a rotated
    /// secret applies at once.
    pub(crate) secret: Option<String>,
}

impl Provider for Line {
    fn name(&self) -> &str {
        "LINE"
    }

    fn verify(&self, request: &Request) -> Result<(), Rejection> {
        let secret = match &self.secret {
            Some(secret) => secret.clone(),
            None => secret().map_err(|_| "Webhook secret is missing.")?,
        };

        signature::base64_sha256(&request.body, request.header("x-line-signature"), &secret)
            .map_err(Rejection::from)
    }

    fn events(&self, payload: &Value) -> Vec<Value> {
        let received = Instant::now();
        let deliveries = payload["events"].as_array().map(Vec::as_slice).unwrap_or_default();

        deliveries
            .iter()
            .filter_map(|delivery| {
                let event = normalize(delivery)?;

                // A redelivered event's token has long expired, so only a first delivery counts.
                let first = delivery["deliveryContext"]["isRedelivery"] != true;

                if let (true, Some(token), Some(chat)) =
                    (first, delivery["replyToken"].as_str(), event["chat"].as_str())
                {
                    self.tokens.remember(chat, token, received);
                }

                Some(event)
            })
            .collect()
    }
}

#[cfg(not(test))]
pub(crate) async fn listen(app: App) -> krabb_core::Result<()> {
    let address = std::env::var("KRABB_LINE_LISTEN").unwrap_or_else(|_| "127.0.0.1:8788".into());

    let listener = tokio::net::TcpListener::bind(&address).await.map_err(|error| {
        krabb_core::Error::Denied(format!("LINE webhook listener failed: {error}."))
    })?;

    let provider = Arc::new(Line { tokens: app.tokens, secret: None });

    tokio::spawn(krabb_webhook::serve(listener, provider, app.queue, limits()));

    Ok(())
}

/// One LINE message event as a channel event, or None for anything Krabb does not read.
pub(crate) fn normalize(delivery: &Value) -> Option<Value> {
    if delivery["type"] != "message" || delivery["mode"] == "standby" {
        return None;
    }

    let id = identifier(&delivery["webhookEventId"])?;
    let message = &delivery["message"];
    let message_id = identifier(&message["id"])?;
    let source = &delivery["source"];
    let sender = identifier(&source["userId"])?;

    let (chat, private) = match source["type"].as_str()? {
        "user" => (sender, true),
        "group" => (identifier(&source["groupId"])?, false),
        "room" => (identifier(&source["roomId"])?, false),
        _ => return None,
    };

    let uri = format!("line://content/{message_id}");
    let hosted = message["contentProvider"]["type"].as_str().is_none_or(|kind| kind == "line");
    let mut text = String::new();

    let content = match message["type"].as_str()? {
        "text" => {
            text = message["text"].as_str().unwrap_or_default().into();
            vec![]
        }

        "image" if hosted => vec![json!({"kind": "image", "uri": uri})],
        "audio" if hosted => vec![json!({"kind": "audio", "uri": uri, "mime": "audio/mp4"})],

        "video" if hosted => {
            vec![json!({"kind": "file", "uri": uri, "name": "video", "mime": "video/mp4"})]
        }

        "file" => {
            let name = message["fileName"].as_str().unwrap_or("attachment");

            vec![json!({"kind": "file", "uri": uri, "name": name})]
        }

        // LINE serves no sticker image to bots, so Krabb reads its keywords instead.
        "sticker" => {
            text = sticker(message);
            vec![]
        }

        _ => return None,
    };

    let mut content = content;

    if !text.is_empty() {
        content.insert(0, json!({"kind": "text", "text": text}));
    }

    if content.is_empty() {
        return None;
    }

    Some(json!({
        "id": id,
        "message": message_id,
        "reply": Reply::from_parts(&message["quotedMessageId"], &Value::Null, None),
        "chat": chat,
        "private": private,
        "sender": sender,
        "text": text,
        "content": content,
    }))
}

fn sticker(message: &Value) -> String {
    let keywords: Vec<&str> = message["keywords"]
        .as_array()
        .map(|values| values.iter().filter_map(Value::as_str).take(5).collect())
        .unwrap_or_default();

    match keywords.is_empty() {
        true => "[Sticker]".into(),
        false => format!("[Sticker: {}]", keywords.join(", ")),
    }
}

/// VALUE as an ID safe in URIs and file names: LINE's IDs are short and alphanumeric.
pub(crate) fn identifier(value: &Value) -> Option<&str> {
    value.as_str().filter(|value| {
        !value.is_empty()
            && value.len() <= 128
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    })
}
