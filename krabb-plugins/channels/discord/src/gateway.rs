//! Runs the Discord gateway connection, its dispatch queue, and its persisted cursor.

use super::*;

pub(super) async fn gateway(
    gateway_state: &AsyncMutex<GatewayState>,
    token: &str,
    seconds: u64,
    base: &str,
) -> krabb_core::Result<serde_json::Value> {
    let url = std::env::var("KRABB_DISCORD_GATEWAY_URL").unwrap_or_else(|_| gateway_url(base));

    let mut state = gateway_state.lock().await;

    let awaiting_acknowledgement = state.pending_sequence.is_some();

    if !awaiting_acknowledgement && let Some(event) = queued_dispatch(&mut state, save_cursor)? {
        state.pending_from_queue = true;
        state.pending_event = Some(event.clone());

        return Ok(json!({"events": [event]}));
    }

    if state.socket.is_none() {
        let (mut socket, _) = timeout(Duration::from_secs(10), connect_async(&url))
            .await
            .map_err(|_| krabb_core::Error::Denied("Discord Gateway connection timed out.".into()))?
            .map_err(|error| {
                krabb_core::Error::Denied(format!("Discord Gateway failed: {error}."))
            })?;

        let hello = timeout(Duration::from_secs(10), socket.next())
            .await
            .map_err(|_| krabb_core::Error::Denied("Discord Gateway hello timed out.".into()))?
            .ok_or_else(|| {
                krabb_core::Error::Denied("Discord Gateway closed before hello.".into())
            })?
            .map_err(|error| {
                krabb_core::Error::Denied(format!("Discord Gateway read failed: {error}."))
            })?;

        state.interval = Duration::from_millis(heartbeat(&hello)?);

        let payload = state.session_id.as_deref().map_or_else(
            || json!({
                "op": 2,
                "d": {
                    "token": token,
                    "intents": intents(),
                    "properties": {"os": "linux", "browser": "krabb", "device": "krabb"}
                }
            }),

            |session_id| json!({"op": 6, "d": {"token": token, "session_id": session_id, "seq": state.sequence}}),
        );

        socket.send(Message::Text(payload.to_string().into())).await.map_err(|error| {
            krabb_core::Error::Denied(format!("Discord Gateway identify failed: {error}."))
        })?;

        state.heartbeat_pending = false;
        state.next_heartbeat = Instant::now() + state.interval;
        state.socket = Some(socket);
    }

    let mut next_heartbeat = state.next_heartbeat;
    let mut heartbeat_pending = state.heartbeat_pending;
    let interval = state.interval;
    let mut sequence = state.sequence;
    let committed_sequence = state.sequence;
    let mut session_id = state.session_id.clone();
    let mut pending_sequence = state.pending_sequence;
    let mut pending_event = state.pending_event.clone();
    let mut closed = false;
    let mut interactions = state.interactions.clone();

    interactions.retain(|_, value| value.expires > Instant::now());

    let mut attachments = state.attachments.clone();

    attachments.retain(|_, value| value.expires > Instant::now());

    let mut queued_dispatches = std::mem::take(&mut state.queued_dispatches);
    let socket = state.socket.as_mut().expect("gateway socket is initialized");
    let mut events = Vec::new();
    let deadline = Duration::from_secs(seconds.clamp(1, 30));

    let result = timeout(deadline, async {
        loop {
            tokio::select! {
                _ = tokio::time::sleep_until(next_heartbeat) => {
                    if heartbeat_pending {
                        return Err(krabb_core::Error::Denied("Discord Gateway heartbeat was not acknowledged.".into()));
                    }

                    heartbeat_pending = true;
                    socket.send(Message::Text(json!({"op": 1, "d": sequence}).to_string().into())).await
                        .map_err(|error| krabb_core::Error::Denied(format!("Discord Gateway heartbeat failed: {error}.")))?;
                    next_heartbeat = Instant::now() + interval;
                }

                message = socket.next() => {
                    let Some(message) = message else { closed = true; break; };

                    let message = message.map_err(|error| krabb_core::Error::Denied(format!("Discord Gateway read failed: {error}.")))?;
                    let Some(value) = message.into_text().ok().and_then(|text| serde_json::from_str::<serde_json::Value>(text.as_ref()).ok()) else { continue; };

                    if value["t"] == "MESSAGE_CREATE" {
                        remember_attachments(&value["d"], &mut attachments);
                    }

                    if value["op"] == 11 {
                        heartbeat_pending = false;
                    }

                    let pending_before_message = pending_sequence;

                    match prepare_gateway_value(
                        &value,
                        &mut sequence,
                        &mut session_id,
                        committed_sequence,
                        &mut pending_sequence,
                    )? {
                        Action::Event(Some(mut event)) => {
                            if awaiting_acknowledgement {
                                pending_sequence = pending_before_message;

                                if event["kind"] != "callback" {
                                    if queued_dispatches.len() < PENDING_DISPATCHES {
                                        let mut pending = queued_dispatches.clone();
                                        pending.push_back(value);
                                        save_dispatches(&pending)?;
                                        queued_dispatches = pending;
                                        break;
                                    }

                                    closed = true;
                                    break;
                                }

                                remember_interaction(&mut event, &mut interactions);

                                if let Some(values) = event.as_object_mut() {
                                    values.remove("gateway_sequence");
                                }

                                events.push(event);
                                break;
                            }

                            if event.get("gateway_sequence").is_some() {
                                pending_event = Some(event.clone());
                            }

                            remember_interaction(&mut event, &mut interactions);

                            events.push(event);
                            break;
                        }

                        Action::Event(None) | Action::Ignore => {}

                        Action::Heartbeat(data) => {
                            heartbeat_pending = true;
                            socket.send(Message::Text(json!({"op": 1, "d": sequence.or(data.as_u64())}).to_string().into())).await
                                .map_err(|error| krabb_core::Error::Denied(format!("Discord Gateway heartbeat failed: {error}.")))?;
                            next_heartbeat = Instant::now() + interval;
                        }

                        Action::Reconnect => return Err(krabb_core::Error::Denied("Discord Gateway requested reconnect.".into())),

                        Action::Reject { resumable } => {
                            if !resumable {
                                session_id = None;
                                save_cursor(committed_sequence, None)?;
                            }

                            return Err(krabb_core::Error::Denied("Discord Gateway rejected the session.".into()));
                        }
                    }
                }
            }
        }

        Ok::<(), krabb_core::Error>(())
    })
    .await;

    if let Ok(Err(error)) = result {
        state.queued_dispatches = queued_dispatches;
        state.session_id = session_id;
        state.socket = None;
        return Err(error);
    }

    if events.is_empty() && !awaiting_acknowledgement {
        state.sequence = sequence;
    }

    state.pending_sequence = pending_sequence;
    state.pending_event = pending_event;
    state.queued_dispatches = queued_dispatches;
    state.interactions = interactions;
    state.attachments = attachments;
    state.session_id = session_id;
    state.next_heartbeat = next_heartbeat;
    state.heartbeat_pending = heartbeat_pending;

    if awaiting_acknowledgement && let Some(event) = state.pending_event.clone() {
        events.insert(0, event);
    }

    if closed {
        state.socket = None;
    }

    if let Err(error) = save_cursor(state.sequence, state.session_id.as_deref()) {
        state.socket = None;
        return Err(error);
    }

    Ok(json!({"events": events}))
}

fn remember_interaction(event: &mut Value, interactions: &mut BTreeMap<String, Interaction>) {
    if let Some(token) = event
        .get("callback_token")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty() && value.len() <= 512)
        .map(str::to_owned)
        && let Some(id) = event["callback_id"].as_str()
    {
        interactions.insert(
            id.into(),
            Interaction { token, expires: Instant::now() + Duration::from_secs(300) },
        );

        if let Some(values) = event.as_object_mut() {
            values.remove("callback_token");
        }

        while interactions.len() > 128 {
            let Some(oldest) = interactions
                .iter()
                .min_by_key(|(_, value)| value.expires)
                .map(|(key, _)| key.clone())
            else {
                break;
            };

            interactions.remove(&oldest);
        }
    }
}

pub(super) fn queued_dispatch(
    state: &mut GatewayState,
    persist_cursor: impl FnOnce(Option<u64>, Option<&str>) -> krabb_core::Result<()>,
) -> krabb_core::Result<Option<Value>> {
    let Some(value) = state.queued_dispatches.front().cloned() else {
        return Ok(None);
    };

    let mut sequence = state.sequence;
    let mut session_id = state.session_id.clone();
    let mut pending_sequence = None;

    let Action::Event(Some(event)) = prepare_gateway_value(
        &value,
        &mut sequence,
        &mut session_id,
        state.sequence,
        &mut pending_sequence,
    )?
    else {
        return Err(krabb_core::Error::Denied(
            "Queued Discord Gateway dispatch was invalid.".into(),
        ));
    };

    persist_cursor(state.sequence, session_id.as_deref())?;
    state.pending_sequence = pending_sequence;
    state.session_id = session_id;

    Ok(Some(event))
}

pub(super) async fn acknowledge(
    gateway_state: &AsyncMutex<GatewayState>,
    sequence: u64,
) -> krabb_core::Result<serde_json::Value> {
    let mut state = gateway_state.lock().await;

    if state.pending_sequence != Some(sequence) {
        if state.sequence == Some(sequence) {
            save_cursor(state.sequence, state.session_id.as_deref())?;

            return Ok(json!({"acknowledged": true}));
        }

        return Err(krabb_core::Error::Denied("Discord Gateway acknowledgement is stale.".into()));
    }

    state.sequence = Some(sequence);
    save_cursor(state.sequence, state.session_id.as_deref())?;
    state.pending_event = None;

    if state.pending_from_queue {
        let mut queued_dispatches = state.queued_dispatches.clone();

        queued_dispatches.pop_front();
        save_dispatches(&queued_dispatches)?;
        state.queued_dispatches = queued_dispatches;
        state.pending_from_queue = false;
    }

    state.pending_sequence = None;
    Ok(json!({"acknowledged": true}))
}

pub(super) fn stage_event(
    event: Option<Value>,
    sequence: Option<u64>,
    pending: &mut Option<u64>,
) -> krabb_core::Result<Option<Value>> {
    let Some(mut event) = event else {
        return Ok(None);
    };

    let Some(sequence) = sequence else {
        return Err(krabb_core::Error::Denied("Discord Gateway message had no sequence.".into()));
    };

    event["gateway_sequence"] = json!(sequence);
    *pending = Some(sequence);
    Ok(Some(event))
}

pub(super) fn prepare_gateway_value(
    value: &Value,
    sequence: &mut Option<u64>,
    session_id: &mut Option<String>,
    committed_sequence: Option<u64>,
    pending: &mut Option<u64>,
) -> krabb_core::Result<Action> {
    if let Some(value) = value["s"].as_u64() {
        *sequence = Some(value);
    }

    if value["t"] == "READY" {
        *session_id = value["d"]["session_id"].as_str().map(str::to_owned);
        save_cursor(committed_sequence, session_id.as_deref())?;
    }

    match action(value) {
        Action::Event(event) => Ok(Action::Event(stage_event(event, *sequence, pending)?)),
        action => Ok(action),
    }
}

fn cursor_path() -> Option<PathBuf> {
    std::env::var_os("KRABB_HOME").map(|home| {
        krabb_file::location(
            &PathBuf::from(home),
            "data/plugins/discord/gateway.json",
            "discord-gateway.json",
        )
    })
}

fn dispatches_path() -> Option<PathBuf> {
    std::env::var_os("KRABB_HOME").map(|home| {
        krabb_file::location(
            &PathBuf::from(home),
            "data/plugins/discord/dispatches.json",
            "discord-gateway-dispatches.json",
        )
    })
}

pub(super) fn load_dispatches() -> VecDeque<Value> {
    let Some(path) = dispatches_path() else {
        return VecDeque::new();
    };

    load_dispatches_at(&path)
}

pub(super) fn load_dispatches_at(path: &Path) -> VecDeque<Value> {
    let Ok(Some(bytes)) = load_file(path, PENDING_DISPATCH_BYTES as u64) else {
        return VecDeque::new();
    };

    let Ok(dispatches) = serde_json::from_slice::<VecDeque<Value>>(&bytes) else {
        return VecDeque::new();
    };

    if dispatches.len() > PENDING_DISPATCHES
        || serde_json::to_vec(&dispatches).is_ok_and(|bytes| bytes.len() > PENDING_DISPATCH_BYTES)
    {
        return VecDeque::new();
    }

    dispatches
}

fn save_dispatches(dispatches: &VecDeque<Value>) -> krabb_core::Result<()> {
    let Some(path) = dispatches_path() else {
        return Ok(());
    };

    save_dispatches_at(&path, dispatches)
}

pub(super) fn save_dispatches_at(
    path: &Path,
    dispatches: &VecDeque<Value>,
) -> krabb_core::Result<()> {
    let bytes = serde_json::to_vec(dispatches)?;

    if dispatches.len() > PENDING_DISPATCHES || bytes.len() > PENDING_DISPATCH_BYTES {
        return Err(krabb_core::Error::Denied(
            "Discord Gateway dispatch queue exceeds its storage limit.".into(),
        ));
    }

    save_file(path, bytes).map_err(|error| {
        krabb_core::Error::Denied(format!(
            "Discord Gateway dispatches could not be stored: {error}."
        ))
    })
}

pub(super) fn load_cursor() -> (Option<u64>, Option<String>) {
    let Some(path) = cursor_path() else {
        return (None, None);
    };

    load_cursor_at(&path)
}

pub(super) fn load_cursor_at(path: &Path) -> (Option<u64>, Option<String>) {
    let Ok(Some(bytes)) = load_file(path, 4 * 1024) else {
        return (None, None);
    };

    let Ok(value) = serde_json::from_slice::<Cursor>(&bytes) else {
        return (None, None);
    };

    if value.version != 1 {
        return (None, None);
    }

    (value.sequence, value.session_id)
}

pub(super) fn save_cursor(
    sequence: Option<u64>,
    session_id: Option<&str>,
) -> krabb_core::Result<()> {
    let Some(path) = cursor_path() else {
        return Ok(());
    };

    save_cursor_at(&path, sequence, session_id)
}

pub(super) fn save_cursor_at(
    path: &Path,
    sequence: Option<u64>,
    session_id: Option<&str>,
) -> krabb_core::Result<()> {
    let value = Cursor { version: 1, sequence, session_id: session_id.map(str::to_owned) };

    save_file(path, serde_json::to_vec(&value)?).map_err(|error| {
        krabb_core::Error::Denied(format!("Discord cursor could not be stored: {error}."))
    })
}

pub(super) fn heartbeat(value: &Message) -> krabb_core::Result<u64> {
    let value = value
        .to_text()
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
        .ok_or_else(|| krabb_core::Error::Denied("Discord Gateway hello was invalid.".into()))?;

    if value["op"].as_u64() != Some(10) {
        return Err(krabb_core::Error::Denied("Discord Gateway hello was invalid.".into()));
    }

    let interval =
        value["d"]["heartbeat_interval"].as_u64().filter(|interval| *interval > 0).ok_or_else(
            || krabb_core::Error::Denied("Discord Gateway heartbeat was invalid.".into()),
        )?;

    Ok(interval)
}

pub(super) fn intents() -> u64 {
    std::env::var("KRABB_DISCORD_INTENTS")
        .ok()
        .and_then(|value| value.parse().ok())
        // GUILDS (1) + GUILD_MESSAGES (512) + DIRECT_MESSAGES (4,096) + MESSAGE_CONTENT (32,768).
        .unwrap_or(37_377)
}

pub(super) fn gateway_url(base: &str) -> String {
    if base == "https://discord.com/api/v10" {
        return "wss://gateway.discord.gg/?v=10&encoding=json".into();
    }

    if let Some(host) = base.strip_prefix("https://") {
        return format!("wss://{host}");
    }

    if let Some(host) = base.strip_prefix("http://") {
        return format!("ws://{host}");
    }

    base.into()
}
