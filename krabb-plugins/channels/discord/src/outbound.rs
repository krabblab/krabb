//! Builds and sends Discord REST requests: messages, edits, approvals, and interaction responses.

use super::*;

pub(super) fn snowflake(value: &str) -> bool {
    !value.is_empty() && value.len() <= 20 && value.bytes().all(|byte| byte.is_ascii_digit())
}

pub(super) fn custom_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 100
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._:-".contains(&byte))
}

/// TEXT with Discord's Markdown characters escaped, so an approval shows exactly what runs.
fn literal(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());

    for character in text.chars() {
        if matches!(
            character,
            '\\' | '*' | '_' | '~' | '|' | '`' | '>' | '#' | '-' | '[' | ']' | '<' | '@'
        ) {
            shown.push('\\');
        }

        shown.push(character);
    }

    shown
}

/// An approval message with its buttons. MARKDOWN shows the request in a code block when it fits
/// one message, and TEXT is the same request for when it does not.
pub(super) fn approval_request(
    text: &str,
    markdown: Option<&str>,
    approve: &str,
    deny: &str,
) -> krabb_core::Result<Value> {
    if approve == deny || !custom_id(approve) || !custom_id(deny) {
        return Err(krabb_core::Error::Denied("Approval callback data is invalid.".into()));
    }

    let formatted = markdown.and_then(formatting::whole);

    let content = match formatted.unwrap_or_else(|| literal(text)) {
        content if content.chars().count() <= 2_000 => content,
        _ if !text.contains("```") && text.chars().count() <= 1_992 => format!("```\n{text}\n```"),

        _ => {
            return Err(krabb_core::Error::Denied(
                "The approval does not fit in one Discord message.".into(),
            ));
        }
    };

    Ok(json!({
        "content": content,
        "allowed_mentions": {"parse": []},
        "components": [{
            "type": 1,
            "components": [
                {"type": 2, "style": 3, "label": "Approve", "custom_id": approve},
                {"type": 2, "style": 4, "label": "Deny", "custom_id": deny}
            ]
        }]
    }))
}

pub(super) async fn callback(
    client: &reqwest::Client,
    gateway: &AsyncMutex<GatewayState>,
    id: &str,
    text: &str,
    base: &str,
) -> krabb_core::Result<Value> {
    respond(
        client,
        gateway,
        id,
        json!({"type": 7, "data": {"content": text, "components": []}}),
        base,
    )
    .await?;

    Ok(json!({"acknowledged": true}))
}

/// Answers a stored interaction once with `body`; expired interactions are dropped first.
pub(super) async fn respond(
    client: &reqwest::Client,
    gateway: &AsyncMutex<GatewayState>,
    id: &str,
    body: Value,
    base: &str,
) -> krabb_core::Result<()> {
    let token = {
        let mut gateway = gateway.lock().await;
        gateway.interactions.retain(|_, value| value.expires > Instant::now());
        gateway.interactions.remove(id).map(|interaction| interaction.token).ok_or_else(|| {
            krabb_core::Error::Denied("Discord interaction is missing or expired.".into())
        })?
    };

    let response = client
        .post(format!("{base}/interactions/{id}/{token}/callback"))
        .json(&body)
        .send()
        .await
        .map_err(|_| {
            krabb_core::Error::Denied("Discord interaction acknowledgement failed.".into())
        })?;

    if !response.status().is_success() {
        return Err(krabb_core::Error::Denied(
            "Discord interaction acknowledgement was rejected.".into(),
        ));
    }

    Ok(())
}

pub(super) fn edit_request(
    base: &str,
    channel: &str,
    message_id: &str,
    text: &str,
) -> (reqwest::Method, String, Value) {
    (
        reqwest::Method::PATCH,
        format!("{base}/channels/{channel}/messages/{message_id}"),
        json!({"content": text}),
    )
}

pub(super) fn edit_requests(
    base: &str,
    channel: &str,
    message_id: &str,
    text: &str,
) -> krabb_core::Result<Vec<(reqwest::Method, String, Value)>> {
    let mut parts = chunks(text, 2_000).into_iter();

    let first = parts
        .next()
        .filter(|part| !part.is_empty())
        .ok_or_else(|| krabb_core::Error::Denied("edit.text is required.".into()))?;

    let mut requests = vec![edit_request(base, channel, message_id, &first)];

    requests.extend(parts.map(|part| {
        (
            reqwest::Method::POST,
            format!("{base}/channels/{channel}/messages"),
            json!({"content": part}),
        )
    }));

    Ok(requests)
}

pub(super) async fn message(
    client: &reqwest::Client,
    method: reqwest::Method,
    url: String,
    token: &str,
    body: Value,
) -> krabb_core::Result<Value> {
    for attempt in 0..=2 {
        let request = client.request(method.clone(), &url).header(
            AUTHORIZATION,
            HeaderValue::from_str(&format!("Bot {token}")).map_err(|error| {
                krabb_core::Error::Denied(format!("Discord token is invalid: {error}."))
            })?,
        );

        let request = if body.is_null() { request } else { request.json(&body) };

        let response = request.send().await.map_err(|error| {
            let sent = !error.is_connect() && method != reqwest::Method::GET;

            match krabb_http::transport(&error, "Discord") {
                krabb_core::Error::Failed { failure, message }
                    if failure.kind.retryable() && sent =>
                {
                    krabb_core::failure::Failure::new(krabb_core::failure::Kind::Uncertain)
                        .error(format!("{message} Delivery may be uncertain."))
                }

                error => error,
            }
        })?;

        let status = response.status();

        let retry_after = response
            .headers()
            .get("retry-after")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<f64>().ok())
            .or_else(|| {
                krabb_http::retry_after(response.headers())
                    .and_then(|seconds| u32::try_from(seconds).ok())
                    .map(f64::from)
            });

        let response_text = read(response).await?;

        let value: Value = match serde_json::from_str(&response_text) {
            Ok(value) => value,
            Err(_) if !status.is_success() => Value::Null,
            Err(_) => return Err(krabb_core::Error::Denied("Discord response failed.".into())),
        };

        if attempt < 2
            && let Some(delay) = retry_delay(status, &value, retry_after)
        {
            tokio::time::sleep(delay).await;
            continue;
        }

        return response_body(status, value);
    }

    unreachable!("the final attempt returns its result")
}

pub(super) fn retry_delay(
    status: reqwest::StatusCode,
    body: &Value,
    header: Option<f64>,
) -> Option<Duration> {
    if status != reqwest::StatusCode::TOO_MANY_REQUESTS {
        return None;
    }

    body["retry_after"]
        .as_f64()
        .or(header)
        .filter(|seconds| seconds.is_finite() && (0.0..=5.0).contains(seconds))
        .map(Duration::from_secs_f64)
}

pub(super) fn chunks(text: &str, limit: usize) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut current = String::new();

    for character in text.chars() {
        current.push(character);

        if current.chars().count() == limit {
            chunks.push(std::mem::take(&mut current));
        }
    }

    if !current.is_empty() || chunks.is_empty() {
        chunks.push(current);
    }

    chunks
}
