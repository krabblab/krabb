//! Relays channel events into turns and replies back to their channel.

use crate::*;

#[allow(clippy::too_many_arguments)]
#[cfg(all(test, unix))]
pub(crate) async fn bridge(
    plugins: &Plugins,
    channel_id: &str,
    model_id: &str,
    model: &str,
    sessions: Arc<Mutex<state::Store>>,
    stop: Arc<Stop>,
    cancels: Arc<Mutex<BTreeMap<String, Arc<Cancellation>>>>,
    channels: BTreeMap<String, ChannelConfig>,
    approval_mode: ApprovalMode,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let home = std::env::var_os("KRABB_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| tests::test_root("bridge-home"));
    init_at(&home)?;

    bridge_with_media(
        plugins,
        channel_id,
        model_id,
        model,
        sessions,
        stop,
        cancels,
        channels,
        approval_mode,
        false,
        home.clone(),
        home.join("workspace"),
        media_root_at(&home),
        Arc::new(AsyncMutex::new(approval::Gate::new()?)),
        10,
    )
    .await
}

pub(crate) fn media_root_at(home: &Path) -> PathBuf {
    std::env::var_os("KRABB_MEDIA")
        .map(PathBuf::from)
        .unwrap_or_else(|| krabb_file::location(home, "data/media", "media"))
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn bridge_with_media(
    plugins: &Plugins,
    channel_id: &str,
    model_id: &str,
    model: &str,
    sessions: Arc<Mutex<state::Store>>,
    stop: Arc<Stop>,
    cancels: Arc<Mutex<BTreeMap<String, Arc<Cancellation>>>>,
    channels: BTreeMap<String, ChannelConfig>,
    approval_mode: ApprovalMode,
    shell_enabled: bool,
    home_root: PathBuf,
    conversation_root: PathBuf,
    media_root: PathBuf,
    approvals: Arc<AsyncMutex<approval::Gate>>,
    mut call: u64,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    std::fs::create_dir_all(&conversation_root)?;
    let mut offset = sessions.lock().map_err(|_| state::POISONED)?.offset(channel_id);
    sessions.lock().map_err(|_| state::POISONED)?.media_root = Some(media_root.clone());
    let mut channel_failures = 0_u32;

    // Each is logged once, not for every message.
    let mut refused = false;
    let mut stranger = false;
    let mut provider_failures = 0_u32;

    // A worker that failed mid-turn left its sessions working, which would hold their queues.
    let released = sessions.lock().map_err(|_| state::POISONED)?.release(channel_id)?;

    if released > 0 {
        warn!(channel = channel_id, sessions = released, "Released turns a failed worker left.");
    }

    'poll: loop {
        let mut changes = plugins.changes();
        let lifecycle = plugins.lifecycle.read().await;
        let Some(channel) =
            plugins.get(channel_id).await.filter(|plugin| plugin.supports(Capability::Channel))
        else {
            drop(lifecycle);
            tokio::select! {
                biased;
                _ = tokio::signal::ctrl_c() => return Ok(()),
                _ = stop.notified() => return Ok(()),
                _ = changes.changed() => continue,
                _ = tokio::time::sleep(Duration::from_millis(250)) => continue,
            }
        };

        let (selected_provider, _) = plugins.channel_selection(channel_id, model_id, model)?;

        let provider_ready = plugins
            .get(&selected_provider)
            .await
            .is_some_and(|plugin| plugin.supports(Capability::Model));

        let delivery_channels = plugins
            .all()
            .await
            .into_iter()
            .filter(|(_, plugin)| plugin.supports(Capability::Channel))
            .collect::<Vec<_>>();
        let pending = {
            let mut store = sessions.lock().map_err(|_| state::POISONED)?;
            let delivery = store
                .outbox
                .iter()
                .find(|delivery| {
                    delivery.status == state::DeliveryStatus::Pending
                        && delivery_channels.iter().any(|(id, _)| id == &delivery.channel)
                })
                .cloned();

            match delivery {
                Some(delivery) => {
                    store.sending(&delivery.id)?;
                    channels::intake::request(&mut store, &delivery.channel, call, &delivery)?
                        .map(|request| (delivery, request))
                }

                None => None,
            }
        };

        if let Some((delivery, request)) = pending {
            let Some((delivery_channel_id, delivery_channel)) =
                delivery_channels.iter().find(|(id, _)| id == &delivery.channel)
            else {
                continue;
            };

            let sent = tokio::select! {
                biased;
                _ = tokio::signal::ctrl_c() => return Ok(()),
                _ = stop.notified() => return Ok(()),
                result = delivery_channel.call(request) => result,
            };

            call += 1;

            match sent {
                Ok(response) => {
                    let mut store = sessions.lock().map_err(|_| state::POISONED)?;

                    match channels::intake::settle(&mut store, &delivery.id, response)? {
                        None => {
                            debug!(channel = delivery_channel_id, delivery = %delivery.id, "Channel delivery acknowledged.");
                        }

                        Some(message) => {
                            warn!(channel = delivery_channel_id, delivery = %delivery.id, error = %diagnostic(&message), "Channel delivery is uncertain.");
                        }
                    }
                }

                Err(error) => {
                    let message = sentence(error.to_string());
                    warn!(channel = delivery_channel_id, delivery = %delivery.id, error = %diagnostic(&message), "Channel delivery is uncertain.");
                    sessions
                        .lock()
                        .map_err(|_| state::POISONED)?
                        .uncertain(&delivery.id, message)?;

                    // Unloading a plugin waits for the lifecycle guard, so the backoff must not hold it.
                    drop(lifecycle);

                    if !recovery::plugin(
                        plugins,
                        delivery_channel_id,
                        delivery_channel,
                        &mut channel_failures,
                        &stop,
                    )
                    .await
                    {
                        return Ok(());
                    }
                }
            }

            continue;
        }

        // A closed channel still delivers above, but is never asked for messages, so nothing a
        // stranger writes reaches the host, and no plugin can answer it by itself.
        let Some(channel_policy) = admission::policy(&channels, channel_id) else {
            drop(lifecycle);

            tokio::select! {
                biased;
                _ = tokio::signal::ctrl_c() => return Ok(()),
                _ = stop.notified() => return Ok(()),
                _ = changes.changed() => continue,
                _ = tokio::time::sleep(Duration::from_millis(250)) => continue,
            }
        };

        let queued = if provider_ready {
            let store = sessions.lock().map_err(|_| state::POISONED)?;
            store
                .sessions
                .values()
                .filter(|session| {
                    session.channel.as_deref() == Some(channel_id)
                        && session.chat.is_some()
                        && session.status != "cancelled"
                        && !session.has_live_tui_reservation()
                        && !session.queued.is_empty()
                })
                .find_map(|session| {
                    session.queued.first().cloned().map(|mut message| {
                        message.session = session.id.clone();
                        let roles =
                            session.queue_roles.get(&message.id).cloned().unwrap_or_default();
                        (
                            message,
                            session.chat.clone().unwrap_or_default(),
                            session.thread.clone(),
                            session.private,
                            roles,
                        )
                    })
                })
        } else {
            None
        };

        let deferred = if provider_ready {
            sessions.lock().map_err(|_| state::POISONED)?.deferred_event(channel_id)
        } else {
            None
        };

        let response = if let Some((message, chat, thread, private, roles)) = queued.as_ref() {
            channel_failures = 0;
            let text = message.content.iter().map(Content::render).collect::<Vec<_>>().join("\n");
            Response::ok(
                call,
                serde_json::json!({
                    "events": [{
                        "id": message.id,
                        "chat": chat,
                        "private": private,
                        "sender": message.sender,
                        "roles": roles,
                        "text": text,
                        "content": message.content,
                        "thread": thread,
                        "topic": thread,
                    }]
                }),
            )
        } else if let Some(event) = deferred {
            Response::ok(call, serde_json::json!({"events": [event]}))
        } else {
            let polled = {
                let poll = channel.call(Request::call(
                    call,
                    "poll",
                    serde_json::json!({"offset": offset}),
                ));
                tokio::pin!(poll);
                tokio::select! {
                    biased;
                    _ = tokio::signal::ctrl_c() => return Ok(()),
                    _ = stop.notified() => return Ok(()),
                    result = tokio::time::timeout(
                        std::time::Duration::from_secs(45),
                        &mut poll,
                    ) => match result {
                        Ok(Ok(response)) => Ok(response),
                        Ok(Err(error)) => Err(format!("Channel polling failed: {}", sentence(error.to_string()))),
                        Err(_) => Err("Channel polling timed out.".into()),
                    },
                }
            };

            match polled {
                Ok(response) => response,

                Err(message) => {
                    warn!(channel = channel_id, error = %diagnostic(&message), "Channel polling failed.");

                    drop(lifecycle);

                    if !recovery::plugin(
                        plugins,
                        channel_id,
                        &channel,
                        &mut channel_failures,
                        &stop,
                    )
                    .await
                    {
                        return Ok(());
                    }

                    continue;
                }
            }
        };

        call += 1;

        let Some(value) = response.result else {
            if let Some(error) = response.error {
                warn!(channel = channel_id, error = %diagnostic(sentence(error.message)), "Channel polling failed.");
            }

            drop(lifecycle);

            if !recovery::plugin(plugins, channel_id, &channel, &mut channel_failures, &stop).await
            {
                return Ok(());
            }

            continue;
        };

        channel_failures = 0;

        let events = value["events"].as_array().cloned().unwrap_or_default();

        let mut busy = false;

        for mut event in events {
            let Some(event_key) = event_id(&event["id"]) else {
                continue;
            };

            let (selected_provider, selected_model) =
                plugins.channel_selection(channel_id, model_id, model)?;

            let gateway_sequence = event["gateway_sequence"].as_u64();
            let next_offset = event["id"].as_i64().map(|value| value.saturating_add(1));

            if event["kind"] == "callback" {
                handle_callback(
                    &channel,
                    channel_id,
                    &event,
                    &access::effective(&plugins.config, channel_id, channel_policy, &event),
                    approval_mode,
                    &approvals,
                    &sessions,
                    &mut offset,
                    &mut call,
                    true,
                )
                .await?;
                continue;
            }

            if event_key.len() > META_LIMIT {
                commit_event(
                    &channel,
                    &sessions,
                    channel_id,
                    &event_key,
                    next_offset,
                    &mut offset,
                    gateway_sequence,
                    &mut call,
                )
                .await?;
                continue;
            }

            let queued_event = queued.as_ref().is_some_and(|(queued, ..)| queued.id == event_key);

            let retained_event = sessions
                .lock()
                .map_err(|_| state::POISONED)?
                .has_deferred_event(channel_id, &event_key);

            if !queued_event
                && !retained_event
                && sessions.lock().map_err(|_| state::POISONED)?.known(channel_id, &event_key)
            {
                commit_event(
                    &channel,
                    &sessions,
                    channel_id,
                    &event_key,
                    next_offset,
                    &mut offset,
                    gateway_sequence,
                    &mut call,
                )
                .await?;
                continue;
            }

            let Some(chat) = event["chat"]
                .as_str()
                .map(str::to_owned)
                .or_else(|| event["chat"].as_i64().map(|value| value.to_string()))
            else {
                commit_event(
                    &channel,
                    &sessions,
                    channel_id,
                    &event_key,
                    next_offset,
                    &mut offset,
                    gateway_sequence,
                    &mut call,
                )
                .await?;
                continue;
            };

            if chat.len() > META_LIMIT {
                commit_event(
                    &channel,
                    &sessions,
                    channel_id,
                    &event_key,
                    next_offset,
                    &mut offset,
                    gateway_sequence,
                    &mut call,
                )
                .await?;
                continue;
            }

            let thread = event_id(&event["thread"]);

            if thread.as_ref().is_some_and(|value| value.len() > META_LIMIT) {
                commit_event(
                    &channel,
                    &sessions,
                    channel_id,
                    &event_key,
                    next_offset,
                    &mut offset,
                    gateway_sequence,
                    &mut call,
                )
                .await?;
                continue;
            }

            if event["topic"].as_str().is_some_and(|value| value.len() > META_LIMIT)
                || event["text"].as_str().is_some_and(|value| value.len() > TEXT_LIMIT)
            {
                commit_event(
                    &channel,
                    &sessions,
                    channel_id,
                    &event_key,
                    next_offset,
                    &mut offset,
                    gateway_sequence,
                    &mut call,
                )
                .await?;
                continue;
            }

            if event["sender"].as_str().is_some_and(|value| value.len() > META_LIMIT)
                || event["roles"].as_array().is_some_and(|roles| {
                    roles.len() > CONTENT_LIMIT
                        || roles
                            .iter()
                            .any(|role| role.as_str().is_some_and(|value| value.len() > META_LIMIT))
                })
            {
                commit_event(
                    &channel,
                    &sessions,
                    channel_id,
                    &event_key,
                    next_offset,
                    &mut offset,
                    gateway_sequence,
                    &mut call,
                )
                .await?;
                continue;
            }

            // A queued message passed the filters when it came in, but who may write can have
            // changed since, such as with an update from before 0.2.0.
            if let Some((message, ..)) = queued.as_ref().filter(|_| queued_event)
                && !admission::admitted(channel_policy, &event, &chat)
            {
                sessions
                    .lock()
                    .map_err(|_| state::POISONED)?
                    .refuse(&message.session, &message.id)?;

                if !std::mem::replace(&mut refused, true) {
                    warn!(
                        channel = channel_id,
                        "Dropped waiting messages from people who may no longer write."
                    );
                }

                continue;
            }

            if !queued_event && !allowed(channel_policy, &event, &chat) {
                // An owner who typed another form of their ID hears nothing back otherwise.
                if channel_policy.owner.is_some()
                    && event["private"] == true
                    && !admission::admitted(channel_policy, &event, &chat)
                    && !std::mem::replace(&mut stranger, true)
                {
                    warn!(
                        channel = channel_id,
                        "Ignored a direct message from somebody the configuration does not name. \
                         If it was yours, compare your ID with the channel's owner."
                    );
                }

                commit_event(
                    &channel,
                    &sessions,
                    channel_id,
                    &event_key,
                    next_offset,
                    &mut offset,
                    gateway_sequence,
                    &mut call,
                )
                .await?;
                continue;
            }

            let session_name = queued.as_ref().filter(|_| queued_event).map_or_else(
                || session_id(channel_id, &chat, thread.as_deref()),
                |(message, ..)| message.session.clone(),
            );

            if !valid(&session_name) {
                warn!(channel = channel_id, event = %event_key, "Message has invalid routing metadata.");
                commit_event(
                    &channel,
                    &sessions,
                    channel_id,
                    &event_key,
                    next_offset,
                    &mut offset,
                    gateway_sequence,
                    &mut call,
                )
                .await?;
                continue;
            }

            let host = slash::Host {
                plugins,
                sessions: &sessions,
                cancels: &cancels,
                approvals: &approvals,
                stop: &stop,
                provider: &selected_provider,
                model: &selected_model,
                call,
                answering: false,
                home: Some(&home_root),
            };

            // Summarizing can take a while, so other chats keep being received meanwhile.
            let summarizing = event["text"]
                .as_str()
                .and_then(krabb_core::slash::parse)
                .is_some_and(|invocation| invocation.spec.lengthy());

            // Committed first so the intake does not receive it again;
            // a lost summary changes nothing.
            if summarizing {
                commit_event(
                    &channel,
                    &sessions,
                    channel_id,
                    &event_key,
                    next_offset,
                    &mut offset,
                    gateway_sequence,
                    &mut call,
                )
                .await?;
            }

            let intake = summarizing.then(|| {
                channels::intake::Intake::start(channels::intake::Context {
                    channel: Arc::clone(&channel),
                    id: channel_id.into(),
                    model: selected_model.clone(),
                    policy: channel_policy.clone(),
                    mode: approval_mode,
                    sessions: Arc::clone(&sessions),
                    approvals: Arc::clone(&approvals),
                    signals: Arc::clone(&plugins.tasks),
                    shutdown: Arc::clone(&stop),
                    offset,
                    call: call.saturating_add(channels::INTAKE_CALLS),
                    plugins: plugins.clone(),
                    cancels: Arc::clone(&cancels),
                    provider: selected_provider.clone(),
                    home: home_root.clone(),
                })
            });

            let command =
                slash::channel(&host, channel_id, &event, channel_policy, approval_mode).await;

            // Lengthy commands always answer, and their event is already committed; the intake
            // finishes before any error propagates so it never outlives this loop.
            if let Some(intake) = intake {
                offset = channels::intake::finish(intake, &sessions, channel_id).await?;
                command?;
                call = call.saturating_add(1);
                continue;
            }

            let commanded = match command? {
                slash::Command::Pass => false,
                slash::Command::Handled => true,

                slash::Command::Ask(question) => {
                    slash::reask(&mut event, question);
                    false
                }
            };

            if commanded {
                call = call.saturating_add(1);
            }

            let controlled = commanded
                || tasks::dialog::channel(
                    &mut *sessions.lock().map_err(|_| state::POISONED)?,
                    &plugins.tasks,
                    channel_id,
                    &event,
                )?;

            if controlled {
                commit_event(
                    &channel,
                    &sessions,
                    channel_id,
                    &event_key,
                    next_offset,
                    &mut offset,
                    gateway_sequence,
                    &mut call,
                )
                .await?;
                continue;
            }

            let mut changes = plugins.changes();

            let Some(provider) = plugins
                .get(&selected_provider)
                .await
                .filter(|plugin| plugin.supports(Capability::Model))
            else {
                if !queue_during_turn(
                    &channel,
                    channel_id,
                    &selected_model,
                    &event,
                    channel_policy,
                    &sessions,
                    &mut offset,
                    &mut call,
                    Some(&plugins.tasks),
                    None,
                )
                .await?
                {
                    tokio::select! {
                        biased;
                        _ = stop.notified() => return Ok(()),

                        _ = changes.changed() => {}

                        _ = tokio::time::sleep(Duration::from_millis(250)) => {}
                    }

                    break;
                }

                continue;
            };

            let (accepts_workspace, cancelling) = {
                let mut store = sessions.lock().map_err(|_| state::POISONED)?;
                let cancelling = store.cancelling(&session_name)?;
                let known = store.sessions.contains_key(&session_name);
                let accepts = if known { !cancelling } else { !store.full() };

                (accepts, cancelling)
            };

            let workspace = if !accepts_workspace {
                None
            } else if channel_policy.worktree {
                match worktree::conversation(&session_name, &home_root) {
                    Ok(path) => Some(path),

                    Err(error) => {
                        warn!(error = %diagnostic(error.to_string()), "Conversation workspace isolation failed.");
                        workspace_failure(
                            &mut *sessions.lock().map_err(|_| state::POISONED)?,
                            channel_id,
                            &event_key,
                            &chat,
                            thread.clone(),
                        )?;
                        commit_event(
                            &channel,
                            &sessions,
                            channel_id,
                            &event_key,
                            next_offset,
                            &mut offset,
                            gateway_sequence,
                            &mut call,
                        )
                        .await?;
                        continue;
                    }
                }
            } else {
                sharing::workspace(&conversation_root)?
            };

            let conversation_media = workspace
                .as_deref()
                .map(|workspace| worktree::media(workspace, channel_id))
                .transpose()?;

            let active_media = conversation_media.as_deref().unwrap_or(&media_root);
            let resolved = resolve_media(channel_id, &channel, content(&event), &mut call).await;
            let (admitted, admission) = {
                let store = sessions.lock().map_err(|_| state::POISONED)?;
                let candidate = Message {
                    id: event_key.clone(),
                    session: session_name.clone(),
                    role: Role::User,
                    sender: None,
                    content: Vec::new(),
                };

                let admitted = (!store.sessions.contains_key(&session_name) && !store.full())
                    || media::admitted(&store, &candidate, queued_event);

                // Counted under the lock, so no save reclaims the copies before the message
                // that names them is stored.
                (admitted, admitted.then(|| store.admissions.begin()))
            };

            let archived = if admitted {
                media::admit(resolved.clone(), &media_root, active_media)?
            } else {
                resolved.clone()
            };

            if admitted
                && let Some(workspace) =
                    workspace.as_deref().filter(|path| !worktree::isolated(path))
            {
                storage::attachments(&home_root, workspace, channel_id, &archived)?;
            }

            let voice = archived.iter().any(|item| matches!(item, Content::Audio { .. }));
            let content = expand_media_files(archived, active_media).await;
            let content =
                transcribe_media(plugins, channel_id, content, active_media, &mut call).await;

            // Transcription deletes raw voice files, so their ownership entries go with them.
            if voice && workspace.as_deref().is_some_and(|path| !worktree::isolated(path)) {
                storage::prune(&home_root);
            }

            if content.is_empty() {
                commit_event(
                    &channel,
                    &sessions,
                    channel_id,
                    &event_key,
                    next_offset,
                    &mut offset,
                    gateway_sequence,
                    &mut call,
                )
                .await?;
                continue;
            }

            let mut message = Message {
                id: event_key.clone(),
                session: session_name.clone(),
                role: Role::User,
                sender: event["sender"]
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| event["sender"].as_i64().map(|id| id.to_string())),
                content,
            };

            let roles = event["roles"]
                .as_array()
                .into_iter()
                .flatten()
                .take(CONTENT_LIMIT)
                .filter_map(event_id)
                .collect::<Vec<_>>();

            let mut retry_message = message.clone();
            let event_id = message.id.clone();
            let (workspace, prepared, commit, defer) = {
                let mut store = sessions.lock().map_err(|_| state::POISONED)?;
                let mut commit = false;
                let mut defer = false;
                // A cancel can arrive while the message's media is prepared.
                let workspace = if cancelling || store.cancelling(&session_name)? {
                    commit = true;
                    None
                } else if store.crowded(&session_name) {
                    warn!(session = %session_name, event = %event_id, "Session capacity reached, message deferred.");
                    defer = true;
                    None
                } else {
                    workspace.clone()
                };

                let prepared = if commit {
                    None
                } else if let Err(error) = store.ensure_channel(&session_name, &selected_model) {
                    if error.kind() == std::io::ErrorKind::WouldBlock {
                        warn!(session = %session_name, event = %event_id, "Session capacity reached, message deferred.");
                        defer = true;
                        None
                    } else {
                        error!(session = %session_name, error = %diagnostic(sentence(error.to_string())), "Session creation failed.");
                        break;
                    }
                } else if let Err(error) =
                    store.storage(&session_name, workspace.as_deref(), channel_policy.worktree)
                {
                    return Err(error.into());
                } else if let Err(error) = store.route(
                    &session_name,
                    channel_id,
                    &chat,
                    thread.as_deref(),
                    event["private"] == true,
                ) {
                    error!(session = %session_name, error = %diagnostic(sentence(error.to_string())), "Message routing failed.");
                    break;
                } else {
                    if !queued_event {
                        reference(
                            &mut store,
                            &session_name,
                            thread.as_deref(),
                            &event,
                            &mut message,
                        )?;

                        retry_message = message.clone();
                    }

                    if provider.supports(Capability::Vision)
                        && media::admitted(&store, &message, queued_event)
                    {
                        message.content =
                            media::pin(std::mem::take(&mut message.content), active_media);
                        retry_message = message.clone();
                    }

                    let existing = store.sessions.get(&session_name).is_some_and(|session| {
                        session.messages.iter().any(|item| item.id == message.id)
                    });

                    if !queued_event
                        && store.sessions.get(&session_name).is_some_and(|session| {
                            existing || session.queued.iter().any(|item| item.id == message.id)
                        })
                    {
                        None
                    } else if !queued_event
                        && store
                            .sessions
                            .get(&session_name)
                            .is_some_and(|session| session.status == "working")
                    {
                        if let Err(error) =
                            store.queue_with_roles(&session_name, message, roles.clone())
                        {
                            if error.kind() == std::io::ErrorKind::WouldBlock {
                                warn!(session = %session_name, event = %event_id, "Session queue is full, message deferred.");
                                defer = true;
                                None
                            } else {
                                error!(
                                    session = %session_name,
                                    error = %diagnostic(sentence(error.to_string())),
                                    "Message queueing failed."
                                );
                                break;
                            }
                        } else {
                            None
                        }
                    } else {
                        let prepared = store.sessions.get(&session_name).map(|session| {
                            let mut history = session.context();

                            if !existing {
                                history.push(message.clone());

                                state::compact_messages(&mut history, store.limits.messages);
                            }

                            (history, session.model.clone())
                        });

                        if prepared.is_some()
                            && let Err(error) = if queued_event {
                                store.begin_queued_with_roles(
                                    &session_name,
                                    message.clone(),
                                    roles.clone(),
                                    channel_id,
                                )
                            } else {
                                store.begin_with_roles(
                                    &session_name,
                                    message.clone(),
                                    roles.clone(),
                                )
                            }
                        {
                            error!(
                                session = %session_name,
                                error = %diagnostic(sentence(error.to_string())),
                                "Session turn could not start."
                            );

                            busy = error.kind() == std::io::ErrorKind::WouldBlock;
                            break;
                        }

                        prepared
                    }
                };

                (workspace, prepared, commit, defer)
            };

            drop(admission);

            if defer {
                if retained_event {
                    tokio::select! {
                        biased;
                        _ = tokio::signal::ctrl_c() => return Ok(()),
                        _ = stop.notified() => return Ok(()),

                        _ = tokio::time::sleep(std::time::Duration::from_millis(250)) => {}
                    }

                    continue;
                }

                let (deferred, crowded) = {
                    let mut store = sessions.lock().map_err(|_| state::POISONED)?;

                    (store.defer_event(channel_id, event.clone()), store.crowded(&session_name))
                };

                if let Err(error) = deferred {
                    // Left uncommitted, it would come back first and hold up every conversation.
                    if crowded && error.kind() == std::io::ErrorKind::WouldBlock {
                        warn!(
                            session = %session_name,
                            event = %event_id,
                            "Message dropped because session and deferred storage are full."
                        );
                        commit_event(
                            &channel,
                            &sessions,
                            channel_id,
                            &event_key,
                            next_offset,
                            &mut offset,
                            gateway_sequence,
                            &mut call,
                        )
                        .await?;
                        continue;
                    }

                    if error.kind() == std::io::ErrorKind::WouldBlock {
                        warn!(
                            session = %session_name,
                            event = %event_id,
                            "Message remains uncommitted because deferred storage is full."
                        );
                        break;
                    }

                    return Err(error.into());
                }

                commit_retained_event(
                    &channel,
                    &sessions,
                    channel_id,
                    &event_key,
                    next_offset,
                    &mut offset,
                    gateway_sequence,
                    &mut call,
                )
                .await?;
                continue;
            }

            if commit {
                commit_event(
                    &channel,
                    &sessions,
                    channel_id,
                    &event_key,
                    next_offset,
                    &mut offset,
                    gateway_sequence,
                    &mut call,
                )
                .await?;
                continue;
            }

            let Some((history, session_model)) = prepared else {
                commit_event(
                    &channel,
                    &sessions,
                    channel_id,
                    &event_key,
                    next_offset,
                    &mut offset,
                    gateway_sequence,
                    &mut call,
                )
                .await?;
                continue;
            };

            media::release(&resolved, &media_root, active_media);
            let mut messages = turn_messages(&session_name, &plugins.config, &home_root, history);

            let reach = access::event_grant(&plugins.config, channel_id, &event).reach();

            if !channel_policy.worktree {
                context::append(
                    &mut messages,
                    &*sessions.lock().map_err(|_| state::POISONED)?,
                    &session_name,
                    &sharing::sources(
                        &plugins.config,
                        &sharing::principal(channel_id),
                        sharing::Data::Context,
                        reach,
                    ),
                    reach,
                    &plugins.config,
                );
            }

            let source = sharing::Principal::Channel(channel_id.into());
            let memory_scope = origin::scope(&source, &session_name, &chat, thread.as_deref());
            append_conversation_memory(
                plugins,
                &mut messages,
                &memory_scope,
                &source,
                reach,
                channel_policy.worktree.then_some(workspace.as_deref()).flatten(),
                &mut call,
            )
            .await;

            if !queued_event {
                commit_event(
                    &channel,
                    &sessions,
                    channel_id,
                    &event_key,
                    next_offset,
                    &mut offset,
                    gateway_sequence,
                    &mut call,
                )
                .await?;
            }

            let delivery_id = format!("{channel_id}-{event_id}");
            let effective_policy =
                access::effective(&plugins.config, channel_id, channel_policy, &event);

            let turn_approval =
                sharing::approval(&plugins.config, &sharing::principal(channel_id), approval_mode);
            let channel_tools_enabled =
                tools_allowed(&effective_policy, &event, &chat, turn_approval.enabled());
            let channel_schedule_enabled = schedule_allowed(&effective_policy, &event, &chat);
            let channel_shell_enabled = !channel_policy.worktree
                && channel_shell_allowed(
                    &effective_policy,
                    &event,
                    &chat,
                    turn_approval.enabled(),
                    shell_enabled,
                );
            let start_intake = |offset, call: u64| {
                channels::intake::Intake::start(channels::intake::Context {
                    channel: Arc::clone(&channel),
                    id: channel_id.into(),
                    model: session_model.clone(),
                    policy: channel_policy.clone(),
                    mode: approval_mode,
                    sessions: Arc::clone(&sessions),
                    approvals: Arc::clone(&approvals),
                    signals: Arc::clone(&plugins.tasks),
                    shutdown: Arc::clone(&stop),
                    offset,
                    call: call.saturating_add(channels::INTAKE_CALLS),
                    plugins: plugins.clone(),
                    cancels: Arc::clone(&cancels),
                    provider: selected_provider.clone(),
                    home: home_root.clone(),
                })
            };

            let mut failed_tool = None;
            let model_result = {
                let (stream_tx, mut stream_rx) = tokio::sync::mpsc::channel(32);
                let turn_cancel = cancellation(&cancels, &session_name);
                let mut stream_call = call.saturating_add(channels::STREAM_CALLS);
                let turn_deadline =
                    tokio::time::Instant::now() + plugins.config.inference.envelope();
                let intake = start_intake(offset, call);

                let span = tracing::error_span!("delivery", delivery = %delivery_id);
                let answer = answer(
                    &provider,
                    plugins,
                    &session_model,
                    messages,
                    &session_name,
                    channel_id,
                    &chat,
                    thread.as_deref(),
                    &sessions,
                    workspace.as_deref(),
                    active_media,
                    channel_tools_enabled,
                    channel_schedule_enabled,
                    channel_shell_enabled,
                    turn_approval,
                    Arc::clone(&approvals),
                    &turn_cancel,
                    &stop,
                    turn_deadline,
                    &mut call,
                    &mut failed_tool,
                    None,
                    stream_tx,
                    None,
                    None,
                    None,
                );
                let answer = tracing::Instrument::instrument(answer, span);
                tokio::pin!(answer);
                let mut output = StreamOutput::new();
                let mut indicating = true;
                let started = tokio::time::Instant::now();
                let mut rhythm =
                    typing::Rhythm::new(channel.typing, getrandom::u64().unwrap_or_default());
                let activity = tokio::time::sleep_until(started + typing::DELAY);
                tokio::pin!(activity);
                let mut ticker = tokio::time::interval_at(
                    tokio::time::Instant::now() + std::time::Duration::from_millis(500),
                    std::time::Duration::from_millis(500),
                );
                let result = loop {
                    tokio::select! {
                        biased;
                        result = &mut answer => break result,

                        Some(notice) = stream_rx.recv() => {
                            match notice {
                                StreamNotice::Approval { chat: approval_chat, thread: approval_thread, text, approve, deny, always, deadline, .. } => {
                                    if let Err(error) = wait_approval(
                                        &channel,
                                        channel_id,
                                        &approval_chat,
                                        approval_thread.as_deref(),
                                        &text,
                                        &approve,
                                        &deny,
                                        always.as_deref(),
                                        &approvals,
                                        &mut stream_call,
                                        deadline,
                                        &turn_cancel,
                                        &stop,
                                    ).await {
                                        approvals.lock().await.cancel(&approve);
                                        warn!(delivery = %delivery_id, error = %diagnostic(sentence(error.to_string())), "Inline approval failed.");
                                    }

                                    rhythm.resume(started.elapsed());
                                    activity.as_mut().reset(tokio::time::Instant::now());
                                }

                                notice => {
                                    if matches!(notice, StreamNotice::Text(_))
                                        && rhythm.reply(started.elapsed())
                                    {
                                        activity.as_mut().reset(tokio::time::Instant::now());
                                    }

                                    output.apply(notice);

                                    if output.ready()
                                        && let Err(error) = flush_stream(
                                            &mut output, &channel, channel_id, &sessions, &session_name,
                                            &delivery_id, &chat, thread.as_deref(), &mut stream_call,
                                        ).await {
                                        output.disabled = true;
                                        warn!(delivery = %delivery_id, error = %diagnostic(sentence(error.to_string())), "Channel streaming paused.");
                                    }
                                }
                            }
                        }

                        _ = ticker.tick(), if output.dirty => {
                            if let Err(error) = flush_stream(
                                &mut output, &channel, channel_id, &sessions, &session_name,
                                &delivery_id, &chat, thread.as_deref(), &mut stream_call,
                            ).await {
                                output.disabled = true;
                                warn!(delivery = %delivery_id, error = %diagnostic(sentence(error.to_string())), "Channel streaming paused.");
                            }
                        }

                        _ = &mut activity, if indicating => {
                            let (beat, next) = rhythm.beat(started.elapsed());

                            activity.as_mut().reset(started + next);

                            if beat == typing::Beat::Rest {
                                continue;
                            }

                            let clear = beat == typing::Beat::Stop;

                            // `answer` observes the cancellation and settles its task; dropping it
                            // here could abandon a running action before its outcome is recorded.
                            let outcome = tokio::select! {
                                biased;
                                _ = stop.notified() => None,
                                _ = turn_cancel.cancelled() => None,
                                outcome = indicate_typing(&channel, channel_id, &chat, thread.as_deref(), &event, clear, &mut stream_call) => Some(outcome),
                            };

                            indicating = outcome != Some(Typing::Unsupported);

                            // A stop cut short by cancellation may not have reached the channel,
                            // so the indicator still counts as shown and gets the final clear.
                            if clear
                                && matches!(outcome, None | Some(Typing::Failed))
                                && let Some(retry) = rhythm.missed(started.elapsed())
                            {
                                activity.as_mut().reset(started + retry);
                            }
                        }
                    }
                };

                if indicating && rhythm.clears() && (turn_cancel.requested() || stop.is_signaled())
                {
                    indicate_typing(
                        &channel,
                        channel_id,
                        &chat,
                        thread.as_deref(),
                        &event,
                        true,
                        &mut stream_call,
                    )
                    .await;
                }

                offset = channels::intake::finish(intake, &sessions, channel_id).await?;

                result
            };

            let model = match model_result {
                Ok(model) => model,

                Err(error) => {
                    if let Some(id) = failed_tool.take()
                        && !stop.is_signaled()
                    {
                        restart_tool(plugins, &id).await;
                    }

                    if let Some(failure) = error.downcast_ref::<tasks::Failure>() {
                        {
                            let mut store = sessions.lock().map_err(|_| state::POISONED)?;

                            // A full table may already have given this reply's place away.
                            if store.tasks.contains_key(&failure.id) {
                                store.publish_task_notice(&failure.id)?;
                            }

                            store.clear(
                                &session_name,
                                if stop.is_signaled() { "interrupted" } else { "idle" },
                            )?;
                        }

                        acknowledge(&cancels, &session_name)?;

                        if !stop.is_signaled()
                            && failure::restarts(failure)
                            && !recovery::plugin(
                                plugins,
                                &provider.hello.id,
                                &provider,
                                &mut provider_failures,
                                &stop,
                            )
                            .await
                        {
                            return Ok(());
                        }

                        continue;
                    }

                    let cancelled = sessions
                        .lock()
                        .map_err(|_| state::POISONED)?
                        .sessions
                        .get(&session_name)
                        .is_some_and(|session| session.status == "cancelled");

                    if cancelled || error.to_string() == "The turn was cancelled." {
                        let _ = sessions
                            .lock()
                            .map_err(|_| state::POISONED)?
                            .clear(&session_name, "cancelled");
                        acknowledge(&cancels, &session_name)?;
                        continue;
                    }

                    if error.to_string() == "The turn was interrupted." {
                        let _ = status(&sessions, &session_name, "interrupted");
                        return Ok(());
                    }

                    warn!(session = %session_name, delivery = %delivery_id, error = %diagnostic(sentence(error.to_string())), "Model turn failed.");
                    let retry = failure::retry(error.as_ref(), provider_failures.saturating_add(1));
                    let mut queued = false;

                    {
                        let mut store = sessions.lock().map_err(|_| state::POISONED)?;
                        let safe = store
                            .sessions
                            .get(&session_name)
                            .is_none_or(|session| session.phase != "unsafe");

                        if safe && retry != failure::Retry::Never {
                            match store.queue_with_roles(&session_name, retry_message, roles) {
                                Ok(()) => queued = true,

                                Err(error) => error!(
                                    session = %session_name,
                                    error = %diagnostic(sentence(error.to_string())),
                                    "Model retry could not be queued."
                                ),
                            }
                        } else if !safe {
                            warn!(
                                session = %session_name,
                                "Failed turn contained a mutating tool, and it will not be retried."
                            );
                        }

                        let text = failure::reply(error.as_ref(), queued);

                        let failure = Message {
                            id: format!("failure-{call}"),
                            session: session_name.clone(),
                            role: Role::Assistant,
                            sender: Some(krabb_core::types::SYSTEM.into()),
                            content: vec![Content::Text { text: text.clone() }],
                        };

                        let replied = match store.reply(
                            &session_name,
                            failure,
                            &delivery_id,
                            channel_id,
                            &chat,
                            thread.clone(),
                            &text,
                        ) {
                            Ok(()) => true,

                            Err(error) => {
                                error!(
                                    session = %session_name,
                                    error = %diagnostic(sentence(error.to_string())),
                                    "Model failure could not be persisted."
                                );
                                false
                            }
                        };

                        if !replied && let Err(error) = store.clear(&session_name, "interrupted") {
                            return Err(format!(
                                "Could not clear the failed turn lease: {}",
                                sentence(error.to_string())
                            )
                            .into());
                        }
                    }

                    match retry {
                        failure::Retry::Never => provider_failures = 0,

                        failure::Retry::After(_) if !queued => provider_failures = 0,

                        failure::Retry::After(delay) => {
                            provider_failures = provider_failures.saturating_add(1);

                            let intake = start_intake(offset, call);

                            let stopped = tokio::select! {
                                biased;
                                _ = stop.notified() => true,
                                _ = tokio::time::sleep(delay) => false,
                            };

                            offset =
                                channels::intake::finish(intake, &sessions, channel_id).await?;

                            if stopped {
                                return Ok(());
                            }
                        }

                        failure::Retry::Restart => {
                            if !recovery::plugin(
                                plugins,
                                &provider.hello.id,
                                &provider,
                                &mut provider_failures,
                                &stop,
                            )
                            .await
                            {
                                return Ok(());
                            }
                        }
                    }

                    continue;
                }
            };

            provider_failures = 0;
            let restart = model.restart;
            let assistant = Message {
                id: format!("assistant-{call}"),
                session: session_name.clone(),
                role: Role::Assistant,
                sender: None,
                content: vec![Content::Text { text: model.text.clone() }],
            };

            let request = {
                let mut store = sessions.lock().map_err(|_| state::POISONED)?;

                if store
                    .sessions
                    .get(&session_name)
                    .is_some_and(|session| session.status == "cancelled")
                {
                    store.clear(&session_name, "cancelled")?;
                    drop(store);
                    acknowledge(&cancels, &session_name)?;
                    continue;
                }

                store.reply_task(
                    model.foreground.as_ref().map(|foreground| foreground.run.id.as_str()),
                    &session_name,
                    assistant,
                    &delivery_id,
                    channel_id,
                    &chat,
                    thread.clone(),
                    &model.text,
                )?;
                let delivery = store
                    .outbox
                    .iter()
                    .find(|delivery| delivery.id == delivery_id)
                    .cloned()
                    .ok_or("Persisted delivery was not found.")?;

                if delivery.status == state::DeliveryStatus::Uncertain {
                    None
                } else {
                    store.sending(&delivery_id)?;
                    channels::intake::request(&mut store, channel_id, call, &delivery)?
                }
            };

            let Some(request) = request else {
                warn!(
                    session = %session_name,
                    "Channel delivery is uncertain, so retry it only after checking the channel."
                );
                continue;
            };

            let sent = tokio::select! {
                biased;

                _ = tokio::signal::ctrl_c() => {
                    let _ = status(&sessions, &session_name, "interrupted");
                    return Ok(());
                },

                _ = stop.notified() => {
                    let _ = status(&sessions, &session_name, "interrupted");
                    return Ok(());
                },

                result = tracing::Instrument::instrument(
                    channel.call(request),
                    tracing::error_span!("delivery", delivery = %delivery_id),
                ) => match result {
                    Ok(sent) => sent,

                    Err(error) => {
                        let message = sentence(error.to_string());
                        warn!(channel = channel_id, delivery = %delivery_id, error = %diagnostic(&message), "Channel delivery is uncertain.");
                        sessions
                            .lock()
                            .map_err(|_| state::POISONED)?
                            .uncertain(&delivery_id, message)?;
                        status_if_present(&sessions, &session_name, "idle")?;

                        if !recovery::plugin(plugins, channel_id, &channel, &mut channel_failures, &stop).await {
                            return Ok(());
                        }

                        // The channel may have been replaced, so the next event polls it afresh.
                        continue 'poll;
                    }
                },
            };

            call += 1;

            let settled = {
                let mut store = sessions.lock().map_err(|_| state::POISONED)?;

                channels::intake::settle(&mut store, &delivery_id, sent)?
            };

            let delivered = settled.is_none();

            match settled {
                None => {
                    debug!(channel = channel_id, delivery = %delivery_id, "Channel delivery acknowledged.")
                }

                Some(message) => {
                    warn!(channel = channel_id, delivery = %delivery_id, error = %diagnostic(&message), "Channel delivery is uncertain.");
                }
            }

            status_if_present(&sessions, &session_name, "idle")?;
            slash::settle(&mut *sessions.lock().map_err(|_| state::POISONED)?, &session_name)?;

            if restart && delivered {
                settings::restart();
            }
        }

        // A session still busy with a turn would be picked again at once, so its queue waits.
        if busy {
            tokio::select! {
                biased;
                _ = stop.notified() => return Ok(()),

                _ = tokio::time::sleep(Duration::from_millis(250)) => {}
            }
        }
    }
}

pub(crate) fn retry_delay(attempts: u32) -> std::time::Duration {
    let seconds = 1_u64 << attempts.min(5);
    std::time::Duration::from_secs(seconds.min(30))
}

pub(crate) fn cancellation(
    cancels: &Arc<Mutex<BTreeMap<String, Arc<Cancellation>>>>,
    session: &str,
) -> Arc<Cancellation> {
    let mut cancels = cancels.lock().expect("Cancellation lock is poisoned.");
    Arc::clone(cancels.entry(session.into()).or_insert_with(|| Arc::new(Cancellation::new())))
}

pub(crate) fn acknowledge(
    cancels: &Arc<Mutex<BTreeMap<String, Arc<Cancellation>>>>,
    session: &str,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    if let Some(cancel) =
        cancels.lock().map_err(|_| "Cancellation lock is poisoned.")?.remove(session)
    {
        cancel.acknowledge();
    }

    Ok(())
}

pub(crate) fn cancelled(
    sessions: &Arc<Mutex<state::Store>>,
    session: &str,
) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
    Ok(sessions
        .lock()
        .map_err(|_| state::POISONED)?
        .sessions
        .get(session)
        .is_some_and(|value| value.status == "cancelled"))
}
