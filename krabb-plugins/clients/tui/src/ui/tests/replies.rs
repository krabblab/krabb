use super::*;

#[test]
fn only_a_real_approval_line_is_clickable_and_only_as_its_label_says() {
    let id = "0123456789abcdef01234567";

    assert!(labelled("Approve", &format!("/approve {id}")));
    assert!(labelled("Deny", &format!("/deny {id}")));
    assert!(!labelled("Deny", &format!("/approve {id}")));
    assert!(!labelled("Approve", &format!("/approve {id} now")));
    assert!(!labelled("Approve", "/approve approval-1"));
    assert!(!labelled("Command", &format!("/approve {id}")));
}

#[test]
fn failed_queued_input_is_restored_without_changing_the_active_interaction() {
    let mut app = App { generation_active: true, ..Default::default() };

    app.begin_interaction("prepare the report");
    app.queued_input("another question", "Storage is full.", true);

    assert_eq!(app.input.iter().collect::<String>(), "another question");
    assert_eq!(app.pending_interactions.len(), 1);
    assert_eq!(app.pending_interactions[0].input, "prepare the report");
    assert!(app.pending_interactions[0].output.is_empty());
    assert!(app.completed_interactions.is_empty());

    app.cursor = 2;
    app.queued_input("first", "Storage is full.", true);

    assert_eq!(app.input.iter().collect::<String>(), "first\nanother question");
    assert_eq!(app.cursor, 8);
}

#[tokio::test]
async fn polling_fetches_the_session_only_after_its_revision_changes() {
    let host = |_: String, _: String, params: serde_json::Value| async move {
        if params["revision"] == "seen" {
            Ok(serde_json::json!({"id": "main", "revision": "seen", "unchanged": true}))
        } else {
            Ok(
                serde_json::json!({"id": "main", "model": "gpt", "messages": [], "revision": "seen"}),
            )
        }
    };

    let fresh = super::poll_session("home", "main", None, host).await.unwrap();
    let (view, revision) = fresh.unwrap();

    assert_eq!((view.model.as_str(), revision.as_deref()), ("gpt", Some("seen")));

    let unchanged = super::poll_session("home", "main", Some("seen".into()), host).await;

    assert!(unchanged.unwrap().is_none());
}

#[test]
fn a_deferred_snapshot_is_not_counted_as_applied() {
    let snapshot = || super::SessionView {
        id: "main".into(),
        model: "gpt".into(),
        workspace: None,
        context_usage: None,
        messages: Vec::new(),
        working: false,
        queue: Vec::new(),
    };

    let mut busy = App { generation_active: true, ..Default::default() };
    let mut idle = App::default();

    assert!(!busy.refresh_session(snapshot()));
    assert!(idle.refresh_session(snapshot()));
}

#[tokio::test]
async fn enter_accepts_another_question_during_generation_without_starting_a_second_stream() {
    let (mut commands, mut input) = tokio::io::duplex(1024);

    let mut app = App {
        generation_active: true,
        model_available: true,
        input: "another question".chars().collect(),
        ..Default::default()
    };

    app.begin_interaction("prepare the report");

    handle_event(
        Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        &mut app,
        &mut commands,
        false,
    )
    .await
    .unwrap();

    let mut bytes = [0_u8; 128];
    let count = tokio::io::AsyncReadExt::read(&mut input, &mut bytes).await.unwrap();

    assert!(String::from_utf8_lossy(&bytes[..count]).contains("another question"));
    assert!(app.input.is_empty());
    assert_eq!(app.pending_interactions.len(), 1);
    assert!(app.generation_active);
}

#[test]
fn saved_task_receipts_do_not_duplicate_history_or_enter_the_original_answer() {
    let mut app = App { generation_active: true, ..App::default() };

    app.begin_interaction("prepare the report");
    app.push_user("pause the report");
    app.push_control_notice("Pause requested.");

    assert!(app.transcript.contains("Pause requested."));
    assert!(app.completed_system_messages.is_empty());
    assert_eq!(app.pending_interactions.len(), 1);
    assert!(app.pending_interactions[0].output.is_empty());
    assert!(app.reply_pending);
}

#[test]
fn assistant_text_stays_separate_when_generation_finishes_before_pipe_output() {
    let mut app = App { name: "Krabb".into(), reply_pending: true, ..App::default() };

    app.push_user("Hey there!");
    app.generation_active = false;
    app.push_assistant_output("Hey! What can I help you with?".into());

    let user = app.transcript.find("Hey there!").unwrap();
    let assistant = app.transcript.find("Krabb |").unwrap();

    assert!(assistant > user);
    assert!(app.transcript[assistant..].contains("Hey! What can I help you with?"));
    assert!(!app.reply_pending);
}

#[test]
fn streamed_completion_keeps_the_visible_reply_without_client_side_reappending() {
    let mut app = App { name: "Krabb".into(), reply_pending: true, ..App::default() };

    app.begin_interaction("Tell me about this project.");
    app.push_user("Tell me about this project.");
    app.push_assistant_output("It is a Rust workspace.".into());

    app.finish_streamed_interactions();

    assert!(app.transcript.contains("It is a Rust workspace."));
    assert!(app.pending_interactions.is_empty());
    assert!(app.completed_interactions.is_empty());
    assert!(!app.reply_pending);
}

#[test]
fn successful_unstreamed_reply_discards_the_temporary_interaction() {
    let mut app = App { generation_active: true, ..App::default() };

    app.begin_interaction("ping");
    app.push_assistant_output("pong".into());
    app.finish_generation(false);

    assert!(app.pending_interactions.is_empty());
    assert!(app.completed_interactions.is_empty());
    assert!(app.transcript.contains("pong"));
}

#[test]
fn failed_model_request_keeps_prompt_and_persists_system_error() {
    let mut app = App {
        name: "Krabb".into(),
        generation_active: true,
        reply_pending: true,
        ..App::default()
    };

    app.begin_interaction("ping");
    app.push_user("ping");
    app.push_request_failure("Request failed: Codex supplied too many tools.");
    app.finish_generation(false);

    let saved = app.take_persistable_interactions();

    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].input, "ping");
    assert_eq!(saved[0].output, "Request failed: Codex supplied too many tools.");
    assert!(saved[0].assistant_message_id.starts_with("tui-system-interaction-assistant-"));
    assert!(app.transcript.contains("ping"));
    assert!(app.transcript.contains("System |"));
    assert!(!app.transcript.contains("Krabb |"));
}

#[tokio::test]
async fn failed_regular_prompt_is_saved_when_a_model_was_available() {
    let (mut command_tx, _command_rx) = tokio::io::duplex(1024);

    let mut app = App {
        name: "Krabb".into(),
        session: "default".into(),
        model_available: true,
        input: "ping".chars().collect(),
        cursor: 4,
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

    app.mark_user_line_saved("ping");
    app.generation_active = true;
    app.push_request_failure("Request failed: The selected model plugin is not running.");
    app.finish_generation(false);
    app.reveal_all();

    let saved = app.take_persistable_interactions();

    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].input, "ping");
    assert_eq!(saved[0].output, "Request failed: The selected model plugin is not running.");
    assert!(saved[0].user_message_persisted);
    assert!(saved[0].assistant_message_id.starts_with("tui-system-interaction-assistant-"));

    app.refresh_session(super::SessionView {
        id: "default".into(),
        model: "codex".into(),
        workspace: None,
        context_usage: None,
        messages: Vec::new(),
        working: false,
        queue: Vec::new(),
    });

    assert!(app.transcript.contains("Request failed"));

    let nonce =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();

    let root = std::env::temp_dir().join(format!("krabb-tui-failed-prompt-{nonce}"));

    std::fs::create_dir_all(&root).unwrap();

    let home = root.to_string_lossy().into_owned();

    crate::local_aware(
        home.clone(),
        "session.ensure".into(),
        serde_json::json!({"id": "default", "model": "codex"}),
    )
    .await
    .unwrap();

    let user = krabb_core::types::Message {
        id: "reserved-user".into(),
        session: "default".into(),
        role: krabb_core::types::Role::User,
        sender: Some("tui".into()),
        content: vec![krabb_core::types::Content::Text { text: "ping".into() }],
    };

    crate::local_aware(
        home.clone(),
        "session.append".into(),
        serde_json::json!({"id": "default", "message": user}),
    )
    .await
    .unwrap();

    let mut saved = saved.into_iter().next().unwrap();

    super::persist_interaction(&home, &mut saved, None, crate::local_aware).await.unwrap();

    let session = crate::read_session(&home, "default", crate::local_aware).await.unwrap();

    assert_eq!(session.messages.len(), 2);
    assert_eq!(session.messages[0].role, krabb_core::types::Role::User);
    assert_eq!(session.messages[1].role, krabb_core::types::Role::Assistant);
    assert!(super::render_messages(&session.messages, "Krabb").contains("Request failed"));

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn stale_session_snapshot_does_not_erase_a_saved_request_error() {
    let mut app = App { name: "Krabb".into(), session: "tui".into(), ..App::default() };
    let error = "Request failed: Codex app-server closed its output.";

    app.begin_interaction("ping");
    app.push_user("ping");
    app.push_request_failure(error);
    app.finish_generation(false);

    let saved = app.take_persistable_interactions();

    assert_eq!(saved.len(), 1);

    app.refresh_session(super::SessionView {
        id: "tui".into(),
        model: "codex".into(),
        workspace: None,
        context_usage: None,
        messages: Vec::new(),
        working: false,
        queue: Vec::new(),
    });

    assert!(app.transcript.contains(error));

    let saved_interaction = &saved[0];

    let messages = vec![
        krabb_core::types::Message {
            id: saved_interaction.user_message_id.clone(),
            session: "tui".into(),
            role: krabb_core::types::Role::User,
            sender: Some("tui".into()),
            content: vec![krabb_core::types::Content::Text {
                text: saved_interaction.input.clone(),
            }],
        },
        krabb_core::types::Message {
            id: saved_interaction.assistant_message_id.clone(),
            session: "tui".into(),
            role: krabb_core::types::Role::Assistant,
            sender: None,
            content: vec![krabb_core::types::Content::Text {
                text: saved_interaction.output.clone(),
            }],
        },
    ];

    app.refresh_session(super::SessionView {
        id: "tui".into(),
        model: "codex".into(),
        workspace: None,
        context_usage: None,
        messages,
        working: false,
        queue: Vec::new(),
    });

    assert!(app.transcript.contains(error));
    assert!(app.pending_snapshot_messages.is_empty());
}

#[test]
fn text_before_a_tool_call_leaves_only_the_progress_and_the_reply() {
    let mut app = App {
        name: "Krabb".into(),
        session: "tui".into(),
        generation_active: true,
        reply_pending: true,
        typewriter: true,
        ..App::default()
    };

    app.push_user("Check the weather.");
    app.reply_pending = true;

    let before = app.transcript.clone();

    app.push_assistant_text("I'll check the weather.".into());
    app.discard_draft();

    assert_eq!(app.transcript, before);
    assert!(app.reply_pending);
    assert!(app.reveal_queue.is_empty());

    app.push_progress("I'll check the weather.");
    app.push_assistant_text("Controllo il meteo.".into());
    app.discard_draft();
    app.push_assistant_text("It is sunny.".into());
    app.reveal_all();

    assert_eq!(app.transcript.matches("I'll check the weather.").count(), 1);
    assert!(!app.transcript.contains("Controllo il meteo."));
    assert!(app.transcript.ends_with("It is sunny."));

    app.finish_streamed_interactions();
    app.discard_draft();

    assert!(app.transcript.contains("It is sunny."));
}

#[test]
fn a_discarded_draft_survives_transcript_trimming() {
    let mut app = App { name: "Krabb".into(), session: "tui".into(), ..App::default() };

    app.append_visible(&"x".repeat(super::TRANSCRIPT_LIMIT - 4));
    app.reply_pending = true;
    app.push_assistant_text("draft text that overflows".into());
    app.reveal_all();

    assert!(app.transcript_trimmed > 0);

    app.discard_draft();

    assert!(app.transcript.bytes().all(|byte| byte == b'x'));
    assert!(app.reply_pending);
}

#[test]
fn reveals_links_and_tables_whole_instead_of_as_broken_markup() {
    use super::{
        REVEAL_LOOKAHEAD,
        RevealStep::{Plain, Wait, Whole},
        reveal_step,
    };

    assert_eq!(reveal_step("[ANSA](https://ansa.it) now", false, true), Whole(23));
    assert_eq!(reveal_step("[ANSA](https://ans", false, true), Wait);
    assert_eq!(reveal_step("[ANSA](https://ans", false, false), Plain);
    assert_eq!(reveal_step("[ANSA] said", false, true), Plain);
    assert_eq!(reveal_step("[a\nb](x)", false, true), Plain);
    assert_eq!(reveal_step("[x](a b)", false, true), Plain);

    let table = "| a | b |\n|---|---|\n| 1 | 2 |\n";

    assert_eq!(reveal_step(&format!("{table}\nDone."), true, true), Whole(table.len()));
    assert_eq!(reveal_step(table, true, true), Wait);
    assert_eq!(reveal_step(table, true, false), Whole(table.len()));
    assert_eq!(reveal_step("| not at a line start", false, true), Plain);

    let stray = format!("[{}", "x".repeat(REVEAL_LOOKAHEAD));

    assert_eq!(reveal_step(&stray, false, true), Plain);
}

#[test]
fn a_long_table_with_wide_characters_never_stalls_the_typewriter() {
    let mut app = App {
        name: "Krabb".into(),
        session: "tui".into(),
        generation_active: true,
        typewriter: true,
        ..App::default()
    };

    let rows = "| é — ✓ | 界 |\n".repeat(400);

    app.push_assistant_text(format!("Intro\n{rows}"));

    for _ in 0..40 {
        app.reveal_next();
    }

    // Only the table's last rows, which may still grow, wait for the rest of the reply.

    assert!(app.transcript.len() > super::REVEAL_LOOKAHEAD);
    assert!(app.reveal_bytes < super::REVEAL_LOOKAHEAD);
}

#[test]
fn the_typewriter_waits_for_a_whole_link_while_the_reply_streams() {
    let mut app = App {
        name: "Krabb".into(),
        session: "tui".into(),
        generation_active: true,
        typewriter: true,
        ..App::default()
    };

    app.push_assistant_text("See [ANSA](https://www.ans".into());

    for _ in 0..40 {
        app.reveal_next();
    }

    assert!(app.transcript.ends_with("See "));

    app.push_assistant_text("a.it/sito/) now.".into());

    for _ in 0..40 {
        app.reveal_next();
    }

    assert!(app.transcript.ends_with("See [ANSA](https://www.ansa.it/sito/) now."));
}

#[test]
fn the_composer_title_names_its_mode_and_bold_keys_only_when_themed() {
    let rule = ratatui::style::Style::default().fg(Color::DarkGray);
    let mut app = App { generation_active: true, theme_enabled: true, ..App::default() };

    let themed = super::composer_title(&app, super::Popup::None, rule);
    let text = themed.spans.iter().map(|span| span.content.as_ref()).collect::<String>();

    let image = if cfg!(windows) { "Alt+V" } else { "Ctrl+V" };

    assert_eq!(
        text,
        format!("─ Message  Enter Send · Ctrl+O New Line · {image} Image · Esc Interrupt ")
    );

    assert_eq!(themed.spans[1].style.fg, Some(super::ACCENT_COLOR));
    assert_eq!(themed.spans[3].content, "Enter");
    assert!(themed.spans[3].style.add_modifier.contains(ratatui::style::Modifier::BOLD));
    assert_eq!(themed.spans[4].style.fg, Some(Color::Gray));

    let picker = App { statusline_picker: true, theme_enabled: true, ..App::default() };
    let labelled = super::composer_title(&picker, super::Popup::None, rule);

    assert_eq!(labelled.spans[1].content, "Statusline");
    assert_eq!(labelled.spans[1].style.fg, Some(super::ACCENT_COLOR));

    app.theme_enabled = false;

    let plain = super::composer_title(&app, super::Popup::None, ratatui::style::Style::default());

    assert!(plain.spans.iter().all(|span| span.style == ratatui::style::Style::default()));
}

#[test]
fn the_composer_title_names_only_a_state_that_takes_no_keys() {
    let app = App { compaction_active: true, ..App::default() };

    let line = super::composer_title(&app, super::Popup::None, ratatui::style::Style::default());

    let text = line.spans.iter().map(|span| span.content.as_ref()).collect::<String>();

    assert_eq!(text, "─ Compacting Conversation… ");
}

#[test]
fn a_replaced_draft_shows_the_final_reply_at_once_with_one_label() {
    let mut app = App {
        name: "Krabb".into(),
        session: "tui".into(),
        generation_active: true,
        typewriter: true,
        ..App::default()
    };

    app.push_user("Check the weather.");
    app.begin_interaction("Check the weather.");
    app.reply_pending = true;

    app.push_assistant_text("Draft wording.".into());
    app.replace_draft("Final wording.".into());

    assert!(app.reveal_queue.is_empty());
    assert!(app.transcript.contains("Final wording."));
    assert!(!app.transcript.contains("Draft wording."));
    assert_eq!(app.transcript.matches("Krabb").count(), 1);
}

#[test]
fn a_label_inside_a_draft_survives_while_the_draft_text_goes() {
    let mut app = App {
        name: "Krabb".into(),
        session: "tui".into(),
        generation_active: true,
        typewriter: true,
        ..App::default()
    };

    app.push_user("Check the weather.");
    app.begin_interaction("Check the weather.");
    app.reply_pending = true;

    app.push_assistant_text("Draft one ".into());
    app.push_user("Also Rome.");
    app.push_assistant_text("draft two.".into());
    app.discard_draft();
    app.reveal_all();

    assert!(!app.transcript.contains("Draft one"));
    assert!(!app.transcript.contains("draft two."));
    assert!(app.transcript.contains("Also Rome."));
    assert!(!app.transcript.contains("\n\n\n"));
    assert!(app.pending_interactions[0].output.is_empty());
    assert!(app.reply_pending);

    app.push_assistant_text("It is sunny.".into());
    app.reveal_all();

    assert!(app.transcript.contains("\n\nKrabb | "));
    assert!(app.transcript.ends_with("It is sunny."));
}

#[test]
fn a_draft_ending_in_blank_lines_keeps_the_next_separator() {
    let mut app = App { name: "Krabb".into(), session: "tui".into(), ..App::default() };

    app.push_user("Check.");
    app.reply_pending = true;
    app.push_assistant_text("I'll check.\n\n\n".into());
    app.push_user("Queued.");
    app.discard_draft();

    assert!(app.transcript.starts_with("You | "));
    assert!(app.transcript.contains("Check.\n\nYou | "));
    assert!(app.transcript.ends_with("Queued.\n"));
}

#[test]
fn progress_speaks_as_the_agent_and_is_left_for_the_daemon_to_save() {
    let mut app = App {
        name: "Krabb".into(),
        session: "tui".into(),
        generation_active: true,
        ..App::default()
    };

    app.push_progress("I'll check the report.");

    assert!(app.transcript.starts_with("Krabb | "));
    assert!(app.transcript.contains("I'll check the report."));
    assert!(!app.transcript.contains("System"));
    assert!(app.completed_system_messages.is_empty());
    assert!(app.reply_pending);

    let messages = [
        ("tui-user-1763243400000000000-1", krabb_core::types::Role::User, "Tell me more."),
        (
            "progress-at-1763243401000000000",
            krabb_core::types::Role::Assistant,
            "I'll check the report.",
        ),
        (
            "tui-assistant-1763243460000000000-1",
            krabb_core::types::Role::Assistant,
            "Here is the report.",
        ),
    ]
    .map(|(id, role, text)| krabb_core::types::Message {
        id: id.into(),
        session: "tui".into(),
        role,
        sender: None,
        content: vec![krabb_core::types::Content::Text { text: text.into() }],
    });

    let transcript = super::render_messages(&messages, "Krabb");
    let progress = transcript.find("I'll check the report.").unwrap();

    assert!(!transcript.contains("System"));
    assert!(progress < transcript.find("Here is the report.").unwrap());

    assert!(
        transcript[..progress].ends_with(&format!(
            "Krabb | {}\n",
            super::message_timestamp(&messages[1].id).unwrap()
        ))
    );
}

/// A turn in a transcript that already shows the person's message.
fn asked(question: &str) -> App {
    let mut app = App { name: "Krabb".into(), session: "tui".into(), ..App::default() };

    app.push_user(question);
    app.begin_interaction(question);
    app.reply_pending = true;
    app.apply_engine_event(crate::EngineEvent::GenerationStarted);

    app
}

fn finish(app: &mut App) {
    app.apply_engine_event(crate::EngineEvent::AssistantFinished);
    app.apply_engine_event(crate::EngineEvent::GenerationFinished { interrupted: false });
}

/// The transcript the saved session draws, from each message's ID, role, sender and text.
fn saved(messages: &[(&str, krabb_core::types::Role, Option<&str>, &str)]) -> String {
    let messages = messages
        .iter()
        .map(|(id, role, sender, text)| krabb_core::types::Message {
            id: (*id).into(),
            session: "tui".into(),
            role: role.clone(),
            sender: sender.map(str::to_owned),
            content: vec![krabb_core::types::Content::Text { text: (*text).into() }],
        })
        .collect::<Vec<_>>();

    super::render_messages(&messages, "Krabb")
}

/// TRANSCRIPT without the times in its labels, which a live line and a saved one take
/// from different clocks.
fn untimed(transcript: &str) -> String {
    transcript
        .trim_end()
        .lines()
        .map(|line| match line.split_once(" | ") {
            Some((label @ ("You" | "Krabb" | "System"), _)) => label,
            _ => line,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn an_acknowledgement_and_a_reworded_opening_show_the_plan_once() {
    use krabb_core::types::Role;

    let mut app = asked("Why did the build fail?");

    app.apply_engine_event(crate::EngineEvent::AssistantText("Let me look at the ".into()));
    app.apply_engine_event(crate::EngineEvent::Progress("I will check the logs.".into()));
    app.apply_engine_event(crate::EngineEvent::AssistantText("logs first.".into()));

    // The acknowledgement goes above the opening it interrupts, so that opening stays one
    // entry instead of becoming a third one under a new label.

    assert_eq!(
        untimed(&app.transcript),
        "You\nWhy did the build fail?\n\nKrabb\nI will check the logs.\n\n\
         Krabb\nLet me look at the logs first."
    );

    app.apply_engine_event(crate::EngineEvent::DraftDiscarded);
    app.apply_engine_event(crate::EngineEvent::AssistantText("The disk is full.".into()));
    finish(&mut app);

    let saved = saved(&[
        ("tui-user-1763243400000000000-1", Role::User, None, "Why did the build fail?"),
        ("progress-at-1763243401000000000", Role::Assistant, None, "I will check the logs."),
        ("tui-assistant-1763243460000000000-1", Role::Assistant, None, "The disk is full."),
    ]);

    assert_eq!(untimed(&app.transcript), untimed(&saved));
    assert_eq!(app.transcript.matches("logs").count(), 1);
}

#[test]
fn a_status_line_stays_under_system_and_the_reply_under_its_own_label() {
    use krabb_core::types::Role;

    let mut app = asked("Summarize the report.");

    app.apply_engine_event(crate::EngineEvent::Status("Still working.".into()));
    app.apply_engine_event(crate::EngineEvent::AssistantText("The report ".into()));

    assert_eq!(
        untimed(&app.transcript),
        "You\nSummarize the report.\n\nSystem\nStill working.\n\nKrabb\nThe report"
    );

    app.apply_engine_event(crate::EngineEvent::Status("Still working: 2 pages read.".into()));
    app.apply_engine_event(crate::EngineEvent::AssistantText("covers three risks.".into()));

    // A later line takes the earlier one's place, above the reply it would otherwise split.

    assert_eq!(
        untimed(&app.transcript),
        "You\nSummarize the report.\n\nSystem\nStill working: 2 pages read.\n\n\
         Krabb\nThe report covers three risks."
    );

    finish(&mut app);

    let saved = saved(&[
        ("tui-user-1763243400000000000-1", Role::User, None, "Summarize the report."),
        (
            "tui-assistant-1763243460000000000-1",
            Role::Assistant,
            None,
            "The report covers three risks.",
        ),
    ]);

    assert_eq!(untimed(&app.transcript), untimed(&saved));
}

#[test]
fn a_status_line_outlives_a_discarded_draft_and_leaves_with_the_reply() {
    let mut app = asked("Summarize the report.");

    app.apply_engine_event(crate::EngineEvent::AssistantText("I'll read it.".into()));
    app.apply_engine_event(crate::EngineEvent::ControlNotice("Message queued.".into()));
    app.apply_engine_event(crate::EngineEvent::DraftDiscarded);
    app.apply_engine_event(crate::EngineEvent::Status("Still working.".into()));
    app.apply_engine_event(crate::EngineEvent::AssistantText("Three risks.".into()));
    app.apply_engine_event(crate::EngineEvent::DraftDiscarded);

    assert_eq!(
        untimed(&app.transcript),
        "You\nSummarize the report.\n\nSystem\nMessage queued.\n\nSystem\nStill working."
    );

    app.apply_engine_event(crate::EngineEvent::AssistantText("It covers three risks.".into()));
    finish(&mut app);

    assert_eq!(
        untimed(&app.transcript),
        "You\nSummarize the report.\n\nSystem\nMessage queued.\n\n\
         Krabb\nIt covers three risks."
    );
}

#[test]
fn a_status_line_after_a_discarded_draft_is_still_found_and_removed() {
    let mut app = asked("Summarize the report.");

    // A notice after the draft closes it, so the status line lands below the draft and
    // moves when the draft goes.
    app.apply_engine_event(crate::EngineEvent::AssistantText("I'll read it.".into()));
    app.push_user("Also the appendix.");
    app.apply_engine_event(crate::EngineEvent::Status("Still working.".into()));
    app.apply_engine_event(crate::EngineEvent::DraftDiscarded);

    assert_eq!(
        untimed(&app.transcript),
        "You\nSummarize the report.\n\nYou\nAlso the appendix.\n\nSystem\nStill working."
    );

    finish(&mut app);

    assert_eq!(untimed(&app.transcript), "You\nSummarize the report.\n\nYou\nAlso the appendix.");
}

#[test]
fn a_line_never_lands_inside_reply_text_that_has_no_label_of_its_own() {
    let mut app = asked("Summarize the report.");

    // Text that continues under an earlier label has no place above it for an entry, so
    // the line goes to the end and the reply takes a label again.
    app.apply_engine_event(crate::EngineEvent::AssistantText("The report ".into()));
    app.push_user("Hurry.");
    app.reply_pending = false;
    app.apply_engine_event(crate::EngineEvent::AssistantText("covers ".into()));
    app.apply_engine_event(crate::EngineEvent::Progress("Reading the appendix.".into()));
    app.apply_engine_event(crate::EngineEvent::AssistantText("three risks.".into()));

    assert!(
        untimed(&app.transcript).ends_with(
            "You\nHurry.\ncovers \n\nKrabb\nReading the appendix.\n\nKrabb\nthree risks."
        )
    );
}

#[test]
fn a_status_line_at_the_top_leaves_when_an_update_followed_it() {
    let mut app = App { name: "Krabb".into(), session: "tui".into(), ..App::default() };

    app.begin_interaction("Summarize the report.");
    app.reply_pending = true;
    app.apply_engine_event(crate::EngineEvent::GenerationStarted);

    // With the reply first in view, the status line brings the separator below it, which
    // the update that follows must not take for part of that line.
    app.apply_engine_event(crate::EngineEvent::AssistantText("The report ".into()));
    app.apply_engine_event(crate::EngineEvent::Status("Still working.".into()));
    app.apply_engine_event(crate::EngineEvent::Progress("Reading the appendix.".into()));
    app.apply_engine_event(crate::EngineEvent::AssistantText("covers three risks.".into()));

    assert_eq!(
        untimed(&app.transcript),
        "System\nStill working.\n\nKrabb\nReading the appendix.\n\n\
         Krabb\nThe report covers three risks."
    );

    finish(&mut app);

    assert_eq!(
        untimed(&app.transcript),
        "Krabb\nReading the appendix.\n\nKrabb\nThe report covers three risks."
    );
}

#[test]
fn a_status_line_that_opens_the_transcript_leaves_the_reply_whole() {
    let mut app = App { name: "Krabb".into(), session: "tui".into(), ..App::default() };

    app.begin_interaction("Summarize the report.");
    app.reply_pending = true;
    app.apply_engine_event(crate::EngineEvent::GenerationStarted);

    app.apply_engine_event(crate::EngineEvent::Status("Still working.".into()));
    app.apply_engine_event(crate::EngineEvent::AssistantText("The report ".into()));
    app.apply_engine_event(crate::EngineEvent::Status("Still working: 2 pages read.".into()));
    app.apply_engine_event(crate::EngineEvent::AssistantText("covers three risks.".into()));

    assert_eq!(
        untimed(&app.transcript),
        "System\nStill working: 2 pages read.\n\nKrabb\nThe report covers three risks."
    );

    // The draft still knows where the reply is once the first line is gone from above it.
    app.apply_engine_event(crate::EngineEvent::DraftDiscarded);
    finish(&mut app);

    assert_eq!(untimed(&app.transcript), "");
}

#[test]
fn a_status_line_that_moved_out_of_place_leaves_the_transcript_alone() {
    let mut app = asked("Summarize the report.");

    app.apply_engine_event(crate::EngineEvent::Status("Still working.".into()));
    app.transcript.insert_str(0, "Earlier.\n\n");

    let before = app.transcript.clone();

    finish(&mut app);

    assert_eq!(app.transcript, before);
    assert!(app.host_line.is_none());
}

#[test]
fn a_typed_out_reply_keeps_its_label_when_a_line_arrives_above_it() {
    let mut app = asked("Summarize the report.");

    app.typewriter = true;
    app.apply_engine_event(crate::EngineEvent::AssistantText("The report ".into()));
    app.apply_engine_event(crate::EngineEvent::Status("Still working.".into()));
    app.apply_engine_event(crate::EngineEvent::AssistantText("covers three risks.".into()));

    assert!(!app.reveal_queue.is_empty());

    finish(&mut app);
    app.reveal_all();

    assert_eq!(
        untimed(&app.transcript),
        "You\nSummarize the report.\n\nKrabb\nThe report covers three risks."
    );
}

#[test]
fn a_queued_message_a_snapshot_already_drew_is_not_drawn_again() {
    use krabb_core::types::{Content, Message, Role};

    let message = |id: &str, role: Role, text: &str| Message {
        id: id.into(),
        session: "tui".into(),
        role,
        sender: None,
        content: vec![Content::Text { text: text.into() }],
    };

    let mut app = App { name: "Krabb".into(), session: "tui".into(), ..App::default() };

    // The daemon moves a queued message into the session before its turn starts here, so
    // a snapshot taken in between already holds it.
    let applied = app.refresh_session(super::SessionView {
        id: "tui".into(),
        model: "test".into(),
        workspace: None,
        context_usage: None,
        messages: vec![
            message("tui-user-1763243400000000000-1", Role::User, "Check Rome."),
            message("tui-assistant-1763243460000000000-1", Role::Assistant, "Sunny."),
            message("tui-user-1763243470000000000-2", Role::User, "And Milan?"),
        ],
        working: true,
        queue: Vec::new(),
    });

    assert!(applied);

    app.apply_engine_event(crate::EngineEvent::QueueStarted {
        id: "tui-user-1763243470000000000-2".into(),
        text: "And Milan?".into(),
    });

    assert_eq!(app.transcript.matches("And Milan?").count(), 1);
    assert_eq!(app.pending_interactions.len(), 1);

    app.apply_engine_event(crate::EngineEvent::GenerationStarted);
    app.apply_engine_event(crate::EngineEvent::AssistantText("Foggy.".into()));

    assert!(untimed(&app.transcript).ends_with("You\nAnd Milan?\n\nKrabb\nFoggy."));

    // A message no snapshot drew is still shown when its turn starts.
    finish(&mut app);

    app.apply_engine_event(crate::EngineEvent::QueueStarted {
        id: "tui-user-1763243480000000000-3".into(),
        text: "And Turin?".into(),
    });

    assert_eq!(app.transcript.matches("And Turin?").count(), 1);
}
