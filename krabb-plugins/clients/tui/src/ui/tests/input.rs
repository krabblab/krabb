use super::*;

#[test]
fn coalesces_keys_that_arrive_together_into_a_paste() {
    let key = |code| Event::Key(KeyEvent::new(code, KeyModifiers::NONE));

    let release = Event::Key(KeyEvent::new_with_kind(
        KeyCode::Char('a'),
        KeyModifiers::NONE,
        crossterm::event::KeyEventKind::Release,
    ));

    let pasted = super::coalesce(vec![
        key(KeyCode::Char('C')),
        release.clone(),
        key(KeyCode::Char(':')),
        key(KeyCode::Enter),
        key(KeyCode::Char('x')),
    ]);

    assert_eq!(pasted, vec![Event::Paste("C:\nx".into())]);

    let typed = super::coalesce(vec![key(KeyCode::Char('a'))]);

    assert_eq!(typed, vec![key(KeyCode::Char('a'))]);

    let control = Event::Key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL));

    let mixed = super::coalesce(vec![
        key(KeyCode::Char('h')),
        key(KeyCode::Char('i')),
        control.clone(),
        key(KeyCode::Enter),
    ]);

    assert_eq!(mixed, vec![Event::Paste("hi".into()), control, key(KeyCode::Enter)]);

    let altgr = KeyModifiers::CONTROL | KeyModifiers::ALT;

    let path = super::coalesce(vec![
        key(KeyCode::Char('C')),
        key(KeyCode::Char(':')),
        Event::Key(KeyEvent::new(KeyCode::Char('\\'), altgr)),
        key(KeyCode::Char('a')),
    ]);

    assert_eq!(path, vec![Event::Paste("C:\\a".into())]);
}

#[tokio::test]
async fn attaches_pasted_files_and_sends_them_with_the_message() {
    let root = std::env::temp_dir().join(format!("krabb-tui-attach-{}", std::process::id()));
    let shot = root.join("shot.png");

    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(&shot, b"png").unwrap();

    let (mut command_tx, mut command_rx) = duplex(4096);
    let mut app = App { model_available: true, ..App::default() };

    handle_event(Event::Paste("hello\r\nworld".into()), &mut app, &mut command_tx, false)
        .await
        .unwrap();

    assert_eq!(app.input.iter().collect::<String>(), "hello\nworld");
    assert!(app.attachments.is_empty());

    app.input.clear();
    app.cursor = 0;

    let pasted = format!("'{}'", shot.display());

    handle_event(Event::Paste(pasted.clone()), &mut app, &mut command_tx, false).await.unwrap();

    assert_eq!(app.attachments.len(), 1);
    assert_eq!(app.input.iter().collect::<String>(), "[Image #1] ");
    assert_eq!(app.status, "Attached shot.png as [Image #1].");

    let backspace = Event::Key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));

    handle_event(backspace.clone(), &mut app, &mut command_tx, false).await.unwrap();
    handle_event(backspace, &mut app, &mut command_tx, false).await.unwrap();

    assert!(app.input.is_empty());
    assert!(app.attachments.is_empty());
    assert!(shot.exists());

    app.input = "look at".chars().collect();
    app.cursor = app.input.len();

    handle_event(Event::Paste(pasted.clone()), &mut app, &mut command_tx, false).await.unwrap();

    handle_event(Event::Paste(pasted), &mut app, &mut command_tx, false).await.unwrap();

    assert_eq!(app.input.iter().collect::<String>(), "look at [Image #2] [Image #3] ");

    // A label deleted by hand leaves its attachment out of the message.
    app.input = "look at [Image #3] ".chars().collect();
    app.cursor = app.input.len();

    handle_event(
        Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    drop(command_tx);

    let mut sent = String::new();

    command_rx.read_to_string(&mut sent).await.unwrap();

    let (text, attachments) = crate::attachments::decode(sent.trim()).unwrap();

    assert_eq!(text, "look at [Image #3] ");
    assert_eq!(attachments.len(), 1);
    assert_eq!(attachments[0].path, shot);
    assert_eq!(attachments[0].label, "[Image #3]");
    assert!(app.attachments.is_empty());
    assert!(app.transcript.contains("look at [Image #3]"));

    let (mut command_tx, _command_rx) = duplex(4096);
    let mut app = App { model_available: true, ..App::default() };

    app.input = format!("/attach {}", shot.display()).chars().collect();
    app.cursor = app.input.len();

    handle_event(
        Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    assert_eq!(app.attachments.len(), 1);
    assert!(app.transcript.contains("Attached shot.png as [Image #1]."));

    app.session_working = true;
    app.input = "describe [Image #1]".chars().collect();
    app.cursor = app.input.len();

    handle_event(
        Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    assert_eq!(app.attachments.len(), 1);
    assert_eq!(app.input.iter().collect::<String>(), "describe [Image #1]");
    assert!(app.status.starts_with("Krabb is busy, so send the attachments"));

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn backspace_removes_a_placeholder_inside_the_text_with_its_attachment() {
    let mut app = App { input: "see ".chars().collect(), cursor: 4, ..App::default() };

    let attachment = |name: &str| crate::attachments::Attachment {
        path: format!("/missing/{name}").into(),
        name: name.into(),
        temporary: false,
        label: String::new(),
    };

    app.attachments = vec![attachment("a.png").labelled(1), attachment("b.pdf").labelled(2)];
    app.input = "see [Image #1] and [File #2] now".chars().collect();
    app.cursor = "see [Image #1]".chars().count();

    assert!(app.remove_label());
    assert_eq!(app.input.iter().collect::<String>(), "see  and [File #2] now");
    assert_eq!(app.cursor, 4);
    assert_eq!(app.attachments.len(), 1);
    assert_eq!(app.attachments[0].label, "[File #2]");
    assert!(!app.remove_label());
}

#[tokio::test]
async fn attachments_number_through_the_conversation_and_follow_their_labels() {
    let root = std::env::temp_dir().join(format!("krabb-tui-labels-{}", std::process::id()));
    let shot = root.join("shot.png");

    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(&shot, b"png").unwrap();

    let (mut command_tx, _command_rx) = duplex(4096);
    let mut app = App { model_available: true, ..App::default() };

    app.transcript = "You\nWho is [Image #3]?\n\n".into();

    let enter = || Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

    let attach = |app: &mut App| {
        app.input = format!("/attach {}", shot.display()).chars().collect();
        app.cursor = app.input.len();
    };

    attach(&mut app);
    handle_event(enter(), &mut app, &mut command_tx, false).await.unwrap();
    attach(&mut app);
    handle_event(enter(), &mut app, &mut command_tx, false).await.unwrap();

    assert_eq!(app.input.iter().collect::<String>(), "[Image #4] [Image #5] ");
    assert_eq!(app.attachments.len(), 2);

    // An action runs as a command yet keeps the draft and what it attaches.
    super::run_action("/help", &mut app, &mut command_tx, false).await.unwrap();

    assert_eq!(app.attachments.len(), 2);

    // A label deleted by hand frees its attachment at the next attach.
    app.input = "[Image #5] ".chars().collect();
    app.cursor = app.input.len();

    app.attach(vec![crate::attachments::Attachment {
        path: shot.clone(),
        name: "again.png".into(),
        temporary: false,
        label: String::new(),
    }]);

    let labels = app.attachments.iter().map(|item| item.label.as_str()).collect::<Vec<_>>();

    assert_eq!(labels, ["[Image #5]", "[Image #6]"]);
    assert_eq!(crate::attachments::highest("[File #2] [Audio #7] [Image #x]"), 7);
    assert_eq!(crate::attachments::highest("[Image #18446744073709551615]"), 0);

    // A trimmed transcript no longer shows earlier labels, yet numbers keep counting.
    app.transcript.clear();
    app.input.clear();
    app.cursor = 0;

    app.attach(vec![crate::attachments::Attachment {
        path: shot.clone(),
        name: "later.png".into(),
        temporary: false,
        label: String::new(),
    }]);

    assert_eq!(app.attachments.last().unwrap().label, "[Image #7]");

    // Another session counts its own attachments from #1, and the first keeps its count.
    let first = app.session.clone();

    app.session = "other".into();
    app.input.clear();
    app.cursor = 0;

    app.attach(vec![crate::attachments::Attachment {
        path: shot.clone(),
        name: "elsewhere.png".into(),
        temporary: false,
        label: String::new(),
    }]);

    assert_eq!(app.attachments.last().unwrap().label, "[Image #1]");

    app.session = first;
    app.input.clear();
    app.cursor = 0;

    app.attach(vec![crate::attachments::Attachment {
        path: shot.clone(),
        name: "back.png".into(),
        temporary: false,
        label: String::new(),
    }]);

    assert_eq!(app.attachments.last().unwrap().label, "[Image #8]");

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_session_continues_its_saved_numbers_and_starts_over_when_cleared() {
    let root = std::env::temp_dir().join(format!("krabb-tui-numbers-{}", std::process::id()));
    let shot = root.join("shot.png");

    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(&shot, b"png").unwrap();

    let attach = |app: &mut App, name: &str| {
        app.input.clear();
        app.cursor = 0;

        app.attach(vec![crate::attachments::Attachment {
            path: shot.clone(),
            name: name.into(),
            temporary: false,
            label: String::new(),
        }]);

        app.attachments.last().unwrap().label.clone()
    };

    let mut app = App::default();

    app.restore_session(super::SessionView {
        id: "saved".into(),
        model: crate::DEFAULT_MODEL.into(),
        workspace: None,
        context_usage: None,
        messages: vec![krabb_core::types::Message {
            id: "earlier".into(),
            session: "saved".into(),
            role: krabb_core::types::Role::User,
            sender: Some("tui".into()),
            content: vec![krabb_core::types::Content::Text { text: "compare [Image #4]".into() }],
        }],
        working: false,
        queue: Vec::new(),
    });

    // The saved history set the count, so trimming the transcript does not reuse #4.
    app.transcript.clear();

    assert_eq!(attach(&mut app, "next.png"), "[Image #5]");

    // A rename keeps the count, so the trimmed numbers are still not reused.
    app.begin_interaction("/session rename renamed");

    app.apply_session(super::SessionView {
        id: "renamed".into(),
        model: crate::DEFAULT_MODEL.into(),
        workspace: None,
        context_usage: None,
        messages: Vec::new(),
        working: false,
        queue: Vec::new(),
    });

    app.transcript.clear();

    assert_eq!(app.session, "renamed");
    assert_eq!(attach(&mut app, "renamed.png"), "[Image #6]");

    app.pending_clear = true;
    app.observe_context_output("Conversation cleared.\n> ");

    assert_eq!(attach(&mut app, "fresh.png"), "[Image #1]");

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn history_shows_named_attachments_where_the_text_placed_them() {
    use krabb_core::types::Content;

    let image = |name: &str| Content::Image { uri: "file:///x.png".into(), alt: Some(name.into()) };

    let content = vec![
        Content::Text { text: "Who is [Image #1]?".into() },
        Content::Text { text: "[Image #1]".into() },
        image("clipboard-1.png"),
        Content::Text { text: "[Image #2]".into() },
        image("clipboard-2.png"),
    ];

    assert_eq!(
        super::message_body(&content),
        "Who is [Image #1]?\n[Image #2]\n[Image: clipboard-2.png]"
    );

    assert_eq!(super::message_body(&[image("old.png")]), "[Image: old.png]");
    assert!(!super::is_label("[Image #x]"));
    assert!(!super::is_label("[Photo #1]"));
}

#[tokio::test]
async fn edits_submits_scrolls_and_quits_from_terminal_events() {
    let (mut command_tx, mut command_rx) = duplex(1024);

    let mut app =
        App { input: "ac".chars().collect(), cursor: 1, model_available: true, ..App::default() };

    app.transcript_scroll.set_extent(100, 10);

    handle_event(
        Event::Key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE)),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    handle_event(
        Event::Key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE)),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    handle_event(
        Event::Key(KeyEvent::new(KeyCode::Delete, KeyModifiers::NONE)),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    handle_event(
        Event::Key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE)),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    handle_event(
        Event::Key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE)),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    handle_event(
        Event::Key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE)),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    handle_event(
        Event::Key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE)),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    handle_event(
        Event::Mouse(MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 0,
            row: 0,
            modifiers: KeyModifiers::NONE,
        }),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    assert_eq!(app.transcript_scroll.offset, 84);
    assert_eq!(app.input.iter().collect::<String>(), "a");

    handle_event(
        Event::Key(KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE)),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    assert_eq!(app.transcript_scroll.offset, 90);

    handle_event(
        Event::Mouse(MouseEvent {
            kind: MouseEventKind::ScrollUp,
            column: 0,
            row: 0,
            modifiers: KeyModifiers::NONE,
        }),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    assert_eq!(app.transcript_scroll.offset, 87);

    app.input = "/help".chars().collect();
    app.cursor = app.input.len();

    handle_event(
        Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    let mut submitted = [0; 16];
    let count = command_rx.read(&mut submitted).await.unwrap();

    assert_eq!(&submitted[..count], b"\"/help\"\n");
    assert!(app.transcript.contains("You | "));
    assert!(app.transcript.contains("/help"));
    assert_eq!(app.capture_interaction_output("Help response.\n> ").len(), 1);

    let backend = TestBackend::new(80, 24);
    let mut terminal = Terminal::new(backend).unwrap();

    terminal.draw(|frame| draw(frame, &mut app)).unwrap();

    let rendered =
        terminal.backend().buffer().content().iter().map(|cell| cell.symbol()).collect::<String>();

    assert!(rendered.contains("You"));
    assert!(rendered.contains("/help"));

    app.model_available = false;
    app.input = "/clear".chars().collect();
    app.cursor = app.input.len();

    handle_event(
        Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    assert!(app.pending_clear);
    assert!(app.pending_interactions.is_empty());
    assert!(app.capture_interaction_output("Conversation cleared.\n> ").is_empty());

    app.observe_context_output("Conversation cleared.\n> ");

    assert!(app.transcript.is_empty());

    app.model_available = true;

    app.input = "/again".chars().collect();
    app.cursor = app.input.len();

    handle_event(
        Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        &mut app,
        &mut command_tx,
        true,
    )
    .await
    .unwrap();

    assert_eq!(app.status, super::reconnect::DISCONNECTED);
    assert_eq!(app.input.iter().collect::<String>(), "/again");
    assert!(app.transcript.is_empty());

    app.input.clear();
    app.cursor = 0;

    assert!(
        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap()
    );
}

#[tokio::test]
async fn mouse_wheel_scrolls_the_message_box_when_pointer_is_over_it() {
    let (mut command_tx, _) = duplex(1024);

    let mut app = App {
        input: "one\ntwo\nthree\nfour\nfive\nsix".chars().collect(),
        input_area: Some(Rect::new(10, 10, 30, 5)),
        ..App::default()
    };

    app.input_scroll.set_extent(6, 3);

    handle_event(
        Event::Mouse(MouseEvent {
            kind: MouseEventKind::ScrollUp,
            column: 12,
            row: 12,
            modifiers: KeyModifiers::NONE,
        }),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    assert_eq!(app.input_scroll.offset, 2);
    assert_eq!(app.transcript_scroll.offset, 0);

    handle_event(
        Event::Mouse(MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 12,
            row: 12,
            modifiers: KeyModifiers::NONE,
        }),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    assert_eq!(app.input_scroll.offset, 3);
}

#[test]
fn scroll_state_pages_predictably_and_follows_only_from_the_end() {
    let mut scroll = ScrollState::default();

    scroll.set_extent(100, 10);

    assert_eq!(scroll.offset, 90);

    scroll.page_up();

    assert_eq!(scroll.offset, 81);
    assert!(!scroll.follow_end);

    scroll.set_extent(110, 10);

    assert_eq!(scroll.offset, 81);

    scroll.scroll_down(100);

    assert_eq!(scroll.offset, 100);
    assert!(scroll.follow_end);

    scroll.set_extent(120, 10);

    assert_eq!(scroll.offset, 110);
}

#[test]
fn input_scroll_keeps_the_moving_cursor_visible() {
    let mut scroll = ScrollState::default();

    scroll.set_extent(20, 5);
    scroll.ensure_visible(2);

    assert_eq!(scroll.offset, 2);
    assert!(!scroll.follow_end);

    scroll.ensure_visible(19);

    assert_eq!(scroll.offset, 15);
    assert!(scroll.follow_end);
}

#[test]
fn bounds_transcript_and_removes_protocol_prompts() {
    let mut app = App::default();

    app.push_output("> hello\n> world\n> ".into());

    assert_eq!(app.transcript, "hello\nworld\n");

    app.push_output("x".repeat(super::TRANSCRIPT_LIMIT + 1));

    assert_eq!(app.transcript.len(), super::TRANSCRIPT_LIMIT);
}

#[tokio::test]
async fn keeps_terminal_history_and_restores_the_draft() {
    let (mut command_tx, _) = duplex(1024);

    let mut app = App {
        input: "draft".chars().collect(),
        cursor: 5,
        history: vec!["first".into(), "second".into()],
        ..App::default()
    };

    for code in [KeyCode::Up, KeyCode::Up, KeyCode::Down, KeyCode::Down] {
        handle_event(
            Event::Key(KeyEvent::new(code, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();
    }

    assert_eq!(app.input.iter().collect::<String>(), "draft");
    assert_eq!(app.cursor, 5);
}

#[tokio::test]
async fn types_the_text_the_layout_produces_and_ignores_modified_letters() {
    let (mut command_tx, _command_rx) = duplex(1024);
    let mut app = App::default();

    for (code, modifiers) in [
        (KeyCode::Char('A'), KeyModifiers::SHIFT),
        (KeyCode::Char('@'), KeyModifiers::NONE),
        (KeyCode::Char('x'), KeyModifiers::ALT),
        (KeyCode::Enter, KeyModifiers::ALT),
        (KeyCode::Char('['), KeyModifiers::CONTROL | KeyModifiers::ALT),
        (KeyCode::Esc, KeyModifiers::ALT),
    ] {
        let quit = handle_event(
            Event::Key(KeyEvent::new(code, modifiers)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        assert!(!quit);
    }

    assert_eq!(app.input.iter().collect::<String>(), "A@\n[");

    app.input.clear();
    app.cursor = 0;

    let modified = handle_event(
        Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::SHIFT)),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    let released = handle_event(
        Event::Key(KeyEvent::new_with_kind(
            KeyCode::Esc,
            KeyModifiers::NONE,
            crossterm::event::KeyEventKind::Release,
        )),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    assert!(!modified && !released);

    let pressed = handle_event(
        Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    assert!(pressed);
}

#[tokio::test]
async fn accepts_multiline_input_and_persists_statusline() {
    let (mut command_tx, mut command_rx) = duplex(1024);

    let root = std::env::temp_dir().join(format!("krabb-tui-preferences-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(&root).unwrap();

    let mut app = App {
        input: "first".chars().collect(),
        cursor: 5,
        name: "Ada".into(),
        model: "model-1".into(),
        model_available: true,
        session: "work".into(),
        typewriter: true,
        statusline: StatuslineOptions::default(),
        preferences_path: root.join("data").join("plugins").join("tui").join("preferences.toml"),
        ..App::default()
    };

    handle_event(
        Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT)),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    app.input.extend("second".chars());
    app.cursor = app.input.len();

    handle_event(
        Event::Key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL)),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    app.input.extend("third".chars());
    app.cursor = app.input.len();

    handle_event(
        Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    let mut submitted = Vec::new();

    command_rx.read_buf(&mut submitted).await.unwrap();

    assert_eq!(
        serde_json::from_slice::<String>(&submitted[..submitted.len() - 1]).unwrap(),
        "first\nsecond\nthird"
    );

    app.input = "/statusline".chars().collect();
    app.cursor = app.input.len();

    handle_event(
        Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    assert!(app.statusline_picker);

    handle_event(
        Event::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    handle_event(
        Event::Key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE)),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    handle_event(
        Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    assert!(!app.statusline_picker);
    assert!(!app.statusline.model);

    save_preferences(&app.preferences_path, app.statusline, app.typewriter, false).unwrap();

    let saved = krabb_file::load(&app.preferences_path, 16 * 1024).unwrap().unwrap();

    let preferences: TuiPreferences = toml::from_str(&String::from_utf8(saved).unwrap()).unwrap();

    assert_eq!(preferences.statusline, app.statusline);

    assert_eq!(
        render_statusline(&app),
        "Ada | context: unavailable | session: work | workspace: unset"
    );

    assert_eq!(input_view(&"one\ntwo".chars().collect::<Vec<_>>(), 0, 80).rows.len(), 2);

    app.input = "/statusline reset".chars().collect();
    app.cursor = app.input.len();

    handle_event(
        Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    assert_eq!(app.statusline, StatuslineOptions::default());

    save_preferences(&app.preferences_path, app.statusline, app.typewriter, false).unwrap();

    let saved = krabb_file::load(&app.preferences_path, 16 * 1024).unwrap().unwrap();

    let preferences: TuiPreferences = toml::from_str(&String::from_utf8(saved).unwrap()).unwrap();

    assert_eq!(preferences.statusline, StatuslineOptions::default());
    assert!(preferences.typewriter);

    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn switching_sessions_delivers_saved_history_to_the_conversation_view() {
    let root = std::env::temp_dir().join(format!("krabb-tui-session-view-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);
    let home = root.to_string_lossy().into_owned();

    crate::offline::control(
        &home,
        "session.ensure",
        serde_json::json!({"id": "tui-work", "model": "model-work"}),
    )
    .await
    .unwrap();

    for index in 0..20 {
        let role = if index % 2 == 0 { "user" } else { "assistant" };

        let sender = if role == "user" { Some("tui") } else { None };

        let content = format!("saved history message {index}");

        crate::offline::control(
            &home,
            "session.append",
            serde_json::json!({
                "id": "tui-work",
                "message": {
                    "id": format!("message-{index}"),
                    "session": "tui-work",
                    "role": role,
                    "sender": sender,
                    "content": [{"kind": "text", "text": content}]
                }
            }),
        )
        .await
        .unwrap();
    }

    let (mut input_tx, input_rx) = duplex(4096);

    input_tx.write_all(b"/session switch missing\n/session switch work\n/quit\n").await.unwrap();

    drop(input_tx);

    let (output_tx, mut output_rx) = duplex(16 * 1024);
    let (session_tx, mut session_rx) = tokio::sync::mpsc::unbounded_channel();
    let (interrupt_tx, interrupt_rx) = tokio::sync::mpsc::unbounded_channel();

    drop(interrupt_tx);

    let engine = tokio::spawn(crate::run_with(
        input_rx,
        output_tx,
        crate::EngineConfig {
            home: home.clone(),
            plugin: "missing-model".into(),
            model: "model-main".into(),
            model_override: None,
            session: "tui-main".into(),
        },
        crate::local_aware,
        crate::EngineEvents { session: Some(session_tx), ..crate::EngineEvents::default() },
        interrupt_rx,
    ));

    let output = async {
        let mut output = String::new();
        output_rx.read_to_string(&mut output).await.unwrap();
        output
    };

    let (result, output) = tokio::join!(engine, output);

    result.unwrap().unwrap();

    let mut app = App {
        session: "tui-main".into(),
        model: "model-main".into(),
        model_available: true,
        statusline: StatuslineOptions {
            title: false,
            model: false,
            context: false,
            session: true,
            workspace: false,
            status: false,
        },
        ..App::default()
    };

    app.name = "Krabb".into();
    app.restore_session(session_rx.recv().await.unwrap());

    assert_eq!(app.session, "tui-work");
    assert_eq!(app.model, "model-work");
    assert!(app.transcript.contains("You\nsaved history message 0"));
    assert!(app.transcript.contains("saved history message 19"));

    assert!(super::wrap_transcript(&app.transcript, "Krabb", 60).iter().any(|row| {
        row.spans.iter().any(|span| span.content.contains("saved history message 19"))
    }));

    assert!(super::wrap_transcript(&app.transcript, "Krabb", 60).len() > 10);
    assert!(output.contains("Using session work."));
    assert!(output.contains("Session not found"));
    assert!(!app.transcript.contains("main"));
    assert_eq!(render_statusline(&app), "session: work");

    app.pending_model = Some("model-next".into());
    app.observe_context_output("Using mod");
    app.observe_context_output("el model-next.\n> ");

    assert_eq!(app.model, "model-next");

    app.pending_workspace = Some(None);
    app.observe_context_output("Workspace: not configured.\n> ");

    assert!(app.workspace.is_empty());

    app.transcript = "old conversation".into();
    app.pending_clear = true;
    app.observe_context_output("Conversation cleared.\n> ");

    assert!(app.transcript.is_empty());

    app.model_available = false;

    app.restore_session(super::SessionView {
        id: "plain".into(),
        model: crate::DEFAULT_MODEL.into(),
        workspace: None,
        context_usage: None,
        messages: Vec::new(),
        working: false,
        queue: Vec::new(),
    });

    assert_eq!(app.model, "unset");
    assert!(app.transcript.is_empty());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn marquee_scrolls_long_statusline_and_keeps_short_statusline_still() {
    assert_eq!(marquee_statusline("short", 10, 0), "short");
    assert_eq!(marquee_statusline("abcdefghij", 4, 0), "abcd");
    assert_eq!(marquee_statusline("abcdefghij", 4, 1), "bcde");
    assert_eq!(marquee_statusline("a界bc", 4, 0), "a界b");
}

fn view(input: &str, cursor: usize, width: u16) -> (Vec<String>, (u16, u16)) {
    let input = input.chars().collect::<Vec<_>>();
    let view = input_view(&input, cursor, width);

    (view.rows, view.cursor)
}

#[test]
fn input_view_wraps_by_character_behind_the_bar() {
    assert_eq!(view("", 0, 19), (vec!["▌ ".to_owned()], (2, 0)));
    assert_eq!(view("abcdef", 3, 5), (vec!["▌ abc".to_owned(), "▌ def".to_owned()], (2, 1)));

    assert_eq!(
        view("abcdef", 6, 5),
        (vec!["▌ abc".to_owned(), "▌ def".to_owned(), "▌ ".to_owned()], (2, 2))
    );

    assert_eq!(view("abcd", 4, 5), (vec!["▌ abc".to_owned(), "▌ d".to_owned()], (3, 1)));
}

#[test]
fn input_view_puts_every_explicit_line_behind_the_bar() {
    assert_eq!(view("ab\ncd", 5, 19), (vec!["▌ ab".to_owned(), "▌ cd".to_owned()], (4, 1)));
    assert_eq!(view("ab\ncd", 2, 19).1, (4, 0));
    assert_eq!(view("ab\n", 3, 19), (vec!["▌ ab".to_owned(), "▌ ".to_owned()], (2, 1)));

    assert_eq!(
        view("abc\nd", 3, 5),
        (vec!["▌ abc".to_owned(), "▌ ".to_owned(), "▌ d".to_owned()], (2, 1))
    );
}

#[test]
fn input_view_measures_wide_characters_by_columns() {
    assert_eq!(view("界", 1, 7), (vec!["▌ 界".to_owned()], (4, 0)));
    assert_eq!(view("a界b", 3, 5), (vec!["▌ a界".to_owned(), "▌ b".to_owned()], (3, 1)));
    assert_eq!(view("ab界", 2, 5), (vec!["▌ ab".to_owned(), "▌ 界".to_owned()], (2, 1)));
    assert_eq!(view("ab😀", 3, 5).1, (4, 1));
}

#[test]
fn marquee_moves_slowly_without_glow_or_cursor_on_its_row() {
    assert_eq!(STATUSLINE_SCROLL_INTERVAL, Duration::from_millis(300));

    let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();

    let mut app = App {
        name: "Krabb".into(),
        model: "provider/model-with-a-long-name".into(),
        session: "session-with-a-long-name".into(),
        workspace: "workspace-with-a-long-name".into(),
        statusline_started: Some(std::time::Instant::now()),
        ..App::default()
    };

    for offset in [0, 1, 2] {
        app.statusline_started =
            Some(std::time::Instant::now() - STATUSLINE_SCROLL_INTERVAL * offset);

        terminal.draw(|frame| draw(frame, &mut app)).unwrap();

        let statusline_area = app.input_area.unwrap();
        let statusline_y = terminal.backend().buffer().area().bottom() - 1;

        let statusline = (0..terminal.backend().buffer().area().width)
            .map(|x| terminal.backend().buffer()[(x, statusline_y)].symbol())
            .collect::<String>();

        let cursor = terminal.backend().cursor_position();

        assert!(terminal.backend().cursor_visible());
        assert_ne!(cursor.y, statusline_y);
        assert!(statusline_area.contains(cursor));
        assert!(!statusline.contains('█'));
    }

    assert_ne!(marquee_statusline("abcdefghij", 4, 0), marquee_statusline("abcdefghij", 4, 1));
}

#[test]
fn marquee_cursor_stays_inside_the_composer() {
    let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();

    let mut app = App {
        name: "Krabb".into(),
        model: "provider/model-with-a-long-name".into(),
        session: "session-with-a-long-name".into(),
        workspace: "workspace-with-a-long-name".into(),
        statusline_started: Some(std::time::Instant::now()),
        ..App::default()
    };

    terminal.draw(|frame| draw(frame, &mut app)).unwrap();

    let position = terminal.backend().cursor_position();
    let input_area = app.input_area.unwrap();

    assert!(terminal.backend().cursor_visible());
    assert!(input_area.contains(position));
    assert!(position.y < 11);
}

#[test]
fn bounds_history_and_handles_empty_navigation() {
    let mut app = App::default();

    app.history_up();
    app.history_down();

    for index in 0..=INPUT_HISTORY_LIMIT {
        app.remember_input(&format!("line-{index}"));
    }

    assert_eq!(app.history.len(), INPUT_HISTORY_LIMIT);
    assert_eq!(app.history.first().map(String::as_str), Some("line-1"));
}

#[test]
fn keeps_new_output_visible_and_supports_scrollback() {
    let transcript = (0..40).map(|line| format!("line {line}\n")).collect::<String>();
    let backend = TestBackend::new(80, 12);
    let mut terminal = Terminal::new(backend).unwrap();
    let mut app = App { transcript, ..App::default() };

    terminal.draw(|frame| draw(frame, &mut app)).unwrap();

    let rendered =
        terminal.backend().buffer().content().iter().map(|cell| cell.symbol()).collect::<String>();

    assert!(rendered.contains("line 39"));

    app.transcript_scroll.scroll_up(10);
    terminal.draw(|frame| draw(frame, &mut app)).unwrap();

    let rendered =
        terminal.backend().buffer().content().iter().map(|cell| cell.symbol()).collect::<String>();

    assert!(!rendered.contains("line 39"));
    assert!(rendered.contains("line 29"));
}

#[test]
fn history_survives_another_tab_clearing_it() {
    let mut app = App { history: vec!["only".into()], history_index: Some(2), ..App::default() };

    app.history_up();

    assert_eq!(app.input.iter().collect::<String>(), "only");
}
