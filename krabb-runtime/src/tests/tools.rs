use super::*;

#[cfg(unix)]
#[tokio::test]
async fn routes_plugin_tool_requests_through_host_policy() {
    let script = r#"while IFS= read -r line; do case "$line" in *hello*) printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"tools","version":"0.1.0","capabilities":["tool"]}}' ;; *read*) printf '%s\n' '{"jsonrpc":"2.0","id":7,"result":{"text":"workspace content"}}' ;; *list*) printf '%s\n' '{"jsonrpc":"2.0","id":8,"result":{"items":["Cargo.toml","src"]}}' ;; *write*) case "$line" in *'"approve":false'*) printf '%s\n' '{"jsonrpc":"2.0","id":9,"error":{"code":-32000,"message":"Approval required."}}' ;; *) printf '%s\n' '{"jsonrpc":"2.0","id":10,"result":{"text":"Write executed."}}' ;; esac ;; *shutdown*) printf '%s\n' '{"jsonrpc":"2.0","id":9999,"result":{"ok":true}}'; exit 0 ;; esac; done"#;
    let process = Process::start_with("sh", ["-c", script]).await.unwrap();
    let plugins = registry([process]).await;
    let sessions = Arc::new(Mutex::new(super::super::state::Store::default()));

    {
        let mut store = sessions.lock().unwrap();
        store.create("room", "test").unwrap();
        store
            .begin(
                "room",
                Message {
                    id: "turn".into(),
                    session: "room".into(),
                    role: Role::User,
                    sender: None,
                    content: vec![Content::Text { text: "request".into() }],
                },
            )
            .unwrap();
    }

    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));

    let approvals =
        Arc::new(super::super::AsyncMutex::new(super::super::approval::Gate::new().unwrap()));

    let (notices, _events) = tokio::sync::mpsc::channel(4);

    let response = super::super::host_tool(
        Request::call(
            7,
            "host/tool",
            serde_json::json!({"name": "file_read", "args": {"path": "note.txt"}}),
        ),
        &plugins,
        &sessions,
        "room",
        "codex",
        "test",
        None,
        true,
        false,
        false,
        super::super::ApprovalMode::Off,
        Arc::clone(&approvals),
        "telegram",
        "8",
        None,
        notices.clone(),
        Arc::clone(&calls),
        tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        None,
        None,
    )
    .await
    .unwrap();

    assert_eq!(response.result.unwrap()["text"], "workspace content");
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 1);

    let listing = super::super::host_tool(
        Request::call(
            8,
            "host/tool",
            serde_json::json!({"name": "file_list", "args": {"path": "."}}),
        ),
        &plugins,
        &sessions,
        "room",
        "codex",
        "test",
        None,
        true,
        false,
        false,
        super::super::ApprovalMode::Off,
        Arc::clone(&approvals),
        "telegram",
        "8",
        None,
        notices.clone(),
        Arc::clone(&calls),
        tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        None,
        None,
    )
    .await
    .unwrap();

    assert_eq!(listing.result.unwrap()["text"], r#"{"items":["Cargo.toml","src"]}"#);

    let mutation = super::super::host_tool(
        Request::call(
            9,
            "host/tool",
            serde_json::json!({
                "name": "file_write",
                "args": {"path": "note.txt", "text": "unapproved", "approve": true}
            }),
        ),
        &plugins,
        &sessions,
        "room",
        "codex",
        "test",
        None,
        true,
        false,
        false,
        super::super::ApprovalMode::Off,
        Arc::clone(&approvals),
        "telegram",
        "8",
        None,
        notices.clone(),
        Arc::clone(&calls),
        tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        None,
        None,
    )
    .await
    .unwrap();

    let mutation_error = mutation.error.unwrap();

    assert!(
        mutation_error.message.contains("Approval policy blocks"),
        "unexpected mutation error: {}",
        mutation_error.message
    );

    assert_eq!(sessions.lock().unwrap().sessions["room"].phase, "safe");

    let disabled = super::super::host_tool(
        Request::call(
            8,
            "host/tool",
            serde_json::json!({"name": "file_read", "args": {"path": "note.txt"}}),
        ),
        &plugins,
        &sessions,
        "room",
        "codex",
        "test",
        None,
        false,
        false,
        false,
        super::super::ApprovalMode::Off,
        Arc::clone(&approvals),
        "telegram",
        "8",
        None,
        notices.clone(),
        Arc::clone(&calls),
        tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        None,
        None,
    )
    .await
    .unwrap();

    assert!(disabled.error.unwrap().message.contains("disabled"));

    let calls_before_scheduler = calls.load(std::sync::atomic::Ordering::Relaxed);

    let scheduler_disabled = super::super::host_tool(
        Request::call(
            11,
            "host/tool",
            serde_json::json!({"name": "schedule_run", "args": {"id": 1}}),
        ),
        &plugins,
        &sessions,
        "room",
        "codex",
        "test",
        None,
        false,
        false,
        false,
        super::super::ApprovalMode::Auto,
        Arc::clone(&approvals),
        "telegram",
        "8",
        None,
        notices.clone(),
        Arc::clone(&calls),
        tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        None,
        None,
    )
    .await
    .unwrap();

    assert!(scheduler_disabled.error.unwrap().message.contains("Scheduling is not authorized"));
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), calls_before_scheduler);

    let approved = super::super::host_tool(
        Request::call(
            10,
            "host/tool",
            serde_json::json!({
                "name": "file_write",
                "args": {"path": "note.txt", "text": "approved"}
            }),
        ),
        &plugins,
        &sessions,
        "room",
        "codex",
        "test",
        None,
        true,
        false,
        false,
        super::super::ApprovalMode::Auto,
        approvals,
        "telegram",
        "8",
        None,
        notices,
        calls,
        tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        None,
        None,
    )
    .await
    .unwrap();

    assert_eq!(approved.result.unwrap()["text"], "Write executed.");
    assert_eq!(sessions.lock().unwrap().sessions["room"].phase, "unsafe");

    stop_registry(&plugins).await;
}

#[cfg(unix)]
#[tokio::test]
async fn interrupts_a_stalled_tool_on_shutdown() {
    let root = test_root("stalled-tool");

    fs::create_dir_all(&root).unwrap();

    let tool_started = root.join("tool-started");

    let provider_script = r#"
while IFS= read -r line; do
    case "$line" in
        *hello*)
            printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"codex","version":"0.1.0","capabilities":["model"]}}'
            ;;
        *generate*)
            request_id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),.*/\1/p')
            printf '{"jsonrpc":"2.0","id":%s,"result":{"text":"","stop":"tool","events":[{"kind":"tool","name":"file_read","args":{"path":"note.txt"},"approve":false}]}}\n' "$request_id"
            ;;
        *shutdown*)
            printf '%s\n' '{"jsonrpc":"2.0","id":9999,"result":{"ok":true}}'
            exit 0
            ;;
    esac
done
"#;

    let tool_script = format!(
        r#"
while IFS= read -r line; do
    case "$line" in
        *hello*)
            printf '%s\n' '{{"jsonrpc":"2.0","id":1,"result":{{"protocol":{{"major":0,"minor":1}},"id":"tools","version":"0.1.0","capabilities":["tool"]}}}}'
            ;;
        *tools/list*)
            request_id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),.*/\1/p')
            printf '{{"jsonrpc":"2.0","id":%s,"error":{{"code":-32601,"message":"Method not found"}}}}\n' "$request_id"
            ;;
        *read*)
            touch '{started}'
            sleep 5
            ;;
        *shutdown*)
            printf '%s\n' '{{"jsonrpc":"2.0","id":9999,"result":{{"ok":true}}}}'
            exit 0
            ;;
    esac
done
"#,
        started = tool_started.display()
    );

    let provider = Process::start_with("sh", ["-c", provider_script]).await.unwrap();
    let tool = Process::start_with("sh", ["-c", &tool_script]).await.unwrap();
    let plugins = registry([provider, tool]).await;
    let provider = plugins.get("codex").await.unwrap();

    let sessions =
        Arc::new(Mutex::new(super::super::state::Store::load(root.join("sessions.json")).unwrap()));

    sessions.lock().unwrap().create("session", "test").unwrap();

    let stop = Arc::new(Stop::new());
    let signal = Arc::clone(&stop);

    let notifier = tokio::spawn(async move {
        let started = tokio::time::timeout(PATIENCE, async {
            while !tool_started.exists() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .is_ok();

        signal.signal();

        started
    });

    let mut call = 10;
    let mut failed_tool = None;
    let (notices, mut events) = tokio::sync::mpsc::channel(32);
    let drain = tokio::spawn(async move { while events.recv().await.is_some() {} });

    let result = tokio::time::timeout(
        PATIENCE * 2,
        answer(
            &provider,
            &plugins,
            "test",
            vec![Message {
                id: "message".into(),
                session: "session".into(),
                role: Role::User,
                sender: Some("sender".into()),
                content: vec![Content::Text { text: "read note".into() }],
            }],
            "session",
            "telegram",
            "7",
            None,
            &sessions,
            None,
            &root,
            true,
            false,
            false,
            super::super::ApprovalMode::Off,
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
        ),
    )
    .await
    .unwrap()
    .unwrap_err();

    assert_eq!(result.to_string(), "The turn was interrupted.");
    assert!(notifier.await.unwrap(), "the stalled tool was not called before shutdown");

    drain.await.unwrap();
    stop_registry(&plugins).await;

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn restarts_a_failed_tool_process() {
    let marker = std::env::temp_dir().join(format!("krabb-tool-restart-{}", std::process::id()));

    let _ = fs::remove_file(&marker);

    let script = format!(
        r#"while IFS= read -r line; do case "$line" in *hello*) printf '%s\n' '{{"jsonrpc":"2.0","id":1,"result":{{"protocol":{{"major":0,"minor":1}},"id":"tools","version":"0.1.0","capabilities":["tool"]}}}}' ;; *read*) if [ ! -e "{marker}" ]; then touch "{marker}"; exit 0; else printf '%s\n' '{{"jsonrpc":"2.0","id":7,"result":{{"text":"recovered"}}}}'; fi ;; *shutdown*) printf '%s\n' '{{"jsonrpc":"2.0","id":9999,"result":{{"ok":true}}}}'; exit 0 ;; esac; done"#,
        marker = marker.display()
    );

    let process = Process::start_with("sh", ["-c", &script]).await.unwrap();
    let plugins = registry([process]).await;
    let mut failed = None;

    let error = super::super::tool(
        &plugins,
        7,
        "read",
        serde_json::json!({"path": "note.txt"}),
        false,
        None,
        "global",
        &mut failed,
    )
    .await
    .unwrap_err();

    assert!(error.to_string().contains("closed stdout"));
    assert_eq!(failed.as_deref(), Some("tools"));

    restart_tool(&plugins, failed.as_deref().unwrap()).await;

    let mut ignored = None;

    let output = super::super::tool(
        &plugins,
        7,
        "read",
        serde_json::json!({"path": "note.txt"}),
        false,
        None,
        "global",
        &mut ignored,
    )
    .await
    .unwrap();

    assert_eq!(output, "recovered");

    stop_registry(&plugins).await;

    let _ = fs::remove_file(marker);
}

#[cfg(unix)]
#[tokio::test]
async fn retries_failed_channel_delivery_and_resets_status() {
    let channel_script = r#"while IFS= read -r line; do case "$line" in *hello*) printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocol\":{\"major\":0,\"minor\":1},\"id\":\"telegram\",\"version\":\"0.1.0\",\"capabilities\":[\"channel\"]}}' ;; *poll*) printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":10,\"result\":{\"events\":[{\"id\":1,\"chat\":7,\"private\":true,\"sender\":8,\"text\":\"hi\"}]}}';; *send*) exit 0 ;; esac; done"#;
    let channel_script = channel_script.replace("\\\\n", "\\n").replace("\\\"", "\"");
    let provider_script = r#"while IFS= read -r line; do case "$line" in *hello*) printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocol\":{\"major\":0,\"minor\":1},\"id\":\"codex\",\"version\":\"0.1.0\",\"capabilities\":[\"model\"]}}' ;; *generate*) printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":11,\"result\":{\"text\":\"world\",\"stop\":\"stop\"}}' ;; *shutdown*) printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":9999,\"result\":{\"ok\":true}}'; exit 0 ;; esac; done"#;
    let provider_script = provider_script.replace("\\\\n", "\\n").replace("\\\"", "\"");
    let channel = Process::start_with("sh", ["-c", &channel_script]).await.unwrap();
    let provider = Process::start_with("sh", ["-c", &provider_script]).await.unwrap();
    let plugins = registry([channel, provider]).await;
    let root = std::env::temp_dir().join(format!("krabb-retry-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);

    let sessions =
        Arc::new(Mutex::new(super::super::state::Store::load(root.join("sessions.json")).unwrap()));

    let stop = Arc::new(Stop::new());
    let sessions_for_signal = Arc::clone(&sessions);
    let signal = Arc::clone(&stop);

    let notifier = tokio::spawn(async move {
        let deadline = tokio::time::Instant::now() + PATIENCE;

        while tokio::time::Instant::now() < deadline {
            let ready = {
                let store = sessions_for_signal.lock().unwrap();

                store.sessions.get("telegram-7").is_some_and(|session| session.status == "idle")
                    && store.outbox.first().is_some_and(|delivery| {
                        delivery.status == super::super::state::DeliveryStatus::Uncertain
                    })
            };

            if ready {
                signal.signal();
                return;
            }

            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        signal.signal();
    });

    tokio::time::timeout(
        PATIENCE * 2,
        super::super::bridge(
            &plugins,
            "telegram",
            "codex",
            "test",
            Arc::clone(&sessions),
            Arc::clone(&stop),
            Arc::new(Mutex::new(BTreeMap::new())),
            crate::tests::configured("telegram"),
            super::super::ApprovalMode::Off,
        ),
    )
    .await
    .unwrap()
    .unwrap();

    notifier.await.unwrap();

    {
        let store = sessions.lock().unwrap();

        assert_eq!(store.sessions["telegram-7"].status, "idle");
        assert_eq!(store.outbox[0].status, super::super::state::DeliveryStatus::Uncertain);
    }

    stop_registry(&plugins).await;

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn retries_channel_acknowledgement_after_restarting_plugin() {
    let root = test_root("ack");
    let marker = root.join("failed");

    let script = r#"while IFS= read -r line; do case "$line" in *hello*) printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"telegram","version":"0.1.0","capabilities":["channel"]}}' ;; *ack*) if [ ! -e "__MARKER__" ]; then touch "__MARKER__"; printf '%s\n' '{"jsonrpc":"2.0","id":10,"error":{"code":-32000,"message":"retry"}}'; else printf '%s\n' '{"jsonrpc":"2.0","id":11,"result":{"acknowledged":true}}'; fi ;; *shutdown*) printf '%s\n' '{"jsonrpc":"2.0","id":9999,"result":{"ok":true}}'; exit 0 ;; esac; done"#
            .replace("__MARKER__", &marker.display().to_string())
            .replace("\\\\n", "\\n")
            .replace("\\\"", "\"");

    let channel = Process::start_with("sh", ["-c", &script]).await.unwrap();
    let channel = Live::new(channel);

    let sessions =
        Arc::new(Mutex::new(super::super::state::Store::load(root.join("sessions.json")).unwrap()));

    let mut current = 0;
    let mut call = 10;

    commit_event(
        &channel,
        &sessions,
        "telegram",
        "event",
        Some(2),
        &mut current,
        Some(7),
        &mut call,
    )
    .await
    .unwrap();

    assert_eq!(current, 2);
    assert_eq!(call, 12);
    assert!(sessions.lock().unwrap().known("telegram", "event"));

    channel.stop().await.unwrap();

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn retries_a_deferred_event_acknowledgement_after_replay() {
    let root = test_root("deferred-ack");

    let sessions =
        Arc::new(Mutex::new(super::super::state::Store::load(root.join("sessions.json")).unwrap()));

    sessions
        .lock()
        .unwrap()
        .defer_event("telegram", serde_json::json!({"id": "event", "gateway_sequence": 7}))
        .unwrap();

    let mut current = 0;
    let mut call = 10;

    assert!(!sessions.lock().unwrap().deferred_acknowledged("telegram", "event"));

    let success_script = r#"while IFS= read -r line; do case "$line" in *hello*) printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"telegram","version":"0.1.0","capabilities":["channel"]}}' ;; *ack*) printf '%s\n' '{"jsonrpc":"2.0","id":10,"result":{"acknowledged":true}}' ;; *shutdown*) printf '%s\n' '{"jsonrpc":"2.0","id":9999,"result":{"ok":true}}'; exit 0 ;; esac; done"#;
    let channel = Live::new(Process::start_with("sh", ["-c", success_script]).await.unwrap());

    commit_event(
        &channel,
        &sessions,
        "telegram",
        "event",
        Some(2),
        &mut current,
        Some(7),
        &mut call,
    )
    .await
    .unwrap();

    assert_eq!(current, 2);
    assert_eq!(call, 11);

    {
        let store = sessions.lock().unwrap();

        assert!(store.known("telegram", "event"));
        assert!(!store.has_deferred_event("telegram", "event"));
    }

    channel.stop().await.unwrap();

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn interrupts_working_sessions_on_shutdown() {
    let channel_script = r#"first=1; while IFS= read -r line; do case "$line" in *hello*) printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"telegram","version":"0.1.0","capabilities":["channel"]}}' ;; *poll*) if [ "$first" = 1 ]; then first=0; printf '%s\n' '{"jsonrpc":"2.0","id":10,"result":{"events":[{"id":1,"chat":7,"private":true,"sender":8,"text":"hi"}]}}'; fi ;; *shutdown*) printf '%s\n' '{"jsonrpc":"2.0","id":9999,"result":{"ok":true}}'; exit 0 ;; esac; done"#;
    let channel_script = channel_script.replace("\\n", "\n").replace("\\\"", "\"");
    let provider_script = r#"while IFS= read -r line; do case "$line" in *hello*) printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"codex","version":"0.1.0","capabilities":["model"]}}' ;; *generate*) sleep 5 ;; *shutdown*) printf '%s\n' '{"jsonrpc":"2.0","id":9999,"result":{"ok":true}}'; exit 0 ;; esac; done"#;
    let provider_script = provider_script.replace("\\n", "\n").replace("\\\"", "\"");
    let channel = Process::start_with("sh", ["-c", &channel_script]).await.unwrap();
    let provider = Process::start_with("sh", ["-c", &provider_script]).await.unwrap();
    let plugins = registry([channel, provider]).await;
    let root = std::env::temp_dir().join(format!("krabb-interrupt-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);

    let sessions =
        Arc::new(Mutex::new(super::super::state::Store::load(root.join("sessions.json")).unwrap()));

    let stop = Arc::new(Stop::new());
    let signal = Arc::clone(&stop);

    let notifier = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        signal.signal();
    });

    super::super::bridge(
        &plugins,
        "telegram",
        "codex",
        "test",
        Arc::clone(&sessions),
        Arc::clone(&stop),
        Arc::new(Mutex::new(BTreeMap::new())),
        crate::tests::configured("telegram"),
        super::super::ApprovalMode::Off,
    )
    .await
    .unwrap();

    notifier.await.unwrap();

    assert_eq!(sessions.lock().unwrap().sessions["telegram-7"].status, "interrupted");

    stop_registry(&plugins).await;

    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn task_calls_are_validated_against_their_schema() {
    let sessions = Arc::new(Mutex::new(super::super::state::Store::default()));

    {
        let mut store = sessions.lock().unwrap();

        store.create("room", "test").unwrap();
        store
            .begin(
                "room",
                Message {
                    id: "turn".into(),
                    session: "room".into(),
                    role: Role::User,
                    sender: None,
                    content: vec![Content::Text { text: "request".into() }],
                },
            )
            .unwrap();
    }

    let call = async |name: &str, args: serde_json::Value| {
        let registry = super::super::ToolRegistry {
            specs: super::super::tasks::control_tools(),
            ..super::super::ToolRegistry::default()
        };

        let (notices, _events) = tokio::sync::mpsc::channel(4);

        super::super::host_tool_with_registry(
            Request::call(7, "host/tool", serde_json::json!({"name": name, "args": args})),
            &Plugins::default(),
            &sessions,
            "room",
            "codex",
            "test",
            None,
            false,
            false,
            false,
            super::super::ApprovalMode::Off,
            Arc::new(super::super::AsyncMutex::new(super::super::approval::Gate::new().unwrap())),
            "telegram",
            "8",
            None,
            notices,
            Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            registry,
            "turn".into(),
            tokio::time::Instant::now() + std::time::Duration::from_secs(5),
            None,
            None,
        )
        .await
        .unwrap()
        .error
        .unwrap()
    };

    let error = call("task_pause", serde_json::json!({"id": "task-1", "extra": 1})).await;

    assert_eq!(error.code, -32602);
    assert!(error.message.starts_with("Tool arguments are invalid:"), "{}", error.message);

    let error = call("task_pause", serde_json::json!({"id": "task-1"})).await;

    assert_eq!(error.code, -32000);
    assert!(error.message.contains("Approval policy blocks"), "{}", error.message);

    let error = call("job", serde_json::json!({"action": "pause", "id": "task-1"})).await;

    assert_eq!(error.message, "Tool access is disabled for this channel.");
}

#[test]
fn plugins_cannot_register_host_tool_names() {
    let mut names = vec![
        super::super::routing::NAME,
        super::super::tasks::CHECKPOINT,
        super::super::tasks::input::NAME,
    ];

    names.extend(super::super::tasks::CONTROLS);
    names.extend([super::super::slash::TOOL, super::super::settings::TOOL]);

    for name in names {
        let registry = super::super::ToolRegistry {
            owners: [(name.to_owned(), "fixture".to_owned())].into(),
            ..super::super::ToolRegistry::default()
        };

        assert_eq!(super::super::reserved_tool(&registry), Some(name));
    }

    let registry = super::super::ToolRegistry {
        owners: [("read".to_owned(), "files".to_owned())].into(),
        ..super::super::ToolRegistry::default()
    };

    assert_eq!(super::super::reserved_tool(&registry), None);
}

/// A scheduler plugin named ID holding SCHEDULES, which lists those of the caller's session two
/// to a page and answers a pause with the ID it received and its own name.
#[cfg(unix)]
async fn scheduler(id: &str, schedules: serde_json::Value) -> Process {
    let script = r#"
import json, sys
identity, schedules = sys.argv[1], json.loads(sys.argv[2])
for line in sys.stdin:
    request = json.loads(line)
    method, params = request['method'], request.get('params', {})
    if method == 'hello':
        result = {'protocol': {'major': 0, 'minor': 1}, 'id': identity,
                  'version': '0.1.0', 'capabilities': ['scheduler']}
    elif method == 'shutdown':
        result = {'ok': True}
    elif params.get('action') == 'list':
        session = params['caller']['session']
        visible = [item for item in schedules if item.get('session', 'room') == session]
        page, size = params.get('page', 1), 2
        items = visible[(page - 1) * size:page * size]
        result = {'items': items, 'total': len(visible), 'page': page,
                  'pages': max(1, -(-len(visible) // size)), 'from': 1, 'to': len(items)}
    else:
        result = {'id': params['id'], 'status': 'paused as %d by %s' % (params['id'], identity)}
    print(json.dumps({'jsonrpc': '2.0', 'id': request['id'], 'result': result}), flush=True)
    if method == 'shutdown':
        break
"#;

    Process::start_with("python3", ["-u", "-c", script, id, &schedules.to_string()]).await.unwrap()
}

/// Pauses a schedule through the host tool path from the `room` session, with ARGS as the
/// model or a replayed approval would send them.
#[cfg(unix)]
async fn pause(plugins: &Plugins, args: serde_json::Value) -> String {
    let sessions = Arc::new(Mutex::new(super::super::state::Store::default()));

    {
        let mut store = sessions.lock().unwrap();

        store.create("room", "test").unwrap();
        store
            .begin(
                "room",
                Message {
                    id: "turn".into(),
                    session: "room".into(),
                    role: Role::User,
                    sender: None,
                    content: vec![Content::Text { text: "pause the digest".into() }],
                },
            )
            .unwrap();
    }

    let (notices, _events) = tokio::sync::mpsc::channel(4);

    let response = super::super::host_tool(
        Request::call(7, "host/tool", serde_json::json!({"name": "schedule_pause", "args": args})),
        plugins,
        &sessions,
        "room",
        "codex",
        "test",
        None,
        true,
        true,
        false,
        super::super::ApprovalMode::Auto,
        Arc::new(super::super::AsyncMutex::new(super::super::approval::Gate::new().unwrap())),
        "telegram",
        "8",
        None,
        notices,
        Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        None,
        None,
    )
    .await
    .unwrap();

    match (response.result, response.error) {
        (Some(result), _) => result["text"].as_str().unwrap().to_owned(),
        (_, Some(error)) => error.message,
        _ => unreachable!(),
    }
}

#[cfg(unix)]
#[tokio::test]
async fn schedules_are_controlled_by_name_or_an_exact_id_written_as_text() {
    // The first ID is above 2^53, as older Krabb versions made them: JavaScript would round it.
    let schedules = serde_json::json!([
        {"id": 3282745069994408259_u64, "name": "squishy-ferret"},
        {"id": 7, "name": "tidy-otter"},
        {"id": 11, "name": "2024"},
        {"id": 12, "name": "twin"},
        {"id": 13, "name": "twin"},
        {"id": 14, "name": "hidden", "session": "elsewhere"}
    ]);

    let plugins = registry([scheduler("scheduler", schedules).await]).await;
    let by = async |selector: &str| pause(&plugins, serde_json::json!({"id": selector})).await;
    let ferret = "Schedule 3282745069994408259 is now paused as 3282745069994408259 by scheduler.";

    assert_eq!(by("squishy-ferret").await, ferret);
    assert_eq!(by("3282745069994408259").await, ferret);
    assert_eq!(by("tidy-otter").await, "Schedule 7 is now paused as 7 by scheduler.");
    assert_eq!(by("2024").await, "Schedule 11 is now paused as 11 by scheduler.");
    assert_eq!(by("twin").await, "Several schedules answer to twin; name one exactly.");
    assert_eq!(by("sleepy-heron").await, "No schedule sleepy-heron was found.");

    // Another conversation's schedule stays out of reach by name and by ID alike.

    assert_eq!(by("hidden").await, "No schedule hidden was found.");
    assert_eq!(by("14").await, "No schedule 14 was found.");

    stop_registry(&plugins).await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_named_schedule_is_controlled_on_the_scheduler_holding_it() {
    // Both schedulers number a schedule 7, so only the resolved scheduler tells them apart.
    let primary = scheduler("scheduler", serde_json::json!([{"id": 7, "name": "weekly-report"}]));
    let cron = scheduler("cron", serde_json::json!([{"id": 7, "name": "tidy-otter"}]));
    let plugins = registry([primary.await, cron.await]).await;

    *plugins.composition.lock().unwrap() = Some(
        [(
            "scheduler".to_owned(),
            crate::composition::Choice {
                primary: Some("scheduler".into()),
                also: vec!["cron".into()],
            },
        )]
        .into(),
    );

    let cron = "Schedule 7 is now paused as 7 by cron.";

    assert_eq!(pause(&plugins, serde_json::json!({"id": "tidy-otter"})).await, cron);

    // An approval replays the arguments it saw, the scheduler resolved before it included.
    let replayed = serde_json::json!({"id": 7, "scheduler": "cron"});

    assert_eq!(pause(&plugins, replayed).await, cron);

    let removed = serde_json::json!({"id": 7, "scheduler": "timer"});

    assert_eq!(
        pause(&plugins, removed).await,
        "The scheduler holding this schedule is no longer installed."
    );

    stop_registry(&plugins).await;
}
