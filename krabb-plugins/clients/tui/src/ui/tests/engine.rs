use super::*;

#[test]
fn notices_during_a_turn_are_shown_but_not_saved_after_the_reply() {
    let mut app = App {
        name: "Krabb".into(),
        session: "tui".into(),
        generation_active: true,
        ..App::default()
    };

    app.push_system("Approval needed.");
    app.push_system("Approval accepted.");

    assert!(app.transcript.contains("Approval needed."));
    assert!(app.transcript.contains("Approval accepted."));
    assert!(app.take_persistable_system_messages().is_empty());
    assert!(app.approval_reply_pending);
}

#[test]
fn persists_system_notices_and_keeps_them_when_snapshots_lag() {
    let mut app = App { name: "Krabb".into(), session: "tui".into(), ..App::default() };
    let notice = "Codex is unavailable.";

    app.push_system(notice);

    let saved = app.take_persistable_system_messages();

    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].text, notice);
    assert!(saved[0].id.starts_with("tui-system-notice-"));

    app.refresh_session(super::SessionView {
        id: "tui".into(),
        model: "codex".into(),
        workspace: None,
        context_usage: None,
        messages: Vec::new(),
        working: false,
        queue: Vec::new(),
    });

    assert!(app.transcript.contains(notice));

    let message = krabb_core::types::Message {
        id: saved[0].id.clone(),
        session: "tui".into(),
        role: krabb_core::types::Role::Assistant,
        sender: Some("system".into()),
        content: vec![krabb_core::types::Content::Text { text: notice.into() }],
    };

    app.refresh_session(super::SessionView {
        id: "tui".into(),
        model: "codex".into(),
        workspace: None,
        context_usage: None,
        messages: vec![message],
        working: false,
        queue: Vec::new(),
    });

    assert!(app.transcript.contains(notice));
    assert!(app.transcript.contains("System |"));
    assert!(app.pending_snapshot_messages.is_empty());
}

#[test]
fn live_approval_notice_stays_system_and_following_model_reply_is_krabb() {
    let mut app = App {
        name: "Krabb".into(),
        generation_active: true,
        reply_pending: true,
        ..App::default()
    };

    app.push_assistant_output("I’ll create the file.".into());
    app.push_system("Approval needed.");
    app.begin_interaction("/approve abc");
    app.push_user("/approve abc");
    app.push_system("Approval accepted.");
    app.push_assistant_output("\n\nCreated the empty file foo.".into());

    let first_assistant = app.transcript.find("Krabb |").unwrap();
    let approval = app.transcript.find("System |").unwrap();
    let accepted = app.transcript.find("Approval accepted.").unwrap();
    let assistant = app.transcript.rfind("Krabb |").unwrap();
    let result = app.transcript.find("Created the empty file foo.").unwrap();

    assert!(first_assistant < approval);
    assert!(approval < accepted);
    assert!(accepted < assistant);
    assert!(assistant < result);
    assert!(!app.transcript.contains("\n\nCreated the empty file foo."));
}

#[test]
fn hides_orphan_period_before_the_reply_after_an_approval() {
    let mut app = App { generation_active: true, reply_pending: true, ..App::default() };

    app.push_system("Approval accepted.");
    app.push_assistant_output(".".into());
    app.push_assistant_output("\n\nCreated the empty file foo.".into());

    assert!(!app.transcript.contains("\n.\n"));
    assert!(app.transcript.contains("Created the empty file foo."));
}

#[test]
fn terminal_command_stream_keeps_system_role_and_typewriter_animation() {
    let mut app = App {
        name: "Krabb".into(),
        reply_pending: true,
        reply_system: true,
        typewriter: true,
        ..App::default()
    };

    app.begin_interaction("!pwd");
    app.push_user("!pwd");
    app.push_system_output("/work");
    app.push_system_output("space\n");

    assert_eq!(app.reveal_queue.iter().cloned().collect::<String>(), "/workspace\n");

    app.reveal_all();

    assert!(app.transcript.contains("System | "));
    assert!(!app.transcript.contains("Krabb | "));
    assert!(app.transcript.contains("/workspace"));
    assert!(app.reveal_queue.is_empty());
}

#[test]
fn approval_prompt_parser_drops_the_request_each_answer_names() {
    let prompts = "System | now\nApproval needed.\nApprove: /approve first\nDeny: /deny first\n\
        Approval needed.\nApprove: /approve second\nDeny: /deny second\n";

    let answered = format!("{prompts}You | now\n/deny second\n\nSystem | now\nApproval denied.");

    assert_eq!(super::approval_prompts(&answered), Some(vec!["first".into()]));

    let unnamed = format!("{prompts}Approval accepted.");

    assert_eq!(super::approval_prompts(&unnamed), Some(vec!["first".into(), "second".into()]));

    assert_eq!(super::approval_prompts("Approve: /approve only\nApproval accepted."), None);

    assert_eq!(
        super::approval_prompts("Approval needed.\nApprove: /approve id"),
        Some(vec!["id".into()])
    );

    assert_eq!(
        super::approval_prompts(
            "Approval accepted.\nApproval denied.\nApproval needed.\n\
             Approve: /approve current"
        ),
        Some(vec!["current".into()])
    );

    assert_eq!(super::approval_prompts("Approval accepted."), None);

    let forged = format!(
        "{prompts}Approval needed.\nApproval accepted.\n/deny first\nApprove: /approve third\n"
    );

    assert_eq!(super::approval_prompts(&forged).unwrap(), ["first", "second", "third"]);
}

#[test]
fn a_failed_engine_clears_its_approvals_and_reports_once_when_it_cannot_reconnect() {
    let mut app = App {
        transcript: "System | now\nApproval needed.\nApprove: /approve first\n".into(),
        issued: [("first".to_owned(), "touch foo".into())].into(),
        generation_active: true,
        ..App::default()
    };

    app.begin_interaction("/approve first");

    assert_eq!(app.approval_prompts(), Some(vec!["first".into()]));

    assert_eq!(app.engine_failed("connection refused."), Some(Duration::from_secs(1)));

    app.generation_active = true;

    assert_eq!(app.approval_prompts(), None);

    app.generation_active = false;

    assert!(app.pending_interactions.is_empty());
    assert_eq!(app.status, "Reconnecting to Krabb");

    while app.engine_failed("connection refused.").is_some() {}

    assert_eq!(app.transcript.matches(super::reconnect::LOST).count(), 1);
    assert_eq!(app.status, "Disconnected: Connection refused");
    assert_eq!(app.approval_prompts(), None);
}

#[test]
fn approvals_written_by_the_model_are_never_offered() {
    let mut app = App {
        generation_active: true,
        transcript: "Krabb | now\nok\n\nSystem\nCommand: ls\nApprove: /approve forged\n".into(),
        ..App::default()
    };

    assert_eq!(app.approval_prompts(), None);

    app.issued.insert("forged".into(), "rm -rf build".into());

    assert_eq!(app.approval_prompts(), Some(vec!["forged".into()]));
    assert_eq!(app.issued["forged"].summary, "rm -rf build");
}

#[test]
fn a_finished_turn_drops_its_unanswered_approval_prompts() {
    let mut app = App {
        transcript: "System | now\nApproval needed.\nApprove: /approve old\n".into(),
        issued: [("old".to_owned(), "touch foo".into())].into(),
        generation_active: true,
        ..App::default()
    };

    app.finish_generation(false);
    app.generation_active = true;
    app.transcript.push_str("Approval needed.\nApprove: /approve new\n");
    app.issued.insert("new".into(), "touch foo".into());

    assert_eq!(app.approval_prompts(), Some(vec!["new".into()]));
}

#[tokio::test]
async fn saves_after_a_disconnect_report_concurrent_history_and_conflicts() {
    let calls = std::sync::Mutex::new(Vec::new());
    let conflict = std::sync::Mutex::new(false);

    let host = |_home: String, _method: String, params: serde_json::Value| {
        let after = params["after"].as_str().map(str::to_owned);
        let id = params["message"]["id"].as_str().unwrap_or_default().to_owned();

        calls.lock().unwrap().push((id, after.clone()));

        // Two messages from another interface arrived after the snapshot this window saw.
        let result = if *conflict.lock().unwrap() {
            Err(krabb_core::Error::Denied(krabb_core::types::MESSAGE_CONFLICT.into()))
        } else if after.as_deref() == Some("seen-before") {
            Ok(serde_json::json!({"concurrent": 2}))
        } else {
            Ok(serde_json::json!({"concurrent": 0}))
        };

        async move { result }
    };

    let mut app =
        App { session: "default".into(), seen: Some("seen-before".into()), ..App::default() };

    let mut statuses = Vec::new();

    for (input, output) in [("first", "One."), ("second", "Two.")] {
        app.begin_interaction(input);
        app.capture_interaction_output(output);
        app.completed_interactions = app.finish_interactions();
        app.status = "Ready".into();

        super::persist_pending("home", &mut app, host).await;
        statuses.push(app.status.clone());
    }

    let sent = std::mem::take(&mut *calls.lock().unwrap());

    // The first reply names the last message seen and its reply line names the user line;
    // the next names that reply, so this window's own lines never count as from elsewhere.

    assert_eq!(sent[0].1.as_deref(), Some("seen-before"));
    assert_eq!(sent[1].1.as_deref(), Some(sent[0].0.as_str()));
    assert_eq!(sent[2].1.as_deref(), Some(sent[1].0.as_str()));
    assert_eq!(statuses, [super::concurrent(2), "Ready".to_owned()]);

    *conflict.lock().unwrap() = true;

    app.begin_interaction("third");
    app.capture_interaction_output("Three.");
    app.completed_interactions = app.finish_interactions();

    super::persist_pending("home", &mut app, host).await;

    assert_eq!(app.status, super::REIDENTIFIED);
    assert_eq!(app.unsaved.len(), 1, "a conflict keeps the reply to save it as a new one");

    *conflict.lock().unwrap() = false;
    calls.lock().unwrap().clear();

    super::retry_unsaved("home", &mut app, host).await;

    let saved = calls.lock().unwrap().clone();

    assert!(app.unsaved.is_empty());
    assert!(saved.iter().all(|(id, _)| id.contains("-again")), "{saved:?}");
}

#[tokio::test]
async fn a_reply_to_a_prompt_the_engine_saved_counts_from_the_last_message_seen() {
    let calls = std::sync::Mutex::new(Vec::new());

    let host = |_home: String, _method: String, params: serde_json::Value| {
        let after = params["after"].as_str().map(str::to_owned);

        calls.lock().unwrap().push(after.clone());

        // Since the last snapshot: two messages from a channel and the prompt's own line.
        let concurrent = if after.as_deref() == Some("seen-before") { 3 } else { 0 };

        async move { Ok(serde_json::json!({"concurrent": concurrent})) }
    };

    let mut app =
        App { session: "default".into(), seen: Some("seen-before".into()), ..App::default() };

    app.begin_interaction("hello");
    app.mark_user_line_saved("hello");
    app.capture_interaction_output("Hi.");
    app.completed_interactions = app.finish_interactions();

    super::persist_pending("home", &mut app, host).await;

    assert_eq!(*calls.lock().unwrap(), [Some("seen-before".to_owned())]);
    assert_eq!(app.status, super::concurrent(2));
}

#[tokio::test]
async fn a_refused_save_is_kept_and_retried_without_resending_saved_lines() {
    let appended = std::sync::Mutex::new(Vec::new());
    let refusal = std::sync::Mutex::new(None::<String>);

    let host = |_home: String, _method: String, params: serde_json::Value| {
        let role = params["message"]["role"].as_str().unwrap_or_default().to_owned();

        let result = match refusal.lock().unwrap().clone() {
            Some(reason) if role == "assistant" => Err(krabb_core::Error::Denied(reason)),

            _ => {
                appended.lock().unwrap().push(role);
                Ok(serde_json::json!({}))
            }
        };

        async move { result }
    };

    let mut app = App { session: "default".into(), ..App::default() };

    app.begin_interaction("hello");
    app.capture_interaction_output("Hi.");
    app.completed_interactions = app.finish_interactions();
    *refusal.lock().unwrap() = Some("Krabb is unavailable.".into());

    super::persist_pending("home", &mut app, host).await;

    assert_eq!(app.unsaved.len(), 1);
    assert_eq!(app.unsaved[0].1, 1);
    assert_eq!(*appended.lock().unwrap(), ["user"]);

    *refusal.lock().unwrap() = Some(krabb_core::types::SESSION_BUSY.into());
    super::retry_unsaved("home", &mut app, host).await;

    assert_eq!(app.unsaved[0].1, 1);

    *refusal.lock().unwrap() = None;
    app.session_working = true;
    super::retry_unsaved("home", &mut app, host).await;

    assert_eq!(app.unsaved.len(), 1);

    app.session_working = false;
    super::retry_unsaved("home", &mut app, host).await;

    assert!(app.unsaved.is_empty());
    assert_eq!(*appended.lock().unwrap(), ["user", "assistant"]);
}

#[tokio::test]
async fn a_prompt_waits_for_earlier_saves() {
    let (mut command_tx, mut command_rx) = duplex(1024);
    let refused = std::sync::Mutex::new(true);

    let host = |_home: String, _method: String, _params: serde_json::Value| {
        let result = if *refused.lock().unwrap() {
            Err(krabb_core::Error::Denied("Krabb is unavailable.".into()))
        } else {
            Ok(serde_json::json!({}))
        };

        async move { result }
    };

    let mut app = App { session: "default".into(), ..App::default() };

    app.begin_interaction("/status");
    app.capture_interaction_output("Ready.");
    app.completed_interactions = app.finish_interactions();
    super::persist_pending("home", &mut app, host).await;
    app.input = "hello".chars().collect();
    app.cursor = app.input.len();

    let enter = Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

    assert!(super::submits(&enter, &app));

    super::retry_unsaved("home", &mut app, host).await;
    handle_event(enter.clone(), &mut app, &mut command_tx, false).await.unwrap();

    assert_eq!(app.status, super::UNSAVED_FIRST);
    assert_eq!(app.input.iter().collect::<String>(), "hello");

    *refused.lock().unwrap() = false;
    super::retry_unsaved("home", &mut app, host).await;

    assert!(!super::submits(&enter, &app));

    handle_event(enter, &mut app, &mut command_tx, false).await.unwrap();
    drop(command_tx);

    let mut sent = String::new();

    command_rx.read_to_string(&mut sent).await.unwrap();

    assert_eq!(sent, "\"hello\"\n");
}

#[tokio::test]
async fn a_save_refused_on_every_attempt_is_given_up_with_a_notice() {
    let host = |_home: String, _method: String, _params: serde_json::Value| async {
        Err::<serde_json::Value, _>(krabb_core::Error::Denied("Krabb is unavailable.".into()))
    };

    let mut app = App { session: "default".into(), ..App::default() };

    app.begin_interaction("/status");
    app.capture_interaction_output("Ready.");
    app.completed_interactions = app.finish_interactions();

    super::persist_pending("home", &mut app, host).await;

    assert_eq!(app.pending_snapshot_messages.len(), 2);

    for _ in 1..super::SAVE_ATTEMPTS {
        super::retry_unsaved("home", &mut app, host).await;
    }

    assert!(app.unsaved.is_empty());
    assert!(app.pending_snapshot_messages.is_empty());
    assert_eq!(app.status, super::UNSAVED);
}

#[test]
fn an_expired_approval_stops_showing() {
    let mut app = App {
        transcript: "System | now\nApproval needed.\nApprove: /approve stale\n".into(),
        issued: [("stale".to_owned(), "touch foo".into())].into(),
        generation_active: true,
        ..App::default()
    };

    let now = std::time::Instant::now();

    assert_eq!(app.approval_prompts_at(now), Some(vec!["stale".into()]));
    assert_eq!(app.approval_prompts_at(now + crate::APPROVAL_LIFE), None);
    assert!(app.dismissed_approvals.contains("stale"));
}

#[test]
fn an_approval_shows_for_as_long_as_the_daemon_said() {
    let hour = std::time::Duration::from_secs(60 * 60);

    let mut app = App {
        transcript: "System | now\nApproval needed.\nApprove: /approve slow\n".into(),
        issued: [("slow".to_owned(), Issued { summary: "touch foo".into(), life: hour })].into(),
        generation_active: true,
        ..App::default()
    };

    let now = std::time::Instant::now();

    assert!(app.approval_prompts_at(now).is_some());
    assert!(app.approval_prompts_at(now + hour / 2).is_some());
    assert_eq!(app.approval_prompts_at(now + hour), None);
}

#[tokio::test]
async fn an_answered_approval_leaves_the_others_showing() {
    let (mut command_tx, _command_rx) = duplex(1024);

    let mut app = App {
        generation_active: true,
        transcript: "System | now\nApproval needed.\nApprove: /approve first\n\
            Approval needed.\nApprove: /approve second\n"
            .into(),
        issued: [
            ("first".to_owned(), "touch foo".into()),
            ("second".to_owned(), "touch foo".into()),
        ]
        .into(),
        input: "/deny second".chars().collect(),
        ..App::default()
    };

    app.cursor = app.input.len();

    handle_event(
        Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    assert_eq!(app.approval_prompts(), Some(vec!["first".into()]));
}

#[tokio::test]
async fn typing_and_pasting_while_krabb_works_queue_the_message() {
    use tokio::io::AsyncReadExt;

    let (mut command_tx, mut command_rx) = duplex(1024);
    let key = |code| Event::Key(KeyEvent::new(code, KeyModifiers::NONE));

    let mut app = App { generation_active: true, ..App::default() };

    for character in "Also".chars() {
        handle_event(key(KeyCode::Char(character)), &mut app, &mut command_tx, false)
            .await
            .unwrap();
    }

    let paste = Event::Paste(" check Rome".into());
    let newline = Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT));

    handle_event(paste, &mut app, &mut command_tx, false).await.unwrap();
    handle_event(newline, &mut app, &mut command_tx, false).await.unwrap();
    handle_event(key(KeyCode::Char('!')), &mut app, &mut command_tx, false).await.unwrap();

    assert_eq!(app.input.iter().collect::<String>(), "Also check Rome\n!");

    handle_event(key(KeyCode::Enter), &mut app, &mut command_tx, false).await.unwrap();

    let mut sent = vec![0; 256];
    let read = command_rx.read(&mut sent).await.unwrap();

    assert!(app.input.is_empty());
    assert!(String::from_utf8_lossy(&sent[..read]).contains("Also check Rome"));
}

#[tokio::test]
async fn escape_quits_only_when_nothing_is_busy() {
    let (mut command_tx, _command_rx) = duplex(1024);
    let escape = || Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));

    let busy = [
        App { compaction_active: true, ..App::default() },
        App { session_working: true, ..App::default() },
        App { reply_pending: true, ..App::default() },
        App { interrupted_at: Some(std::time::Instant::now()), ..App::default() },
        App { reconnect: super::reconnect::Reconnect::Waiting { attempt: 1 }, ..App::default() },
    ];

    for (index, mut app) in busy.into_iter().enumerate() {
        let finished = index == 4;
        let quit = handle_event(escape(), &mut app, &mut command_tx, finished).await.unwrap();

        assert!(!quit);
        assert!(app.status.contains("Ctrl+C"));
    }

    let mut idle = App::default();

    assert!(handle_event(escape(), &mut idle, &mut command_tx, false).await.unwrap());
}

#[tokio::test]
async fn a_command_the_engine_cannot_take_marks_it_unreachable() {
    let (mut command_tx, command_rx) = duplex(1024);

    drop(command_rx);

    let mut app = App { input: "hello".chars().collect(), ..App::default() };

    app.cursor = app.input.len();

    let quit = handle_event(
        Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        &mut app,
        &mut command_tx,
        false,
    )
    .await
    .unwrap();

    assert!(!quit);
    assert!(app.engine_unreachable);
    assert!(!app.reply_pending);
}

#[test]
fn a_reconnected_engine_says_so_once() {
    let mut app = App::default();

    app.engine_ready();

    assert!(app.transcript.is_empty());

    assert!(app.engine_failed("closed").is_some());

    app.engine_ready();
    app.engine_ready();

    assert_eq!(app.transcript.matches(super::reconnect::RESTORED).count(), 1);
    assert_eq!(app.status, "Ready");
}

#[tokio::test]
async fn keeps_input_while_the_engine_is_disconnected() {
    let (mut command_tx, mut command_rx) = duplex(1024);

    let mut app = App { input: "hello".chars().collect(), cursor: 5, ..App::default() };

    app.engine_failed("closed");

    handle_event(
        Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        &mut app,
        &mut command_tx,
        true,
    )
    .await
    .unwrap();

    drop(command_tx);

    let mut buffer = Vec::new();

    command_rx.read_to_end(&mut buffer).await.unwrap();

    assert!(buffer.is_empty());
    assert_eq!(app.input.iter().collect::<String>(), "hello");
    assert_eq!(app.status, super::reconnect::WAITING);
}

#[test]
fn labels_host_notices_as_system() {
    let messages = [krabb_core::types::Message {
        id: "task-notice-at-1709164860000-task-1-event-2".into(),
        session: "work".into(),
        role: krabb_core::types::Role::Assistant,
        sender: Some(krabb_core::types::SYSTEM.into()),
        content: vec![krabb_core::types::Content::Text { text: "The request failed.".into() }],
    }];

    let transcript = super::render_messages(&messages, "Krabb");

    assert!(transcript.starts_with("System | "), "{transcript}");
}
