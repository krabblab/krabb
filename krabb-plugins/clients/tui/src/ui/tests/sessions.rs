use super::*;

#[test]
fn migrates_legacy_statusline_placeholders_to_fixed_options() {
    let options = super::statusline_from_legacy("{name} / {session}");

    assert!(options.title);
    assert!(options.session);
    assert!(!options.model);
    assert!(!options.context);
    assert!(!options.workspace);
    assert!(!options.status);

    assert_eq!(super::statusline_from_legacy("old custom text"), StatuslineOptions::default());
}

#[test]
fn statusline_shows_workspace_label_and_only_its_basename() {
    let app = App {
        name: "Krabb".into(),
        model: "unset".into(),
        session: "default".into(),
        workspace: "/home/airscript/repos/personal/krabb".into(),
        context_usage: Some(krabb_core::types::ContextUsage { used: 12345, limit: 128000 }),
        statusline: StatuslineOptions::default(),
        ..App::default()
    };

    assert_eq!(
        render_statusline(&app),
        "Krabb | model: unset | context: 12,345/128,000 (9.6%) | session: default | workspace: krabb"
    );
}

#[test]
fn statusline_reports_unavailable_context_for_providers_without_usage() {
    let app = App {
        statusline: StatuslineOptions {
            title: false,
            model: false,
            context: true,
            session: false,
            workspace: false,
            status: false,
        },
        ..App::default()
    };

    assert_eq!(render_statusline(&app), "context: unavailable");
}

#[test]
fn restores_session_context_with_the_correct_model_label() {
    let mut app = App {
        name: "Ada".into(),
        session: "old".into(),
        model: "old-model".into(),
        statusline: StatuslineOptions {
            title: true,
            model: true,
            context: false,
            session: true,
            workspace: false,
            status: false,
        },

        model_available: false,
        ..App::default()
    };

    app.transcript_scroll.set_extent(30, 10);
    app.transcript_scroll.scroll_up(12);

    app.restore_session(super::SessionView {
        id: "fresh".into(),
        model: crate::DEFAULT_MODEL.into(),
        workspace: Some("/work".into()),
        context_usage: None,
        messages: Vec::new(),
        working: false,
        queue: Vec::new(),
    });

    assert_eq!(app.session, "fresh");
    assert_eq!(app.model, "unset");
    assert_eq!(app.workspace, "/work");
    assert!(app.transcript_scroll.follow_end);
    assert_eq!(render_statusline(&app), "Ada | model: unset | session: fresh");

    app.model_available = true;

    app.restore_session(super::SessionView {
        id: "configured".into(),
        model: "provider/model".into(),
        workspace: None,
        context_usage: None,
        messages: Vec::new(),
        working: false,
        queue: Vec::new(),
    });

    assert_eq!(app.model, "provider/model");
    assert!(app.workspace.is_empty());
    assert_eq!(render_statusline(&app), "Ada | model: provider/model | session: configured");
}

#[test]
fn refreshes_a_shared_session_snapshot_without_requiring_a_manual_reload() {
    let mut app = App {
        name: "Krabb".into(),
        session: "shared".into(),
        model: "model".into(),
        default_workspace: "/work".into(),
        ..App::default()
    };

    app.refresh_session(super::SessionView {
        id: "shared".into(),
        model: "model".into(),
        workspace: Some("/work".into()),
        context_usage: None,
        messages: vec![krabb_core::types::Message {
            id: "new-user-message".into(),
            session: "shared".into(),
            role: krabb_core::types::Role::User,
            sender: Some("tui".into()),
            content: vec![krabb_core::types::Content::Text {
                text: "message from the other TUI".into(),
            }],
        }],
        working: true,
        queue: Vec::new(),
    });

    assert!(app.transcript.contains("message from the other TUI"));
    assert!(app.session_working);
}

#[test]
fn compaction_snapshot_waits_for_the_local_system_reply_to_be_saved() {
    let mut app = App {
        name: "Krabb".into(),
        session: "work".into(),
        model: "model".into(),
        ..App::default()
    };

    app.begin_interaction("/compact");
    app.push_user("/compact");
    app.reply_pending = true;
    app.reply_system = true;

    app.refresh_session(super::SessionView {
        id: "work".into(),
        model: "model".into(),
        workspace: None,
        context_usage: None,
        messages: vec![krabb_core::types::Message {
            id: "compact-summary".into(),
            session: "work".into(),
            role: krabb_core::types::Role::Assistant,
            sender: Some("compaction".into()),
            content: vec![krabb_core::types::Content::Text {
                text: "Earlier conversation summary: Keep the project goals.".into(),
            }],
        }],
        working: false,
        queue: Vec::new(),
    });

    assert!(app.transcript.contains("/compact"));
    assert!(!app.transcript.contains("Earlier conversation summary"));

    let reply = "Compacted 11 older messages into a summary; kept 5 recent messages.";
    let completed = app.push_assistant_output(format!("{reply}\n> "));

    assert_eq!(completed.len(), 1);

    app.refresh_session(super::SessionView {
        id: "work".into(),
        model: "model".into(),
        workspace: None,
        context_usage: None,
        messages: vec![
            krabb_core::types::Message {
                id: "tui-interaction-user-1709164800000-1".into(),
                session: "work".into(),
                role: krabb_core::types::Role::User,
                sender: Some("tui".into()),
                content: vec![krabb_core::types::Content::Text { text: "/compact".into() }],
            },
            krabb_core::types::Message {
                id: "tui-system-interaction-assistant-1709164860000-1".into(),
                session: "work".into(),
                role: krabb_core::types::Role::Assistant,
                sender: None,
                content: vec![krabb_core::types::Content::Text { text: reply.into() }],
            },
        ],
        working: false,
        queue: Vec::new(),
    });

    assert_eq!(app.transcript.matches(reply).count(), 1);
    assert!(app.transcript.contains("System | "));
}

#[test]
fn shared_session_refresh_does_not_replace_an_animating_local_reply() {
    let mut app = App {
        name: "Krabb".into(),
        session: "shared".into(),
        model: "model".into(),
        typewriter: true,
        reply_pending: true,
        reply_system: true,
        ..App::default()
    };

    let reply = "Commands:\n  /status  Show runtime status.\n";

    app.begin_interaction("/help");
    app.push_user("/help");

    let completed = app.push_assistant_output(format!("{reply}> "));

    assert_eq!(completed.len(), 1);
    assert!(app.transcript.contains("System | "));

    for _ in 0..4 {
        app.reveal_next();

        let transcript = app.transcript.clone();
        let queued = app.reveal_queue.len();

        app.refresh_session(super::SessionView {
            id: "shared".into(),
            model: "model".into(),
            workspace: None,
            context_usage: None,
            messages: Vec::new(),
            working: false,
            queue: Vec::new(),
        });

        assert_eq!(app.transcript, transcript);
        assert_eq!(app.reveal_queue.len(), queued);
    }

    app.reveal_all();

    assert!(app.transcript.contains("Commands:"));
    assert!(app.transcript.contains("Show runtime status."));
}

#[test]
fn separates_live_replies_once_after_session_restore_and_on_empty_session() {
    let mut app = App { name: "Krabb".into(), ..App::default() };

    app.push_bot("Created session temp.\n".into());

    assert!(app.transcript.starts_with("Krabb | "));
    assert!(app.transcript.ends_with("\nCreated session temp.\n"));

    app.restore_session(super::SessionView {
        id: "work".into(),
        model: "model".into(),
        workspace: None,
        context_usage: None,
        messages: vec![krabb_core::types::Message {
            id: "old-reply".into(),
            session: "work".into(),
            role: krabb_core::types::Role::Assistant,
            sender: None,
            content: vec![krabb_core::types::Content::Text { text: "Previous reply".into() }],
        }],
        working: false,
        queue: Vec::new(),
    });

    app.push_bot("Using session work.\n".into());

    assert!(app.transcript.contains("Krabb\nPrevious reply"));
    assert!(app.transcript.ends_with("Using session work.\n"));

    assert!(
        super::wrap_transcript(&app.transcript, "Krabb", 80)
            .iter()
            .any(|row| row.spans.iter().any(|span| span.content == "▌ "))
    );
}

#[test]
fn renders_an_unboxed_conversation_and_horizontal_prompt() {
    let backend = TestBackend::new(80, 24);
    let mut terminal = Terminal::new(backend).unwrap();

    let mut app = App {
        transcript: "Welcome\nAnswer".into(),
        input: "next".chars().collect(),
        cursor: 4,
        status: "Local session".into(),
        session: "main".into(),
        ..App::default()
    };

    app.name = "Krabb".into();

    terminal.draw(|frame| draw(frame, &mut app)).unwrap();

    let rendered =
        terminal.backend().buffer().content().iter().map(|cell| cell.symbol()).collect::<String>();

    assert!(!rendered.contains("Conversation"));
    assert!(!rendered.contains("Agent"));
    assert!(rendered.contains("Welcome"));
    assert!(rendered.contains("Message"));
    assert!(rendered.contains("▌ next"));
    assert!(rendered.contains("Esc Quit ─"));

    let buffer = terminal.backend().buffer();
    let input_area = app.input_area.unwrap();
    let gap_row = input_area.y - super::COMPOSER_GAP_ROWS;

    assert_eq!(buffer[(input_area.x + 2, input_area.y)].symbol(), "M");
    assert!((0..buffer.area.width).all(|x| buffer[(x, gap_row)].symbol() == " "));

    assert!(
        (input_area.x..input_area.x + input_area.width)
            .any(|x| buffer[(x, input_area.y)].symbol() == "─")
    );

    assert_eq!(buffer[(input_area.x, input_area.y + input_area.height - 1)].symbol(), "─");

    assert!((input_area.y..input_area.y + input_area.height).all(|y| {
        buffer[(input_area.x, y)].symbol() != "│"
            && buffer[(input_area.x + input_area.width - 1, y)].symbol() != "│"
    }));

    assert!(rendered.contains(" | Krabb | /help for commands"));

    assert!(!rendered.contains("Ready | /help for commands"));

    app.push_output("Again".into());
    terminal.draw(|frame| draw(frame, &mut app)).unwrap();

    assert!(app.transcript.ends_with("Again"));

    assert!(
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>()
            .contains("Again")
    );
}

#[test]
fn explains_when_a_session_has_no_saved_messages() {
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    let mut app = App::default();

    terminal.draw(|frame| draw(frame, &mut app)).unwrap();

    let rendered =
        terminal.backend().buffer().content().iter().map(|cell| cell.symbol()).collect::<String>();

    assert!(rendered.contains("No messages in this session yet."));
}

#[tokio::test]
async fn persists_command_and_no_model_interactions_for_session_restore() {
    let root = std::env::temp_dir().join(format!("krabb-tui-interactions-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);
    let home = root.to_string_lossy().into_owned();

    crate::local_aware(
        home.clone(),
        "session.ensure".into(),
        serde_json::json!({"id": "tui-work", "model": "model-work"}),
    )
    .await
    .unwrap();

    let mut app = App { session: "tui-work".into(), model_available: false, ..App::default() };

    app.begin_interaction("/status");

    assert!(app.capture_interaction_output("Runtime: ").is_empty());
    assert!(app.capture_interaction_output("stopped.\n").is_empty());

    let mut saved = app.capture_interaction_output("> ").pop().unwrap();

    super::persist_interaction(&home, &mut saved, None, crate::local_aware).await.unwrap();

    app.begin_interaction("hello without a model");

    let mut saved = app
        .capture_interaction_output(
            "No intelligence plugin is installed. Install a model plugin to send messages; session and help commands remain available.\n> ",
        )
        .pop()
        .unwrap();

    super::persist_interaction(&home, &mut saved, None, crate::local_aware).await.unwrap();

    app.begin_interaction("/session missing");
    app.capture_interaction_output("\nSession was not found.");

    let mut saved = app.finish_interactions().pop().unwrap();

    super::persist_interaction(&home, &mut saved, None, crate::local_aware).await.unwrap();

    let session = super::load_session(&home, "tui-work", crate::local_aware).await.unwrap();
    let transcript = super::render_messages(&session.messages, "Krabb");

    assert_eq!(session.messages.len(), 6);
    assert!(transcript.contains("You | "));
    assert!(transcript.contains("System | "));
    assert!(transcript.contains("/status"));
    assert!(transcript.contains("Runtime: stopped."));
    assert!(transcript.contains("hello without a model"));
    assert!(transcript.contains("No intelligence plugin is installed."));
    assert!(transcript.contains("/session missing"));
    assert!(transcript.contains("Session was not found."));
    assert!(!transcript.contains("Error:"));

    let bounded =
        super::bounded_interaction_text(&format!("{}é", "x".repeat(super::INTERACTION_LIMIT)));

    assert!(bounded.len() <= super::INTERACTION_LIMIT);
    assert!(bounded.ends_with("[history entry truncated]"));

    app.begin_interaction("/session rename old-name");

    let saved =
        app.capture_interaction_output("Renamed session old-name to new-name.\n> ").pop().unwrap();

    assert_eq!(saved.session, "new-name");

    app.begin_interaction("/first");
    app.begin_interaction("/second");

    let saved = app.capture_interaction_output("first reply\n> second reply\n> ");

    assert_eq!(saved.len(), 2);
    assert_eq!(saved[0].output, "first reply");
    assert_eq!(saved[1].output, "second reply");

    app.begin_interaction("/large");

    let saved = app
        .capture_interaction_output(&format!("{}\n> ", "x".repeat(super::INTERACTION_LIMIT + 10)))
        .pop()
        .unwrap();

    assert!(saved.output.ends_with("[history entry truncated]"));

    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn active_turn_accepts_chat_and_shows_command_reply_as_system() {
    let (mut command_tx, mut command_rx) = duplex(1024);
    let mut app = App { generation_active: true, ..App::default() };

    app.input = "please wait".chars().collect();
    app.cursor = app.input.len();

    handle_event(
        Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    assert!(app.input.is_empty());
    assert!(!app.transcript.contains("please wait"));

    let mut queued = [0; 64];
    let count = command_rx.read(&mut queued).await.unwrap();

    assert_eq!(&queued[..count], b"\"please wait\"\n");
    assert!(app.pending_interactions.is_empty());

    app.input.clear();
    app.cursor = 0;

    for character in "/approvals".chars() {
        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();
    }

    handle_event(
        Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    let mut submitted = [0; 32];
    let count = command_rx.read(&mut submitted).await.unwrap();

    assert_eq!(&submitted[..count], b"\"/approvals\"\n");
    assert!(app.transcript.contains("You | "));
    assert!(!app.transcript.contains("System | "));

    app.push_system("Pending approvals: none.");

    assert!(app.transcript.contains("System | "));
}

#[tokio::test]
async fn shared_working_session_submits_chat_for_durable_admission() {
    let (mut command_tx, mut command_rx) = duplex(1024);
    let mut app = App { session_working: true, ..App::default() };

    app.input = "hello from the second TUI".chars().collect();
    app.cursor = app.input.len();

    handle_event(
        Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    assert!(app.input.is_empty());
    assert!(!app.transcript.contains("You | "));
    assert!(app.pending_interactions.is_empty());

    let mut queued = [0; 128];
    let count = command_rx.read(&mut queued).await.unwrap();

    assert_eq!(&queued[..count], b"\"hello from the second TUI\"\n");
}

#[test]
fn system_rail_uses_the_statusline_gray() {
    let rows = super::wrap_transcript("System | now\nApproval needed.", "Krabb", 60);
    let title = rows[0].spans.iter().find(|span| span.content == "System").unwrap();
    let rail = rows[0].spans.iter().find(|span| span.content == "▌ ").unwrap();

    assert_eq!(title.style.fg, Some(Color::DarkGray));
    assert_eq!(rail.style.fg, Some(Color::DarkGray));
}

#[test]
fn approval_actions_and_command_are_highlighted() {
    for line in [
        "Tool: shell",
        "Arguments: {\"command\":\"rm foo\"}",
        "Command: rm foo",
        "Approve: /approve id",
        "Deny: /deny id",
    ] {
        let row = super::wrap_transcript_line(line, "Krabb", 80).lines;

        assert_eq!(row[0].spans.len(), 2);
        assert_eq!(row[0].spans[0].style.fg, Some(Color::DarkGray));
        assert!(row[0].spans[1].style.add_modifier.contains(ratatui::style::Modifier::BOLD));

        let expected = super::ACCENT_COLOR;

        assert_eq!(row[0].spans[1].style.fg, Some(expected));
    }
}

#[test]
fn tree_listings_use_branch_connectors_instead_of_status_glyphs() {
    let entry = super::super::super::format_tree_entry(
        "codex | v1.0.0",
        &["health: ready".into(), "permissions: none".into()],
        false,
    );

    assert_eq!(entry, "├─ codex | v1.0.0\n│  ├─ health: ready\n│  └─ permissions: none");
    assert!(!entry.contains('◆'));
    assert!(!entry.contains('◇'));
}
