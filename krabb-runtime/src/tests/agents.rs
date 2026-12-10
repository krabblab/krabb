use super::*;

#[cfg(unix)]
#[tokio::test]
async fn maximum_data_page_survives_tool_and_model_serialization() {
    let root = test_root("data-page");

    fs::create_dir_all(&root).unwrap();

    let record_limit = 255 * 1024;
    let overhead = serde_json::to_vec(&serde_json::json!({"a": ""})).unwrap().len();
    let record = serde_json::json!({"a": "\"".repeat((record_limit - overhead) / 2)});

    let page = serde_json::json!({
        "items": [{"id": i64::MAX, "record": record}],
        "limit": 20, "truncated": true, "next_after": i64::MAX
    });

    let response = root.join("page.json");

    fs::write(
        &response,
        format!(
            "{}\n",
            serde_json::json!({
                "jsonrpc": "2.0", "id": 2, "result": page
            })
        ),
    )
    .unwrap();

    let script = r#"while IFS= read -r line; do
            case "$line" in
                *hello*) printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"sqlite","version":"0.1.0","capabilities":["store"]}}' ;;
                *shutdown*) exit 0 ;;
                *) cat "$KRABB_TEST_PAGE" ;;
            esac
        done"#;

    let process =
        Process::start_with_env("sh", ["-c", script], [("KRABB_TEST_PAGE", response.as_os_str())])
            .await
            .unwrap();

    let plugins = registry([process]).await;

    let result = super::super::tool_with_registry(
        &plugins,
        &super::super::ToolRegistry::default(),
        2,
        "data_query",
        serde_json::json!({"operation": "query", "table": "notes"}),
        false,
        None,
        "cli",
        "s",
        "turn",
        &mut None,
    )
    .await
    .unwrap();

    let text = super::super::tool_result_text(&result);

    assert_eq!(serde_json::from_str::<serde_json::Value>(&text).unwrap(), page);

    let messages = vec![Message {
        id: "tool-1".into(),
        session: "s".into(),
        role: Role::Tool,
        sender: Some("data".into()),
        content: super::super::bound(vec![Content::Text { text }]),
    }];

    let request =
        super::super::model_request(3, "test", &messages, &[], None, Protocol::CURRENT).unwrap();

    let Request::Call { params, .. } = request else { panic!("expected model request") };

    let text = params["messages"][0]["content"][0]["text"].as_str().unwrap();

    assert_eq!(serde_json::from_str::<serde_json::Value>(text).unwrap(), page);

    stop_registry(&plugins).await;
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn agent_filesystem_requests_preserve_workspace_and_approval_policy() {
    let script = r#"while IFS= read -r line; do
            id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p')
            case "$line" in
                *hello*) printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"tools","version":"0.1.0","capabilities":["tool"]}}' ;;
                *shutdown*) exit 0 ;;
                *) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":'"$line"'}' ;;
            esac
        done"#;

    let tools = Arc::new(tokio::sync::Mutex::new(Some(
        Process::start_with("sh", ["-c", script]).await.unwrap(),
    )));

    let model = Arc::new(tokio::sync::Mutex::new(None));
    let root = test_root("agent-filesystem");

    fs::create_dir_all(root.join("project")).unwrap();

    let root = root.canonicalize().unwrap();
    let workspace = root.join("project");

    for (name, mode, allowed) in [
        ("file_read", super::super::ApprovalMode::Off, true),
        ("file_write", super::super::ApprovalMode::Off, false),
        ("file_write", super::super::ApprovalMode::Prompt, false),
        ("file_write", super::super::ApprovalMode::Auto, true),
    ] {
        let response = super::super::agent_request(
            Request::call(
                7,
                "host/tool",
                serde_json::json!({
                    "name": name, "workspace": workspace,
                    "args": {"path": "note.txt", "text": "value"}
                }),
            ),
            model.clone(),
            tools.clone(),
            root.clone(),
            super::super::Bridge { approval: mode, limit: Duration::from_secs(60) },
            true,
            tokio::sync::mpsc::unbounded_channel().0,
        )
        .await
        .unwrap();

        assert_eq!(response.error.is_none(), allowed);

        if allowed {
            let args = response.result.unwrap()["params"].clone();

            assert_eq!(args["workspace"], workspace.display().to_string());
            assert_eq!(args["approve"], name == "file_write");
        }
    }

    assert!(
        super::super::agent_request(
            Request::call(
                8,
                "host/tool",
                serde_json::json!({
                    "name": "file_read", "workspace": root.parent().unwrap(),
                    "args": {"path": "note.txt"}
                })
            ),
            model,
            tools.clone(),
            root.clone(),
            super::super::Bridge {
                approval: super::super::ApprovalMode::Auto,
                limit: Duration::from_secs(60)
            },
            true,
            tokio::sync::mpsc::unbounded_channel().0,
        )
        .await
        .is_err()
    );

    tools.lock().await.take().unwrap().stop().await.unwrap();

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn agent_model_stream_returns_normalized_provider_events() {
    let script = r#"
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p')
    case "$line" in
        *'"method":"hello"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"protocol":{"major":0,"minor":1},"id":"test-model","version":"0.1.0","capabilities":["model"]}}' ;;
        *'"method":"generate"'*)
            printf '%s\n' '{"jsonrpc":"2.0","method":"event","params":{"event":{"kind":"text","text":"piece"}}}'
            printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"text":"complete","stop":"stop","input":null,"output":null}}' ;;
        *'"method":"shutdown"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"ok":true}}'; exit 0 ;;
    esac
done
"#;

    let provider = Process::start_with("sh", ["-c", script]).await.unwrap();
    let model = Arc::new(tokio::sync::Mutex::new(Some(provider)));
    let tools = Arc::new(tokio::sync::Mutex::new(None));
    let workspace = test_root("model-stream");

    fs::create_dir_all(&workspace).unwrap();

    let response = super::super::agent_request(
        Request::call(42, "host/model_stream", serde_json::json!({})),
        model.clone(),
        tools,
        workspace,
        super::super::Bridge {
            approval: super::super::ApprovalMode::Off,
            limit: Duration::from_secs(60),
        },
        true,
        tokio::sync::mpsc::unbounded_channel().0,
    )
    .await
    .unwrap();

    let reply: ModelReply = serde_json::from_value(response.result.unwrap()).unwrap();

    assert_eq!(reply.text, "complete");
    assert_eq!(reply.events, vec![Event::Text { text: "piece".into() }]);

    model.lock().await.take().unwrap().stop().await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn silent_agent_generations_stop_at_the_host_allowance() {
    let script = r#"
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p')
    case "$line" in
        *'"method":"hello"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"protocol":{"major":0,"minor":1},"id":"test-model","version":"0.1.0","capabilities":["model"]}}' ;;
        *'"method":"generate"'*) sleep 30 ;;
        *'"method":"shutdown"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"ok":true}}'; exit 0 ;;
    esac
done
"#;

    let workspace = test_root("model-allowance");

    fs::create_dir_all(&workspace).unwrap();

    for method in ["host/model", "host/model_stream"] {
        let provider = Process::start_with("sh", ["-c", script]).await.unwrap();
        let model = Arc::new(tokio::sync::Mutex::new(Some(provider)));
        let started = tokio::time::Instant::now();

        let error = super::super::agent_request(
            Request::call(42, method, serde_json::json!({})),
            model.clone(),
            Arc::new(tokio::sync::Mutex::new(None)),
            workspace.clone(),
            super::super::Bridge {
                approval: super::super::ApprovalMode::Off,
                limit: Duration::from_millis(200),
            },
            true,
            tokio::sync::mpsc::unbounded_channel().0,
        )
        .await
        .unwrap_err();

        assert!(error.to_string().contains("host inference allowance"), "{method}: {error}");
        assert!(started.elapsed() < Duration::from_secs(10), "{method}");

        let _ = model.lock().await.take().unwrap().stop().await;
    }

    let mut config = Config::default();

    config.inference.max_seconds = 600;
    config.inference.task_seconds = Some(5);

    assert_eq!(super::super::Bridge::new(&config).limit, Duration::from_secs(5));

    config.inference.task_seconds = None;

    assert_eq!(super::super::Bridge::new(&config).limit, Duration::from_secs(600));
}

#[cfg(unix)]
#[tokio::test]
async fn agent_model_stream_hands_provider_callbacks_to_the_frontend() {
    let script = r#"
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p')
    case "$line" in
        *'"method":"hello"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"protocol":{"major":0,"minor":1},"id":"test-model","version":"0.1.0","capabilities":["model"]}}' ;;
        *'"method":"generate"'*)
            printf '%s\n' '{"jsonrpc":"2.0","method":"event","params":{"event":{"kind":"text","text":"Choose a color."}}}'
            printf '%s\n' '{"jsonrpc":"2.0","id":7,"method":"host/tool","params":{"name":"pick","args":{"color":"blue"}}}'
            IFS= read -r reply
            touch "$KRABB_TEST_EXECUTED"
            exit 1 ;;
        *'"method":"shutdown"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"ok":true}}'; exit 0 ;;
    esac
done
"#;

    let root = test_root("model-stream-handoff");

    fs::create_dir_all(&root).unwrap();

    let executed = root.join("executed");

    for declared in [true, false] {
        let provider = Process::start_with_env(
            "sh",
            ["-c", script],
            [("KRABB_TEST_EXECUTED", executed.as_os_str())],
        )
        .await
        .unwrap();

        let model = Arc::new(tokio::sync::Mutex::new(Some(provider)));

        let tools = if declared {
            serde_json::json!([{"name":"pick","schema":{"type":"object"}}])
        } else {
            serde_json::json!([])
        };

        let response = super::super::agent_request(
            Request::call(42, "host/model_stream", serde_json::json!({"tools":tools})),
            model.clone(),
            Arc::new(tokio::sync::Mutex::new(None)),
            root.clone(),
            super::super::Bridge {
                approval: super::super::ApprovalMode::Off,
                limit: Duration::from_secs(60),
            },
            true,
            tokio::sync::mpsc::unbounded_channel().0,
        )
        .await;

        if declared {
            let reply: ModelReply =
                serde_json::from_value(response.unwrap().result.unwrap()).unwrap();

            assert_eq!(reply.text, "Choose a color.");
            assert_eq!(reply.stop, "tool_calls");

            assert_eq!(
                reply.events.last().unwrap(),
                &Event::Tool {
                    name: "pick".into(),
                    args: serde_json::json!({"color":"blue"}),
                    id: None,
                    thought_signature: None,
                }
            );
        } else {
            assert!(response.unwrap_err().to_string().contains("undeclared frontend tool"));
        }

        assert!(!executed.exists());

        model.lock().await.take().unwrap().stop().await.unwrap();
    }

    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn cancelled_agent_model_stream_restarts_the_provider_process() {
    let root = test_root("model-stream-cancel");

    fs::create_dir_all(&root).unwrap();

    let marker = root.join("starts");

    let script = r#"
echo started >> "$KRABB_TEST_STARTS"
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p')
    case "$line" in
        *'"method":"hello"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"protocol":{"major":0,"minor":1},"id":"test-model","version":"0.1.0","capabilities":["model"]}}' ;;
        *'"method":"generate"'*) printf '%s\n' '{"jsonrpc":"2.0","method":"event","params":{"event":{"kind":"text","text":"piece"}}}'; sleep 30 ;;
        *'"method":"shutdown"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"ok":true}}'; exit 0 ;;
    esac
done
"#;

    let provider =
        Process::start_with_env("sh", ["-c", script], [("KRABB_TEST_STARTS", marker.as_os_str())])
            .await
            .unwrap();

    let model = Arc::new(tokio::sync::Mutex::new(Some(provider)));
    let (events, mut received) = tokio::sync::mpsc::unbounded_channel();

    let stream = tokio::spawn(super::super::agent_request(
        Request::call(43, "host/model_stream", serde_json::json!({})),
        model.clone(),
        Arc::new(tokio::sync::Mutex::new(None)),
        root.clone(),
        super::super::Bridge {
            approval: super::super::ApprovalMode::Off,
            limit: Duration::from_secs(60),
        },
        true,
        events,
    ));

    assert!(tokio::time::timeout(Duration::from_secs(2), received.recv()).await.unwrap().is_some());

    stream.abort();

    assert!(stream.await.unwrap_err().is_cancelled());

    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if fs::read_to_string(&marker).is_ok_and(|starts| starts.lines().count() >= 2) {
                break;
            }

            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    model.lock().await.take().unwrap().stop().await.unwrap();
}
