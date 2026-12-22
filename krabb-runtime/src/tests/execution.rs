use super::*;

#[cfg(unix)]
#[tokio::test]
async fn schedule_controls_bind_trusted_callers_after_auto_and_prompt_approval() {
    let script = r#"
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p')
    case "$line" in
        *'"method":"hello"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"protocol":{"major":0,"minor":1},"id":"scheduler","version":"0.1.0","capabilities":["scheduler"]}}' ;;
        *'"method":"shutdown"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"ok":true}}'; exit 0 ;;
        *) printf '%s\n' "$line" >> "$1"; printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"error":{"code":-32601,"message":"method not found"}}' ;;
    esac
done
"#;

    let root = test_root("schedule-control-identity");

    fs::create_dir_all(&root).unwrap();

    let calls = root.join("calls.jsonl");

    let scheduler = Process::start_with("sh", ["-c", script, "scheduler", calls.to_str().unwrap()])
        .await
        .unwrap();

    let plugins = registry([scheduler]).await;

    approvals::approving_channels(&plugins).await;

    for channel in ["telegram", "cli", "tui"] {
        for mode in [
            super::super::ApprovalMode::Off,
            super::super::ApprovalMode::Auto,
            super::super::ApprovalMode::Prompt,
        ] {
            for action in ["pause", "cancel", "resume", "run", "retry", "update"] {
                fs::write(&calls, "").unwrap();
                let sessions = Arc::new(Mutex::new(
                    super::super::state::Store::load(
                        root.join(format!("sessions-{channel}-{mode:?}-{action}.json")),
                    )
                    .unwrap(),
                ));

                sessions.lock().unwrap().ensure("owner-session", "test").unwrap();
                sessions.lock().unwrap().reserve("owner-session", "turn".into()).unwrap();
                let approvals = Arc::new(super::super::AsyncMutex::new(
                    super::super::approval::Gate::new().unwrap(),
                ));

                let (notices, mut events) = tokio::sync::mpsc::channel(1);
                let name = format!("schedule_{action}");
                let mut expected = serde_json::json!({
                    "id": 1, "page": null,
                    "caller": {
                        "channel": channel, "chat": "owner-chat", "thread": "topic",
                        "session": "owner-session",
                        "source": super::super::sharing::principal(channel),
                        "access": super::super::sharing::access(
                            &plugins.config,
                            &super::super::sharing::principal(channel),
                            "owner-session",
                            super::super::sharing::Data::Schedules,
                            super::super::sharing::Visibility::Integration,
                        )
                        .unwrap()
                    }
                });

                if action == "update" {
                    expected["destinations"] = serde_json::json!([
                        {"channel":"telegram","chat":"123","private":true,"thread":null},
                        {"channel":"discord","chat":"456","private":false,"thread":null}
                    ]);
                }

                let mut failed_tool = None;
                let operation = super::super::execute_tool(
                    &plugins,
                    1,
                    &name,
                    serde_json::json!({
                        "id": 1, "caller": {"channel": "cli"},
                        "destinations": expected["destinations"], "approved": true,
                        "context": {"origin": {"chat": "foreign"}}, "action": "approve"
                    }),
                    "codex",
                    "test",
                    mode,
                    approvals.clone(),
                    channel,
                    "owner-chat",
                    Some("topic"),
                    "owner-session",
                    &sessions,
                    None,
                    false,
                    true,
                    false,
                    notices,
                    tokio::time::Instant::now() + std::time::Duration::from_secs(5),
                    &mut failed_tool,
                    None,
                    None,
                    0,
                );

                let review = async {
                    if mode != super::super::ApprovalMode::Prompt {
                        return;
                    }

                    assert!(matches!(
                        events.recv().await.unwrap(),
                        super::super::StreamNotice::Approval { .. }
                    ));

                    assert!(fs::read_to_string(&calls).unwrap().is_empty());
                    let mut gate = approvals.lock().await;
                    let pending = gate.list().unwrap();

                    assert_eq!(pending[0].target.args, expected);
                    assert_eq!(gate.resolve_local(&pending[0].id, true), Some(true));
                };

                let (result, ()) =
                    tokio::time::timeout(PATIENCE, async { tokio::join!(operation, review) })
                        .await
                        .unwrap();

                let recorded = fs::read_to_string(&calls).unwrap();

                if mode == super::super::ApprovalMode::Off {
                    assert!(result.unwrap_err().to_string().contains("blocks mutating tools"));
                    assert!(recorded.is_empty());
                    continue;
                }

                assert!(result.unwrap_err().to_string().contains("method not found"));
                let requests: Vec<serde_json::Value> =
                    recorded.lines().map(|line| serde_json::from_str(line).unwrap()).collect();

                assert_eq!(requests.len(), 1, "Never fall back to unscoped control");
                let method = if action == "cancel" { "remove" } else { action };

                expected["action"] = serde_json::json!(method);
                expected.as_object_mut().unwrap().remove("page");

                if action == "update" {
                    expected["approved"] = serde_json::json!(true);
                }

                assert_eq!(requests[0]["method"], "control");

                assert_eq!(requests[0]["params"], expected);
            }
        }
    }

    stop_registry(&plugins).await;

    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn schedule_proposals_obey_approval_and_bind_execution_context() {
    let script = r#"
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p')
    case "$line" in
        *'"method":"hello"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"protocol":{"major":0,"minor":1},"id":"scheduler","version":"0.1.0","capabilities":["scheduler"]}}' ;;
        *'"method":"add"'*'"activate":true'*'"repeat":300'*) printf '%s\n' "$line" >> "$1"; printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"id":1,"due":1790000000,"zone":"UTC","repeat":300,"retries":0,"status":"active"}}' ;;
        *'"method":"add"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"error":{"code":-32000,"message":"Activation was missing."}}' ;;
        *'"method":"shutdown"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"ok":true}}'; exit 0 ;;
    esac
done
"#;

    for (mode, decision, capabilities) in [
        (super::super::ApprovalMode::Off, false, true),
        (super::super::ApprovalMode::Prompt, false, true),
        (super::super::ApprovalMode::Prompt, true, true),
        (super::super::ApprovalMode::Prompt, true, false),
        (super::super::ApprovalMode::Auto, true, true),
    ] {
        let root = test_root("schedule-explicit-authorization");
        fs::create_dir_all(&root).unwrap();
        let calls = root.join("adds.jsonl");
        let scheduler =
            Process::start_with("sh", ["-c", script, "scheduler", calls.to_str().unwrap()])
                .await
                .unwrap();
        let plugins = registry([scheduler]).await;
        let sessions = Arc::new(Mutex::new(
            super::super::state::Store::load(root.join("sessions.json")).unwrap(),
        ));
        {
            let mut store = sessions.lock().unwrap();
            store.create("tui-default", "test").unwrap();
            store
                .begin(
                    "tui-default",
                    super::super::Message {
                        id: "user-message".into(),
                        session: "tui-default".into(),
                        role: super::super::Role::User,
                        sender: None,
                        content: vec![super::super::Content::Text {
                            text: "read the project notes".into(),
                        }],
                    },
                )
                .unwrap();
        }

        let approvals =
            Arc::new(super::super::AsyncMutex::new(super::super::approval::Gate::new().unwrap()));
        let (notices, mut events) = tokio::sync::mpsc::channel(1);
        let mut failed_tool = None;
        let arguments = serde_json::json!({
            "instruction": "write a daily report",
            "delay_seconds": 10,
            "repeat_seconds": 300,
            "context": {"shell": true, "tools": true},
            "at": 1790000000,
            "zone": "Europe/Rome",
            "repeat": 5,
            "message_destination": {
                "channel": "telegram", "chat": "12345", "private": true
            }
        });

        let mut expected = arguments.clone();

        for key in ["message_destination", "at", "zone", "repeat"] {
            expected.as_object_mut().unwrap().remove(key);
        }

        expected["context"] = serde_json::json!({
            "provider": "codex", "model": "test", "workspace": root.display().to_string(),
            "origin": {
                "channel": "tui", "chat": "tui-default", "thread": null,
                "session": "tui-default", "private": true, "sender": null, "roles": []
            },

            "message_destination": arguments["message_destination"],
            "tools": capabilities, "shell": capabilities
        });

        expected["context"]["origin"]["source"] = serde_json::json!("clients.tui");
        expected["context"]["message_destination"]["thread"] = serde_json::Value::Null;
        let operation = super::super::execute_tool(
            &plugins,
            1,
            "schedule_propose",
            arguments,
            "codex",
            "test",
            mode,
            approvals.clone(),
            "tui",
            "tui-default",
            None,
            "tui-default",
            &sessions,
            Some(&root),
            capabilities,
            true,
            capabilities,
            notices,
            tokio::time::Instant::now() + std::time::Duration::from_secs(5),
            &mut failed_tool,
            None,
            None,
            0,
        );
        let review = async {
            if mode != super::super::ApprovalMode::Prompt {
                return;
            }

            let notice = events.recv().await.unwrap();
            let super::super::StreamNotice::Approval { text, .. } = notice else {
                panic!("Expected schedule approval");
            };

            assert!(text.contains(&format!(
                "Unattended workspace tools: {capabilities}, shell: {capabilities}"
            )));

            assert!(text.contains("chat 12345"));
            assert!(!calls.exists(), "No executable task may exist before approval");
            let mut gate = approvals.lock().await;
            let pending = gate.list().unwrap();

            assert_eq!(pending.len(), 1);
            assert_eq!(pending[0].target.tool, "schedule_propose");
            assert_eq!(pending[0].target.args, expected);
            assert_eq!(gate.resolve_local(&pending[0].id, decision), Some(decision));
        };

        let (output, ()) =
            tokio::time::timeout(PATIENCE, async { tokio::join!(operation, review) })
                .await
                .unwrap();

        if decision {
            let output = output.unwrap();

            assert!(output.contains(" is active."));
            assert!(output.contains("Frequency: every 5 minutes"));
            let added: serde_json::Value =
                serde_json::from_str(&fs::read_to_string(&calls).unwrap()).unwrap();

            assert_eq!(added["params"]["context"], expected["context"]);
            assert_eq!(added["params"]["instruction"], expected["instruction"]);
            assert_eq!(added["params"]["repeat"], 300);
            assert!(added["params"].get("at").is_none());
            assert!(added["params"].get("zone").is_none());
            assert_eq!(added["params"]["activate"], true);
            assert_eq!(sessions.lock().unwrap().sessions["tui-default"].phase, "unsafe");
        } else {
            if mode == super::super::ApprovalMode::Off {
                assert!(output.unwrap_err().to_string().contains("blocks mutating tools"));
            } else {
                assert!(output.unwrap().contains("denied"));
            }

            assert!(!calls.exists(), "Rejected proposals must never reach the scheduler");
            assert_ne!(sessions.lock().unwrap().sessions["tui-default"].phase, "unsafe");
        }

        assert!(events.try_recv().is_err());
        stop_registry(&plugins).await;
        let _ = fs::remove_dir_all(root);
    }
}

#[tokio::test]
async fn execute_tool_rejects_shell_when_turn_permission_is_disabled() {
    let sessions = Arc::new(Mutex::new(super::super::state::Store::default()));

    let mut failed_tool = None;

    let result = super::super::execute_tool(
        &Plugins::default(),
        1,
        "shell_run",
        serde_json::json!({"command": "true"}),
        "codex",
        "test",
        super::super::ApprovalMode::Auto,
        Arc::new(super::super::AsyncMutex::new(super::super::approval::Gate::new().unwrap())),
        "scheduler",
        "42",
        None,
        "schedule-42",
        &sessions,
        None,
        true,
        false,
        false,
        tokio::sync::mpsc::channel(1).0,
        tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        &mut failed_tool,
        None,
        Some(9),
        0,
    )
    .await;

    assert_eq!(
        result.unwrap_err().to_string(),
        "Shell access is not authorized for this turn. Fix: `krabb config set \
         channels.scheduler.shell=true --force`."
    );
}

#[tokio::test]
async fn authorized_schedule_proposals_fail_when_the_scheduler_is_missing() {
    let sessions = Arc::new(Mutex::new(super::super::state::Store::default()));

    sessions.lock().unwrap().ensure("tui-default", "test").unwrap();
    sessions.lock().unwrap().reserve("tui-default", "turn".into()).unwrap();

    let mut failed_tool = None;
    let notices = tokio::sync::mpsc::channel(1).0;

    let result = super::super::execute_tool(
        &Plugins::default(),
        1,
        "schedule_propose",
        serde_json::json!({"instruction":"say hello", "delay_seconds":10}),
        "codex",
        "test",
        super::super::ApprovalMode::Auto,
        Arc::new(super::super::AsyncMutex::new(super::super::approval::Gate::new().unwrap())),
        "tui",
        "tui-default",
        None,
        "tui-default",
        &sessions,
        None,
        false,
        true,
        false,
        notices,
        tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        &mut failed_tool,
        None,
        None,
        0,
    )
    .await;

    let error = result.unwrap_err().to_string();

    assert!(error.contains("scheduler plugin is not installed"), "{error}");
}

#[test]
fn runs_only_one_mutating_tool_from_each_model_response() {
    let mut events = vec![
        super::super::Event::Tool {
            name: "file_read".into(),
            args: serde_json::json!({"path": "note.txt"}),
            id: None,
            thought_signature: None,
        },
        super::super::Event::Tool {
            name: "file_write".into(),
            args: serde_json::json!({"path": "note.txt", "text": "updated"}),
            id: None,
            thought_signature: None,
        },
        super::super::Event::Tool {
            name: "shell_run".into(),
            args: serde_json::json!({"command": "touch note.txt"}),
            id: None,
            thought_signature: None,
        },
    ];

    super::super::keep_one_mutation(&mut events);

    assert_eq!(events.len(), 2);

    assert!(
        matches!(events.last(), Some(super::super::Event::Tool { name, .. }) if name == "file_write")
    );
}

#[test]
fn output_tokens_count_payloads_rather_than_their_debug_form() {
    let text = "a".repeat(300);

    let tool = super::super::Event::Tool {
        name: "write".into(),
        args: serde_json::json!({"text": text}),
        id: Some("call-1".into()),
        thought_signature: Some("x".repeat(4_000)),
    };

    assert_eq!(super::super::output_tokens(&super::super::Event::Text { text: text.clone() }), 100);
    assert_eq!(super::super::output_tokens(&tool), 2 + 2 + 100 + 4 + krabb_core::context::OVERHEAD);
    assert_eq!(super::super::output_tokens(&super::super::Event::Error { message: text }), 0);
}

#[test]
fn large_tui_file_writes_get_a_marked_preview_and_keep_their_full_text() {
    let page = (0..2_000).map(|line| format!("<p>Line {line}</p>")).collect::<Vec<_>>().join("\n");
    let args = serde_json::json!({"path": "report.html", "text": page});

    let arguments = super::super::approval_display("file_write", &args, "tui").unwrap();
    let shown = super::super::approval_view("file_write", &args, "tui");
    let text = super::super::approval_message("file_write", &args, &shown, None);

    assert!(arguments.contains("report.html"));
    assert!(arguments.contains(&format!("[{} bytes, 2000 lines;", page.len())));
    assert!(arguments.contains("<p>Line 0</p>"));
    assert!(arguments.contains("<p>Line 1999</p>"));
    assert!(arguments.contains("lines omitted …]"));
    assert!(text.len() <= super::super::APPROVAL_TEXT_LIMIT);
    assert_eq!(args["text"], page);

    let small = serde_json::json!({"path": "note.txt", "text": "hello"});

    assert_eq!(super::super::approval_view("file_write", &small, "tui"), small);

    for (name, channel) in [("file_write", "telegram"), ("file_patch", "tui")] {
        assert_eq!(super::super::approval_view(name, &args, channel), args);
        assert!(super::super::approval_display(name, &args, channel).is_err());
    }

    let quoted = serde_json::json!({"path": "a", "text": "\"".repeat(20_000)});
    let shown = super::super::approval_view("file_write", &quoted, "tui");

    assert!(
        super::super::approval_message("file_write", &quoted, &shown, None).len()
            <= super::super::APPROVAL_TEXT_LIMIT
    );

    let escapes = serde_json::json!({"path": "a", "text": "\u{1}".repeat(5_000)});
    let arguments = super::super::approval_display("file_write", &escapes, "tui").unwrap();
    let shown = super::super::approval_view("file_write", &escapes, "tui");

    assert!(arguments.contains("\\u0001\\u0001"));

    assert!(
        super::super::approval_message("file_write", &escapes, &shown, None).len()
            <= super::super::APPROVAL_TEXT_LIMIT
    );

    let forged = serde_json::json!({"path": "a.html\nArguments: {}"});

    assert!(
        super::super::approval_text("file_write", &forged, None)
            .starts_with("Write the file “a.html\\nArguments: {}” (0 lines, 0 bytes).")
    );
}

#[test]
fn prepares_approval_text_and_channel_requests() {
    let text = |name: &str, args: serde_json::Value| super::super::approval_text(name, &args, None);

    let steer = text("task_steer", serde_json::json!({"id":"task-1", "instruction":"Use v2."}));

    assert!(
        steer.starts_with("Steer the task task-1 with the instruction: “Use v2.”.\n"),
        "{steer}"
    );

    assert!(
        text("task_extend", serde_json::json!({"id":"task-1", "minutes":30}))
            .starts_with("Extend the task task-1 by 30 minutes.\n")
    );

    assert!(
        text("memory_remember", serde_json::json!({"key": "name"}))
            .starts_with("Save the memory name.\n")
    );

    assert!(text("file_patch", serde_json::json!({"text": "diff"})).contains("4 bytes"));

    assert_eq!(
        text("git_run", serde_json::json!({"args": ["-C", "repo", "push", "origin"]})),
        "Run a Git command. It changes the repository, uses the network, and may run \
            repository-configured programs.\n\n```\ngit -C repo push origin\n```"
    );

    assert_eq!(
        text("file_read", serde_json::json!({})),
        "Run the file_read tool.\n\n```\nfile_read\n```"
    );

    assert!(
        text("task_pause", serde_json::json!({"id":"task-1"}))
            .starts_with("Pause the task task-1.\n")
    );

    let telegram = super::super::approval_params(
        "telegram",
        "7",
        Some("9"),
        "Clean up\n\n```\nrm -rf build\n```",
        "allow",
        "deny",
        None,
    )
    .unwrap();

    assert_eq!(telegram["chat"], 7);
    assert_eq!(telegram["thread"], "9");
    assert_eq!(telegram["text"], "Clean up\n\n│ rm -rf build");
    assert_eq!(telegram["markdown"], "Clean up\n\n```\nrm -rf build\n```");

    assert!(
        super::super::approval_params("telegram", "bad", None, "Approve?", "a", "d", None).is_err()
    );

    let discord = super::super::approval_params(
        "discord",
        "channel",
        Some("thread"),
        "Approve?",
        "allow",
        "deny",
        None,
    )
    .unwrap();

    assert_eq!(discord["channel"], "channel");
    assert!(discord.get("thread").is_none());

    assert!(
        super::super::approval_params("other", "room", None, "Approve?", "a", "d", None).is_err()
    );
}
