//! Shows LINE's loading animation while Krabb works on a private chat's answer.

use serde_json::{Value, json};

use super::*;

/// Matches the manifest's typing lifetime; LINE accepts multiples of 5 up to 60 seconds.
const SECONDS: u64 = 20;

pub(crate) async fn send(app: &App, params: &Value, token: &str) -> krabb_core::Result<Value> {
    // LINE shows the animation only in one-on-one chats.
    if params["private"] != true || params["stop"] == true {
        return Ok(json!(false));
    }

    let chat = params["chat"]
        .as_str()
        .filter(|chat| webhook::identifier(&Value::from(*chat)).is_some())
        .ok_or_else(|| krabb_core::Error::Denied("typing.chat is invalid.".into()))?;

    let response = app
        .client
        .post(format!("{}/v2/bot/chat/loading/start", app.api.base))
        .bearer_auth(token)
        .json(&json!({"chatId": chat, "loadingSeconds": SECONDS}))
        .send()
        .await
        .map_err(|error| krabb_http::transport(&error, "LINE"))?;

    if !response.status().is_success() {
        return Err(krabb_http::rejected(response, "LINE").await);
    }

    Ok(json!(true))
}
