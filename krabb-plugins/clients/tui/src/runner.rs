//! The engine loop behind the window and one-shot runs, and how one turn runs.

use super::*;

pub(super) async fn run_with<R, W, C, F>(
    input: R,
    mut output: W,
    config: EngineConfig,
    host: C,
    events: EngineEvents,
    mut interrupt_rx: mpsc::UnboundedReceiver<()>,
) -> krabb_core::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
    C: Fn(String, String, Value) -> F + Copy + Send + Sync + 'static,
    F: Future<Output = krabb_core::Result<Value>> + Send + 'static,
{
    let EngineConfig { home, plugin, mut model, model_override, mut session } = config;
    let EngineEvents {
        session: session_events,
        engine: engine_events,
        streaming_host,
        stop_after_generation,
        mut wake,
    } = events;
    let input = BufReader::new(input);
    let initial_session = ensure_session(&home, &session, &model, host).await?;
    let last_session_path = data::plugin_file(&home, "tui", "last-session.json");
    data::save_last_session(&last_session_path, &session)?;

    model = if let Some(model_override) = model_override {
        host(
            home.clone(),
            "session.model".into(),
            serde_json::json!({"id": session, "model": model_override}),
        )
        .await?;
        model_override
    } else {
        initial_session.model.clone()
    };

    let mut messages = initial_session.messages;
    let mut workspace = initial_session.workspace;

    if let Ok(Some(saved)) = recovery::recent(&home, &session, &messages, host).await
        && !matches!(saved["task"]["state"].as_str(), Some("completed" | "cancelled" | "failed"))
        && let Some(notice) = recovery::notice(&saved)
    {
        announce(engine_events.as_ref(), &mut output, EngineEvent::ControlNotice(notice), "\n")
            .await?;
    }

    // Startup only needs to know which plugins are installed, not each one's runtime state.
    let inventory = host(home.clone(), "plugin.list".into(), serde_json::json!({"states": false}))
        .await
        .unwrap_or(Value::Null);

    let model_plugin_available = inventory["items"].as_array().is_some_and(|items| {
        items.iter().any(|item| {
            // Installed in any state: the daemon reports why it is not ready on its own.
            item["id"] == plugin
                && item["health"] != "missing"
                && item["capabilities"].as_array().is_some_and(|capabilities| {
                    capabilities.iter().any(|capability| capability == "model")
                })
        })
    });

    let bot_name = std::env::var("KRABB_NAME").unwrap_or_else(|_| DEFAULT_NAME.into());

    if engine_events.is_some() {
        output.write_all(b"> ").await?;
    } else {
        output
            .write_all(format!("{bot_name} terminal.\nType /help for commands.\n> ").as_bytes())
            .await?;
    }

    output.flush().await?;

    if !model_plugin_available {
        let message = format!(
            "No intelligence plugin is installed at {plugin}.\nInstall one to send prompts, \
            while session commands remain available."
        );

        if let Some(events) = &engine_events {
            let provider = plugin.clone();

            let _ = events.send(EngineEvent::ProviderMissing { provider, notice: message });
        } else {
            output.write_all(format!("{message}\n> ").as_bytes()).await?;
        }

        output.flush().await?;

        if stop_after_generation {
            return Ok(());
        }
    }

    let mut sequence = 0_u64;
    let result = async {
        let mut lines = input.lines();

        let mut drain = !stop_after_generation;

        // A queued turn that fails would fail the same way for every message behind it, so the
        // queue waits until a turn succeeds or the person types again.
        let mut paused = !model_plugin_available;

        loop {
            if std::mem::take(&mut drain)
                && !paused
                && let Some((owner, user)) = queue::next(&home, &session, host).await
            {
                let mut reservation =
                    SessionReservation::new(home.clone(), session.clone(), owner, host);
                let submitted = queue::text(&user);

                messages = match read_session_reserved(&home, &session, host).await {
                    Ok(snapshot) => snapshot.messages,

                    Err(error) => {
                        let _ = reservation.release().await;
                        let message = format!("Queue paused: {}.", sentence(error.to_string()));

                        announce(
                            engine_events.as_ref(),
                            &mut output,
                            EngineEvent::SystemNotice(message),
                            "\n> ",
                        )
                        .await?;

                        paused = true;
                        continue;
                    }
                };

                if let Some(events) = &engine_events {
                    let _ = events.send(EngineEvent::QueueStarted {
                        id: user.id.clone(),
                        text: submitted.clone(),
                    });
                }

                match turn(
                    Turn {
                        home: &home,
                        session: &session,
                        plugin: &plugin,
                        output: &mut output,
                        lines: &mut lines,
                        interrupt_rx: &mut interrupt_rx,
                        engine_events: &engine_events,
                        streaming_host,
                        sequence: &mut sequence,
                    },
                    reservation,
                    user.id,
                    submitted,
                    false,
                    host,
                )
                .await?
                {
                    Ended::Quit => break,
                    Ended::Answered => drain = true,
                    Ended::Failed => paused = true,
                }

                continue;
            }

            let incoming = tokio::select! {
                biased;
                line = lines.next_line() => line?,

                () = woken(&mut wake) => {
                    drain = true;
                    continue;
                }
            };

            let Some(line) = incoming else {
                break;
            };

            paused = !model_plugin_available;

            let (line, attachments) = attachments::decode(&line)
                .unwrap_or_else(|| (decode_terminal_input(&line), Vec::new()));
            let _cleanup = attachments::Cleanup(&attachments);
            let line = line.trim();

            if line == "/quit" || line == "/exit" {
                break;
            }

            if let Some(text) =
                queue_command(&home, &session, line, engine_events.as_ref(), host).await
            {
                announce(
                    engine_events.as_ref(),
                    &mut output,
                    EngineEvent::ControlNotice(text),
                    "\n> ",
                )
                .await?;

                continue;
            }

            if let Some(result) = task_message(&home, &session, line, &mut sequence, host).await {
                let message = control_text(result);

                announce(
                    engine_events.as_ref(),
                    &mut output,
                    EngineEvent::ControlNotice(message),
                    "\n> ",
                )
                .await?;

                continue;
            }

            if line == "/help" {
                let daemon = host(home.clone(), "status".into(), serde_json::json!({})).await.is_ok();
                let help = command_help(&home, model_plugin_available, daemon);
                output.write_all(help.as_bytes()).await?;
                output.flush().await?;
                continue;
            }

            if line == "/schedule" || line.starts_with("/schedule ") {
                let command = line.strip_prefix("/schedule").unwrap_or_default().trim();
                let text = schedule_command(
                    home.clone(),
                    command,
                    session.clone(),
                    plugin.clone(),
                    model.clone(),
                    workspace.clone(),
                    host,
                )
                .await;

                output.write_all(text.as_bytes()).await?;
                output.flush().await?;
                continue;
            }

            if line == "/memory" || line.starts_with("/memory ") {
                let command = line.strip_prefix("/memory").unwrap_or_default().trim();
                let text = memory_command(home.clone(), session.clone(), command, host).await;

                output.write_all(text.as_bytes()).await?;
                output.flush().await?;
                continue;
            }

            if line == "/store" || line.starts_with("/store ") {
                let command = line.strip_prefix("/store").unwrap_or_default().trim();
                let text = store_command(home.clone(), session.clone(), command, host).await;

                output.write_all(text.as_bytes()).await?;
                output.flush().await?;
                continue;
            }

            if line == "/data" || line.starts_with("/data ") {
                let command = line.strip_prefix("/data").unwrap_or_default().trim();
                let text = data_command(home.clone(), session.clone(), command, host).await;

                output.write_all(text.as_bytes()).await?;
                output.flush().await?;
                continue;
            }

            if line == "/plugin" || line.starts_with("/plugin ") {
                let text = match parse_plugin_list_page(line) {
                    Ok(page) => {
                        let value = match host(
                            home.clone(),
                            "plugin.list".into(),
                            serde_json::json!({}),
                        )
                        .await
                        {
                            Ok(value) => value,
                            Err(_) => local_plugin_list(&home),
                        };

                        format!("{}\n> ", format_plugins(&value, page))
                    }

                    Err(()) => "Usage: /plugin [page].\n> ".into(),
                };

                output.write_all(text.as_bytes()).await?;
                output.flush().await?;
                continue;
            }

            if line == "/status" {
                let text = status_screen(&home, host).await;

                output.write_all(text.as_bytes()).await?;
                output.flush().await?;
                continue;
            }

            if line == "/setup" || line.starts_with("/setup ") {
                let command = line.strip_prefix("/setup").unwrap_or_default().trim();
                let missing = (!model_plugin_available).then_some(plugin.as_str());
                let text = settings::setup_command(home.clone(), command, missing, host).await;

                output.write_all(text.as_bytes()).await?;
                output.flush().await?;
                continue;
            }

            if line == "/settings" || line.starts_with("/settings ") {
                let command = line.strip_prefix("/settings").unwrap_or_default().trim();

                let (text, chosen) =
                    settings::settings_command(home.clone(), &session, &plugin, command, host)
                        .await;

                if let Some(chosen) = chosen {
                    model = chosen;
                }

                output.write_all(text.as_bytes()).await?;
                output.flush().await?;
                continue;
            }

            if line == "/approval" {
                let text = match host(home.clone(), "status".into(), serde_json::json!({})).await {
                    Ok(value) => format_approval(&value),
                    Err(error) => format!(
                        "Approval status unavailable: {}.\n> ",
                        sentence(error.to_string())
                    ),
                };

                output.write_all(text.as_bytes()).await?;
                output.flush().await?;
                continue;
            }

            if line == "/approvals" {
                let text = match host(home.clone(), "approval.list".into(), serde_json::json!({})).await {
                    Ok(value) => format_approvals(&value),
                    Err(error) => format!(
                        "Pending approvals unavailable: {}.\n> ",
                        sentence(error.to_string())
                    ),
                };

                output.write_all(text.as_bytes()).await?;
                output.flush().await?;
                continue;
            }

            if line == "/approve" || line == "/always" || line == "/deny" {
                output.write_all(b"Usage: /approve <id>, /always <id>, or /deny <id>.\n> ").await?;
                output.flush().await?;
                continue;
            }

            if let Some(id) = line.strip_prefix("/approve ") {
                let text = approval_action(&home, id, true, false, host).await;
                output.write_all(format!("{text}\n> ").as_bytes()).await?;
                output.flush().await?;
                continue;
            }

            // An approval may wait on this session while no turn of this window runs, such as
            // one a task asked for.
            if let Some(id) = line.strip_prefix("/always ") {
                let text = approval_action(&home, id, true, true, host).await;
                output.write_all(format!("{text}\n> ").as_bytes()).await?;
                output.flush().await?;
                continue;
            }

            if let Some(id) = line.strip_prefix("/deny ") {
                let text = approval_action(&home, id, false, false, host).await;
                output.write_all(format!("{text}\n> ").as_bytes()).await?;
                output.flush().await?;
                continue;
            }

            if line == "/session list" || line.starts_with("/session list ") {
                let text = match parse_session_list_page(line) {
                    Ok(page) => {
                        match host(home.clone(), "session.list".into(), serde_json::json!({})).await {
                            Ok(value) => {
                                format_sessions(&value, &session, model_plugin_available, page)
                            }

                            Err(error) => format!("{}.\n> ", sentence(error.to_string())),
                        }
                    }

                    Err(()) => "Usage: /session list [page].\n> ".into(),
                };

                output.write_all(text.as_bytes()).await?;
                output.flush().await?;
                continue;
            }

            // The full terminal shows results in a menu, so this answers where there is none.
            if line == "/search" || line.starts_with("/search ") {
                let query = line.strip_prefix("/search").unwrap_or_default().trim();

                let text = if query.is_empty() {
                    "Usage: /search <words>.".into()
                } else {
                    found(&home, query, host).await
                };

                output.write_all(format!("{text}\n> ").as_bytes()).await?;
                output.flush().await?;
                continue;
            }

            if line == "/session help" {
                output.write_all(session_help().as_bytes()).await?;
                output.flush().await?;
                continue;
            }

            if let Some(value) = line.strip_prefix("/session rename ") {
                let target = value.trim();

                if !valid_session(target) {
                    output.write_all(b"Session ID is invalid.\nUse lowercase letters, numbers, \
                                      and hyphens.\n> ").await?;
                } else if tui_session_name(&session) == Some(target) {
                    output.write_all(b"Session ID is unchanged.\n> ").await?;
                } else {
                    match host(
                        home.clone(),
                        "session.rename".into(),
                        serde_json::json!({"id": session, "target": tui_session_id(target)}),
                    )
                    .await
                    {
                        Ok(_) => {
                            let old_name = tui_session_name(&session).unwrap_or(&session);
                            output.write_all(format!("Renamed session {old_name} to {target}.\n> ").as_bytes()).await?;
                            session = tui_session_id(target);
                            data::save_last_session(&last_session_path, &session)?;
                            let view = read_session(&home, &session, host).await?;
                            model = view.model.clone();
                            messages = view.messages.clone();
                            workspace = view.workspace.clone();
                            send_session_view(&session_events, view);
                        }

                        Err(error) => {
                            output
                                .write_all(
                                    format!("{}.\n> ", sentence(error.to_string()))
                                        .as_bytes(),
                                )
                                .await?;
                        }
                    }
                }

                output.flush().await?;
                continue;
            }

            let session_action = [
                ("/session archive ", "archive"),
                ("/session unarchive ", "unarchive"),
                ("/session delete ", "delete"),
            ]
            .into_iter()
            .find_map(|(prefix, action)| line.strip_prefix(prefix).map(|value| (action, value)));

            if let Some((action, value)) = session_action {
                let allow_confirmation = action == "delete";
                let usage = match action {
                    "archive" => {
                        "Usage: /session archive <id>... or /session archive --all.\n> "
                    }

                    "unarchive" => {
                        "Usage: /session unarchive <id>... or /session unarchive --all.\n> "
                    }

                    _ => {
                        "Usage: /session delete <id>... or /session delete --all, with -y and \
                         --deep as options.\n> "
                    }
                };

                match parse_session_targets(value, allow_confirmation) {
                    Ok(targets) if action == "delete" && !targets.confirmed => {
                        output.write_all(b"Deleting sessions permanently removes their \
                                          history.\nRe-run with -y to confirm.\n> ").await?;
                    }

                    Ok(targets) => {
                        let result = apply_session_action(
                            &home,
                            action,
                            targets,
                            &session,
                            host,
                        )
                        .await;
                        output.write_all(format!("{result}\n> ").as_bytes()).await?;
                    }

                    Err(()) => output.write_all(usage.as_bytes()).await?,
                }

                output.flush().await?;
                continue;
            }

            if line == "/deliveries" {
                let text = match host(home.clone(), "delivery.list".into(), serde_json::json!({})).await {
                    Ok(value) => format_deliveries(&value),
                    Err(error) => format!(
                        "Delivery list unavailable: {}.\n> ",
                        sentence(error.to_string())
                    ),
                };

                output.write_all(text.as_bytes()).await?;
                output.flush().await?;
                continue;
            }

            if let Some(id) = line.strip_prefix("/retry ") {
                let text = delivery_action(&home, "delivery.retry", id, host).await;
                output.write_all(format!("{text}\n> ").as_bytes()).await?;
                output.flush().await?;
                continue;
            }

            if let Some(id) = line.strip_prefix("/drop ") {
                let text = delivery_action(&home, "delivery.drop", id, host).await;
                output.write_all(format!("{text}\n> ").as_bytes()).await?;
                output.flush().await?;
                continue;
            }

            if line == "/workspace" {
                let active = workspace_root(&home, workspace.as_deref());
                output
                    .write_all(format!("Current workspace: {}\n> ", active.display()).as_bytes())
                    .await?;

                output.flush().await?;
                continue;
            }

            if let Some(value) = line.strip_prefix("/workspace ") {
                let value = value.trim();

                if value.is_empty() {
                    output.write_all(b"Workspace path cannot be empty.\n> ").await?;
                } else {
                    let selected = match resolve_workspace(value) {
                        Ok(selected) => selected,

                        Err(error) => {
                            output
                                .write_all(format!("Workspace was not changed: {error}.\n> ").as_bytes())
                                .await?;
                            output.flush().await?;
                            continue;
                        }
                    };

                    match host(
                        home.clone(),
                        "session.workspace".into(),
                        serde_json::json!({"id": session, "workspace": selected}),
                    )
                    .await
                    {
                        Ok(result) => {
                            workspace = result["workspace"].as_str().map(str::to_owned);
                            let active = workspace_root(&home, workspace.as_deref());
                            let message = if value == "reset" {
                                format!(
                                    "Workspace reset to the configured default: {}\n> ",
                                    active.display()
                                )
                            } else {
                                format!("Workspace changed to: {}\n> ", active.display())
                            };

                            output.write_all(message.as_bytes()).await?;
                        }

                        Err(error) => {
                            output
                                .write_all(
                                    format!("Workspace was not changed: {}.\n> ", sentence(error.to_string()))
                                        .as_bytes(),
                                )
                                .await?;
                        }
                    }
                }

                output.flush().await?;
                continue;
            }

            if line == "/clear" {
                host(home.clone(), "session.clear".into(), serde_json::json!({"id": session}))
                    .await?;
                messages.clear();
                output.write_all(b"Conversation cleared.\n> ").await?;
                output.flush().await?;
                continue;
            }

            if line == "/compact" {
                if let Some(events) = &engine_events {
                    let _ = events.send(EngineEvent::CompactionStarted);
                }

                let result = if !model_plugin_available {
                    Err(krabb_core::Error::Denied(
                        "The selected model plugin is unavailable.".into(),
                    ))
                } else {
                    compact_command(&home, &session, &plugin, host).await
                };

                match result {
                    Ok((Some((removed, retained)), _, view)) => {
                        messages = view.messages.clone();
                        send_session_view(&session_events, view);
                        output
                            .write_all(
                                format!(
                                    "Compacted {removed} older messages into a summary and kept \
                                    {retained} recent messages.\n> "
                                )
                                .as_bytes(),
                            )
                            .await?;
                    }

                    Ok((None, Some(reason), _)) if reason == "already_compacted" => {
                        output.write_all(b"This conversation was just compacted, so another \
                                          compaction is skipped.\n> ").await?;
                    }

                    Ok((None, _, _)) => {
                        output.write_all(b"There are not enough earlier turns to compact.\n> ").await?;
                    }

                    Err(error) => {
                        output
                            .write_all(format!("Compaction failed: {}.\n> ", sentence(error.to_string())).as_bytes())
                            .await?;
                    }
                }

                output.flush().await?;

                if let Some(events) = &engine_events {
                    let _ = events.send(EngineEvent::CompactionFinished);
                }

                continue;
            }

            if line == "/model help" {
                output.write_all(model_help().as_bytes()).await?;
                output.flush().await?;
                continue;
            }

            if line == "/model" || line == "/model show" {
                output.write_all(format!("Current model: {model}.\n> ").as_bytes()).await?;
                output.flush().await?;
                continue;
            }

            if line == "/model list" || line.starts_with("/model list ") {
                let text = if !model_plugin_available {
                    "The selected model plugin is unavailable.".into()
                } else {
                    sequence = sequence.saturating_add(1);

                    match host(
                        home.clone(),
                        "model.list".into(),
                        serde_json::json!({"plugin": plugin}),
                    )
                    .await {
                        Ok(value) => {
                            let text = value["text"]
                                .as_str()
                                .unwrap_or("The model plugin returned no model list.");

                            let part = line.strip_prefix("/model list").unwrap_or_default();

                            krabb_text::models::narrowed(text, part, usize::MAX)
                        }

                        Err(error) => format!("Model list failed: {}", sentence(error.to_string())),
                    }
                };

                output.write_all(format!("{text}\n> ").as_bytes()).await?;
                output.flush().await?;
                continue;
            }

            if line == "/model set" {
                output.write_all(b"Usage: /model set <id>\nUse /model list to see the \
                                  models.\n> ").await?;
                output.flush().await?;
                continue;
            }

            if let Some(value) = line
                .strip_prefix("/model set ")
                .or_else(|| line.strip_prefix("/model "))
            {
                let value = value.trim();

                if !valid_model(value) {
                    output.write_all(b"Model ID is invalid.\nUse letters, numbers, and . _ : / \
                                      -\n> ").await?;
                } else {
                    host(
                        home.clone(),
                        "session.model".into(),
                        serde_json::json!({"id": session, "model": value}),
                    )
                    .await?;
                    model = value.to_owned();
                    output.write_all(format!("Using model {model}.\n> ").as_bytes()).await?;
                }

                output.flush().await?;
                continue;
            }

            if line == "/session switch" || line == "/session create" {
                output.write_all(b"Use /session help to see session commands.\n> ").await?;
                output.flush().await?;
                continue;
            }

            if let Some(value) = line
                .strip_prefix("/session switch ")
                .or_else(|| {
                    line.strip_prefix("/session ")
                        .filter(|value| value.split_whitespace().count() == 1)
                })
            {
                let value = value.trim();

                if !valid_session(value) {
                    output.write_all(b"Session ID is invalid.\n> ").await?;
                } else {
                    let target = tui_session_id(value);

                    match read_session(&home, &target, host).await {
                        Ok(view) => {
                            session = target;
                            data::save_last_session(&last_session_path, &session)?;
                            model = view.model.clone();
                            messages = view.messages.clone();
                            workspace = view.workspace.clone();
                            output
                                .write_all(format!("Using session {}.\n> ", tui_session_name(&session).unwrap_or(&session)).as_bytes())
                                .await?;
                            send_session_view(&session_events, view);
                        }

                        Err(error) => {
                            output
                                .write_all(
                                    format!("{}.\n> ", sentence(error.to_string()))
                                        .as_bytes(),
                                )
                                .await?;
                        }
                    }
                }

                output.flush().await?;
                continue;
            }

            if line == "/session" || line == "/session switch" {
                output.write_all(b"Use /session help to see session commands.\n> ").await?;
                output.flush().await?;
                continue;
            }

            if let Some(value) = line
                .strip_prefix("/session create ")
                .or_else(|| line.strip_prefix("/new "))
            {
                let value = value.trim();

                if !valid_session(value) {
                    output.write_all(b"Session ID is invalid.\n> ").await?;
                } else {
                    match host(
                        home.clone(),
                        "session.new".into(),
                        serde_json::json!({"id": tui_session_id(value), "model": model}),
                    )
                    .await
                    {
                        Ok(_) => {
                            let session_id = tui_session_id(value);
                            let view = read_session(&home, &session_id, host).await?;
                            session = session_id;
                            data::save_last_session(&last_session_path, &session)?;
                            model = view.model.clone();
                            messages = view.messages.clone();
                            workspace = view.workspace.clone();

                            output
                                .write_all(format!("Created session {}.\n> ", tui_session_name(&session).unwrap_or(&session)).as_bytes())
                                .await?;

                            send_session_view(&session_events, view);
                        }

                        Err(error) => {
                            output
                                .write_all(
                                    format!("{}.\n> ", sentence(error.to_string()))
                                        .as_bytes(),
                                )
                                .await?;
                        }
                    }
                }

                output.flush().await?;
                continue;
            }

            if line == "/new" {
                output.write_all(b"Use /session help to see session commands.\n> ").await?;
                output.flush().await?;
                continue;
            }

            let reply = reply_command(line);

            if line.starts_with('/') && reply.is_none() {
                if !shared(line) {
                    output.write_all(format!("{}\n> ", unknown_command(line)).as_bytes()).await?;
                    output.flush().await?;
                    continue;
                }

                let name = line.split_whitespace().next().unwrap_or(line);

                if let Some(events) = &engine_events {
                    let _ = events.send(EngineEvent::CommandStarted(name.into()));
                }

                let text = shared_command(&home, &session, line, host).await;

                if let Some(events) = &engine_events {
                    let _ = events.send(EngineEvent::CommandFinished);
                }

                output.write_all(format!("{text}\n> ").as_bytes()).await?;
                output.flush().await?;
                continue;
            }

            if line.is_empty() && attachments.is_empty() {
                output.write_all(b"> ").await?;
                output.flush().await?;
                continue;
            }

            let submitted = line;

            let (line, reply_to) = match reply {
                Some(Some((target, text))) => (text, Some(target)),

                Some(None) => {
                    output.write_all(b"Usage: /reply <last|message-id> <message>\n> ").await?;
                    output.flush().await?;
                    continue;
                }

                None => (line, None),
            };

            let terminal_command = if reply_to.is_none() { line.strip_prefix('!') } else { None };

            if terminal_command.is_some_and(|command| command.trim().is_empty()) {
                output.write_all(b"Usage: !<shell command>\n> ").await?;
                output.flush().await?;
                continue;
            }

            let reservation = host(
                home.clone(),
                "session.reserve".into(),
                serde_json::json!({"id": session}),
            )
            .await;

            let owner = match reservation {
                Ok(value) => value["owner"].as_str().map(str::to_owned),

                Err(error) => {
                    if reply_to.is_none() && !line.starts_with('/') && !line.starts_with('!')
                        && attachments.is_empty()
                        && error.to_string().contains(krabb_core::types::SESSION_BUSY) {
                        let event = queue_input(
                            &home,
                            &session,
                            &plugin,
                            line,
                            &mut sequence,
                            engine_events.as_ref(),
                            stop_after_generation,
                            host,
                        )
                        .await;

                        announce(engine_events.as_ref(), &mut output, event, "\n> ").await?;

                        drain = true;
                        continue;
                    }

                    let message = if error.to_string().contains(krabb_core::types::SESSION_BUSY)
                        && !attachments.is_empty()
                    {
                        "Krabb is already working in this session, so the attachments were not \
                        sent.\nAttach them again when the current turn finishes."
                            .to_owned()
                    } else if error.to_string().contains(krabb_core::types::SESSION_BUSY) {
                        "Krabb is already working in this session.\nWait for the current turn to \
                        finish."
                            .to_owned()
                    } else {
                        sentence(error.to_string())
                    };

                    if let Some(events) = &engine_events {
                        let _ = events.send(EngineEvent::SystemNotice(message));
                        output.write_all(b"> ").await?;
                    } else {
                        output.write_all(format!("{message}\n> ").as_bytes()).await?;
                    }

                    output.flush().await?;
                    continue;
                }
            };

            let Some(owner) = owner else {
                return Err(krabb_core::Error::Denied(
                    "Session reservation returned no owner token.".into(),
                ));
            };

            let mut reservation =
                SessionReservation::new(home.clone(), session.clone(), owner, host);

            let current_session = match read_session_reserved(&home, &session, host).await {
                Ok(view) => view,

                Err(error) => {
                    let _ = reservation.release().await;
                    return Err(error);
                }
            };

            messages = current_session.messages;

            let reply = if let Some(target) = reply_to {
                let Some(reply) = krabb_core::reply::Reply::select(&messages, target) else {
                    reservation.release().await?;
                    output.write_all(b"That message is unavailable in this session.\nChoose \
                                      another message or use /reply last.\n> ").await?;
                    output.flush().await?;
                    continue;
                };

                Some(reply)
            } else { None };

            let mut content = Vec::new();

            if !line.is_empty() {
                content.push(Content::Text { text: line.into() });
            }

            let mut failed = None;

            for attachment in &attachments {
                match upload(&home, &session, attachment, host).await {
                    Ok(items) => {
                        // The label ties the text's `[Image #1]` to the content that follows it,
                        // for every provider, including those that ignore image descriptions.
                        if !attachment.label.is_empty() {
                            content.push(Content::Text { text: attachment.label.clone() });
                        }

                        content.extend(items);
                    }

                    Err(error) => {
                        failed = Some(error);
                        break;
                    }
                }
            }

            if let Some(error) = failed {
                let _ = reservation.release().await;
                let message = format!("Turn was not saved: {error}");

                if let Some(events) = &engine_events {
                    let _ = events.send(EngineEvent::SystemNotice(message));
                    output.write_all(b"> ").await?;
                } else {
                    output.write_all(format!("{message}\n> ").as_bytes()).await?;
                }

                output.flush().await?;
                continue;
            }

            sequence = sequence.saturating_add(1);
            let mut user = Message {
                id: message_id("user", sequence),
                session: session.clone(),
                role: Role::User,
                sender: Some(client::TUI.into()),
                content,
            };

            let appended = host(
                home.clone(),
                "session.append_reserved".into(),
                serde_json::json!({"id": session, "owner": reservation.owner, "message": user, "reply_to": reply_to}),
            )
            .await;

            let appended = match appended {
                Ok(appended) => appended,

                Err(error) => {
                    let _ = reservation.release().await;

                    let message = format!("Turn was not saved: {}.", sentence(error.to_string()));

                    if let Some(events) = &engine_events {
                        let _ = events.send(EngineEvent::SystemNotice(message));
                        output.write_all(b"> ").await?;
                    } else {
                        output.write_all(format!("{message}\n> ").as_bytes()).await?;
                    }

                    output.flush().await?;

                    if stop_after_generation {
                        break;
                    }

                    continue;
                }
            };

            match serde_json::from_value::<Message>(appended["message"].clone()) {
                Ok(saved) if saved.id == user.id => user = saved,

                _ => {
                    if let Some(reply) = reply {
                        user.content = reply.quote(std::mem::take(&mut user.content));
                    }
                }
            }

            let request_identity = user.id.clone();
            messages.push(user);

            let ended = turn(
                Turn {
                    home: &home,
                    session: &session,
                    plugin: &plugin,
                    output: &mut output,
                    lines: &mut lines,
                    interrupt_rx: &mut interrupt_rx,
                    engine_events: &engine_events,
                    streaming_host,
                    sequence: &mut sequence,
                },
                reservation,
                request_identity,
                submitted.to_owned(),
                terminal_command.is_some(),
                host,
            )
            .await?;

            if ended == Ended::Quit || stop_after_generation {
                break;
            }

            paused |= ended == Ended::Failed;
            drain = true;
            continue;
        }

        Ok::<(), krabb_core::Error>(())
    }
    .await;

    result?;
    Ok(())
}

/// Borrows what a running turn reads and writes, from the engine loop.
pub(super) struct Turn<'a, R, W> {
    home: &'a String,
    session: &'a String,
    plugin: &'a String,
    output: &'a mut W,
    lines: &'a mut tokio::io::Lines<BufReader<R>>,
    interrupt_rx: &'a mut mpsc::UnboundedReceiver<()>,
    engine_events: &'a Option<mpsc::UnboundedSender<EngineEvent>>,
    streaming_host: Option<StreamingHost>,
    sequence: &'a mut u64,
}

/// How a turn ended, which decides whether the queue moves on: an interrupted turn counts as
/// answered, so Esc moves to the next message as a chat does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Ended {
    Quit,
    Answered,
    Failed,
}

/// Runs the saved turn of REQUEST under RESERVATION, handling input typed while it runs.
pub(super) async fn turn<R, W, C, F>(
    link: Turn<'_, R, W>,
    mut reservation: SessionReservation,
    request_identity: String,
    submitted: String,
    terminal: bool,
    host: C,
) -> krabb_core::Result<Ended>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
    C: Fn(String, String, Value) -> F + Copy + Send + Sync + 'static,
    F: Future<Output = krabb_core::Result<Value>> + Send + 'static,
{
    let Turn {
        home,
        session,
        plugin,
        output,
        lines,
        interrupt_rx,
        engine_events,
        streaming_host,
        sequence,
    } = link;

    while interrupt_rx.try_recv().is_ok() {}

    if let Some(events) = &engine_events {
        let _ = events.send(EngineEvent::UserSaved(submitted));
        let _ = events.send(EngineEvent::GenerationStarted);
    }

    let (method, params) = if terminal {
        ("session.command", serde_json::json!({"id": session, "owner": reservation.owner}))
    } else {
        (
            "session.answer",
            serde_json::json!({"id": session, "plugin": plugin,
            "client": client::TUI, "request":request_identity}),
        )
    };

    let streaming_turn = streaming_host.is_some() && engine_events.is_some();
    let response: Pin<Box<dyn Future<Output = krabb_core::Result<Value>> + Send>> =
        match (streaming_host, engine_events.as_ref()) {
            (Some(streaming_host), Some(events)) => {
                streaming_host(home.clone(), method.into(), params, events.clone())
            }

            _ => Box::pin(host(home.clone(), method.into(), params)),
        };

    tokio::pin!(response);
    let (response, interrupted) = loop {
        tokio::select! {
            biased;
            response = &mut response => break (response, false),

            incoming = lines.next_line() => {
                // Closed input means no one is left to see the next turn, so leave this one
                // running as /quit does and start nothing more.
                let Some(command) = incoming? else { return Ok(Ended::Quit) };

                let command = decode_terminal_input(&command);
                let command = command.trim();

                if command == "/quit" || command == "/exit" {
                    // A typed command stops with its connection; only a model turn keeps running.
                    if !terminal {
                        output.write_all(DETACHED.as_bytes()).await?;
                        output.flush().await?;
                    }

                    return Ok(Ended::Quit);
                }

                if let Some(text) =
                    queue_command(home, session, command, engine_events.as_ref(), host).await
                {
                    announce(
                        engine_events.as_ref(),
                        output,
                        EngineEvent::ControlNotice(text),
                        "\n",
                    )
                    .await?;

                    continue;
                }

                if let Some(result) =
                    task_message(home, session, command, sequence, host).await
                {
                    let message = control_text(result);

                    announce(
                        engine_events.as_ref(),
                        output,
                        EngineEvent::ControlNotice(message),
                        "\n",
                    )
                    .await?;

                    continue;
                }

                if command == "/approvals" || command.starts_with("/approve") || command.starts_with("/always") || command.starts_with("/deny") {
                    let message = resolve_turn_approval(
                        home,
                        session,
                        &reservation.owner,
                        command,
                        sequence,
                        engine_events.as_ref(),
                        host,
                    )
                    .await;

                    let reported = engine_events
                        .as_ref()
                        .is_some_and(|events| {
                            events
                                .send(EngineEvent::SystemNotice(
                                    message.trim_end().to_owned(),
                                ))
                                .is_ok()
                        });

                    if !reported {
                        output.write_all(message.as_bytes()).await?;
                        output.flush().await?;
                    }

                    continue;
                }

                if !command.starts_with('/')
                    && !command.starts_with('!')
                    && !command.is_empty()
                {
                    let event = queue_input(
                        home,
                        session,
                        plugin,
                        command,
                        sequence,
                        engine_events.as_ref(),
                        false,
                        host,
                    )
                    .await;

                    announce(engine_events.as_ref(), output, event, "\n").await?;

                    continue;
                }

                output.write_all(b"A turn is still running.\nUse /queue, /approvals, \
                                  /approve <id>, /deny <id>, or Esc to cancel.\n").await?;
                output.flush().await?;
            }

            _ = interrupt_rx.recv(), if !interrupt_rx.is_closed() => {
                let _ = host(
                    home.clone(),
                    "session.cancel".into(),
                    serde_json::json!({"id": session, "turn":true}),
                ).await;
                break (Err(krabb_core::Error::Denied("Generation interrupted".into())), true);
            }
        }
    };

    let response = if response.is_err() && !interrupted && !terminal {
        match recovery::lookup(home, session, &request_identity, host).await {
            Ok(Some(saved)) if recovery::useful(&saved) => Ok(saved),
            _ => response,
        }
    } else {
        response
    };

    let _ = reservation.release().await;

    let request_succeeded = response.is_ok();

    match response {
        Ok(value) => {
            if let Some(notice) = recovery::notice(&value) {
                announce(engine_events.as_ref(), output, EngineEvent::ControlNotice(notice), "\n")
                    .await?;
            }

            if let Some(reason) = recovery::unanswered(&value)
                && let Some(events) = &engine_events
            {
                let _ = events.send(EngineEvent::Unanswered(reason));
            }

            let reply = value["text"].as_str().unwrap_or_default();

            let restored = value["recovered"] == true || value["replayed"] == true;

            if !reply.is_empty() && (!streaming_turn || restored) {
                if let Some(events) = &engine_events {
                    let _ = events.send(EngineEvent::AssistantText(reply.to_owned()));
                } else {
                    output.write_all(reply.as_bytes()).await?;
                    output.write_all(b"\n").await?;
                }
            }
        }

        Err(error) => {
            if interrupted {
                // The full-screen view reports the interruption itself as a System line.
                if engine_events.is_none() {
                    output.write_all(b"Generation interrupted.\n").await?;
                }
            } else if let Some(events) = &engine_events {
                let message = format!("Request failed: {}.", sentence(error.to_string()));

                let _ = events.send(EngineEvent::RequestFailed(message));
            } else {
                output
                    .write_all(
                        format!("Request failed: {}.\n", sentence(error.to_string())).as_bytes(),
                    )
                    .await?;
            }
        }
    }

    if request_succeeded
        && streaming_turn
        && let Some(events) = &engine_events
    {
        let _ = events.send(EngineEvent::AssistantFinished);
    }

    if let Some(events) = &engine_events {
        let _ = events.send(EngineEvent::GenerationFinished { interrupted });
    }

    output.write_all(b"> ").await?;
    output.flush().await?;

    Ok(if request_succeeded || interrupted { Ended::Answered } else { Ended::Failed })
}
