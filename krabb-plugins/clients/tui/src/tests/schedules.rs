use super::*;

#[test]
fn tui_schedule_history_paginates_five_runs() {
    let root =
        std::env::temp_dir().join(format!("krabb-tui-schedule-history-{}", std::process::id()));

    let directory = root.join("logs/schedules");

    std::fs::create_dir_all(&directory).unwrap();

    let path = directory.join("morning-check-42.jsonl");

    let records = (1..=12)
        .map(|run_id| {
            json!({
                "timestamp": "2026-10-19T14:00:00Z",
                "schedule": {"id": 42, "name": "morning-check", "timezone": "UTC"},
                "run": {"id": run_id, "status": "completed", "scheduled_for": 1_800_000_000},
                "agent": {"provider": "codex", "model": "gpt-6-luna"},
                "result": format!("run-{run_id}")
            })
        })
        .collect::<Vec<_>>();

    std::fs::write(&path, records.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n"))
        .unwrap();

    let (page, total, found_path) =
        super::read_schedule_history(root.to_str().unwrap(), 42, 2).unwrap();

    let output = super::format_schedule_history(&page, total, 42, "morning-check", 2, &found_path);

    assert_eq!(page.len(), 5);
    assert_eq!(total, 12);
    assert!(output.contains("Schedule history: morning-check | 6–10 of 12 | page 2/3:"));

    assert!(
        output.find("Run 7 | completed successfully").unwrap()
            < output.find("Run 3 | completed successfully").unwrap()
    );

    assert!(output.contains("Raw JSONL: "));

    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn tui_schedule_add_shows_name_access_and_frequency() {
    let host = |_: String, _: String, _: serde_json::Value| async move {
        Ok(json!({
            "id": 77,
            "name": "morning-check",
            "status": "active",
            "due": 1_800_000_000_u64,
            "repeat": 300,
            "zone": "UTC",
            "context": {"tools": false, "shell": false}
        }))
    };

    let output = super::schedule_command(
        "/tmp/krabb".into(),
        "add --every 5m --name morning-check Review the report",
        "default".into(),
        "codex".into(),
        "gpt-6-luna".into(),
        Some("/work/reports".into()),
        host,
    )
    .await;

    assert!(output.starts_with("Schedule morning-check ("));
    assert!(output.contains(") is active.\n\nInstruction: Review the report"));
    assert!(output.contains("\nTools: disabled\nShell: disabled\n"));
    assert!(output.contains("Frequency: every 5 minutes"));
    assert!(output.contains("\n\nCheck it with /schedule list\nPause it with"));
}

#[tokio::test]
async fn schedule_selectors_resolve_names_across_pages() {
    let host = |_: String, _: String, params: serde_json::Value| async move {
        let page = params["params"]["page"].as_u64().unwrap();
        let value = if page == 1 {
            json!({"items": [{"id": 10, "name": "first-task"}], "pages": 2})
        } else {
            json!({"items": [{"id": 11, "name": "mighty-raccoon"}], "pages": 2})
        };

        Ok(value)
    };

    assert_eq!(super::schedule_selector_id("/home/krabb", "mighty-raccoon", host).await, Ok(11));

    assert_eq!(super::schedule_selector_id("/home/krabb", "10", host).await, Ok(10));
    assert!(super::schedule_selector_id("/home/krabb", "missing", host).await.is_err());
}

#[test]
fn schedule_list_shows_repeat_interval_and_last_outcome() {
    let output = super::format_schedules(&json!({
        "items": [{
            "id": 8,
            "name": "send-report",
            "due": 1_700_000_000,
            "repeat": 300,
            "status": "paused",
            "text": "send report",
            "last_outcome": "failed",
            "last_result": "PAUSED: The channel is not available."
        }]
    }));

    assert!(output.contains("Repeats every 5 minutes"));
    assert!(output.contains("Last result: failed, task paused, details in"));
    assert!(output.contains("krabb schedule history send-report"));
    assert!(!output.contains("The channel is not available"));
}

#[test]
fn schedule_list_shows_continue_after_retries_policy() {
    let output = super::format_schedules(&json!({
        "items": [{
            "id": 10,
            "due": 1_700_000_000,
            "repeat": 300,
            "status": "active",
            "on_failure": "continue",
            "text": "check the backup"
        }]
    }));

    assert!(output.contains("Continues after failed occurrences"));
}

#[test]
fn parses_memory_list_pages_and_type_filters() {
    assert_eq!(super::parse_memory_list("list"), Ok((1, None)));
    assert_eq!(super::parse_memory_list("list 3"), Ok((3, None)));
    assert_eq!(super::parse_memory_list("list --type global"), Ok((1, Some("global"))));
    assert_eq!(super::parse_memory_list("list 2 --type session"), Ok((2, Some("session"))));
    assert_eq!(super::parse_memory_list("list --type global 2"), Ok((2, Some("global"))));
    assert!(super::parse_memory_list("list 0").is_err());
    assert!(super::parse_memory_list("list --type invalid").is_err());
    assert!(super::parse_memory_list("list 2 3").is_err());
    assert!(super::parse_memory_list("list --type global --type session").is_err());
}

#[tokio::test]
async fn lists_memories_with_page_and_type_filter() {
    let host = |_: String, method: String, params: serde_json::Value| async move {
        assert_eq!(method, "capability.call");
        assert_eq!(params["service"], "memory");
        assert_eq!(params["method"], "list");
        assert_eq!(params["params"]["page"], 2);
        assert_eq!(params["params"]["type"], "session");
        assert_eq!(
            params["params"]["scopes"],
            json!(["global", "tui:default", "provider:tui:default"])
        );

        Ok(json!({
            "items": [{"key": "note", "value": "session detail", "type": "session"}],
            "total": 6,
            "page": 2,
            "pages": 2
        }))
    };

    let response =
        super::memory_command("/tmp/krabb".into(), "default".into(), "list 2 --type session", host)
            .await;

    assert!(response.contains("Memories | 6–6 of 6 | page 2/2:"));
    assert!(response.contains("└─ note\n   ├─ type: session\n   └─ session detail"));
}

#[test]
fn schedule_help_uses_enterable_arguments() {
    let help = super::schedule_help();

    assert!(help.contains("/schedule add TIMING [options] TEXT"));
    assert!(help.contains("--after DURATION"));
    assert!(help.contains("--at DATE-TIME"));
    assert!(help.contains("--every DURATION"));
    assert!(help.contains("--name NAME"));
    assert!(help.contains("--cron 'FIELDS'"));
    assert!(help.contains("--timezone AREA/CITY"));
    assert!(help.contains("/schedule run ID|NAME"));
    assert!(help.contains("/schedule retry ID|NAME"));
    assert!(help.contains("--missed skip|coalesce|replay"));
    assert!(help.contains("--retries 0..5"));
    assert!(help.contains("--on-failure pause|continue"));
    assert!(!help.contains('<'));

    let memory_help = super::memory_help();

    assert!(memory_help.contains("/memory list [PAGE] [options]"));
    assert!(memory_help.contains("--type global|session"));
    assert!(memory_help.contains("Notes:"));
    assert!(!memory_help.contains('<'));
}

#[test]
fn tui_schedule_add_accepts_cli_timing_and_retry_options() {
    let (params, instruction) = super::parse_schedule_add(
        "--every 300 --at 2030-10-20T09:00:00+02:00 --missed replay --retries 2 --on-failure continue 'Check user's backup folder'",
        "/missing-krabb-home",
    )
    .unwrap();

    let expected_at =
        u64::try_from("2030-10-20T09:00:00+02:00".parse::<jiff::Timestamp>().unwrap().as_second())
            .unwrap();

    assert_eq!(instruction, "Check user's backup folder");
    assert_eq!(params["repeat"], 300);
    assert_eq!(params["at"], expected_at);
    assert_eq!(params["missed"], "replay");
    assert_eq!(params["retries"], 2);
    assert_eq!(params["on_failure"], "continue");
}

#[test]
fn tui_schedule_add_accepts_human_durations_and_options_after_instruction() {
    let (params, instruction) = super::parse_schedule_add(
        "run a backup --after '1m30s' --every 1mo --name Backup",
        "/missing-krabb-home",
    )
    .unwrap();

    assert_eq!(instruction, "run a backup");
    assert_eq!(params["delay"], 90);
    assert_eq!(params["repeat"], 2_592_000);
    assert_eq!(params["name"], "Backup");

    let (params, _) =
        super::parse_schedule_add("--after '1 month' do the monthly backup", "/missing-krabb-home")
            .unwrap();

    assert_eq!(params["delay"], 2_592_000);

    let (params, _) = super::parse_schedule_add(
        "--at '2030-10-20 09:00' --timezone UTC Run the report",
        "/missing-krabb-home",
    )
    .unwrap();

    assert_eq!(
        params["at"],
        "2030-10-20T09:00:00Z".parse::<jiff::Timestamp>().unwrap().as_second() as u64
    );

    assert!(
        super::parse_schedule_add("--after 5m --name 'Backup job' Send report", "/tmp").is_err()
    );
}

#[test]
fn tui_schedule_destinations_are_explicit_and_updates_replace_the_list() {
    let (params, _) = super::parse_schedule_add(
        "--after 5m --to telegram:private:1 --to discord:group:2 Prepare report",
        "/tmp",
    )
    .unwrap();

    assert_eq!(params["context"]["destinations"].as_array().unwrap().len(), 2);
    assert!(super::schedule_destinations(&["--clear".into()]).unwrap().is_empty());
    assert!(super::schedule_destinations(&[]).is_err());
    assert!(super::schedule_destinations(&["--bad".into(), "x".into()]).is_err());

    assert_eq!(
        super::schedule_destinations(&["--to".into(), "tui:group:tui-default".into()])
            .unwrap()
            .len(),
        1
    );

    assert!(
        super::parse_schedule_add(
            "--after 5m --to telegram:private:1 --to telegram:group:1 Report",
            "/tmp"
        )
        .is_err()
    );
}

#[test]
fn tui_schedule_add_parses_quoted_cron_and_validates_options() {
    let (params, instruction) = super::parse_schedule_add(
        "--cron '0 9 * * 1-5' --timezone Europe/Rome --retries 1 Send the weekday report",
        "/missing-krabb-home",
    )
    .unwrap();

    assert_eq!(params["cron"], "0 9 * * 1-5");
    assert_eq!(params["zone"], "Europe/Rome");
    assert_eq!(instruction, "Send the weekday report");

    assert!(
        super::parse_schedule_add("--every 300 --cron '* * * * *' --timezone UTC Run", "/tmp")
            .unwrap_err()
            .contains("either --every or --cron")
    );

    assert!(super::parse_schedule_add("--at yesterday Run", "/tmp").is_err());
    assert!(super::parse_schedule_add("30 --retries 8 Run", "/tmp").is_err());
}

#[tokio::test]
async fn manual_schedule_controls_use_scheduler_ipc_methods() {
    let host = |_: String, _: String, params: serde_json::Value| async move {
        if params["method"] == "list" {
            Ok(json!({
                "items": [
                    {"id": 7, "name": "morning-check"},
                    {"id": 8, "name": "evening-check"},
                    {"id": 9, "name": "night-check"}
                ],
                "pages": 1
            }))
        } else {
            Ok(json!({"id": params["params"]["id"], "status": "active"}))
        }
    };

    let run = super::schedule_command(
        "/tmp/krabb".into(),
        "run 7",
        "default".into(),
        "codex".into(),
        "gpt-6-luna".into(),
        None,
        host,
    )
    .await;

    let retry = super::schedule_command(
        "/tmp/krabb".into(),
        "retry 8",
        "default".into(),
        "codex".into(),
        "gpt-6-luna".into(),
        None,
        host,
    )
    .await;

    let remove_host = |_: String, _: String, params: serde_json::Value| async move {
        if params["method"] == "list" {
            Ok(json!({
                "items": [{"id": 9, "name": "night-check"}],
                "pages": 1
            }))
        } else {
            Ok(json!({"deleted": false, "cancel_requested": true}))
        }
    };

    let remove = super::schedule_command(
        "/tmp/krabb".into(),
        "remove 9",
        "default".into(),
        "codex".into(),
        "gpt-6-luna".into(),
        None,
        remove_host,
    )
    .await;

    assert!(run.contains("Schedule morning-check (7) queued to run now."), "{run}");
    assert!(retry.contains("Schedule evening-check (8) retry queued."));
    assert!(remove.contains("Cancellation requested for schedule night-check (9)."));
    assert!(remove.contains("side effect may already have happened"));
}

#[test]
fn scheduled_tui_tasks_capture_the_configured_shell_setting() {
    let root =
        std::env::temp_dir().join(format!("krabb-tui-schedule-shell-{}", std::process::id()));

    std::fs::create_dir_all(&root).unwrap();

    let config = root.join("config.toml");

    std::fs::write(&config, "[clients.tui]\nshell = true\n").unwrap();

    assert!(super::configured_tui_shell(root.to_str().unwrap()));

    std::fs::write(&config, "shell = true\n[clients.tui]\nshell = false\n").unwrap();

    assert!(!super::configured_tui_shell(root.to_str().unwrap()));

    std::fs::write(&config, "shell = true\n").unwrap();

    assert!(super::configured_tui_shell(root.to_str().unwrap()));

    std::fs::remove_dir_all(root).unwrap();
}
