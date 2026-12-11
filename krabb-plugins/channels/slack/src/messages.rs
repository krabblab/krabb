//! Resolves thread parents for pending events and sends messages.

use super::*;

pub(super) async fn pending_history(
    app: &App,
    token: &str,
    channels: &str,
    base: &str,
) -> Option<Value> {
    let event = { app.inbox.lock().await.pending_event() };
    let mut event = event?;
    let chat = event["chat"].as_str()?;

    if channel_allowed(channels, chat) && !event["reply"].is_null() {
        let original = json!({"ts":event["id"], "thread_ts":event["thread"]});
        event["reply"] = json!(thread_reply(app, token, chat, &original, base).await);
    }

    Some(event)
}

/// References a thread's parent for every message in that thread; the host quotes it only once
/// per conversation. Each parent is looked up within a short wait; a found parent is cached for
/// later messages and polls and refreshed after a while to pick up edits, and a missing one is
/// retried after a shorter pause.
pub(super) async fn thread_reply(
    app: &App,
    token: &str,
    chat: &str,
    event: &Value,
    base: &str,
) -> Option<Reply> {
    let timestamp = event["ts"].as_str().unwrap_or_default();
    let parent = event["thread_ts"].as_str().filter(|id| *id != timestamp)?;
    let reply = Reply::new(parent.into(), None, None)?;

    let cached = app.inbox.lock().await.threads.iter().find_map(|(room, thread, reply, time)| {
        let fresh = if reply.text.is_some() { THREAD_REFRESH } else { THREAD_RETRY };

        (room == chat && thread == parent && time.elapsed() < fresh).then(|| reply.clone())
    });

    if cached.is_some() {
        return cached;
    }

    let lookup = api_at(
        &app.client,
        token,
        "conversations.replies",
        json!({"channel":chat,"ts":parent,"limit":1}),
        base,
    );

    let reply = match tokio::time::timeout(THREAD_WAIT, lookup).await {
        Ok(Ok(result)) => result["messages"]
            .as_array()
            .and_then(|messages| messages.first())
            .filter(|message| message["ts"] == parent)
            .and_then(|message| {
                Reply::from_parts(&message["ts"], &message["user"], message["text"].as_str())
            })
            .unwrap_or(reply),

        _ => reply,
    };

    let threads = &mut app.inbox.lock().await.threads;

    threads.retain(|(room, thread, ..)| room != chat || thread != parent);

    if threads.len() == THREAD_LIMIT {
        threads.pop_front();
    }

    threads.push_back((chat.into(), parent.into(), reply.clone(), Instant::now()));

    Some(reply)
}

#[cfg(not(test))]
pub(super) async fn send(
    client: &reqwest::Client,
    token: &str,
    params: &Value,
) -> krabb_core::Result<Value> {
    send_at(client, token, params, "https://slack.com/api").await
}

pub(super) async fn send_at(
    client: &reqwest::Client,
    token: &str,
    params: &Value,
    base: &str,
) -> krabb_core::Result<Value> {
    let channel = params["chat"]
        .as_str()
        .ok_or_else(|| krabb_core::Error::Denied("Slack send requires a chat.".into()))?;

    let text = params["text"]
        .as_str()
        .ok_or_else(|| krabb_core::Error::Denied("Slack send requires text.".into()))?;

    if params["format"] == "markdown" {
        let mut result = Value::Null;
        let mut references = Vec::new();

        for body in formatting::bodies(channel, text, &params["thread"]) {
            let text = body["text"].as_str().unwrap_or_default().to_owned();
            result = api_at(client, token, "chat.postMessage", body, base).await?;

            if let Some(reply) = Reply::from_parts(&result["ts"], &Value::Null, Some(&text)) {
                references.push(reply);
            }
        }

        result["references"] = json!(references);
        return Ok(result);
    }

    let mut result = api_at(
        client,
        token,
        "chat.postMessage",
        json!({"channel": channel, "text": text, "thread_ts": params["thread"]}),
        base,
    )
    .await?;

    if result.is_object() {
        let sent = Reply::from_parts(&result["ts"], &Value::Null, Some(text));
        result["references"] = json!(sent.into_iter().collect::<Vec<_>>());
    }

    Ok(result)
}
