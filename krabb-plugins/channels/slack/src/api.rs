//! Calls the Slack Web API and bounds its response bodies.

use super::*;

/// Confirms the bot token with `auth.test` and names the bot and workspace it belongs to.
pub(super) async fn check(
    client: &reqwest::Client,
    token: &str,
    base: &str,
) -> krabb_core::Result<Value> {
    let identity = api_at(client, token, "auth.test", json!({}), base).await?;

    Ok(match (identity["user"].as_str(), identity["team"].as_str()) {
        (Some(user), Some(team)) => json!({"account": format!("{user} in {team}")}),
        (Some(user), None) => json!({"account": user}),
        _ => json!({}),
    })
}

pub(super) async fn api_at(
    client: &reqwest::Client,
    token: &str,
    method: &str,
    body: Value,
    base: &str,
) -> krabb_core::Result<Value> {
    let mut base = reqwest::Url::parse(base).map_err(|error| {
        krabb_core::Error::Denied(format!("Slack API URL was invalid: {error}."))
    })?;

    if !base.path().ends_with('/') {
        base.set_path(&format!("{}/", base.path()));
    }

    let url = base.join(method).map_err(|error| {
        krabb_core::Error::Denied(format!("Slack API URL was invalid: {error}."))
    })?;

    let loopback_http = cfg!(test)
        && url.scheme() == "http"
        && url
            .host_str()
            .and_then(|host| host.parse::<std::net::IpAddr>().ok())
            .is_some_and(|ip| ip.is_loopback());

    if url.scheme() != "https" && !loopback_http {
        return Err(krabb_core::Error::Denied("Slack API requests require HTTPS.".into()));
    }

    for attempt in 0..=2 {
        let response =
            client.post(url.clone()).bearer_auth(token).json(&body).send().await.map_err(
                |error| krabb_core::Error::Denied(format!("Slack request failed: {error}.")),
            )?;

        let status = response.status();

        let retry_after = krabb_http::retry_after(response.headers());

        let response_bytes = collect_api_body(response.bytes_stream()).await?;

        let value: Value = match serde_json::from_slice(&response_bytes) {
            Ok(value) => value,

            Err(_error) if status.as_u16() == 429 => {
                let retry_after =
                    retry_after.unwrap_or(if method == "chat.postMessage" { 1 } else { 0 });

                if method == "chat.postMessage" && attempt < 2 && retry_after <= 5 {
                    tokio::time::sleep(Duration::from_secs(retry_after)).await;
                    continue;
                }

                return Err(krabb_core::Error::Denied(format!(
                    "Slack rate limited the request, retry_after={retry_after}."
                )));
            }

            Err(error) => {
                return Err(krabb_core::Error::Denied(format!(
                    "Slack response was invalid: {error}."
                )));
            }
        };

        if status.as_u16() == 429 || value["error"] == "ratelimited" {
            let retry_after = value["retry_after"]
                .as_u64()
                .or(retry_after)
                .unwrap_or(if method == "chat.postMessage" { 1 } else { 0 });

            if value["ok"] != true
                && method == "chat.postMessage"
                && attempt < 2
                && retry_after <= 5
            {
                tokio::time::sleep(Duration::from_secs(retry_after)).await;
                continue;
            }

            return Err(krabb_core::Error::Denied(format!(
                "Slack rate limited the request, retry_after={retry_after}."
            )));
        }

        if !status.is_success() || value["ok"] != true {
            return Err(krabb_core::Error::Denied(
                value["error"].as_str().unwrap_or("Slack rejected the request.").into(),
            ));
        }

        return Ok(value);
    }

    unreachable!("the final attempt returns its result")
}

pub(super) async fn collect_api_body<S, C>(mut stream: S) -> krabb_core::Result<Vec<u8>>
where
    S: futures_util::Stream<Item = Result<C, reqwest::Error>> + Unpin,
    C: AsRef<[u8]>,
{
    let mut body = Vec::new();

    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| {
            krabb_core::Error::Denied(format!("Slack response failed: {error}."))
        })?;

        if chunk.as_ref().len() > EVENT_BYTES_LIMIT.saturating_sub(body.len()) {
            return Err(krabb_core::Error::Denied(
                "Slack response exceeded the protocol limit.".into(),
            ));
        }

        body.extend_from_slice(chunk.as_ref());
    }

    Ok(body)
}
