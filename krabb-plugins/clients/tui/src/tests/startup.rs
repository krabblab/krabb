use super::*;

#[test]
fn persists_message_timestamps_as_utc_epoch_milliseconds() {
    let before =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis();

    let id = super::message_id("user", 4);

    let after =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis();

    let timestamp = id.split('-').nth(2).unwrap().parse::<u128>().unwrap();

    assert!(timestamp >= before && timestamp <= after);
    assert!(id.ends_with("-4"));
}

#[test]
fn describes_client_capability() {
    let hello = super::hello();

    assert_eq!(hello.id, "tui");
    assert_eq!(hello.capabilities, vec![krabb_core::types::Capability::Client]);
    assert_eq!(hello.commands[0].name, "tui");
    assert!(hello.commands[0].description.contains("while the Krabb daemon is running"));

    let manifest: serde_json::Value =
        toml::from_str(include_str!("../../krabb-plugin.toml")).unwrap();

    let commands: Vec<krabb_core::types::CommandSpec> =
        serde_json::from_value(manifest["commands"].clone()).unwrap();

    assert_eq!(hello.commands, commands);
}

#[test]
fn bounds_saved_replies_without_splitting_utf8() {
    let text = format!("{}étail", "a".repeat(super::SAVED_REPLY_LIMIT - 1));
    let (saved, truncated) = super::saveable_reply(&text);

    assert!(truncated);
    assert_eq!(saved.len(), super::SAVED_REPLY_LIMIT - 1);
    assert!(saved.is_char_boundary(saved.len()));
    assert_eq!(super::saveable_reply("short"), ("short".into(), false));
}

#[test]
fn parses_one_shot_and_session_options() {
    let args = [
        "--once".into(),
        "hello there".into(),
        "--session".into(),
        "work-1".into(),
        "--model".into(),
        "small".into(),
        "--plugin".into(),
        "ollama".into(),
    ];

    let options = super::parse_options(&args).unwrap();

    assert_eq!(options.once.as_deref(), Some("hello there"));
    assert_eq!(options.session.as_deref(), Some("work-1"));
    assert_eq!(options.model.as_deref(), Some("small"));
    assert_eq!(options.plugin.as_deref(), Some("ollama"));
}

#[test]
fn temporary_run_names_are_random_tui_sessions() {
    let first = super::temporary_run_namespace().unwrap();
    let second = super::temporary_run_namespace().unwrap();

    assert_ne!(first, second);
    assert!(first.starts_with("tui-once-"));
    assert!(super::tui_session_name(&first).is_some());
}

#[test]
fn defaults_to_the_default_session_and_keeps_explicit_selection() {
    assert_eq!(super::selected_session_id(None), "tui-default");
    assert_eq!(super::selected_session_id(Some("work".into())), "tui-work");
}

#[test]
fn resumes_last_session_or_most_recent_active_tui_session() {
    let sessions = json!({
        "items": [
            {"id": "tui-old", "archived": false, "updated": 10},
            {"id": "tui-recent", "archived": false, "updated": 20},
            {"id": "tui-archived", "archived": true, "updated": 30},
            {"id": "other", "archived": false, "updated": 40}
        ]
    });

    assert_eq!(super::resume_session_id(&sessions, Some("tui-old")), "tui-old");
    assert_eq!(super::resume_session_id(&sessions, Some("tui-missing")), "tui-recent");
}

#[test]
fn defaults_when_no_active_tui_session_exists() {
    let sessions = json!({
        "items": [
            {"id": "tui-archived", "archived": true, "updated": 30},
            {"id": "other", "archived": false, "updated": 40}
        ]
    });

    assert_eq!(super::resume_session_id(&sessions, Some("tui-archived")), "tui-default");
}

#[test]
fn does_not_assume_a_provider_model_by_default() {
    assert_eq!(super::DEFAULT_MODEL, "default");
}

#[test]
fn suggests_model_selection_only_for_model_errors() {
    assert!(super::invalid_model_error("Invalid model: gpt-missing"));
    assert!(super::invalid_model_error("model not found"));

    assert!(!super::invalid_model_error(
        "runtimeWorkspaceRoots requires experimentalApi capability"
    ));
}

#[test]
fn parses_multiple_and_all_session_targets_with_confirmation() {
    let targets = super::parse_session_targets("one two-three", false).unwrap();

    assert_eq!(targets.ids, ["one", "two-three"]);
    assert!(!targets.all);
    assert!(!targets.confirmed);

    let targets = super::parse_session_targets("--all -y", true).unwrap();

    assert!(targets.all);
    assert!(targets.confirmed);

    let targets = super::parse_session_targets("one --deep --yes", true).unwrap();

    assert!(targets.deep);
    assert!(targets.confirmed);
    assert!(super::parse_session_targets("--all one", true).is_err());
    assert!(super::parse_session_targets("one one", true).is_err());
    assert!(super::parse_session_targets("-y", true).is_err());
    assert!(super::parse_session_targets("-y", false).is_err());
    assert!(super::parse_session_targets("one --deep", false).is_err());
}

#[tokio::test]
async fn bulk_session_actions_preserve_the_active_session() {
    let targets = super::parse_session_targets("--all", false).unwrap();

    let result =
        super::apply_session_action("/tmp", "archive", targets, "tui-other", mock_control).await;

    assert_eq!(result, "Archived session saved.");

    let targets = super::parse_session_targets("--all -y", true).unwrap();

    let result =
        super::apply_session_action("/tmp", "delete", targets, "tui-saved", mock_control).await;

    assert_eq!(result, "No sessions were deleted.\nKept active session saved.");
}

#[tokio::test]
async fn deep_session_delete_removes_matching_local_fallback() {
    let root = std::env::temp_dir().join(format!("krabb-tui-deep-delete-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);
    let home = root.to_string_lossy().into_owned();

    super::offline::control(&home, "session.new", json!({"id": "tui-first", "model": "test"}))
        .await
        .unwrap();

    super::offline::control(&home, "session.new", json!({"id": "tui-second", "model": "test"}))
        .await
        .unwrap();

    let targets = super::parse_session_targets("first --deep -y", true).unwrap();

    let result =
        super::apply_session_action(&home, "delete", targets, "tui-active", mock_deep_delete).await;

    assert_eq!(result, "Deleted session first.");

    assert!(
        super::offline::control(&home, "session.get", json!({"id": "tui-first"})).await.is_err()
    );

    assert!(
        super::offline::control(&home, "session.get", json!({"id": "tui-second"})).await.is_ok()
    );

    let targets = super::parse_session_targets("second -y", true).unwrap();

    let result =
        super::apply_session_action(&home, "delete", targets, "tui-active", mock_control).await;

    assert_eq!(result, "Deleted session second.");

    assert!(
        super::offline::control(&home, "session.get", json!({"id": "tui-second"})).await.is_ok()
    );

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn rejects_invalid_one_shot_and_session_options() {
    assert!(super::parse_options(&["--once".into()]).is_err());
    assert!(super::parse_options(&["--once".into(), "  ".into()]).is_err());
    assert!(super::parse_options(&["--session".into(), "Bad_ID".into()]).is_err());
    assert!(super::parse_options(&["--bogus".into()]).is_err());
}

#[test]
fn validates_model_ids_and_only_lists_available_commands() {
    assert!(super::valid_model("provider/model-2.1"));
    assert!(!super::valid_model("two models"));
    assert!(!super::valid_model(""));

    let basic = super::command_help("missing-home", false, false);

    assert!(basic.contains("/statusline"));
    assert!(basic.contains("/session help"));
    assert!(!basic.contains("/compact"));
    assert!(!basic.contains("/model [id]"));
    assert!(!basic.contains("/deliveries"));
    assert!(basic.contains("Plugin commands run in the terminal as krabb <command>."));
    assert!(basic.contains("Page Up and Page Down scroll the conversation"));
    assert!(basic.contains("Ctrl+O starts a new line, as do Shift+Enter and Alt+Enter"));

    let description_columns = basic
        .lines()
        .filter_map(|line| {
            if line.contains("Set this session's workspace folder.")
                || line.contains("Choose the statusline details.")
            {
                line.find("Set this").or_else(|| line.find("Choose"))
            } else {
                None
            }
        })
        .collect::<Vec<_>>();

    assert_eq!(description_columns.len(), 2);
    assert_eq!(description_columns[0], description_columns[1]);

    let model_commands = super::command_help("missing-home", true, false);

    assert!(model_commands.contains("/model set <id>"));
    assert!(model_commands.contains("/compact"));
    assert!(model_commands.contains("/plugin <page>"));
    assert!(model_commands.lines().all(|line| !line.contains('|')), "{model_commands}");
    assert!(model_commands.contains("Conditional Commands:"));
    assert!(model_commands.contains("\n\nPlugin commands run in the terminal"));
    assert!(!model_commands.contains("`krabb"));
    assert!(super::model_help().contains("/model list"));

    let sessions = super::session_help();

    assert!(sessions.contains("/session archive <id>..."));
    assert!(sessions.contains("/session archive --all"));
    assert!(sessions.contains("/session unarchive --all"));
    assert!(sessions.contains("/session rename <new-id>"));
    assert!(sessions.contains("/session delete <id>... [-y] [--deep]"));
    assert!(sessions.contains("/session delete --all [-y] [--deep]"));
    assert!(sessions.contains("--deep also deletes their data."));
    assert!(sessions.contains("/new <id>"));
    assert!(!sessions.contains("/sessions"));

    let aligned_columns = [
        "List sessions, 10 per page, active first, then recent.",
        "Delete sessions for good; --deep also deletes their data.",
    ]
    .map(|description| sessions.lines().find_map(|line| line.find(description)).unwrap());

    assert_eq!(aligned_columns[0], aligned_columns[1]);
}

#[test]
fn conditional_command_descriptions_share_one_indented_column() {
    let rows = super::format_help_rows(&[
        ("/schedule add <timing> <text>", "Manage the selected model."),
        ("/approval", "Show when Krabb asks before acting."),
        ("/approvals", "List actions waiting for approval."),
    ]);

    let descriptions = [
        "Manage the selected model.",
        "Show when Krabb asks before acting.",
        "List actions waiting for approval.",
    ];

    let description_columns = rows
        .lines()
        .zip(descriptions)
        .map(|(line, description)| line.find(description).unwrap())
        .collect::<Vec<_>>();

    assert_eq!(description_columns[0], description_columns[1]);
    assert_eq!(description_columns[1], description_columns[2]);
}

#[test]
fn detects_only_installed_plugin_capabilities() {
    let root = std::env::temp_dir().join(format!("krabb-tui-capability-{}", std::process::id()));

    let plugin = root.join("plugins/scheduler");
    let binary = krabb_core::plugin::binary_name("scheduler");

    std::fs::create_dir_all(plugin.join("bin")).unwrap();
    std::fs::write(plugin.join("krabb-plugin.toml"), "capabilities = ['scheduler']\n").unwrap();
    std::fs::write(plugin.join("bin").join(binary), "test").unwrap();

    let memory = root.join("plugins/memory");
    let memory_binary = krabb_core::plugin::binary_name("memory");

    std::fs::create_dir_all(memory.join("bin")).unwrap();
    std::fs::write(memory.join("krabb-plugin.toml"), "capabilities = ['memory']\n").unwrap();

    std::fs::write(memory.join("bin").join(memory_binary), "test").unwrap();

    assert!(super::has_capability(root.to_str().unwrap(), "scheduler"));
    assert!(super::has_capability(root.to_str().unwrap(), "memory"));

    let help = super::command_help(root.to_str().unwrap(), true, true);

    assert!(help.contains("/memory"));
    assert!(!help.contains("/memory <"));

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn one_shot_replies_cannot_drive_the_terminal() {
    assert_eq!(printable("one\n\ttwo\r\n"), "one\n\ttwo\n");
    assert_eq!(printable("a\u{1b}]52;c;eA==\u{7}b"), "a\u{fffd}]52;c;eA==\u{fffd}b");
}
