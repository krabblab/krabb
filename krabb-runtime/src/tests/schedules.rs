use super::*;

#[test]
fn schedule_list_shows_pending_state_and_exact_utc_time() {
    let output = super::super::format_schedule_list(&serde_json::json!({
        "items": [{
            "id": 7,
            "name": "Backup",
            "status": "pending",
            "due": 1_700_000_000,
            "text": "create a backup",
        }]
    }));

    assert_eq!(
        output,
        "Schedules (1–1 of 1, page 1 of 1)\n└─ 7 | Backup | pending\n   ├─ Next run: 2023-11-14 22:13:20 UTC\n   └─ Automatic retries are off"
    );

    assert_eq!(
        super::super::format_schedule_list(&serde_json::json!({"items": []})),
        "No schedules yet.\nAdd one with `krabb schedule add`, or ask your Krabb to schedule a task."
    );

    let local = super::super::format_schedule_list(&serde_json::json!({
        "items": [{
            "id": 8,
            "name": "rome-report",
            "status": "active",
            "due": 1_700_000_000,
            "cron": "0 9 * * *",
            "zone": "Europe/Rome"
        }]
    }));

    assert!(
        local.contains(
            "Next run: 2023-11-14 23:13:20 +01:00 (Europe/Rome; 2023-11-14 22:13:20 UTC)"
        )
    );
}

#[test]
fn schedule_list_shows_retry_progress_and_manual_runs() {
    let output = super::super::format_schedule_list(&serde_json::json!({
        "items": [{
            "id": 8,
            "name": "send-report",
            "status": "active",
            "due": 1_700_000_000,
            "text": "send report",
            "attempts": 2,
            "retries": 3,
            "retry_at": 1_700_000_010,
            "run_requested": true,
            "pause_requested": true,
            "last_outcome": "retrying",
            "last_result": "RETRYABLE: Provider is temporarily unavailable."
        }]
    }));

    assert!(output.contains("A manual run is queued"));

    assert!(
        output.contains(
            "Pause requested, and the current run will finish before the schedule pauses"
        )
    );

    assert!(output.contains("Automatic retries: 1 of 3 used"));
    assert!(output.contains("Next retry: 2023-11-14 22:13:30 UTC"));
    assert!(output.contains("Last result: failed, retry queued, details in"));
    assert!(output.contains("krabb schedule history send-report"));
    assert!(!output.contains("Provider is temporarily unavailable"));
}

#[test]
fn schedule_list_shows_fixed_repeat_intervals() {
    let output = super::super::format_schedule_list(&serde_json::json!({
        "items": [{
            "id": 9,
            "status": "active",
            "due": 1_700_000_000,
            "repeat": 300,
            "text": "check the backup"
        }]
    }));

    assert!(output.contains("Repeats every 5 minutes"));
}

#[test]
fn schedule_list_shows_continue_after_retries_policy() {
    let output = super::super::format_schedule_list(&serde_json::json!({
        "items": [{
            "id": 10,
            "status": "active",
            "due": 1_700_000_000,
            "repeat": 300,
            "on_failure": "continue",
            "text": "check the backup"
        }]
    }));

    assert!(output.contains("Continues after failed occurrences"));
}

#[test]
fn scheduled_turn_tracks_tool_errors_even_when_the_model_can_continue() {
    let failures = Arc::new(Mutex::new(Vec::new()));

    let failed = super::super::track_scheduled_tool_response(
        super::super::Response::fail(1, -32000, "The file operation failed."),
        Some(&failures),
    );

    let corrected = super::super::track_scheduled_tool_response(
        super::super::Response::fail(
            3,
            super::super::WRONG_ARGUMENTS,
            "Tool arguments are invalid.",
        ),
        Some(&failures),
    );

    let succeeded = super::super::track_scheduled_tool_response(
        super::super::Response::ok(2, serde_json::json!({"text": "Read completed."})),
        Some(&failures),
    );

    assert_eq!(failed.error.unwrap().message, "The file operation failed.");
    assert!(succeeded.error.is_none());
    assert!(corrected.error.is_some());
    assert_eq!(failures.lock().unwrap().as_slice(), ["The file operation failed."]);
}

#[test]
fn schedule_notices_distinguish_continue_from_pause() {
    assert_eq!(
        super::super::scheduled_result_heading("continuing"),
        "Scheduled task failed, next run remains active"
    );

    // A repeating schedule stays active after a run that worked, which is not a pause.

    assert_eq!(super::super::scheduled_result_heading("active"), "Scheduled task completed");
    assert_eq!(super::super::scheduled_result_heading("paused"), "Scheduled task paused");
}

#[cfg(unix)]
#[tokio::test]
async fn pending_schedule_reports_are_recovered_and_acknowledged() {
    let root = test_root("scheduled-report-recovery");
    let home = root.join("home");
    let acknowledgement = root.join("acknowledged");

    fs::create_dir_all(home.join("data/sessions")).unwrap();
    fs::create_dir_all(home.join("logs/schedules")).unwrap();

    let script = r#"
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p')
    case "$line" in
        *'"method":"hello"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"protocol":{"major":0,"minor":1},"id":"scheduler","version":"0.1.0","capabilities":["scheduler"]}}' ;;
        *'"method":"reports"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"items":[{"id":7,"run_id":9,"context":{"origin":{"channel":"tui","session":"origin"}},"finish":{"status":"completed","success":true,"finished_at":1700000000,"result":"Recovered result."}},{"id":8,"run_id":10,"context":{"origin":{"channel":"tui","session":"deleted"}},"finish":{"status":"completed","success":true,"finished_at":1700000001,"result":"Destination deleted."}}]}}' ;;
        *'"method":"report"'*) printf '%s\n' "$line" >> "ACKNOWLEDGEMENT"; printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"reported":true}}' ;;
        *'"method":"shutdown"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"ok":true}}'; exit 0 ;;
    esac
done
"#;

    let script = script.replace("ACKNOWLEDGEMENT", &acknowledgement.display().to_string());
    let scheduler = Process::start_with("sh", ["-c", &script]).await.unwrap();
    let plugins = registry([scheduler]).await;

    let mut store =
        super::super::state::Store::load(home.join("data/sessions/index.json")).unwrap();

    store.create("origin", "model").unwrap();

    let sessions = Arc::new(Mutex::new(store));
    let stop = Stop::new();
    let mut call = 1;

    super::super::process_pending_schedule_reports(&plugins, &sessions, &home, &stop, &mut call)
        .await;

    let messages = sessions.lock().unwrap().sessions["origin"].messages.clone();

    assert!(messages.iter().any(|message| {
        message.id == "schedule-notice-at-1700000000000-7-9"
                && message.content.iter().any(|content| {
                    matches!(content, Content::Text { text } if text.contains("Recovered result."))
                })
    }));

    assert!(acknowledgement.is_file());
    assert_eq!(fs::read_to_string(&acknowledgement).unwrap().lines().count(), 2);

    let missing_destination_log =
        fs::read_to_string(home.join("logs/schedules/schedule-8.jsonl")).unwrap();

    assert_eq!(missing_destination_log.lines().count(), 1);

    stop_registry(&plugins).await;

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn skipped_schedule_falls_back_when_scheduler_has_no_reports_method() {
    let root = test_root("scheduled-legacy-skip");
    let home = root.join("home");

    fs::create_dir_all(home.join("data/sessions")).unwrap();

    let script = r#"
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p')
    case "$line" in
        *'"method":"hello"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"protocol":{"major":0,"minor":1},"id":"scheduler","version":"0.1.0","capabilities":["scheduler"]}}' ;;
        *'"method":"reports"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"error":{"code":-32601,"message":"method not found"}}' ;;
        *'"method":"shutdown"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"ok":true}}'; exit 0 ;;
    esac
done
"#;

    let scheduler = Process::start_with("sh", ["-c", script]).await.unwrap();
    let plugins = registry([scheduler]).await;

    let mut store =
        super::super::state::Store::load(home.join("data/sessions/index.json")).unwrap();

    store.create("origin", "model").unwrap();

    let sessions = Arc::new(Mutex::new(store));
    let stop = Stop::new();
    let mut call = 1;

    let task = serde_json::json!({
        "id": 17,
        "name": "legacy-task",
        "skipped": true,
        "skipped_at": 1_700_000_000,
        "context": {"origin": {"channel": "tui", "session": "origin"}}
    });

    super::super::process_skipped_schedule(&plugins, &sessions, &home, &task, &stop, &mut call)
        .await;

    let messages = sessions.lock().unwrap().sessions["origin"].messages.clone();

    assert!(messages.iter().any(|message| {
            message.id == "schedule-notice-at-1700000000000-17-0"
                && message.content.iter().any(|content| {
                    matches!(content, Content::Text { text } if text.contains("skipped because the daemon was offline"))
                })
        }));

    let history = fs::read_to_string(home.join("logs/schedules/legacy-task-17.jsonl")).unwrap();

    assert!(history.contains("\"status\":\"skipped\""));

    stop_registry(&plugins).await;

    let _ = fs::remove_dir_all(root);
}

#[test]
fn scheduled_tui_results_remain_non_system_in_later_turns() {
    let root = test_root("scheduled-tui-notice");

    fs::create_dir_all(&root).unwrap();

    let mut store = super::super::state::Store::load(root.join("sessions.json")).unwrap();

    store.create("origin", "model").unwrap();

    let sessions = Arc::new(Mutex::new(store));

    let task = serde_json::json!({
        "context": {
            "origin": {
                "channel": "tui",
                "session": "origin"
            }
        }
    });

    assert_eq!(
        super::super::report_scheduled_result(
            &root,
            &task,
            7,
            Some(9),
            Some(1_700_000_000),
            "completed",
            "DONE: Finished.",
            &sessions
        ),
        super::super::ScheduleReportOutcome::Delivered
    );

    assert_eq!(
        super::super::report_scheduled_result(
            &root,
            &task,
            7,
            Some(9),
            Some(1_700_000_000),
            "completed",
            "DONE: Finished.",
            &sessions
        ),
        super::super::ScheduleReportOutcome::Delivered
    );

    assert_eq!(
        super::super::report_scheduled_result(
            &root,
            &task,
            8,
            Some(10),
            None,
            "completed",
            "Legacy scheduler report.",
            &sessions
        ),
        super::super::ScheduleReportOutcome::Delivered
    );

    let history = sessions.lock().unwrap().sessions["origin"].messages.clone();

    assert_eq!(
        history
            .iter()
            .filter(|message| message.id == "schedule-notice-at-1700000000000-7-9")
            .count(),
        1
    );

    assert!(history.iter().any(|message| message.id == "schedule-notice-8-10"));

    let messages = turn_messages("origin", &Config::default(), &root, history);
    let notice = messages.iter().find(|message| message.id.starts_with("schedule-notice-"));

    assert_eq!(notice.unwrap().role, Role::Assistant);

    drop(sessions);

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
/// Runs one conversation turn against a provider whose `generate` prints GENERATE, and
/// returns the reply with the notices the turn sent.
#[cfg(unix)]
async fn provider_turn(label: &str, generate: &str) -> (String, Vec<String>) {
    let provider_script = format!(
        r#"
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p')
    case "$line" in
        *'"method":"hello"'*) printf '%s\n' '{{"jsonrpc":"2.0","id":'"$id"',"result":{{"protocol":{{"major":0,"minor":1}},"id":"codex","version":"0.1.0","capabilities":["model"]}}}}' ;;
        *'"method":"generate"'*)
{generate}
            ;;
        *'"method":"shutdown"'*) printf '%s\n' '{{"jsonrpc":"2.0","id":'"$id"',"result":{{"ok":true}}}}'; exit 0 ;;
    esac
done
"#
    );

    let provider = Process::start_with("sh", ["-c", provider_script.as_str()]).await.unwrap();
    let plugins = registry([provider]).await;
    let provider = plugins.get("codex").await.unwrap();
    let root = test_root(label);

    fs::create_dir_all(&root).unwrap();

    let sessions =
        Arc::new(Mutex::new(super::super::state::Store::load(root.join("sessions.json")).unwrap()));

    sessions.lock().unwrap().ensure("plan", "test").unwrap();

    let stop = Stop::new();
    let mut call = 1;
    let mut failed_tool = None;
    let (notices, mut events) = tokio::sync::mpsc::channel(32);

    let seen = tokio::spawn(async move {
        let mut seen = Vec::new();

        while let Some(notice) = events.recv().await {
            seen.push(match notice {
                super::super::StreamNotice::Text(text) => format!("text: {text}"),
                super::super::StreamNotice::Tool(name) => format!("tool: {name}"),
                super::super::StreamNotice::Progress(text) => format!("progress: {text}"),
                _ => "other".into(),
            });
        }

        seen
    });

    let reply = answer(
        &provider,
        &plugins,
        "test",
        vec![Message {
            id: "user".into(),
            session: "plan".into(),
            role: Role::User,
            sender: Some("tui".into()),
            content: vec![Content::Text { text: "Why did the build fail?".into() }],
        }],
        "plan",
        "tui",
        "plan",
        None,
        &sessions,
        Some(&root),
        &root,
        true,
        false,
        false,
        super::super::ApprovalMode::Auto,
        Arc::new(super::super::AsyncMutex::new(super::super::approval::Gate::new().unwrap())),
        &Cancellation::new(),
        &stop,
        tokio::time::Instant::now() + super::super::TURN_LIMIT,
        &mut call,
        &mut failed_tool,
        None,
        notices,
        None,
        None,
        None,
    )
    .await
    .unwrap();

    let seen = seen.await.unwrap();

    stop_registry(&plugins).await;

    let _ = fs::remove_dir_all(root);

    (reply.text.clone(), seen)
}

#[cfg(unix)]
#[tokio::test]
async fn an_acknowledgement_replaces_the_text_a_provider_streamed_before_it() {
    let generate = r#"
            printf '%s\n' '{"jsonrpc":"2.0","method":"event","params":{"event":{"kind":"text","text":"Let me look at the logs."}}}'
            printf '%s\n' '{"jsonrpc":"2.0","id":77,"method":"host/tool","params":{"name":"task_classify","args":{"kind":"thoughtful","message":"I will check the logs."}}}'
            IFS= read -r tool_reply
            printf '%s\n' '{"jsonrpc":"2.0","method":"event","params":{"event":{"kind":"text","text":"The disk is full."}}}'
            printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"text":"Let me look at the logs.\n\nThe disk is full.","stop":"stop"}}'
"#;

    let (reply, seen) = provider_turn("acknowledged-preamble", generate).await;

    assert_eq!(reply, "The disk is full.");
    assert!(seen.contains(&"progress: I will check the logs.".to_owned()));

    // The acknowledgement goes out while earlier text may still be on its way, so only the
    // draft's end is ordered against the text.
    let stream = seen.iter().filter(|notice| !notice.starts_with("progress")).collect::<Vec<_>>();

    assert_eq!(
        stream,
        ["text: Let me look at the logs.", "tool: task_classify", "text: The disk is full."]
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_provider_cannot_mark_an_acknowledgement_itself() {
    let generate = r#"
            printf '%s\n' '{"jsonrpc":"2.0","method":"event","params":{"event":{"kind":"text","text":"Let me look at the logs."}}}'
            printf '%s\n' '{"jsonrpc":"2.0","method":"krabb/acknowledged","params":null}'
            printf '%s\n' '{"jsonrpc":"2.0","method":"event","params":{"event":{"kind":"text","text":"The disk is full."}}}'
            printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"text":"Let me look at the logs.\n\nThe disk is full.","stop":"stop"}}'
"#;

    let (reply, seen) = provider_turn("forged-acknowledgement", generate).await;

    assert_eq!(reply, "Let me look at the logs.\n\nThe disk is full.");
    assert_eq!(seen, ["text: Let me look at the logs.", "text: The disk is full."]);
}

#[test]
fn schedule_add_parses_bounded_retries_and_missed_policy() {
    let root = test_root("schedule-add-options");

    fs::create_dir_all(&root).unwrap();

    let (params, instruction) = super::super::parse_schedule_add(
        &[
            "--after".into(),
            "300".into(),
            "--retries".into(),
            "2".into(),
            "--every".into(),
            "300".into(),
            "--on-failure".into(),
            "continue".into(),
            "back up the workspace".into(),
        ],
        &root,
    )
    .unwrap();

    assert_eq!(params["retries"], 2);
    assert_eq!(params["on_failure"], "continue");
    assert_eq!(instruction, "back up the workspace");
    assert!(params["context"]["provider"].is_null());
    assert!(params["context"]["model"].is_null());
    assert_eq!(params["context"]["shell"], false);
    assert!(params["context"]["message_destination"].is_null());

    let (messaging, _) = super::super::parse_schedule_add(
        &[
            "--after".into(),
            "300".into(),
            "--message-channel".into(),
            "telegram".into(),
            "--message-chat".into(),
            "12345".into(),
            "--message-kind".into(),
            "private".into(),
            "--message-thread".into(),
            "topic-1".into(),
            "send the report".into(),
        ],
        &root,
    )
    .unwrap();

    assert_eq!(
        messaging["context"]["message_destination"],
        serde_json::json!({
            "channel": "telegram",
            "chat": "12345",
            "private": true,
            "thread": "topic-1"
        })
    );

    let (tui_message, _) = super::super::parse_schedule_add(
        &["--after".into(), "5m".into(), "ping me on default tui chat".into()],
        &root,
    )
    .unwrap();

    assert_eq!(
        tui_message["context"]["message_destination"],
        serde_json::json!({
            "channel": "tui",
            "chat": "tui-default",
            "private": false,
            "thread": null
        })
    );

    let (named_tui_message, _) = super::super::parse_schedule_add(
        &[
            "--after".into(),
            "5m".into(),
            "--message-channel".into(),
            "tui".into(),
            "--message-chat".into(),
            "tui-default".into(),
            "--message-kind".into(),
            "group".into(),
            "say hello".into(),
        ],
        &root,
    )
    .unwrap();

    assert_eq!(named_tui_message["context"]["message_destination"]["channel"], "tui");

    assert!(!super::super::valid_schedule_name("my schedule"));
    assert!(super::super::valid_schedule_name("mighty-raccoon"));

    for args in [
        vec![
            "--after".into(),
            "300".into(),
            "--message-channel".into(),
            "telegram".into(),
            "send the report".into(),
        ],
        vec![
            "--after".into(),
            "300".into(),
            "--message-channel".into(),
            "telegram".into(),
            "--message-chat".into(),
            "12345".into(),
            "--message-kind".into(),
            "direct".into(),
            "send the report".into(),
        ],
        vec![
            "--after".into(),
            "300".into(),
            "--message-thread".into(),
            "topic-1".into(),
            "send the report".into(),
        ],
        vec![
            "--after".into(),
            "300".into(),
            "--message-channel".into(),
            "telegram".into(),
            "--message-chat".into(),
            "12345".into(),
            "--message-kind".into(),
            "private".into(),
            "--message-thread".into(),
            " ".into(),
            "send the report".into(),
        ],
    ] {
        assert!(super::super::parse_schedule_add(&args, &root).is_err());
    }

    fs::write(root.join("config.toml"), "[clients.tui]\nshell = true\n").unwrap();

    let (without_shell, _) = super::super::parse_schedule_add(
        &["--after".into(), "300".into(), "run a workspace task".into()],
        &root,
    )
    .unwrap();

    assert_eq!(without_shell["context"]["shell"], false);

    let shell_root = test_root("schedule-add-shell");

    let binary =
        shell_root.join("plugins/tools/bin").join(krabb_core::plugin::binary_name("tools"));

    fs::create_dir_all(binary.parent().unwrap()).unwrap();
    fs::write(&binary, "test plugin binary").unwrap();

    fs::write(
        shell_root.join("plugins.lock"),
        serde_json::json!({
            "plugins": {
                "tools": {
                    "source": "local",
                    "version": "0.1.0",
                    "protocol": {"major": 0, "minor": 1},
                    "capabilities": ["tool"]
                }
            }
        })
        .to_string(),
    )
    .unwrap();

    assert!(
        super::super::parse_schedule_add(
            &["--after".into(), "300".into(), "--shell".into(), "run backup".into()],
            &shell_root,
        )
        .is_err()
    );

    fs::write(shell_root.join("config.toml"), "[clients.tui]\nshell = true\n").unwrap();

    let (shell, _) = super::super::parse_schedule_add(
        &["--after".into(), "300".into(), "--shell".into(), "run a local backup".into()],
        &shell_root,
    )
    .unwrap();

    assert_eq!(shell["context"]["tools"], true);
    assert_eq!(shell["context"]["shell"], true);

    assert!(
        super::super::parse_schedule_add(
            &["--after".into(), "300".into(), "--shell".into(), "run backup".into()],
            &root,
        )
        .is_err()
    );

    let _ = fs::remove_dir_all(shell_root);

    let (interval, _) = super::super::parse_schedule_add(
        &["--every".into(), "300".into(), "--after".into(), "60".into(), "check the backup".into()],
        &root,
    )
    .unwrap();

    assert_eq!(interval["delay"], 60);
    assert_eq!(interval["repeat"], 300);

    let (interval_start, _) = super::super::parse_schedule_add(
        &["--every".into(), "300".into(), "check the backup".into()],
        &root,
    )
    .unwrap();

    assert_eq!(interval_start["delay"], 300);
    assert_eq!(interval_start["repeat"], 300);

    let run_at = "2099-10-20T09:00:00+02:00".parse::<jiff::Timestamp>().unwrap();

    let (exact, _) = super::super::parse_schedule_add(
        &[
            "--at".into(),
            run_at.to_string(),
            "--missed".into(),
            "replay".into(),
            "send the report".into(),
        ],
        &root,
    )
    .unwrap();

    assert_eq!(exact["at"], run_at.as_second() as u64);
    assert_eq!(exact["missed"], "replay");

    let (local, _) = super::super::parse_schedule_add(
        &[
            "--at".into(),
            "2099-10-20 09:00".into(),
            "--timezone".into(),
            "UTC".into(),
            "--provider".into(),
            "codex".into(),
            "--model".into(),
            "gpt-6-luna".into(),
            "send the report".into(),
        ],
        &root,
    )
    .unwrap();

    assert_eq!(
        local["at"],
        "2099-10-20T09:00:00Z".parse::<jiff::Timestamp>().unwrap().as_second() as u64
    );

    assert!(
        super::super::parse_schedule_add(
            &[
                "--cron".into(),
                "0 9 * * *".into(),
                "--timezone".into(),
                "Europe/Rome".into(),
                "--missed".into(),
                "replay".into(),
                "--retries".into(),
                "6".into(),
                "check".into(),
            ],
            &root,
        )
        .is_err()
    );

    assert!(
        super::super::parse_schedule_add(
            &[
                "--after".into(),
                "300".into(),
                "--on-failure".into(),
                "continue".into(),
                "one-time task".into(),
            ],
            &root,
        )
        .is_err()
    );

    let _ = fs::remove_dir_all(root);
}

#[test]
fn schedule_add_accepts_named_human_durations_and_options_after_instruction() {
    let root = test_root("schedule-add-human-duration");

    fs::create_dir_all(&root).unwrap();

    let args = [
        "run a backup".into(),
        "--after".into(),
        "1m30s".into(),
        "--every".into(),
        "1mo".into(),
        "--provider".into(),
        "codex".into(),
        "--model".into(),
        "gpt-6-luna".into(),
        "--name".into(),
        "Backup".into(),
    ];

    let (params, instruction) = super::super::parse_schedule_add(&args, &root).unwrap();

    assert_eq!(instruction, "run a backup");
    assert_eq!(params["delay"], 90);
    assert_eq!(params["repeat"], 2_592_000);
    assert_eq!(params["context"]["provider"], "codex");
    assert_eq!(params["context"]["model"], "gpt-6-luna");
    assert_eq!(params["name"], "Backup");

    let month = super::super::parse_schedule_add(
        &["--after".into(), "1 month".into(), "wait one month".into()],
        &root,
    )
    .unwrap();

    assert_eq!(month.0["delay"], 2_592_000);

    let missing_model = super::super::parse_schedule_add(
        &["--after".into(), "5m".into(), "--provider".into(), "codex".into(), "run a check".into()],
        &root,
    )
    .unwrap();

    assert!(missing_model.0["context"].get("model").is_none());

    let missing_provider = super::super::parse_schedule_add(
        &[
            "--after".into(),
            "5m".into(),
            "--model".into(),
            "gpt-6-luna".into(),
            "run a check".into(),
        ],
        &root,
    )
    .unwrap();

    assert!(missing_provider.0["context"].get("provider").is_none());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn captured_model_selection_is_stored_in_schedule_context() {
    let mut context = serde_json::json!({"workspace": "/workspace"});

    super::super::capture_model_selection(
        &mut context,
        Some("anthropic".into()),
        Some("sonnet".into()),
    );

    assert_eq!(context["provider"], "anthropic");
    assert_eq!(context["model"], "sonnet");
    assert_eq!(context["workspace"], "/workspace");

    super::super::capture_model_selection(&mut context, None, None);

    assert_eq!(context["provider"], "anthropic");
    assert_eq!(context["model"], "sonnet");
}

#[test]
fn session_model_uses_the_requested_or_configured_model() {
    let configured = std::env::var("KRABB_MODEL").unwrap_or_else(|_| "default".into());

    let root = test_root("session-defaults");

    assert_eq!(super::super::session_model(None, &root).unwrap(), configured);
    assert_eq!(super::super::session_model(Some("explicit".into()), &root).unwrap(), "explicit");
}

#[test]
fn scheduled_policy_explores_the_machine_only_with_enabled_shell_access() {
    let workspace = Path::new("/home/airscript/repos/personal/krabb");
    let origin = &serde_json::json!({"channel": "cli", "session": ""});
    let confined = super::super::scheduled_policy(workspace, origin, false);

    assert!(confined.contains("captured workspace root is /home/airscript/repos/personal/krabb"));

    assert!(confined.contains("Shell access is unavailable"));
    assert!(!confined.contains("explore the daemon machine"));

    let host_discovery = super::super::scheduled_policy(workspace, origin, true);

    assert!(host_discovery.contains("explore the daemon machine"));
    assert!(host_discovery.contains("folder, file, or binary"));
    assert!(host_discovery.contains("read-only discovery commands"));
    assert!(host_discovery.contains("search by name across other readable locations"));

    assert!(
        host_discovery
            .contains("unless the scheduled instruction explicitly requests that specific change")
    );

    assert!(host_discovery.contains("do not read credentials"));
    assert!(host_discovery.contains("do not append its name again"));
}

#[test]
fn cli_schedule_workspace_is_canonical_current_directory() {
    let current_directory = std::env::current_dir().unwrap().canonicalize().unwrap();

    assert_eq!(super::super::current_schedule_workspace().unwrap(), current_directory);
}

#[test]
fn schedule_ids_stay_unique_and_exact_as_javascript_numbers() {
    let ids = (0..256).map(|_| super::super::schedule_id().unwrap()).collect::<Vec<_>>();

    for id in &ids {
        assert!((1..=super::super::EXACT_ID).contains(id), "{id}");
        assert_eq!(*id as f64 as u64, *id, "{id} must survive a round trip through f64");
    }

    let unique = ids.iter().collect::<std::collections::BTreeSet<_>>();

    assert_eq!(unique.len(), ids.len());
}

#[test]
fn schedule_logs_use_name_and_id_and_preserve_legacy_history() {
    let home = test_root("schedule-log-paths");
    let directory = home.join("logs/schedules");

    fs::create_dir_all(&directory).unwrap();

    assert_eq!(
        super::super::schedule_log_filename("mighty-raccoon", 42),
        "mighty-raccoon-42.jsonl"
    );

    let legacy = directory.join("42.jsonl");

    fs::write(&legacy, "{\"status\":\"completed\"}\n").unwrap();

    assert_eq!(super::super::schedule_log_path(&home, 42).unwrap(), legacy);

    let task = serde_json::json!({
        "id": 42,
        "name": "mighty-raccoon",
        "zone": "Europe/Rome",
        "text": "Send the daily report.",
        "context": {
            "provider": "codex",
            "model": "gpt-6-luna",
            "workspace": "/work/reports"
        },

        "attempt": 1,
        "scheduled_for": 1_800_000_000,
        "missed": "skip",
        "manual": false,
        "retry": false
    });

    let finish = serde_json::json!({
        "success": true,
        "status": "completed",
        "attempts": 1,
        "retries": 2,
        "scheduled_for": 1_800_000_000
    });

    for run_id in 1..=105 {
        let mut run = task.clone();

        run["run_id"] = serde_json::json!(run_id);

        super::super::scheduler_log(
            &home,
            &run,
            "completed",
            "done\nAuthorization: Bearer secret",
            Some(&finish),
        );
    }

    let named = directory.join("mighty-raccoon-42.jsonl");
    let content = fs::read_to_string(&named).unwrap();
    let lines = content.lines().collect::<Vec<_>>();

    assert_eq!(lines.len(), 106);

    let record: serde_json::Value = serde_json::from_str(lines[1]).unwrap();

    assert_eq!(record["schema_version"], 1);
    assert_eq!(record["schedule"]["name"], "mighty-raccoon");
    assert_eq!(record["schedule"]["timezone"], "Europe/Rome");
    assert_eq!(record["run"]["id"], 1);
    assert_eq!(record["run"]["status"], "completed");
    assert_eq!(record["run"]["success"], true);
    assert_eq!(record["run"]["scheduled_for"], 1_800_000_000_u64);
    assert_eq!(record["agent"]["provider"], "codex");
    assert_eq!(record["agent"]["model"], "gpt-6-luna");

    let mut duplicate = task.clone();

    duplicate["run_id"] = serde_json::json!(1);
    super::super::scheduler_log(&home, &duplicate, "completed", "done", Some(&finish));

    assert_eq!(fs::read_to_string(&named).unwrap().lines().count(), 106);
    assert_eq!(record["agent"]["workspace"], "/work/reports");
    assert_eq!(record["result"], "done\nAuthorization: [redacted]");
    assert!(!legacy.exists());
    assert_eq!(super::super::schedule_log_path(&home, 42).unwrap(), named);

    let _ = fs::remove_dir_all(home);
}

#[test]
fn schedule_history_rotation_bounds_file_and_duplicate_scan() {
    let home = test_root("schedule-history-rotation");
    let directory = home.join("logs/schedules");

    fs::create_dir_all(&directory).unwrap();

    let path = directory.join("42.jsonl");
    let old_record = format!("{{\"payload\":\"{}\"}}\n", "x".repeat(200));
    let history = old_record.repeat(2_000);

    fs::write(&path, history).unwrap();

    let task = serde_json::json!({
        "id": 42,
        "run_id": 9_999,
        "name": "mighty-raccoon",
        "zone": "UTC",
        "context": {"provider": "codex", "model": "test", "workspace": "/work"}
    });

    super::super::scheduler_log(&home, &task, "completed", "done", None);

    let path = directory.join("mighty-raccoon-42.jsonl");
    let metadata = fs::metadata(&path).unwrap();
    let tail = super::super::schedule_history_tail(&path).unwrap();

    assert!(metadata.len() <= super::super::SCHEDULE_HISTORY_LIMIT);
    assert!(tail.len() as u64 <= super::super::SCHEDULE_HISTORY_LIMIT);
    assert!(String::from_utf8(tail).unwrap().contains("9999"));

    let _ = fs::remove_dir_all(home);
}

#[test]
fn schedule_history_without_log_directory_is_empty() {
    let home = test_root("schedule-history-missing-directory");
    let path = super::super::schedule_log_path(&home, 42).unwrap();

    assert_eq!(path, home.join("logs/schedules/42.jsonl"));
    assert_eq!(super::super::read_schedule_history_page(&path, 1).unwrap(), (Vec::new(), 0));

    let _ = fs::remove_dir_all(home);
}

#[test]
fn schedule_history_is_readable_recent_first_and_links_raw_jsonl() {
    let records = (1..=22)
        .map(|run_id| {
            serde_json::json!({
                "timestamp": "2023-11-14T22:13:20Z",
                "schedule": {
                    "id": 42,
                    "name": "mighty-raccoon",
                    "timezone": "Europe/Rome"
                },

                "run": {
                    "id": run_id,
                    "status": "completed",
                    "scheduled_for": 1_700_000_000,
                    "attempt": 1,
                    "retry_limit": 2
                },

                "agent": {
                    "provider": "codex",
                    "model": "gpt-6-luna",
                    "workspace": if run_id == 22 {
                        "/work/\u{1b}[2Jreports—folder"
                    } else {
                        "/work/reports"
                    }
                },

                "result": if run_id == 22 {
                    "result-22\ncontinued\t\u{1b}[31m—unsafe\u{1b}[0m".to_owned()
                } else {
                    format!("result-{run_id}\ncontinued")
                }
            })
        })
        .collect::<Vec<_>>();

    let jsonl = records.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n");
    let parsed = super::super::parse_schedule_history(&jsonl).unwrap();
    let home = test_root("schedule-history");
    let path = home.join("mighty-raccoon-42.jsonl");

    fs::create_dir_all(&home).unwrap();
    fs::write(&path, &jsonl).unwrap();

    let (recent, total) = super::super::read_schedule_history_page(&path, 1).unwrap();
    let output = super::super::format_schedule_history(&recent, total, &path, "42", 1, false);

    assert!(output.contains("Schedule history: mighty-raccoon"));
    assert!(output.contains("Runs | 1–5 of 22 | page 1/5 (newest first)"));
    assert!(output.contains("├─ Run 22 | completed successfully"));
    assert!(output.contains("Result: result-22 continued [31m-unsafe[0m"));
    assert!(output.contains("Recorded: 2023-11-14 22:13:20 UTC"));

    assert!(output.contains(
        "Scheduled for: 2023-11-14 23:13:20 +01:00 (Europe/Rome; 2023-11-14 22:13:20 UTC)"
    ));

    assert!(output.contains("Agent: codex (gpt-6-luna)"));
    assert!(output.contains("Workspace: /work/[2Jreports-folder"));
    assert!(output.contains(&format!("Raw JSONL: {}", path.display())));

    assert!(output.contains("--raw` to print the raw log"));
    assert!(!output.contains("result-1 continued"));
    assert!(!output.contains('—'));
    assert!(!output.contains('\t'));
    assert!(!output.contains('\u{1b}'));

    let all = super::super::format_schedule_history(&parsed, parsed.len(), &path, "42", 1, true);
    let (older, _) = super::super::read_schedule_history_page(&path, 5).unwrap();
    let older_page = super::super::format_schedule_history(&older, total, &path, "42", 5, false);

    assert!(all.contains("Result: result-1 continued"));
    assert!(all.find("Run 22").unwrap() < all.find("Run 1 |").unwrap());
    assert!(older_page.find("Run 2 |").unwrap() < older_page.find("Run 1 |").unwrap());
    assert_eq!(recent.len(), 5);

    let _ = fs::remove_file(path);
    let _ = fs::remove_dir_all(home);
}

#[test]
fn schedule_history_reports_malformed_jsonl_line_numbers() {
    let error = super::super::parse_schedule_history("{}\nnot-json\n").unwrap_err();

    assert!(error.contains("line 2"));
}

#[test]
fn schedule_history_ignores_a_torn_final_record() {
    let home = test_root("schedule-history-torn-final-record");
    let path = home.join("history.jsonl");
    let valid = r#"{"run":{"id":1}}"#;

    fs::create_dir_all(&home).unwrap();
    fs::write(&path, format!("{valid}\n{{\"run\":")).unwrap();

    let (records, total) = super::super::read_schedule_history_page(&path, 1).unwrap();

    assert_eq!(total, 1);
    assert_eq!(records[0]["run"]["id"], 1);
    assert_eq!(super::super::parse_schedule_history("{}\n{\"run\":").unwrap().len(), 1);

    let _ = fs::remove_dir_all(home);
}

#[test]
fn streamed_schedule_history_bounds_record_size() {
    let home = test_root("schedule-history-large-record");
    let path = home.join("history.jsonl");

    fs::create_dir_all(&home).unwrap();
    fs::write(&path, vec![b'x'; super::super::SCHEDULE_HISTORY_LINE_LIMIT + 1]).unwrap();

    let error = super::super::read_schedule_history_page(&path, 1).unwrap_err();

    assert!(error.contains("64 KiB limit"));

    let _ = fs::remove_file(path);
    let _ = fs::remove_dir_all(home);
}

#[test]
fn schedule_history_without_a_log_is_an_empty_history() {
    let path = test_root("schedule-history-not-created").join("history.jsonl");
    let (records, total) = super::super::read_schedule_history_page(&path, 1).unwrap();
    let output = super::super::format_schedule_history(&records, total, &path, "42", 1, false);

    assert!(records.is_empty());
    assert_eq!(total, 0);
    assert!(output.contains("No execution history has been recorded."));
    assert!(output.contains(&format!("Raw JSONL: {}", path.display())));
}

#[test]
fn schedule_history_handles_legacy_outcome_records() {
    let records = super::super::parse_schedule_history(r#"{"status":"completed"}"#).unwrap();

    let output = super::super::format_schedule_history(
        &records,
        records.len(),
        Path::new("history.jsonl"),
        "42",
        1,
        false,
    );

    assert!(output.contains("└─ Run | completed successfully"));
    assert!(output.contains("└─ Result: (no result text)"));
}
