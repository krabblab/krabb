//! Sends text through the Messaging API: a free reply while the chat's token is fresh, and
//! push messages, which count against the monthly quota, for the rest.

use krabb_core::{reply::Reply, types::Content};
use serde_json::{Value, json};

use super::*;

/// LINE allows 5,000 UTF-16 units per text message, and no character takes more than two.
const TEXT_LIMIT: usize = 2_500;

/// LINE takes at most five messages per reply or push.
const BATCH: usize = 5;

pub(crate) async fn send(app: &App, params: &Value, token: &str) -> krabb_core::Result<Value> {
    let chat = params["chat"]
        .as_str()
        .and_then(webhook::identifier)
        .ok_or_else(|| krabb_core::Error::Denied("send.chat is invalid.".into()))?;

    let texts = texts(params)?;

    if texts.is_empty() {
        return Err(krabb_core::Error::Denied("send.text is required.".into()));
    }

    let delivery = params["delivery"].as_str().unwrap_or_default();
    let mut batches = texts.chunks(BATCH).enumerate();
    let mut references = Vec::new();

    // A retry of a delivery whose first batch went out as a reply sends only the rest.
    if !delivery.is_empty() && app.tokens.was_replied(delivery) {
        batches.next();
    } else if let Some(reply) = app.tokens.take(chat)
        && let Some((index, batch)) = batches.next()
    {
        let sent = match post(
            app,
            "reply",
            token,
            None,
            json!({"replyToken": reply, "messages": messages(batch)}),
        )
        .await
        {
            Ok(sent) => {
                if !delivery.is_empty() {
                    app.tokens.replied(delivery);
                }

                sent
            }

            // A refused token sends nothing, so pushing the same batch cannot repeat it.
            Err(Refused::Token) => push(app, token, chat, delivery, index, batch).await?,
            Err(Refused::Other(error)) => return Err(error),
        };

        references.extend(referenced(&sent, batch));
    }

    for (index, batch) in batches {
        let sent = push(app, token, chat, delivery, index, batch).await?;

        references.extend(referenced(&sent, batch));
    }

    Ok(json!({"references": references}))
}

/// The message texts PARAMS asks for: its Markdown as plain text, then any content items.
fn texts(params: &Value) -> krabb_core::Result<Vec<String>> {
    let text = params["text"].as_str().unwrap_or_default();
    let mut texts = plain(text);

    for value in params["content"].as_array().map(Vec::as_slice).unwrap_or_default() {
        let item: Content = serde_json::from_value(value.clone())
            .map_err(|_| krabb_core::Error::Denied("send.content is invalid.".into()))?;

        match item {
            Content::Context { .. } => {}
            Content::Text { text } => texts.extend(plain(&text)),
            Content::ToolCall { .. } => texts.extend(plain(&item.render())),

            Content::Image { .. } | Content::Audio { .. } | Content::File { .. } => {
                return Err(krabb_core::Error::Denied(
                    "LINE replies cannot carry files yet.".into(),
                ));
            }
        }
    }

    texts.retain(|text| !text.trim().is_empty());
    Ok(texts)
}

/// SOURCE without emphasis markers, which LINE would show literally, in parts that fit a
/// message. Code and quotes keep their readable plain-text markers.
pub(crate) fn plain(source: &str) -> Vec<String> {
    let syntax = krabb_text::Syntax {
        bold: "",
        italic: "",
        strike: "",
        escape: false,
        links: false,
        headings: false,
        language: false,
    };

    syntax.chunks(&krabb_text::Document::parse(source, false), TEXT_LIMIT)
}

fn messages(batch: &[String]) -> Vec<Value> {
    batch.iter().map(|text| json!({"type": "text", "text": text})).collect()
}

fn referenced(sent: &Value, batch: &[String]) -> Vec<Reply> {
    let ids = sent["sentMessages"].as_array().map(Vec::as_slice).unwrap_or_default();

    ids.iter()
        .zip(batch)
        .filter_map(|(message, text)| Reply::from_parts(&message["id"], &Value::Null, Some(text)))
        .collect()
}

async fn push(
    app: &App,
    token: &str,
    chat: &str,
    delivery: &str,
    index: usize,
    batch: &[String],
) -> krabb_core::Result<Value> {
    // Without a delivery ID there is nothing stable to derive a key from, so none is sent.
    let key = (!delivery.is_empty()).then(|| retry_key(delivery, index));
    let body = json!({"to": chat, "messages": messages(batch)});

    post(app, "push", token, key.as_deref(), body).await.map_err(Refused::into_error)
}

/// A UUID that stays the same when the host retries DELIVERY, so LINE sends batch INDEX once.
pub(crate) fn retry_key(delivery: &str, index: usize) -> String {
    let digest =
        ring::digest::digest(&ring::digest::SHA256, format!("{delivery}:{index}").as_bytes());
    let mut bytes = [0_u8; 16];

    bytes.copy_from_slice(&digest.as_ref()[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;

    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();

    format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..])
}

pub(crate) enum Refused {
    /// LINE refused the reply token, which it does before sending anything.
    Token,
    Other(krabb_core::Error),
}

impl Refused {
    fn into_error(self) -> krabb_core::Error {
        match self {
            Self::Token => krabb_core::Error::Denied("LINE refused the message.".into()),
            Self::Other(error) => error,
        }
    }
}

async fn post(
    app: &App,
    kind: &str,
    token: &str,
    retry: Option<&str>,
    body: Value,
) -> Result<Value, Refused> {
    let mut request = app
        .client
        .post(format!("{}/v2/bot/message/{kind}", app.api.base))
        .bearer_auth(token)
        .json(&body);

    if let Some(key) = retry {
        request = request.header("X-Line-Retry-Key", key);
    }

    let response = request
        .send()
        .await
        .map_err(|error| Refused::Other(krabb_http::transport(&error, "LINE")))?;

    let status = response.status().as_u16();

    // A retried push that LINE already accepted answers 409; the messages went out once.
    if status == 409 && retry.is_some() {
        return Ok(json!({}));
    }

    if status == 400 && kind == "reply" {
        let bytes = media::collect(response, RESPONSE_LIMIT, "LINE response").await;
        let text = String::from_utf8_lossy(bytes.as_deref().unwrap_or_default()).to_lowercase();

        if text.contains("reply token") {
            return Err(Refused::Token);
        }

        let error = krabb_http::status(reqwest::StatusCode::BAD_REQUEST, None, "LINE");

        return Err(Refused::Other(error));
    }

    if !response.status().is_success() {
        return Err(Refused::Other(krabb_http::rejected(response, "LINE").await));
    }

    let bytes =
        media::collect(response, RESPONSE_LIMIT, "LINE response").await.map_err(Refused::Other)?;

    Ok(serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}
