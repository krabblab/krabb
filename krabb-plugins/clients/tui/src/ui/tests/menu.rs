use super::super::menu::{Loaded, Models, Request, Target};
use super::*;

fn report() -> serde_json::Value {
    serde_json::json!({
        "provider": "openai",
        "model": "gpt-5",
        "providers": ["codex", "openai"],
        "preset": "standard",
        "access": "standard",
        "presets": [
            {"name": "standard", "about": "Standard: asks for the rest", "risk": null},
            {"name": "unrestricted", "about": "Unrestricted: never asks",
             "risk": "The owner role runs every action without asking, across this whole machine \
                      and as root when needed, at your risk."},
        ],
        "channels": [{
            "id": "telegram", "running": true, "owner": "42", "allow": ["-100"], "model": "llama",
            "provider": "ollama", "own_provider": true,
            "secrets": [{"name": "KRABB_TELEGRAM_TOKEN", "state": "set"}],
        }],
        "terminal": {"provider": "openai", "ready": true},
        "restart": false,
        "steps": [
            {"name": "provider", "done": true, "text": "Provider: openai."},
            {"name": "channel", "done": false, "text": "Channel: add one.",
             "next": "krabb init channel"},
            {"name": "chat", "done": false, "text": "First chat: type a message below."},
        ],
    })
}

/// Presses CODE and returns the line it sent to the engine, or nothing.
async fn press(app: &mut App, code: KeyCode) -> String {
    let (mut command_tx, mut command_rx) = duplex(4096);

    handle_event(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)), app, &mut command_tx, false)
        .await
        .unwrap();

    drop(command_tx);

    let mut sent = String::new();

    command_rx.read_to_string(&mut sent).await.unwrap();

    // Typed lines travel to the engine as JSON strings.
    serde_json::from_str(sent.trim()).unwrap_or_default()
}

fn screen(app: &mut App, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();

    terminal.draw(|frame| draw(frame, app)).unwrap();

    let buffer = terminal.backend().buffer();

    (0..height)
        .map(|y| {
            let row = (0..width).map(|x| buffer[(x, y)].symbol()).collect::<String>();

            row.trim_end().to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn reply(app: &mut App, request: Request, value: serde_json::Value) {
    let ticket = app.menu_ticket;

    app.menu_loaded(Loaded { ticket, request, result: Ok(value) });
}

async fn opened() -> App {
    let mut app = App {
        input: "/settings".chars().collect(),
        cursor: 9,
        name: "Krabb".into(),
        theme_enabled: true,
        ..App::default()
    };

    assert_eq!(press(&mut app, KeyCode::Enter).await, "");
    assert_eq!(app.menu_request.take(), Some(Request::Settings));
    assert!(screen(&mut app, 80, 24).contains("Loading settings."));

    reply(&mut app, Request::Settings, report());

    app
}

#[tokio::test]
async fn the_menu_shows_each_setting_and_runs_the_chosen_command() {
    let mut app = opened().await;
    let shown = screen(&mut app, 80, 24);

    for expected in ["› Model  gpt-5", "Provider  openai", "Access  standard", "telegram  running"]
    {
        assert!(shown.contains(expected), "{expected}\n{shown}");
    }

    press(&mut app, KeyCode::Enter).await;

    let request = app.menu_request.take().unwrap();

    assert!(matches!(&request, Request::Models(Models { provider, .. }) if provider == "openai"));

    let models = serde_json::json!({"models": ["gpt-5", "gpt-6", "bad model"]});

    reply(&mut app, request, models);

    let shown = screen(&mut app, 80, 24);

    assert!(shown.contains("gpt-6") && !shown.contains("bad model"), "{shown}");
    assert!(shown.contains("› gpt-5  in use"), "{shown}");

    press(&mut app, KeyCode::Down).await;

    assert_eq!(press(&mut app, KeyCode::Enter).await, "/settings model gpt-6");
    assert!(app.menu.is_none());
    assert_eq!(app.pending_model.as_deref(), Some("gpt-6"));

    app.observe_context_output("Saved.\nThis conversation now uses gpt-6.\n");

    assert_eq!((app.model.as_str(), app.chosen_model.as_deref()), ("gpt-6", Some("gpt-6")));
}

#[tokio::test]
async fn risky_access_shows_its_risk_with_staying_put_selected() {
    let mut app = opened().await;

    for code in [KeyCode::Down, KeyCode::Down, KeyCode::Enter, KeyCode::Down, KeyCode::Enter] {
        assert_eq!(press(&mut app, code).await, "");
    }

    let shown = screen(&mut app, 60, 24);

    assert!(shown.contains("at your risk."), "{shown}");
    assert!(shown.contains("› Keep the current access"), "{shown}");

    assert_eq!(press(&mut app, KeyCode::Enter).await, "");
    assert!(screen(&mut app, 80, 24).contains("How much may Krabb do"));

    press(&mut app, KeyCode::Enter).await;
    press(&mut app, KeyCode::Down).await;

    let command = press(&mut app, KeyCode::Enter).await;

    assert_eq!(command, "/settings access unrestricted confirm");
}

#[tokio::test]
async fn channel_values_are_typed_in_the_composer_and_secrets_show_only_whether_they_are_set() {
    let mut app = opened().await;

    for code in [KeyCode::End, KeyCode::Enter] {
        press(&mut app, code).await;
    }

    let shown = screen(&mut app, 80, 24);

    assert!(shown.contains("KRABB_TELEGRAM_TOKEN: set."), "{shown}");
    assert!(shown.contains("krabb plugin setup telegram"), "{shown}");

    press(&mut app, KeyCode::Enter).await;

    assert!(screen(&mut app, 80, 24).contains("such as 123456789 on Telegram"));

    press(&mut app, KeyCode::Enter).await;

    assert!(app.menu.is_none());
    assert_eq!(app.input.iter().collect::<String>(), "/settings channel telegram owner ");
}

#[tokio::test]
async fn escape_goes_back_one_menu_at_a_time_and_late_replies_are_dropped() {
    let mut app = opened().await;

    press(&mut app, KeyCode::Enter).await;

    let late = app.menu_ticket;
    let request = app.menu_request.take().unwrap();

    press(&mut app, KeyCode::Esc).await;

    app.menu_loaded(Loaded { ticket: late, request, result: Ok(serde_json::json!({})) });

    assert!(screen(&mut app, 80, 24).contains("› Model  gpt-5"));

    press(&mut app, KeyCode::Esc).await;

    assert!(app.menu.is_none() && !app.exiting);
}

#[tokio::test]
async fn the_menu_keeps_the_selection_in_view_on_small_and_plain_terminals() {
    let mut app = opened().await;

    app.theme_enabled = false;

    press(&mut app, KeyCode::End).await;

    for (width, height) in [(30, 8), (40, 10), (200, 60)] {
        let shown = screen(&mut app, width, height);

        assert!(shown.contains("› Channel telegram"), "{width}x{height}\n{shown}");
    }
}

#[test]
fn an_empty_conversation_shows_what_is_left_until_done_or_hidden() {
    let mut app = App { name: "Krabb".into(), theme_enabled: true, ..App::default() };

    assert!(screen(&mut app, 80, 24).contains("No messages in this session yet."));

    reply(&mut app, Request::Settings, report());

    let shown = screen(&mut app, 80, 24);

    assert!(shown.contains("▌ Finish Setting Up"), "{shown}");
    assert!(shown.contains("✓ Provider: openai."), "{shown}");
    assert!(shown.contains("Run `krabb init channel` in another terminal."), "{shown}");

    app.checklist_hidden = true;

    assert!(!screen(&mut app, 80, 24).contains("Finish Setting Up"));

    app.checklist_hidden = false;

    let mut finished = report();

    for step in finished["steps"].as_array_mut().unwrap() {
        step["done"] = true.into();
    }

    reply(&mut app, Request::Settings, finished);

    assert!(!screen(&mut app, 80, 24).contains("Finish Setting Up"));
}

#[test]
fn preferences_leave_the_checklist_out_until_it_is_hidden() {
    let path = std::env::temp_dir().join(format!("krabb-tui-setup-{}.toml", std::process::id()));

    save_preferences(&path, StatuslineOptions::default(), true, false).unwrap();

    assert!(!std::fs::read_to_string(&path).unwrap().contains("checklist"));

    save_preferences(&path, StatuslineOptions::default(), true, true).unwrap();

    let text = std::fs::read_to_string(&path).unwrap();

    assert!(toml::from_str::<TuiPreferences>(&text).unwrap().checklist_hidden);

    let _ = std::fs::remove_file(path);
}

#[test]
fn a_missing_provider_shows_the_steps_until_the_conversation_starts() {
    let mut app = App { name: "Krabb".into(), ..App::default() };
    let notice = "No intelligence plugin is installed at codex.".to_owned();
    let provider = "codex".to_owned();

    app.apply_engine_event(crate::EngineEvent::ProviderMissing { provider, notice });

    assert!(app.transcript.is_empty() && app.completed_system_messages.is_empty());

    assert!(screen(&mut app, 80, 24).contains("No intelligence plugin is installed"));

    reply(&mut app, Request::Settings, report());

    let shown = screen(&mut app, 80, 24);

    assert!(shown.contains("Finish Setting Up"), "{shown}");
    assert!(shown.contains("run `krabb tui` again to use openai."), "{shown}");

    app.push_user("/status");

    let shown = screen(&mut app, 80, 24);

    assert!(shown.contains("/status") && !shown.contains("Finish Setting Up"), "{shown}");
}

#[tokio::test]
async fn a_choice_made_while_krabb_works_stays_open_and_says_why() {
    let mut app = opened().await;

    app.generation_active = true;

    for code in [KeyCode::Down, KeyCode::Enter, KeyCode::Up] {
        press(&mut app, code).await;
    }

    assert_eq!(press(&mut app, KeyCode::Enter).await, "");

    let shown = screen(&mut app, 80, 24);

    assert!(shown.contains("Krabb is working, so choose again"), "{shown}");
    assert!(shown.contains("› codex"), "{shown}");

    app.generation_active = false;

    assert_eq!(press(&mut app, KeyCode::Enter).await, "/settings provider codex");
}

#[tokio::test]
async fn a_risk_that_does_not_fit_cannot_be_accepted() {
    let mut app = opened().await;

    for code in [KeyCode::Down, KeyCode::Down, KeyCode::Enter, KeyCode::Down, KeyCode::Enter] {
        press(&mut app, code).await;
    }

    press(&mut app, KeyCode::Down).await;
    screen(&mut app, 30, 8);

    assert_eq!(press(&mut app, KeyCode::Enter).await, "");
    assert!(screen(&mut app, 60, 24).contains("Make the window taller"));
    assert_eq!(press(&mut app, KeyCode::Enter).await, "/settings access unrestricted confirm");
}

#[tokio::test]
async fn a_channel_lists_its_own_providers_models_and_can_stop_choosing_one() {
    let mut app = opened().await;

    for code in [KeyCode::End, KeyCode::Enter, KeyCode::Down, KeyCode::Enter] {
        press(&mut app, code).await;
    }

    let request = app.menu_request.take().unwrap();

    assert!(matches!(&request, Request::Models(Models { provider, .. }) if provider == "ollama"));

    let ticket = app.menu_ticket;
    let result = Err(krabb_core::Error::Denied("The key was refused.".into()));

    app.menu_loaded(Loaded { ticket, request, result });

    let shown = screen(&mut app, 80, 24);

    assert!(shown.contains("The key was refused."), "{shown}");
    assert!(shown.contains("› Use the default model"), "{shown}");

    let command = press(&mut app, KeyCode::Enter).await;

    assert_eq!(command, "/settings channel telegram model inherit");
}

#[tokio::test]
async fn a_name_without_a_match_never_stops_choosing_the_channels_model() {
    let mut app = opened().await;

    for code in [KeyCode::End, KeyCode::Enter, KeyCode::Down, KeyCode::Enter] {
        press(&mut app, code).await;
    }

    let request = app.menu_request.take().unwrap();
    let models = (0..40).map(|index| format!("model-{index}")).collect::<Vec<_>>();

    reply(&mut app, request, serde_json::json!({"models": models}));
    press(&mut app, KeyCode::Char('z')).await;

    let shown = screen(&mut app, 80, 24);

    assert!(shown.contains("› Type another model"), "{shown}");
    assert!(shown.contains("Use the default model"), "{shown}");

    press(&mut app, KeyCode::Enter).await;

    let typed = app.input.iter().collect::<String>();

    assert_eq!(typed, "/settings channel telegram model z");
}

#[tokio::test]
async fn keys_with_control_leave_the_draft_and_the_tab_behind_the_menu_alone() {
    let mut app = opened().await;
    let (mut command_tx, _command_rx) = duplex(64);

    for code in [KeyCode::Char('o'), KeyCode::Char('t'), KeyCode::PageDown, KeyCode::Enter] {
        let key = Event::Key(KeyEvent::new(code, KeyModifiers::CONTROL));

        handle_event(key, &mut app, &mut command_tx, false).await.unwrap();
    }

    assert!(app.menu.is_some() && app.input.is_empty() && app.tab_request.is_none());
}

#[tokio::test]
async fn a_long_list_says_where_it_is_and_moves_by_page() {
    let mut app = opened().await;

    press(&mut app, KeyCode::Enter).await;

    let request = app.menu_request.take().unwrap();
    let models = (0..40).map(|index| format!("model-{index}")).collect::<Vec<_>>();

    reply(&mut app, request, serde_json::json!({"models": models}));
    press(&mut app, KeyCode::PageDown).await;

    let shown = screen(&mut app, 80, 24);

    assert!(shown.contains("Model 9 of 41") && shown.contains("› model-8"), "{shown}");
}

#[tokio::test]
async fn typing_narrows_a_long_list_of_models() {
    let mut app = opened().await;

    press(&mut app, KeyCode::Enter).await;

    let request = app.menu_request.take().unwrap();
    let models = (0..40).map(|index| format!("maker/Model-{index}")).collect::<Vec<_>>();

    reply(&mut app, request, serde_json::json!({"models": models}));

    for letter in "model-37".chars() {
        press(&mut app, KeyCode::Char(letter)).await;
    }

    let shown = screen(&mut app, 80, 24);

    assert!(shown.contains("Model: model-37") && shown.contains("› maker/Model-37"), "{shown}");
    assert!(shown.contains("Type another model") && !shown.contains("maker/Model-30"), "{shown}");
    assert!(app.input.is_empty());

    press(&mut app, KeyCode::Backspace).await;

    let shown = screen(&mut app, 80, 24);

    assert!(shown.contains("› maker/Model-3\n") && shown.contains("maker/Model-30"), "{shown}");

    // A name that the list does not have goes on in the composer.
    press(&mut app, KeyCode::Char('x')).await;
    press(&mut app, KeyCode::Enter).await;

    assert!(app.menu.is_none());
    assert!(app.input.iter().collect::<String>().ends_with(" model-3x"));
}

fn conversation(id: &str, count: usize) -> SessionView {
    let messages = (0..count)
        .map(|index| Message {
            id: format!("m{index}"),
            session: id.into(),
            role: Role::User,
            sender: None,
            content: vec![krabb_core::types::Content::Text {
                text: format!("message number {index}"),
            }],
        })
        .collect();

    SessionView {
        id: id.into(),
        model: "gpt-5".into(),
        workspace: None,
        context_usage: None,
        messages,
        working: false,
        queue: Vec::new(),
    }
}

/// Searches from the conversation in APP and picks message m40 of tui-work.
async fn picked(app: &mut App) -> String {
    app.input = "/search number".chars().collect();

    app.cursor = app.input.len();

    press(app, KeyCode::Enter).await;

    let request = app.menu_request.take().unwrap();

    assert_eq!(request, Request::Search("number".into()));

    let found = serde_json::json!({"more": true, "items": [
        {"session": "tui-main", "message": "a", "role": "assistant", "text": "another number"},
        {"session": "tui-work", "message": "m40", "role": "user", "text": "message number 40"},
    ]});

    reply(app, request, found);

    let shown = screen(app, 80, 24);

    assert!(shown.contains("› main  another number"), "{shown}");
    assert!(shown.contains("  work  You: message number 40"), "{shown}");
    assert!(shown.contains("Only the newest are shown"), "{shown}");

    press(app, KeyCode::Down).await;
    press(app, KeyCode::Enter).await
}

#[tokio::test]
async fn a_found_message_opens_in_its_conversation_and_stays_in_view_until_a_key() {
    let mut app = App { name: "Krabb".into(), session: "tui-main".into(), ..App::default() };

    assert_eq!(picked(&mut app).await, "/session switch work");

    app.apply_session(conversation("tui-work", 80));

    let top = |shown: &str| shown.lines().take(4).collect::<Vec<_>>().join(" ");
    let shown = screen(&mut app, 80, 24);

    assert!(top(&shown).contains("message number 40"), "{shown}");

    // A snapshot that redraws the conversation must not lose the place.
    app.restore_session(conversation("tui-work", 81));

    let shown = screen(&mut app, 80, 24);

    assert!(top(&shown).contains("message number 40"), "{shown}");

    press(&mut app, KeyCode::Char('x')).await;
    app.restore_session(conversation("tui-work", 82));

    let shown = screen(&mut app, 80, 24);

    assert!(shown.contains("message number 81"), "{shown}");
}

#[tokio::test]
async fn a_message_in_the_open_conversation_is_found_without_switching() {
    let mut app = App { name: "Krabb".into(), ..App::default() };

    app.restore_session(conversation("tui-work", 80));
    app.session_revision = Some(("tui-work".into(), "same".into()));

    assert_eq!(picked(&mut app).await, "");
    assert!(app.session_revision.is_none());
    assert!(app.refresh_session(conversation("tui-work", 80)));

    let shown = screen(&mut app, 80, 24);

    assert!(shown.contains("message number 40") && !shown.contains("message number 79"), "{shown}");
}

#[test]
fn a_message_too_old_to_load_says_where_to_read_it() {
    let mut app = App { name: "Krabb".into(), ..App::default() };

    app.target = Some(Target { session: "tui-work".into(), message: "gone".into(), cut: false });
    app.restore_session(conversation("tui-work", 3));

    let shown = screen(&mut app, 80, 24);

    assert!(shown.contains("That message is older than this window shows."), "{shown}");
    assert!(shown.contains("krabb session search"), "{shown}");
    assert!(app.completed_system_messages.is_empty(), "the notice must not join the conversation");
    assert!(app.refresh_session(conversation("tui-work", 3)));

    let shown = screen(&mut app, 80, 24);

    assert!(shown.contains("That message is older"), "a poll must not remove it: {shown}");
}

#[tokio::test]
async fn a_found_message_keeps_its_place_when_the_window_changes_until_a_key() {
    let mut app = App { name: "Krabb".into(), ..App::default() };

    app.restore_session(conversation("tui-work", 80));
    picked(&mut app).await;
    app.refresh_session(conversation("tui-work", 80));

    for (width, height) in [(80, 24), (12, 24), (60, 16)] {
        screen(&mut app, width, height);

        let found = app.target_at.as_ref().unwrap();
        let layout = app.transcript_layout.as_ref().unwrap();

        let row = layout
            .messages
            .iter()
            .find(|message| message.title.end > found.start)
            .map(|message| message.rows.start);

        assert_eq!(Some(app.transcript_scroll.offset), row, "{width}x{height}");
    }

    press(&mut app, KeyCode::PageUp).await;

    let offset = app.transcript_scroll.offset;

    screen(&mut app, 60, 16);

    assert_eq!(app.transcript_scroll.offset, offset);
}

#[tokio::test]
async fn a_match_past_the_shown_part_of_a_message_is_said() {
    let mut app = App { name: "Krabb".into(), ..App::default() };

    app.target = Some(Target { session: "tui-work".into(), message: "m2".into(), cut: true });
    app.restore_session(conversation("tui-work", 3));
    app.refresh_session(conversation("tui-work", 3));

    let shown = screen(&mut app, 50, 24);

    assert!(shown.contains("The match is further down this message"), "{shown}");
    assert!(shown.contains("krabb session search"), "{shown}");

    press(&mut app, KeyCode::Down).await;

    assert!(!screen(&mut app, 50, 24).contains("The match is further down"));
}

#[test]
fn a_search_without_results_says_what_to_try() {
    let mut app = App { name: "Krabb".into(), ..App::default() };

    app.open_search("absent");

    let request = app.menu_request.take().unwrap();

    reply(&mut app, request, serde_json::json!({"items": [], "more": false}));

    let shown = screen(&mut app, 80, 24);

    assert!(shown.contains("No message matches absent."), "{shown}");
}

#[tokio::test]
async fn the_menu_never_calls_a_channel_running_that_accepts_no_messages() {
    for (closed, restart, expected) in [
        (true, false, "telegram  closed"),
        (false, true, "telegram  restart needed"),
        (true, true, "telegram  restart needed"),
        (false, false, "telegram  groups only"),
    ] {
        let mut app = opened().await;
        let mut value = report();

        value["channels"][0]["closed"] = closed.into();
        value["channels"][0]["restart"] = restart.into();
        value["channels"][0]["groups_only"] = (expected == "telegram  groups only").into();
        reply(&mut app, Request::Settings, value);

        let shown = screen(&mut app, 80, 24);

        assert!(shown.contains(expected), "{expected}\n{shown}");
    }
}
