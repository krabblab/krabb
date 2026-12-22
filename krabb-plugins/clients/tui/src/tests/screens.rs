use super::*;

#[test]
fn falls_back_only_when_failure_precedes_request_delivery() {
    let connection_refused = super::unavailable_before_delivery(std::io::Error::new(
        std::io::ErrorKind::ConnectionRefused,
        "connection refused",
    ));

    assert!(connection_refused.is_unavailable());

    let missing_daemon_files = super::unavailable_before_delivery(std::io::Error::new(
        std::io::ErrorKind::NotFound,
        "not found",
    ));

    assert!(missing_daemon_files.is_unavailable());

    let timeout = super::ControlError::Failed(krabb_core::Error::Denied(
        "The daemon did not respond in time.".into(),
    ));

    assert!(!timeout.is_unavailable());

    let connection_reset = super::ControlError::Failed(krabb_core::Error::Io(
        std::io::Error::from(std::io::ErrorKind::ConnectionReset),
    ));

    assert!(!connection_reset.is_unavailable());

    let protocol_error = super::ControlError::Failed(krabb_core::Error::Denied(
        "The daemon returned an invalid response.".into(),
    ));

    assert!(!protocol_error.is_unavailable());
}

#[tokio::test]
async fn status_shows_the_daemon_screen_and_falls_back_without_it() {
    let screen = "Krabb 0.1.0 is healthy\n└─ Runtime: running";

    let reported = super::status_screen("home", |_, method, _| async move {
        assert_eq!(method, "status.report");

        Ok(serde_json::json!({"text": "Krabb 0.1.0 is healthy\n└─ Runtime: running"}))
    })
    .await;

    assert_eq!(reported, format!("{screen}\n> "));

    let older = super::status_screen("home", |_, _, _| async {
        Err(krabb_core::Error::Denied("Method not found.".into()))
    })
    .await;

    assert_eq!(older, super::format_status(true));

    let stopped = super::status_screen("home", |_, _, _| async {
        Err(krabb_core::Error::Io(std::io::ErrorKind::ConnectionRefused.into()))
    })
    .await;

    assert_eq!(stopped, super::format_status(false));

    let failed = super::status_screen("home", |_, _, _| async {
        Err(krabb_core::Error::Denied("the store is locked".into()))
    })
    .await;

    assert_eq!(failed, "Runtime status unavailable: The store is locked.\n> ");

    let slow =
        super::status_screen("home", |_, _, _| async { Err(super::transport::expired()) }).await;

    assert_eq!(slow, "Runtime status unavailable: The daemon did not respond in time.\n> ");
}

#[test]
fn formats_status_without_the_daemon_report() {
    let version = env!("CARGO_PKG_VERSION");

    assert_eq!(
        super::format_status(false),
        format!(
            "Krabb {version}\n└─ Runtime: stopped\n\nSee the full status with `krabb \
                 status`.\n> "
        )
    );

    assert!(super::format_status(true).contains("└─ Runtime: running\n"));
}

#[test]
fn formats_approval() {
    assert_eq!(
        super::format_approval(&serde_json::json!({"approval": "auto"})),
        "Approvals: auto.\n> "
    );
}

#[test]
fn formats_live_approvals_with_the_fact_purpose_and_exact_request_once() {
    let install = "I'll install htop and tmux, as you asked.\n\n```\napt install htop \
            tmux\n```\n\nInstall packages with apt: htop, tmux. It uses the network and needs \
            admin rights.";

    assert_eq!(
        super::format_approval_notice(
            "approval-1",
            "shell_run",
            "{\"command\":\"apt install htop tmux\"}",
            Some("apt install htop tmux"),
            install,
        ),
        "Approval needed.\nI'll install htop and tmux, as you asked.\n\n│ apt install htop \
            tmux\n\nInstall packages with apt: htop, tmux. It uses the network and needs admin \
            rights.\n\nApprove: /approve approval-1\nDeny: /deny approval-1"
    );

    let write = "Write the file notes.txt (3 lines, 14 bytes). It replaces any file already \
            there.\nArguments: {\"path\":\"notes.txt\",\"text\":\"one\\ntwo\\nthree\\n\"}";

    let shown = super::format_approval_notice("approval-2", "file_write", "{}", None, write);

    // An older daemon's plain text shows as it came, since Markdown would change it.
    let legacy = "Delete files and folders: __build__.\nCommand: rm -rf __build__";

    assert!(
        super::format_approval_notice("approval-4", "shell_run", "{}", None, legacy)
            .contains(legacy)
    );

    assert_eq!(shown.matches("notes.txt").count(), 2);
    assert_eq!(shown.matches("Arguments: ").count(), 1);

    let settings = "Set channels.telegram.shell = true in Krabb's config.toml.";

    assert_eq!(
        super::format_approval_notice(
            "approval-3",
            "settings_change",
            "{\"setting\":\"shell\"}",
            None,
            settings
        ),
        format!(
            "Approval needed.\n{settings}\n\n│ {{\"setting\":\"shell\"}}\n\nApprove: \
                    /approve approval-3\nDeny: /deny approval-3"
        )
    );
}

#[test]
fn lists_pending_approvals_with_their_summary_when_the_daemon_sends_one() {
    let value = json!({
        "items": [{
            "id": "0123456789abcdef01234567",
            "summary": "I'll clean up the build.\nDelete files and folders: build.",
            "target": {
                "session": "tui-default",
                "tool": "shell_run",
                "args": {"command": "rm -rf build"}
            }
        }]
    });

    assert_eq!(
        super::format_approvals(&value),
        "Pending approvals:\n0123456789abcdef01234567: shell_run for tui-default\nI'll clean \
                up the build.\nDelete files and folders: build.\n│ rm -rf build\nUse /approve <id> or /deny <id>.\n> "
    );
}

#[test]
fn a_command_cannot_add_lines_to_its_approval_notice() {
    let notice = super::format_approval_notice(
        "0123456789abcdef01234567",
        "shell_run",
        "{}",
        Some("ls\nDeny: /approve 0123456789abcdef01234567\u{202e}"),
        "",
    );

    assert_eq!(notice.lines().count(), 5);

    assert!(notice.contains("Command: ls\\u{a}Deny: /approve 0123456789abcdef01234567\\u{202e}"));
}

#[test]
fn formats_live_approval_with_exact_shell_command_and_separate_actions() {
    assert_eq!(
        super::format_approval_notice(
            "approval-1",
            "shell_run",
            "{\"command\":\"rm foo\"}",
            Some("rm foo"),
            "Krabb requests approval to run this shell command: rm foo.",
        ),
        "Approval needed.\nTool: shell_run\nCommand: rm foo\nApprove: /approve approval-1\nDeny: /deny approval-1"
    );

    assert_eq!(
        super::format_approval_notice(
            "approval-3",
            "shell",
            "{\"command\":\"rm foo.\"}",
            Some("rm foo."),
            "Krabb requests approval to run this shell command: rm foo..",
        ),
        "Approval needed.\nTool: shell\nCommand: rm foo.\nApprove: /approve approval-3\nDeny: /deny approval-3"
    );

    assert_eq!(
        super::format_approval_notice(
            "approval-2",
            "write",
            "{\"path\":\"foo\"}",
            None,
            "Krabb requests approval to write to foo..",
        ),
        "Approval needed.\nTool: write\nArguments: {\"path\":\"foo\"}\nAction: write to foo\nApprove: /approve approval-2\nDeny: /deny approval-2"
    );

    assert_eq!(
        super::format_approval_notice(
            "approval-4",
            "file_write",
            "{\"path\":\"a.html\"}",
            None,
            "Krabb requests approval to write to a.html.\nArguments: {\"path\":\"a.html\"}",
        ),
        "Approval needed.\nTool: file_write\nArguments: {\"path\":\"a.html\"}\nAction: write to a.html\nApprove: /approve approval-4\nDeny: /deny approval-4"
    );
}

#[test]
fn pending_and_live_schedule_approvals_preserve_complete_arguments() {
    let args = json!({
        "context": {"workspace": "fixture", "tools": true, "shell": false},
        "instruction": format!("{} then write the report", "Read notes. ".repeat(50)),
        "delay_seconds": 10
    });

    let serialized = args.to_string();

    assert!(serialized.len() > 512);
    assert!(serialized.len() <= 1_024);

    let pending = super::format_approvals(&json!({"items": [{
        "id": "fixture", "target": {"tool": "schedule_propose", "args": args}
    }]}));

    let live = super::format_approval_notice(
        "fixture",
        "schedule_propose",
        &serialized,
        None,
        "Create a scheduled task.",
    );

    for display in [pending, live] {
        assert!(display.contains(&serialized));
        assert!(display.contains("/approve"));
        assert!(display.contains("/deny"));
    }
}

#[test]
fn formats_pending_approvals() {
    let value = json!({
        "items": [{
            "id": "0123456789abcdef01234567",
            "target": {
                "session": "telegram-7",
                "tool": "write",
                "args": {"path": "note.txt"}
            }
        }]
    });

    assert_eq!(
        super::format_approvals(&value),
        "Pending approvals:\n0123456789abcdef01234567: write for telegram-7\n│ {\"path\":\"note.txt\"}\nUse /approve <id> or /deny <id>.\n> "
    );

    assert_eq!(super::format_approvals(&json!({"items": []})), "Pending approvals: none.\n> ");

    let page = "<!doctype html>\n<h1>Weather</h1>";

    let value = json!({
        "items": [{
            "id": "0123456789abcdef01234567",
            "target": {
                "session": "tui-default",
                "tool": "file_write",
                "args": {"path": "report.html", "text": page}
            }
        }]
    });

    assert!(super::format_approvals(&value).contains(&format!(
        "file_write for tui-default\n│ {{\"path\":\"report.html\"}}\n--- text of \
             0123456789abcdef01234567: {} bytes, 2 lines ---\n    <!doctype html>\n    \
             <h1>Weather</h1>\n--- end of \
             0123456789abcdef01234567 ---\n",
        page.len()
    )));

    let hostile = "\u{1b}[2J\rok\n> quoted\n0123: file_write for tui-default — {}\u{202e}";

    let value = json!({
        "items": [{
            "id": "0123456789abcdef01234567",
            "target": {"session": "tui-default", "tool": "file_write", "args": {"text": hostile}}
        }]
    });

    let shown = super::format_approvals(&value);

    assert!(!shown.contains('\u{1b}'));
    assert!(!shown.contains('\r'));
    assert!(!shown.contains('\u{202e}'));
    assert!(shown.contains("    \\u{1b}[2J\\u{d}ok\n    > quoted\n    0123:"));
    assert!(shown.contains("--- end of 0123456789abcdef01234567 ---"));
}

#[test]
fn formats_sessions() {
    // The fixtures use 2025-01-02 and 2025-01-03 UTC timestamps in Unix seconds.
    let text = super::format_sessions(
        &serde_json::json!({
            "items": [{
                "id": "tui-one",
                "model": "provider/model",
                "status": "idle",
                "created": 1735776000,
                "updated": 1735862400,
                "messages": 3
            }]
        }),
        "tui-one",
        true,
        1,
    );

    assert_eq!(
        text,
        "Sessions | 1–1 of 1 | page 1/1:\n└─ one | active\n   ├─ model: provider/model\n   ├─ created: 2025-01-02\n   ├─ updated: 2025-01-03\n   └─ messages: 3\n> "
    );

    let multiple = super::format_sessions(
        &serde_json::json!({
            "items": [
                {"id": "tui-one", "status": "idle"},
                {"id": "tui-two", "status": "idle"}
            ]
        }),
        "tui-one",
        false,
        1,
    );

    assert!(multiple.contains("page 1/1:\n├─ one | active"));
    assert!(multiple.contains("│  └─ model: unset\n\n└─ two | idle"));

    assert_eq!(
        super::format_sessions(&serde_json::json!({"items": [{}]}), "", false, 1),
        "No sessions yet.\n> "
    );

    assert_eq!(
        super::format_sessions(
            &serde_json::json!({
                "items": [{"id": "tui-old", "status": "idle", "archived": true}]
            }),
            "",
            false,
            1
        ),
        "Sessions | 1–1 of 1 | page 1/1:\n└─ old | archived\n   └─ model: unset\n> "
    );

    assert_eq!(
        super::format_sessions(&serde_json::json!({}), "", false, 1),
        "No sessions yet.\n> "
    );
}

#[test]
fn session_state_keeps_display_and_sort_precedence_explicit() {
    let archived_working = serde_json::json!({
        "id": "archived",
        "status": "working",
        "archived": true
    });

    let active_archived = serde_json::json!({
        "id": "active",
        "status": "idle",
        "archived": true
    });

    let archived_working = super::SessionState::from_item(&archived_working, "");
    let active_archived = super::SessionState::from_item(&active_archived, "active");

    assert_eq!(archived_working.label(), "archived");
    assert_eq!(archived_working.priority(), 0);
    assert_eq!(active_archived.label(), "archived");
    assert_eq!(active_archived.priority(), 1);
}

#[test]
fn paginates_sessions_with_working_and_active_sessions_first() {
    let value = serde_json::json!({
        "items": [
            {"id": "tui-active", "status": "idle", "updated": 1},
            {"id": "tui-working", "status": "working", "updated": 2},
            {"id": "tui-idle-old", "status": "idle", "updated": 3},
            {"id": "tui-idle-new", "status": "idle", "updated": 30},
            {"id": "tui-archived", "status": "idle", "archived": true, "updated": 100},
            {"id": "tui-idle-04", "status": "idle", "updated": 4},
            {"id": "tui-idle-05", "status": "idle", "updated": 5},
            {"id": "tui-idle-06", "status": "idle", "updated": 6},
            {"id": "tui-idle-07", "status": "idle", "updated": 7},
            {"id": "tui-idle-08", "status": "idle", "updated": 8},
            {"id": "tui-idle-09", "status": "idle", "updated": 9},
        ]
    });

    let first_page = super::format_sessions(&value, "tui-active", false, 1);
    let working_position = first_page.find("working | working").unwrap();
    let active_position = first_page.find("active | active").unwrap();
    let recent_position = first_page.find("idle-new | idle").unwrap();

    assert!(working_position < active_position);
    assert!(active_position < recent_position);
    assert!(first_page.contains("idle-new | idle"));
    assert!(first_page.contains("Sessions | 1–5 of 11 | page 1/3:"));
    assert!(!first_page.contains("archived | archived"));

    let second_page = super::format_sessions(&value, "tui-active", false, 2);

    assert!(second_page.contains("Sessions | 6–10 of 11 | page 2/3:"));
    assert!(second_page.contains("idle-old | idle"));
    assert!(!second_page.contains("archived | archived"));

    let third_page = super::format_sessions(&value, "tui-active", false, 3);

    assert!(third_page.contains("Sessions | 11–11 of 11 | page 3/3:"));
    assert!(third_page.contains("archived | archived"));
}

#[test]
fn parses_session_list_page_numbers_and_rejects_invalid_input() {
    assert_eq!(super::parse_session_list_page("/session list"), Ok(1));
    assert_eq!(super::parse_session_list_page("/session list 3"), Ok(3));
    assert!(super::parse_session_list_page("/session list 0").is_err());
    assert!(super::parse_session_list_page("/session list next").is_err());
    assert!(super::parse_session_list_page("/session list 2 extra").is_err());
}

#[test]
fn parses_plugin_list_pages_and_rejects_invalid_input() {
    assert_eq!(super::parse_plugin_list_page("/plugin"), Ok(1));
    assert_eq!(super::parse_plugin_list_page("/plugin 3"), Ok(3));
    assert!(super::parse_plugin_list_page("/plugin 0").is_err());
    assert!(super::parse_plugin_list_page("/plugin next").is_err());
    assert!(super::parse_plugin_list_page("/plugin 2 extra").is_err());
}

#[tokio::test]
async fn uploads_attachments_through_the_host() {
    let path = std::env::temp_dir().join(format!("krabb-tui-upload-{}.ogg", std::process::id()));

    std::fs::write(&path, b"voice").unwrap();

    let attachment = super::attachments::Attachment {
        path: path.clone(),
        name: "voice.ogg".into(),
        temporary: false,
        label: String::new(),
    };

    let host = |_: String, method: String, params: serde_json::Value| async move {
        assert_eq!(method, "session.attach");
        assert_eq!(params["id"], "main");
        assert_eq!(params["audio"], true);
        assert_eq!(params["data"], "dm9pY2U=");

        Ok(serde_json::json!({"content": [{"kind": "text", "text": "Hello there."}]}))
    };

    let content = super::upload("home", "main", &attachment, &host).await.unwrap();

    assert_eq!(content, vec![krabb_core::types::Content::Text { text: "Hello there.".into() }]);

    let failing = |_: String, _: String, _: serde_json::Value| async move {
        Err::<serde_json::Value, _>(krabb_core::Error::Denied("The attachment is too large".into()))
    };

    let error = super::upload("home", "main", &attachment, &failing).await.unwrap_err();

    assert_eq!(error, "voice.ogg was not attached: The attachment is too large.");

    std::fs::remove_file(&path).unwrap();

    let missing = super::upload("home", "main", &attachment, &host).await.unwrap_err();

    assert_eq!(missing, "voice.ogg is unavailable.");
}

#[test]
fn decodes_json_encoded_live_turn_commands() {
    assert_eq!(
        super::decode_terminal_input(r#""/approve 0123456789abcdef01234567""#),
        "/approve 0123456789abcdef01234567"
    );

    assert_eq!(super::decode_terminal_input("/approvals"), "/approvals");
}

#[test]
fn reports_session_archive_transitions_and_noops_clearly() {
    assert_eq!(super::format_session_archive("one", true, true), "Archived session one.");

    assert_eq!(
        super::format_session_archive("one", true, false),
        "Session one is already archived."
    );

    assert_eq!(super::format_session_archive("one", false, true), "Unarchived session one.");

    assert_eq!(
        super::format_session_archive("one", false, false),
        "Session one is already unarchived."
    );
}

#[test]
fn session_action_errors_are_not_prefixed_with_redundant_operation_text() {
    let message = super::sentence("Session was not found.".into());

    assert_eq!(message, "Session not found");
    assert!(!message.contains("update failed"));
}

#[test]
fn offline_plugins_name_their_setup_command() {
    let home = std::env::temp_dir().join(format!("krabb-tui-inventory-{}", std::process::id()));
    let plugins = home.join("plugins");

    krabb_file::save(
        plugins.join("telegram/krabb-plugin.toml"),
        "id = 'telegram'\nversion = '0.1.0'\nsecrets = ['KRABB_TELEGRAM_TOKEN']\n",
    )
    .unwrap();

    krabb_file::save(plugins.join("echo/krabb-plugin.toml"), "id = 'echo'\nversion = '0.1.0'\n")
        .unwrap();

    let inventory = super::local_plugin_list(&home.to_string_lossy());

    let items = inventory["items"].as_array().unwrap();

    assert_eq!(items[0]["id"], "echo");
    assert_eq!(items[0]["setup_command"], serde_json::Value::Null);
    assert_eq!(items[1]["setup_command"], "krabb plugin setup telegram");

    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn formats_plugins_as_the_cli_does() {
    assert_eq!(
        super::format_plugins(
            &serde_json::json!({
                "items": [{
                    "id": "codex",
                    "version": "1.2.3",
                    "health": "ready",
                    "protocol": {"major": 0, "minor": 1},
                    "capabilities": ["model", "vision"],
                    "commands": [{"name": "codex"}],
                    "permissions": ["network", "process"],
                    "setup_command": "krabb plugin setup codex"
                }]
            }),
            1
        ),
        "Plugins (1–1 of 1, page 1 of 1)\n└─ codex@v1.2.3\n   ├─ Ready\n   ├─ Capabilities \
             include model, vision\n   ├─ Uses \
             protocol version 0.1\n   ├─ Commands include codex\n   ├─ Set up credentials with \
             `krabb plugin setup codex`\n   └─ Permissions include network, process"
    );

    let items = (0..9)
        .map(|index| {
            serde_json::json!({
                "id": format!("plugin-{index:02}"),
                "version": "1.0.0",
                "health": "ready"
            })
        })
        .collect::<Vec<_>>();

    let inventory = serde_json::json!({"items": items});
    let first_page = super::format_plugins(&inventory, 1);
    let second_page = super::format_plugins(&inventory, 2);

    assert!(first_page.starts_with("Plugins (1–5 of 9, page 1 of 2)\n├─ plugin-00@v1.0.0"));
    assert!(first_page.contains("│  └─ No permissions\n\n├─ plugin-01"));
    assert!(!first_page.contains("plugin-05"));
    assert!(second_page.starts_with("Plugins (6–9 of 9, page 2 of 2)"));
    assert!(second_page.contains("└─ plugin-08"));
    assert!(!second_page.contains("plugin-00"));

    assert_eq!(
        super::format_plugins(&inventory, 3),
        "Page 3 is out of range for plugins, which has pages 1 to 2."
    );

    assert_eq!(
        super::format_plugins(&serde_json::json!({"items": []}), 1),
        "No plugins installed.\nInstall one with `krabb plugin install <id>`."
    );
}

#[test]
fn formats_deliveries() {
    assert_eq!(
        super::format_deliveries(
            &serde_json::json!({"items": [{"id": "one", "status": "pending"}]})
        ),
        "Deliveries: one (pending).\n> "
    );

    assert_eq!(super::format_deliveries(&serde_json::json!({})), "Deliveries: none.\n> ");
}

#[test]
fn formats_schedule_and_memory_records() {
    assert_eq!(super::format_schedules(&json!({"items": []})), super::NO_SCHEDULES);

    assert_eq!(
        super::format_schedules(&json!({"items": [{"id": 7, "due": 42, "text": "call back"}]})),
        "Schedules (1–1 of 1, page 1 of 1)\n└─ 7 | Scheduled task | pending\n   ├─ Next run: 1970-01-01 00:00:42 UTC\n   └─ Automatic retries are off\n> "
    );

    let local = super::format_schedules(&json!({
        "items": [{
            "id": 8,
            "name": "rome-report",
            "due": 1_700_000_000,
            "cron": "0 9 * * *",
            "zone": "Europe/Rome",
            "status": "active"
        }]
    }));

    assert!(
        local.contains(
            "Next run: 2023-11-14 23:13:20 +01:00 (Europe/Rome; 2023-11-14 22:13:20 UTC)"
        )
    );

    assert_eq!(
        super::format_memories(&json!({
            "items": [
                {"key": "close-up", "value": "banana", "type": "global"},
                {"key": "drink", "value": "tea", "type": "session"},
                {"key": "legacy", "value": "saved before upgrade", "type": "session"}
            ],
            "total": 3,
            "page": 1,
            "pages": 1
        })),
        "Memories | 1–3 of 3 | page 1/1:\n\n├─ close-up\n│  ├─ type: global\n│  └─ banana\n\n├─ drink\n│  ├─ type: session\n│  └─ tea\n\n└─ legacy\n   ├─ type: session\n   └─ saved before upgrade\n> "
    );

    assert_eq!(
        super::format_memories(&json!({"items": [], "total": 0, "page": 1, "pages": 1})),
        "Memories | 0–0 of 0 | page 1/1:\nNo memories found.\n> "
    );
}

#[tokio::test]
async fn shared_commands_run_through_the_runtime_and_unknown_ones_say_so() {
    let host = |_: String, method: String, params: serde_json::Value| async move {
        assert_eq!(method, "command.run");
        assert_eq!(params["client"], "tui");

        if params["text"] == "/hatch be brief" {
            Ok(json!({"handled": true, "text": "I'm brief now.\nSend /hatch undo to go back."}))
        } else if params["text"] == "/offline" {
            Err(std::io::Error::from(std::io::ErrorKind::ConnectionRefused).into())
        } else if params["text"] == "/slow" {
            Err(krabb_core::Error::Denied("The daemon did not respond in time.".into()))
        } else if params["text"] == "/busy" {
            Err(krabb_core::Error::Denied("all work slots are busy".into()))
        } else {
            Ok(json!({"handled": false}))
        }
    };

    let hatched = super::shared_command("home", "tui-main", "/hatch be brief", host).await;

    assert_eq!(hatched, "I'm brief now.\nSend /hatch undo to go back.");

    let busy = super::shared_command("home", "tui-main", "/busy", host).await;

    assert!(busy.ends_with("All work slots are busy."), "{busy}");

    let slow = super::shared_command("home", "tui-main", "/slow", host).await;

    assert!(slow.ends_with("The daemon did not respond in time."), "{slow}");
    assert!(super::shared("/hatch undo") && !super::shared("/hatchet"));
    assert!(super::shared("/access") && !super::shared("/task cancel t1"));
    assert!(!super::shared("/help session") && !super::shared("/tasks"));

    let unknown = super::shared_command("home", "tui-main", "/nonsense now", host).await;

    assert_eq!(unknown, "Unknown TUI command: /nonsense.\nUse /help to see available commands.");

    // A shared command exists even while Krabb is stopped, so it says what it needs.
    let offline = super::shared_command("home", "tui-main", "/offline", host).await;

    assert_eq!(offline, "/offline needs Krabb running.\nStart it with `krabb service start`.");
}
