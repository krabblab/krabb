//! Polls Slack channel history and paces it under rate limits.

use super::*;

pub(super) async fn pace_history(state: &Arc<Mutex<HistoryPoll>>) -> bool {
    let (wait, rate_limited) = {
        let state = state.lock().await;
        let now = Instant::now();
        let wait = state.next.map_or(Duration::ZERO, |next| next.saturating_duration_since(now));
        (wait, !wait.is_zero() && !state.backoff.is_zero())
    };

    if wait.is_zero() {
        return true;
    }

    if !rate_limited {
        return false;
    }

    tokio::time::sleep(wait.min(RATE_LIMIT_POLL_SLICE)).await;
    false
}

pub(super) async fn history_succeeded(state: &Arc<Mutex<HistoryPoll>>) {
    let mut state = state.lock().await;
    state.next = Some(Instant::now() + HISTORY_INTERVAL);
    state.backoff = Duration::ZERO;
}

async fn history_rate_limited(state: &Arc<Mutex<HistoryPoll>>, error: &krabb_core::Error) {
    let mut state = state.lock().await;
    let retry_after = error
        .to_string()
        .split_once("retry_after=")
        .and_then(|(_, value)| value.split_once('.').map(|(value, _)| value))
        .and_then(|value| value.parse::<u64>().ok())
        .map(Duration::from_secs);
    let delay = retry_after.unwrap_or_else(|| {
        let seconds =
            state.backoff.as_secs().max(15).saturating_mul(2).min(RATE_LIMIT_MAX.as_secs());
        Duration::from_secs(seconds)
    });

    state.backoff = delay;
    state.next = Some(Instant::now() + delay.max(Duration::from_secs(1)).min(RATE_LIMIT_MAX));
}

#[cfg(not(test))]
pub(super) async fn poll(app: &App, token: &str, wait: Duration) -> krabb_core::Result<Value> {
    let channels = std::env::var("KRABB_SLACK_CHANNELS").unwrap_or_default();

    if let Ok(app_token) = std::env::var("KRABB_SLACK_APP_TOKEN")
        && !app_token.trim().is_empty()
    {
        match socket_poll(app, &app_token, &channels, wait).await {
            Ok(Some(events)) => return Ok(json!({"events": events})),

            Ok(None) => {}

            Err(_error) => {
                *app.socket.lock().await = None;
            }
        }
    }

    poll_at(app, token, &channels, "https://slack.com/api").await
}

pub(super) async fn poll_at(
    app: &App,
    token: &str,
    channels: &str,
    base: &str,
) -> krabb_core::Result<Value> {
    if let Some(event) = pending_history(app, token, channels, base).await {
        return Ok(json!({"events": [event]}));
    }

    let channels = channels
        .split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .collect::<Vec<_>>();

    if channels.is_empty() {
        return Ok(json!({"events": []}));
    }

    if !pace_history(&app.history).await {
        return Ok(json!({"events": []}));
    }

    let mut history_polled = false;
    let start = {
        let mut history = app.history.lock().await;
        let start = history.next_channel % channels.len();
        history.next_channel = (start + 1) % channels.len();
        start
    };

    for offset in 0..channels.len() {
        let channel_index = (start + offset) % channels.len();
        let channel = &channels[channel_index];
        {
            let mut history = app.history.lock().await;
            history.next_channel = (channel_index + 1) % channels.len();
        }

        let (capacity, history_budget, oldest, start_cursor) = {
            let inbox = app.inbox.lock().await;
            (
                INBOX_LIMIT.saturating_sub(inbox.pending.len()),
                INBOX_BYTES_LIMIT.saturating_sub(inbox.serialized_size()?),
                inbox.watermark(channel),
                inbox.cursors.get(channel).cloned(),
            )
        };

        let mut cursor = start_cursor.clone();

        if capacity == 0 || history_budget == 0 {
            continue;
        }

        let mut pages = 0;
        let mut messages = Vec::new();
        let mut message_bytes = 2_usize;
        let mut history_complete = true;
        let socket_events = {
            let inbox = app.inbox.lock().await;
            inbox.socket.get(channel).cloned().unwrap_or_default()
        };

        loop {
            let remaining = capacity.saturating_sub(messages.len()) as u64;
            let mut body = json!({
                "channel": channel,
                "limit": HISTORY_LIMIT.min(remaining),
                "inclusive": false,
            });

            if cursor.is_none()
                && let Some(oldest) = oldest.as_deref()
            {
                body["oldest"] = json!(oldest);
            }

            if let Some(cursor) = cursor.as_deref() {
                body["cursor"] = json!(cursor);
            }

            let value = match api_at(&app.client, token, "conversations.history", body, base).await
            {
                Ok(value) => {
                    history_polled = true;
                    value
                }

                Err(error) => {
                    if error.to_string().contains("rate limited") {
                        history_rate_limited(&app.history, &error).await;
                        return Ok(json!({"events": []}));
                    }

                    return Err(error);
                }
            };

            let page = value["messages"].as_array().cloned().unwrap_or_default();
            let page_bytes = serde_json::to_vec(&page)?.len();
            messages.extend(page);
            let next_cursor = value["response_metadata"]["next_cursor"]
                .as_str()
                .filter(|value| !value.is_empty())
                .map(str::to_owned);

            if messages.len() >= capacity {
                history_complete = next_cursor.is_none();
                cursor = next_cursor;
                break;
            }

            message_bytes = message_bytes.saturating_add(page_bytes);

            if message_bytes > history_budget {
                history_complete = false;
                cursor = next_cursor;
                break;
            }

            cursor = next_cursor;
            pages += 1;

            if cursor.is_none() {
                break;
            }

            if pages >= HISTORY_PAGES {
                history_complete = false;
                break;
            }
        }

        let mut seen = BTreeSet::new();
        let mut events = Vec::new();
        let mut scanned = None;

        for message in messages {
            let Some(timestamp) = message["ts"].as_str().filter(|value| !value.is_empty()) else {
                continue;
            };

            if socket_timestamp_seen(&socket_events, timestamp) {
                continue;
            }

            if !seen.insert(timestamp.to_owned()) || !message_supported(&message) {
                if scanned.as_deref().is_none_or(|value| slack_timestamp_after(timestamp, value)) {
                    scanned = Some(timestamp.to_owned());
                }

                continue;
            }

            let text = message["text"].as_str().unwrap_or_default();
            let content = remember_files(&message, &app.attachments).await;
            let reply = message["thread_ts"]
                .as_str()
                .filter(|parent| *parent != timestamp)
                .and_then(|id| Reply::new(id.into(), None, None));

            if text.is_empty() && content.is_empty() {
                if scanned.as_deref().is_none_or(|value| slack_timestamp_after(timestamp, value)) {
                    scanned = Some(timestamp.to_owned());
                }

                continue;
            }

            events.push((
                json!({
                    "id": timestamp,
                    "chat": channel,
                    "sender": message["user"].as_str().unwrap_or_default(),
                    "private": channel.starts_with('D'),
                    "text": text,
                    "thread": message["thread_ts"].as_str(),
                    "reply": reply,
                    "content": content,
                }),
                Some(channel.to_owned()),
                Some(timestamp.to_owned()),
                None,
            ));
        }

        events.sort_by(|left, right| {
            let left = left.2.as_deref().unwrap_or_default();
            let right = right.2.as_deref().unwrap_or_default();
            slack_timestamp_cmp(left, right)
        });

        let attachments = app.attachments.lock().await.clone();
        let mut inbox = app.inbox.lock().await;
        let fitting = inbox.fitting_count(
            &events,
            &attachments,
            channel,
            scanned.as_deref().filter(|_| history_complete),
            cursor.as_deref(),
        )?;

        if fitting < events.len() {
            continue;
        }

        inbox.stage(events, &attachments, channel, scanned.as_deref(), cursor.as_deref())?;
        drop(inbox);
    }

    if history_polled {
        history_succeeded(&app.history).await;
    }

    let channels = channels.join(",");
    let event = pending_history(app, token, &channels, base).await;

    Ok(json!({ "events": event.into_iter().collect::<Vec<_>>() }))
}
