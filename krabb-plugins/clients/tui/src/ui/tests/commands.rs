use super::*;

#[tokio::test]
async fn command_picker_fills_composer_without_submitting() {
    let (mut command_tx, mut command_rx) = duplex(1024);

    let mut app = App {
        input: vec!['/'],
        cursor: 1,
        command_options: super::TUI_COMMANDS.to_vec(),
        ..App::default()
    };

    handle_event(
        Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    assert_eq!(app.input.iter().collect::<String>(), "/help");
    assert!(app.transcript.is_empty());

    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(1), command_rx.read(&mut [0; 32]),)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn command_picker_omits_optional_argument_placeholders() {
    let cases = [
        ("/pl", "/plugin"),
        ("/session l", "/session list"),
        ("/work", "/workspace"),
        ("/statusl", "/statusline"),
        ("/anim", "/animation"),
    ];

    for (input, expected) in cases {
        let (mut command_tx, _command_rx) = duplex(1024);

        let mut app = App {
            input: input.chars().collect(),
            cursor: input.len(),
            command_options: super::TUI_COMMANDS.to_vec(),
            ..App::default()
        };

        handle_event(
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            &mut app,
            &mut command_tx,
            false,
        )
        .await
        .unwrap();

        assert_eq!(app.input.iter().collect::<String>(), expected);
    }

    assert!(super::TUI_COMMANDS.iter().all(|(command, _)| !command.contains('[')));
}

#[test]
fn history_commands_list_help_and_clear_persisted_inputs() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();

    let root =
        std::env::temp_dir().join(format!("krabb-tui-history-{}-{nonce}", std::process::id()));

    let history_path = super::super::super::data::plugin_file(&root, "tui", "history.json");

    let mut app = App {
        history: vec!["first input".into(), "second\ninput".into()],
        history_path: Some(history_path.clone()),
        ..App::default()
    };

    let listed = app.history_command("/history list");

    assert!(listed.contains("first input"));
    assert!(listed.contains("second ↵ input"));
    assert!(app.history_command("/history help").contains("/history clear"));
    assert_eq!(app.history_command("/history clear"), "Input history cleared.");
    assert!(app.history.is_empty());
    assert!(super::super::super::data::load_history(&history_path).is_empty());

    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn compact_submission_shows_the_wait_state_before_engine_response() {
    let (mut command_tx, mut command_rx) = duplex(1024);

    let mut app = App {
        input: "/compact".chars().collect(),
        cursor: "/compact".len(),
        command_options: vec![("/compact", "Summarize older messages to free context.")],
        ..App::default()
    };

    handle_event(
        Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    assert!(app.compaction_active);
    assert!(app.compaction_started.is_some());

    let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();

    terminal.draw(|frame| draw(frame, &mut app)).unwrap();

    let rendered =
        terminal.backend().buffer().content().iter().map(|cell| cell.symbol()).collect::<String>();

    assert!(rendered.contains("The Krabb is"));

    let mut submitted = [0; 32];
    let count = command_rx.read(&mut submitted).await.unwrap();

    assert_eq!(&submitted[..count], b"\"/compact\"\n");

    app.finish_compaction();

    assert!(!app.compaction_active);
    assert!(app.compaction_started.is_none());
}

#[tokio::test]
async fn saves_a_command_line_the_engine_did_not_save() {
    let (mut command_tx, _command_rx) = tokio::io::duplex(1024);

    let mut app = App {
        name: "Krabb".into(),
        session: "default".into(),
        model_available: true,
        input: "  /hatch be brief".chars().collect(),
        cursor: 17,
        ..App::default()
    };

    handle_event(
        Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    let saved = app.push_assistant_output("I'm brief now.\n> ".into());

    assert_eq!(saved.len(), 1);

    let appended = std::sync::Mutex::new(Vec::new());

    let host = |_home: String, method: String, params: serde_json::Value| {
        appended.lock().unwrap().push((method, params));
        async { Ok(serde_json::json!({})) }
    };

    for mut interaction in saved {
        super::persist_interaction("home", &mut interaction, None, host).await.unwrap();
    }

    let appended = appended.into_inner().unwrap();

    let texts = appended
        .iter()
        .map(|(_, params)| params["message"]["content"][0]["text"].as_str().unwrap())
        .collect::<Vec<_>>();

    assert!(appended.iter().all(|(method, _)| method == "session.append"));
    assert_eq!(texts, ["  /hatch be brief", "I'm brief now."]);
}

#[test]
fn marks_only_the_interaction_whose_line_the_engine_saved() {
    let mut app = App { session: "default".into(), ..App::default() };

    app.begin_interaction("/approve abc");
    app.begin_interaction(" hello ");
    app.mark_user_line_saved("hello");
    app.mark_user_line_saved("also do this");

    let saved = app
        .pending_interactions
        .iter()
        .map(|interaction| interaction.user_message_persisted)
        .collect::<Vec<_>>();

    assert_eq!(saved, [false, true]);
}

#[test]
fn shows_progress_while_a_shared_command_runs() {
    let mut app = App {
        name: "Krabb".into(),
        running_command: Some(("/hatch".into(), std::time::Instant::now())),
        ..App::default()
    };

    let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();

    terminal.draw(|frame| draw(frame, &mut app)).unwrap();

    let rendered =
        terminal.backend().buffer().content().iter().map(|cell| cell.symbol()).collect::<String>();

    assert!(rendered.contains("Krabb is running /hatch"));
}

#[test]
fn every_command_suggestion_is_one_form_and_inserts_only_typeable_text() {
    let commands = super::command_options("missing-home", true);

    for (command, _) in &commands {
        assert!(!command.contains('|'), "{command}");
    }

    assert_eq!(super::typeable("/session delete <id>"), "/session delete ");
    assert_eq!(super::typeable("/task steer <id> <instruction>"), "/task steer ");
    assert_eq!(super::typeable("/tab <n>"), "/tab ");
    assert_eq!(super::typeable("/hatch undo"), "/hatch undo");
}

#[tokio::test]
async fn a_whole_command_with_a_longer_form_runs_with_one_enter() {
    let (mut command_tx, mut command_rx) = duplex(1024);
    let input = "/model list";

    let mut app = App {
        input: input.chars().collect(),
        cursor: input.len(),
        command_options: crate::MODEL_COMMANDS.to_vec(),
        ..App::default()
    };

    let enter = Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

    handle_event(enter, &mut app, &mut command_tx, false).await.unwrap();

    let mut sent = [0_u8; 64];
    let read = command_rx.read(&mut sent);

    let size =
        tokio::time::timeout(std::time::Duration::from_secs(2), read).await.unwrap().unwrap();

    assert!(String::from_utf8_lossy(&sent[..size]).contains(input));
}

#[tokio::test]
async fn enter_on_a_placeholder_suggestion_leaves_the_argument_to_type() {
    let (mut command_tx, _command_rx) = duplex(1024);

    let mut app = App {
        input: "/session del".chars().collect(),
        cursor: 12,
        command_options: vec![("/session delete <id>", "Delete sessions.")],
        ..App::default()
    };

    let enter = Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

    handle_event(enter, &mut app, &mut command_tx, false).await.unwrap();

    assert_eq!(app.input.iter().collect::<String>(), "/session delete ");
    assert_eq!(app.cursor, 16);
}

#[test]
fn compact_appears_in_command_picker_when_a_model_is_available() {
    let commands = super::command_options("missing-home", true);

    assert!(commands.iter().any(|(command, _)| *command == "/compact"));

    let commands = super::command_options("missing-home", false);

    assert!(!commands.iter().any(|(command, _)| *command == "/compact"));
}

#[test]
fn command_picker_includes_every_session_action_and_alias() {
    let commands = super::command_options("missing-home", false);
    let names = commands.iter().map(|(command, _)| *command).collect::<Vec<_>>();

    for command in [
        "/session archive <id>",
        "/session archive --all",
        "/session unarchive <id>",
        "/session unarchive --all",
        "/session delete <id>",
        "/session delete --all",
        "/exit",
    ] {
        assert!(names.contains(&command), "missing command: {command}");
    }
}

#[test]
fn command_picker_includes_installed_capability_commands() {
    let home = std::env::temp_dir().join(format!("krabb-tui-commands-{}", std::process::id()));

    for (id, capability) in [
        ("tools", "tool"),
        ("channel", "channel"),
        ("scheduler", "scheduler"),
        ("memory", "memory"),
        ("sqlite", "store"),
    ] {
        let plugin = home.join("plugins").join(id);
        let binary = krabb_core::plugin::binary_name(id);

        std::fs::create_dir_all(plugin.join("bin")).unwrap();
        std::fs::write(
            plugin.join("krabb-plugin.toml"),
            format!("capabilities = ['{capability}']\n"),
        )
        .unwrap();
        std::fs::write(plugin.join("bin").join(binary), "test").unwrap();
    }

    let commands = super::command_options(home.to_str().unwrap(), false);

    let names = commands.iter().map(|(command, _)| *command).collect::<Vec<_>>();

    for command in [
        "/approval",
        "/approvals",
        "/approve <id>",
        "/deny <id>",
        "/deliveries",
        "/retry <id>",
        "/drop <id>",
        "/schedule list",
        "/schedule add <timing> <text>",
        "/memory list",
        "/memory forget <key>",
        "/data <operation>",
    ] {
        assert!(names.contains(&command), "missing command: {command}");
    }

    assert!(!names.iter().any(|command| command.starts_with("/store")));

    let _ = std::fs::remove_dir_all(home);
}

#[tokio::test]
async fn approval_picker_submits_the_selected_decision() {
    let (mut command_tx, mut command_rx) = duplex(1024);

    let mut app = App {
        generation_active: true,
        transcript: "System | now\nApproval needed.\nTool: shell\nCommand: touch foo\n\
            Approve: /approve 0123456789abcdef01234567\nDeny: /deny 0123456789abcdef01234567\n"
            .into(),
        issued: [("0123456789abcdef01234567".to_owned(), "touch foo".into())].into(),
        ..App::default()
    };

    handle_event(
        Event::Key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE)),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    assert_eq!(app.approval_selection, 1);

    handle_event(
        Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    let mut bytes = [0; 128];
    let count = command_rx.read(&mut bytes).await.unwrap();

    assert_eq!(&bytes[..count], b"\"/deny 0123456789abcdef01234567\"\n");
    assert_eq!(app.approval_prompts(), None);

    app.dismissed_approvals.clear();
    app.approval_selection = 1;

    handle_event(
        Event::Key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE)),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    assert_eq!(app.approval_selection, 0);

    handle_event(
        Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    let count = command_rx.read(&mut bytes).await.unwrap();

    assert_eq!(&bytes[..count], b"\"/approve 0123456789abcdef01234567\"\n");
}
