//! Terminal events: keys, pastes, and the mouse, and the actions they ask for.

use super::*;

pub(super) async fn handle_event<W>(
    event: Event,
    app: &mut App,
    command_tx: &mut W,
    engine_finished: bool,
) -> krabb_core::Result<bool>
where
    W: AsyncWrite + Unpin,
{
    match event {
        Event::Key(key) if key.kind == KeyEventKind::Press => {
            app.input_cursor_needs_visibility = true;

            // A found message stays in view until the person does something else.
            app.target = None;
            app.missed.clear();

            if key.code == KeyCode::Esc && app.clear_selection() {
                return Ok(false);
            }

            if let Some(range) = app.pointer.selection.and_then(Selection::characters) {
                app.pointer.selection = None;

                let end = range.end.min(app.input.len());
                let range = range.start.min(end)..end;

                let replaces = match key.code {
                    KeyCode::Backspace | KeyCode::Delete => true,

                    KeyCode::Char(_) => text_key(key.modifiers),

                    _ => false,
                };

                if replaces {
                    app.input.drain(range.clone());
                    app.cursor = range.start;
                    app.history_index = None;

                    if matches!(key.code, KeyCode::Backspace | KeyCode::Delete) {
                        return Ok(false);
                    }
                }
            }

            // The menu takes every key but Ctrl+C, so none edits the draft or changes the tab
            // behind it.
            let leaving =
                key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL);

            if app.menu.is_some() && !leaving {
                if key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) {
                    return Ok(false);
                }

                let blocked = app.menu_blocked(engine_finished);

                return match app.menu_key(key.code, blocked) {
                    Some(command) => {
                        // The command runs as a pressed key, which would drop a found message.
                        let target = app.target.take();
                        let quit = run_action(&command, app, command_tx, engine_finished).await;

                        app.target = target;

                        quit
                    }

                    None => Ok(false),
                };
            }

            if app.statusline_picker {
                match key.code {
                    KeyCode::Up => {
                        app.statusline_selection = app.statusline_selection.saturating_sub(1);
                    }

                    KeyCode::Down => {
                        app.statusline_selection = app
                            .statusline_selection
                            .saturating_add(1)
                            .min(STATUSLINE_ITEMS.len().saturating_sub(1));
                    }

                    KeyCode::Char(' ') => {
                        let item = STATUSLINE_ITEMS[app.statusline_selection].1;

                        if !statusline_item_enabled(app.statusline_draft, item)
                            || STATUSLINE_ITEMS
                                .iter()
                                .filter(|(_, name)| {
                                    statusline_item_enabled(app.statusline_draft, name)
                                })
                                .count()
                                > 1
                        {
                            toggle_statusline_item(&mut app.statusline_draft, item);
                        }
                    }

                    KeyCode::Enter => {
                        app.statusline = app.statusline_draft;
                        app.statusline_changed = true;
                        app.statusline_picker = false;
                        app.push_bot("Statusline updated.\n".into());
                        app.complete_local_interaction("Statusline updated.".into());
                    }

                    KeyCode::Esc => {
                        app.statusline_picker = false;
                        app.statusline_draft = app.statusline;
                        app.push_bot("Statusline unchanged.\n".into());
                        app.complete_local_interaction("Statusline unchanged.".into());
                    }

                    _ => {}
                }

                return Ok(false);
            }

            if let Some(approvals) = app.approval_prompts() {
                match key.code {
                    KeyCode::Left => {
                        app.approval_selection = 0;
                        return Ok(false);
                    }

                    KeyCode::Right => {
                        app.approval_selection = 1;
                        return Ok(false);
                    }

                    KeyCode::Up | KeyCode::Down => return Ok(false),

                    KeyCode::Enter if app.input.is_empty() => {
                        if let Some(id) = approvals.first() {
                            let command =
                                if app.approval_selection == 0 { "approve" } else { "deny" };

                            app.input = format!("/{command} {id}").chars().collect();
                            app.cursor = app.input.len();
                        }
                    }

                    KeyCode::Esc => return Ok(false),

                    _ => {}
                }
            }

            if let Some(suggestions) =
                command_suggestions(&app.input.iter().collect::<String>(), &app.command_options)
            {
                match key.code {
                    KeyCode::Up => {
                        app.command_selection = app.command_selection.saturating_sub(1);
                        return Ok(false);
                    }

                    KeyCode::Down => {
                        app.command_selection = app
                            .command_selection
                            .saturating_add(1)
                            .min(suggestions.len().saturating_sub(1));

                        return Ok(false);
                    }

                    KeyCode::Enter => {
                        let input = app.input.iter().collect::<String>();

                        let typed = suggestions
                            .get(app.command_selection)
                            .map(|(command, _)| typeable(command))
                            .filter(|typed| *typed != input);

                        if let Some(typed) = typed {
                            app.input = typed.chars().collect();
                            app.cursor = app.input.len();
                            app.input_scroll.follow_latest();
                            return Ok(false);
                        }
                    }

                    _ => {}
                }
            }

            if let Some(request) = tab_key(key) {
                app.tab_request = Some(request);
                return Ok(false);
            }

            match key.code {
                KeyCode::Char('c') if key.modifiers.contains(event::KeyModifiers::CONTROL) => {
                    return Ok(true);
                }

                KeyCode::Char('v')
                    if key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    match crate::attachments::clipboard() {
                        Ok(attachment) => app.attach(vec![attachment]),
                        Err(message) => app.status = message,
                    }
                }

                KeyCode::Char('o') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    app.input.insert(app.cursor, '\n');
                    app.cursor += 1;
                    app.input_scroll.follow_latest();
                    app.history_index = None;
                }

                KeyCode::Char(character) if text_key(key.modifiers) => {
                    app.input.insert(app.cursor, character);
                    app.cursor += 1;
                    app.input_scroll.follow_latest();
                    app.history_index = None;
                }

                KeyCode::Enter
                    if key.modifiers.intersects(KeyModifiers::SHIFT | KeyModifiers::ALT) =>
                {
                    app.input.insert(app.cursor, '\n');
                    app.cursor += 1;
                    app.input_scroll.follow_latest();
                    app.history_index = None;
                }

                KeyCode::Backspace if app.cursor > 0 && app.remove_label() => {}

                KeyCode::Backspace if app.cursor > 0 => {
                    app.cursor -= 1;
                    app.input.remove(app.cursor);
                    app.input_scroll.follow_latest();
                }

                KeyCode::Delete if app.cursor < app.input.len() => {
                    app.input.remove(app.cursor);
                    app.input_scroll.follow_latest();
                }

                KeyCode::Left if app.cursor > 0 => {
                    app.cursor -= 1;
                    app.input_scroll.follow_latest();
                }

                KeyCode::Right if app.cursor < app.input.len() => {
                    app.cursor += 1;
                    app.input_scroll.follow_latest();
                }

                KeyCode::Home => {
                    app.cursor = 0;
                    app.input_scroll.follow_latest();
                }

                KeyCode::End => {
                    app.cursor = app.input.len();
                    app.input_scroll.follow_latest();
                }

                KeyCode::Up if !app.input.contains(&'\n') => app.history_up(),
                KeyCode::Down if !app.input.contains(&'\n') => app.history_down(),

                KeyCode::PageUp => {
                    app.transcript_scroll.page_up();
                }

                KeyCode::PageDown => {
                    app.transcript_scroll.page_down();
                }

                KeyCode::Enter => {
                    let line = app.input.iter().collect::<String>();

                    let command = line.trim();

                    // Tabs belong to this window, not to the session, so they work while it is
                    // busy or reconnecting.
                    if let Some(request) = tabs::parse(command) {
                        match request {
                            Ok(request) => app.tab_request = Some(request),
                            Err(usage) => app.status = usage,
                        }

                        app.input.clear();
                        app.cursor = 0;
                        return Ok(false);
                    }

                    if engine_finished && !matches!(command, "/quit" | "/exit") {
                        app.status = app.reconnect.status().into();
                        return Ok(false);
                    }

                    if let Some(query) = command.strip_prefix("/search ").map(str::trim) {
                        let query = query.to_owned();

                        app.input.clear();
                        app.cursor = 0;
                        app.open_search(&query);
                        return Ok(false);
                    }

                    if command == "/settings" {
                        app.input.clear();
                        app.cursor = 0;
                        app.open_settings();
                        return Ok(false);
                    }

                    let busy = app.generation_active
                        || app.session_working
                        || !app.pending_interactions.is_empty()
                        || !app.queue.is_empty();
                    let ordinary = !command.starts_with('/') && !command.starts_with('!');
                    let is_task_command = krabb_core::task::command(command);
                    let is_queue_command = command == "/queue"
                        || command == "/unqueue"
                        || command.starts_with("/unqueue ");
                    let is_live_control = (ordinary && !app.compaction_active)
                        || is_task_command
                        || matches!(
                            command,
                            "/approvals" | "/approve" | "/always" | "/deny" | "/quit" | "/exit"
                        )
                        || command.starts_with("/approve ")
                        || command.starts_with("/always ")
                        || command.starts_with("/deny ")
                        || is_queue_command
                        || command == "/animation"
                        || command == "/attach"
                        || command.starts_with("/attach ")
                        || command.starts_with("/animation ")
                        || command == "/statusline"
                        || command.starts_with("/statusline ");

                    if (app.generation_active
                        || app.compaction_active
                        || app.session_working
                        || !app.pending_interactions.is_empty())
                        && !is_live_control
                    {
                        app.status = if app.generation_active {
                            "A response is still running, so use /approvals, /approve, /deny, or \
                            Esc."
                                .into()
                        } else if app.compaction_active {
                            "Krabb is compacting this conversation, so wait for it to finish."
                                .into()
                        } else {
                            "Krabb is working in this session, so wait for the turn to finish."
                                .into()
                        };

                        if !app.generation_active && !app.compaction_active {
                            app.push_system(&app.status.clone());
                        }

                        return Ok(false);
                    }

                    if ordinary && !busy && !app.unsaved.is_empty() {
                        app.status = UNSAVED_FIRST.into();
                        return Ok(false);
                    }

                    let attached =
                        app.attachments.iter().any(|item| line.contains(item.label.as_str()));

                    if ordinary && busy && attached {
                        app.status = "Krabb is busy, so send the attachments after this turn \
                            finishes."
                            .into();
                        return Ok(false);
                    }

                    app.input.clear();
                    app.cursor = 0;
                    app.input_scroll.follow_latest();
                    app.history_index = None;

                    let attaching = command == "/attach" || command.starts_with("/attach ");

                    // A command, or a message queued while busy, took the draft's place, so the
                    // attachments it no longer names go with it.
                    if (!ordinary || busy) && !attaching {
                        app.attachments = app.referenced(&line);
                    }

                    let sending = ordinary && !busy && attached;

                    if line.trim().is_empty() && !sending {
                        return Ok(false);
                    }

                    let shown = line.clone();

                    let is_approval =
                        matches!(command, "/approvals" | "/approve" | "/always" | "/deny")
                            || command.starts_with("/approve ")
                            || command.starts_with("/always ")
                            || command.starts_with("/deny ");

                    if !(is_task_command
                        || is_queue_command
                        || busy && ordinary
                        || app.generation_active && is_approval
                        || matches!(line.as_str(), "/clear" | "/quit" | "/exit"))
                    {
                        app.begin_interaction(&line);
                    }

                    app.transcript_scroll.follow_latest();

                    if !(busy && ordinary) {
                        app.push_user(&shown);
                    }

                    app.remember_input(&line);

                    if line == "/history" || line.starts_with("/history ") {
                        let output = app.history_command(command);
                        app.push_bot(format!("{output}\n"));
                        app.complete_local_interaction(output);
                        return Ok(false);
                    }

                    if let Some(model) = line
                        .strip_prefix("/model set ")
                        .or_else(|| {
                            line.strip_prefix("/model ").filter(|value| {
                                !matches!(value.trim(), "help" | "list" | "show" | "set")
                            })
                        })
                        .map(str::trim)
                        && crate::valid_model(model)
                    {
                        app.pending_model = Some(model.to_owned());
                    }

                    if let Some(model) = line.strip_prefix("/settings model ").map(str::trim) {
                        app.pending_model = Some(model.to_owned());
                    }

                    if let Some(workspace) = line.strip_prefix("/workspace ").map(str::trim)
                        && !workspace.is_empty()
                    {
                        app.pending_workspace = crate::resolve_workspace(workspace).ok();
                    }

                    if line == "/clear" {
                        app.pending_clear = true;
                    }

                    if let Some(workspace) = line.strip_prefix("/workspace ").map(str::trim)
                        && !workspace.is_empty()
                        && let Ok(workspace) = crate::resolve_workspace(workspace)
                    {
                        app.workspace = workspace.unwrap_or_else(|| app.default_workspace.clone());
                    }

                    if line == "/statusline" {
                        app.statusline_draft = app.statusline;
                        app.statusline_selection = 0;
                        app.statusline_picker = true;
                        app.push_bot("Choose which details appear in the statusline.\n".into());
                        return Ok(false);
                    }

                    if let Some(value) = line.strip_prefix("/statusline ") {
                        let value = value.trim();

                        if value == "reset" {
                            app.statusline = StatuslineOptions::default();
                            app.statusline_changed = true;
                            app.push_bot("Statusline restored to its default.\n".into());

                            app.complete_local_interaction(
                                "Statusline restored to its default.".into(),
                            );
                        } else {
                            let error =
                                "Use /statusline to choose visible details, or /statusline reset.";
                            app.push_bot(format!("{error}\n"));
                            app.complete_local_interaction(error.into());
                        }

                        return Ok(false);
                    }

                    if let Some(path) = command
                        .strip_prefix("/attach")
                        .filter(|rest| rest.is_empty() || rest.starts_with(' '))
                    {
                        let base = std::env::var_os("KRABB_TUI_LAUNCH_DIR")
                            .map(PathBuf::from)
                            .or_else(|| std::env::current_dir().ok())
                            .unwrap_or_default();

                        // The command took the draft's place, so earlier labels come back first.
                        let labels = app.attachments.iter().map(|item| item.label.clone());

                        for label in labels.collect::<Vec<_>>() {
                            app.insert_label(&label);
                        }

                        let message = match crate::attachments::named(path, &base) {
                            Ok(attachment) => {
                                app.attach(vec![attachment]);
                                app.status.clone()
                            }

                            Err(error) => error,
                        };

                        app.push_bot(format!("{message}\n"));
                        app.complete_local_interaction(message);
                        return Ok(false);
                    }

                    if line == "/animation" {
                        let state = if app.typewriter { "on" } else { "off" };

                        app.push_bot(format!(
                            "Typewriter animation is {state}.\nUse /animation \
                                             on or /animation off.\n"
                        ));
                        app.complete_local_interaction(format!("Typewriter animation is {state}."));
                        return Ok(false);
                    }

                    if let Some(value) = line.strip_prefix("/animation ") {
                        match value.trim() {
                            "on" => app.typewriter = true,

                            "off" => {
                                app.typewriter = false;
                                app.reveal_all();
                            }

                            _ => {
                                let message = "Usage: /animation [on|off].";
                                app.push_bot(format!("{message}\n"));
                                app.complete_local_interaction(message.into());
                                return Ok(false);
                            }
                        }

                        app.statusline_changed = true;
                        let state = if app.typewriter { "enabled" } else { "disabled" };

                        let message = format!("Typewriter animation {state}.");
                        app.push_bot(format!("{message}\n"));
                        app.complete_local_interaction(message);
                        return Ok(false);
                    }

                    if matches!(line.as_str(), "/setup hide" | "/setup show") {
                        app.checklist_hidden = line == "/setup hide";
                        app.statusline_changed = true;

                        let message = if app.checklist_hidden {
                            "The setup list stays hidden.\nSee it any time with /setup."
                        } else {
                            "The setup list shows in empty conversations until all is done."
                        };

                        app.push_bot(format!("{message}\n"));
                        app.complete_local_interaction(message.into());
                        return Ok(false);
                    }

                    if line == "/quit" || line == "/exit" {
                        app.exiting = true;
                        return Ok(true);
                    }

                    if command == "/compact" {
                        app.begin_compaction();
                    }

                    let attachments =
                        if ordinary && !busy { app.referenced(&line) } else { Vec::new() };

                    let encoded = crate::attachments::encode(&line, &attachments);

                    if send_command(command_tx, &encoded).await.is_err() {
                        app.engine_unreachable = true;
                        app.status = "Reconnecting to Krabb".into();
                        return Ok(false);
                    }

                    if let Some(id) = command
                        .strip_prefix("/approve ")
                        .or(command.strip_prefix("/always "))
                        .or(command.strip_prefix("/deny "))
                    {
                        app.dismissed_approvals.insert(id.trim().to_owned());
                    }

                    if !app.generation_active {
                        app.reply_pending = true;
                        app.reply_system = line.starts_with('/') || line.starts_with('!');
                    }
                }

                KeyCode::Esc if app.input.is_empty() && key.modifiers.is_empty() => {
                    if app.escape_busy(engine_finished) {
                        app.status = "Krabb is busy, so press Ctrl+C to leave now.".into();
                        return Ok(false);
                    }

                    app.exiting = true;
                    return Ok(true);
                }

                _ => {}
            }
        }

        Event::Mouse(mouse) => {
            if !matches!(mouse.kind, MouseEventKind::Moved) {
                app.target = None;
                app.missed.clear();
            }

            app.mouse_position = Some((mouse.column, mouse.row));

            if let Some(command) = app.point(mouse, Instant::now()) {
                return run_action(&command, app, command_tx, engine_finished).await;
            }

            match mouse.kind {
                MouseEventKind::Moved | MouseEventKind::Drag(_) => {}

                MouseEventKind::ScrollUp => {
                    if app
                        .input_area
                        .is_some_and(|area| area.contains((mouse.column, mouse.row).into()))
                    {
                        app.input_scroll.scroll_up(1);
                    } else {
                        app.transcript_scroll.scroll_up(3);
                    }
                }

                MouseEventKind::ScrollDown => {
                    if app
                        .input_area
                        .is_some_and(|area| area.contains((mouse.column, mouse.row).into()))
                    {
                        app.input_scroll.scroll_down(1);
                    } else {
                        app.transcript_scroll.scroll_down(3);
                    }
                }

                _ => {}
            }
        }

        Event::Paste(text) => {
            app.input_cursor_needs_visibility = true;
            app.pointer.selection = None;

            if let Some(attachments) = crate::attachments::pasted(&text) {
                app.attach(attachments);
            } else if app.menu.is_some() {
                app.status = "Close the menu before pasting.".into();
            } else if app.statusline_picker {
                app.status = "Close the status line picker before pasting.".into();
            } else {
                let text = text.replace("\r\n", "\n").replace('\r', "\n");

                for character in text.chars() {
                    app.input.insert(app.cursor, character);
                    app.cursor += 1;
                }

                app.input_scroll.follow_latest();
                app.history_index = None;
            }
        }

        _ => {}
    }

    Ok(false)
}

/// The tab a key asks for: Ctrl+T opens one, Ctrl+W closes it, Ctrl+PageUp and Ctrl+PageDown
/// move between them, and Alt+0 to Alt+9 jump to one.
fn tab_key(key: event::KeyEvent) -> Option<tabs::Request> {
    let control = key.modifiers.contains(KeyModifiers::CONTROL);

    match key.code {
        KeyCode::Char('t') if control => Some(tabs::Request::New(None)),
        KeyCode::Char('w') if control => Some(tabs::Request::Close(None)),
        KeyCode::PageUp if control => Some(tabs::Request::Previous),
        KeyCode::PageDown if control => Some(tabs::Request::Next),

        KeyCode::Char(digit) if key.modifiers.contains(KeyModifiers::ALT) => {
            digit.to_digit(10).map(|number| tabs::Request::Go(number as usize))
        }

        _ => None,
    }
}

/// Runs a clicked COMMAND exactly as if it were typed and sent, keeping the draft around it.
pub(super) async fn run_action<W>(
    command: &str,
    app: &mut App,
    command_tx: &mut W,
    engine_finished: bool,
) -> krabb_core::Result<bool>
where
    W: AsyncWrite + Unpin,
{
    if app.statusline_picker || app.menu.is_some() {
        return Ok(false);
    }

    let input = std::mem::replace(&mut app.input, command.chars().collect());
    let cursor = std::mem::replace(&mut app.cursor, app.input.len());

    // The action runs as a command but leaves the draft, and its attachments, as they were.
    let attachments = std::mem::take(&mut app.attachments);
    let enter = Event::Key(event::KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let quit = Box::pin(handle_event(enter, app, command_tx, engine_finished)).await;

    app.input = input;
    app.cursor = cursor.min(app.input.len());
    app.attachments = attachments;

    quit
}

/// Reads the rest of a burst of waiting events, allowing short gaps between pasted chunks.
pub(super) fn burst(events: &mut Vec<Event>) {
    let mut wait = Duration::ZERO;

    while events.len() < PASTE_EVENTS && event::poll(wait).unwrap_or(false) {
        let Ok(event) = event::read() else { break };

        events.push(event);
        wait = PASTE_GAP;
    }
}

/// Joins runs of text keys that arrived together into one paste; typed keys arrive one by one.
pub(super) fn coalesce(events: Vec<Event>) -> Vec<Event> {
    let mut output = Vec::with_capacity(events.len());
    let mut run: Vec<Event> = Vec::new();
    let mut text = String::new();

    let flush = |run: &mut Vec<Event>, text: &mut String, output: &mut Vec<Event>| {
        if text.chars().count() >= 2 {
            output.push(Event::Paste(std::mem::take(text)));
            run.clear();
        } else {
            output.append(run);
            text.clear();
        }
    };

    for event in events {
        let character = match &event {
            Event::Key(key) if key.kind != KeyEventKind::Press => {
                run.push(event);
                continue;
            }

            Event::Key(key) if text_key(key.modifiers) => match key.code {
                KeyCode::Char(character) => Some(character),
                KeyCode::Enter => Some('\n'),
                KeyCode::Tab => Some('\t'),
                _ => None,
            },

            _ => None,
        };

        match character {
            Some(character) => {
                text.push(character);
                run.push(event);
            }

            None => {
                flush(&mut run, &mut text, &mut output);
                output.push(event);
            }
        }
    }

    flush(&mut run, &mut text, &mut output);
    output
}

/// Plain or shifted keys, or AltGr, which Windows reports as Control and Alt held together.
fn text_key(modifiers: KeyModifiers) -> bool {
    let rest = modifiers.difference(KeyModifiers::SHIFT);

    rest.is_empty() || rest == KeyModifiers::CONTROL | KeyModifiers::ALT
}

/// Deletes a clipboard image Krabb saved once it is no longer attached.
pub(super) fn forget(attachment: &crate::attachments::Attachment) {
    if attachment.temporary {
        let _ = std::fs::remove_file(&attachment.path);
    }
}
