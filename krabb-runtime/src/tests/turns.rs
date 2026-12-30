use super::*;

#[cfg(unix)]
#[tokio::test]
async fn loads_channel_and_model_during_bridge() {
    let channel_script = r#"first=1; second=1; while IFS= read -r line; do case "$line" in *hello*) printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocol\":{\"major\":0,\"minor\":1},\"id\":\"telegram\",\"version\":\"0.1.0\",\"capabilities\":[\"channel\"]}}' ;; *poll*) if [ \"$first\" = 1 ]; then first=0; printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":10,\"result\":{\"events\":[{\"id\":1,\"chat\":7,\"private\":true,\"sender\":8,\"text\":\"hi\",\"gateway_sequence\":7}]}}'; elif [ \"$second\" = 1 ]; then second=0; printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":14,\"result\":{\"events\":[{\"id\":1,\"chat\":7,\"private\":true,\"sender\":8,\"text\":\"hi\"}]}}'; else printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":15,\"result\":{\"events\":[]}}'; fi ;; *ack*) printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":11,\"result\":{\"acknowledged\":true}}' ;; *send*) printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":13,\"result\":{\"ok\":true}}' ;; *shutdown*) printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":9999,\"result\":{\"ok\":true}}'; exit 0 ;; esac; done"#;
    let channel_script = channel_script.replace("\\\\n", "\\n").replace("\\\"", "\"");
    let provider_script = r#"while IFS= read -r line; do case "$line" in *hello*) printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocol\":{\"major\":0,\"minor\":1},\"id\":\"codex\",\"version\":\"0.1.0\",\"capabilities\":[\"model\"]}}' ;; *generate*) printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":12,\"result\":{\"text\":\"world\",\"stop\":\"stop\"}}' ;; *shutdown*) printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":9999,\"result\":{\"ok\":true}}'; exit 0 ;; esac; done"#;
    let provider_script = provider_script.replace("\\\\n", "\\n").replace("\\\"", "\"");
    let channel = Process::start_with("sh", ["-c", &channel_script]).await.unwrap();
    let provider = Process::start_with("sh", ["-c", &provider_script]).await.unwrap();
    let plugins = Plugins::default();
    let root = std::env::temp_dir().join(format!("krabb-bridge-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);

    let sessions =
        Arc::new(Mutex::new(super::super::state::Store::load(root.join("sessions.json")).unwrap()));

    let stop = Arc::new(Stop::new());
    let signal = Arc::clone(&stop);
    let completed_sessions = Arc::clone(&sessions);

    let notifier = tokio::spawn(async move {
        let completed = tokio::time::timeout(PATIENCE, async {
            loop {
                let has_reply = completed_sessions
                    .lock()
                    .unwrap()
                    .sessions
                    .get("telegram-7")
                    .is_some_and(|session| session.messages.len() >= 2);

                if has_reply {
                    return true;
                }

                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .is_ok();

        signal.signal();

        assert!(completed, "bridge did not complete the model turn before timeout");
    });

    let active_plugins = plugins.clone();
    let active_sessions = Arc::clone(&sessions);
    let active_stop = Arc::clone(&stop);

    let bridge = tokio::spawn(async move {
        super::super::bridge(
            &active_plugins,
            "telegram",
            "codex",
            "test",
            active_sessions,
            active_stop,
            Arc::new(Mutex::new(BTreeMap::new())),
            crate::tests::configured("telegram"),
            super::super::ApprovalMode::Off,
        )
        .await
    });

    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    plugins.insert(Live::new(channel)).await;
    plugins.insert(Live::new(provider)).await;
    tokio::time::timeout(PATIENCE * 2, bridge).await.unwrap().unwrap().unwrap();

    notifier.await.unwrap();

    let messages = {
        let store = sessions.lock().unwrap();
        store.sessions.get("telegram-7").unwrap().messages.clone()
    };

    assert_eq!(messages.len(), 2);

    assert_eq!(messages[1].content[0], krabb_core::types::Content::Text { text: "world".into() });

    stop_registry(&plugins).await;

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn drains_queued_channel_events() {
    let channel_script = r#"while IFS= read -r line; do case "$line" in *hello*) printf '%s\n' '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocol\":{\"major\":0,\"minor\":1},\"id\":\"telegram\",\"version\":\"0.1.0\",\"capabilities\":[\"channel\"]}}' ;; *poll*) printf '%s\n' '{\"jsonrpc\":\"2.0\",\"id\":13,\"result\":{\"events\":[]}}' ;; *send*) printf '%s\n' '{\"jsonrpc\":\"2.0\",\"id\":12,\"result\":{\"ok\":true}}' ;; *shutdown*) printf '%s\n' '{\"jsonrpc\":\"2.0\",\"id\":9999,\"result\":{\"ok\":true}}'; exit 0 ;; esac; done"#;
    let channel_script = channel_script.replace("\\\\n", "\\n").replace("\\\"", "\"");
    let provider_script = r#"while IFS= read -r line; do case "$line" in *hello*) printf '%s\n' '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocol\":{\"major\":0,\"minor\":1},\"id\":\"codex\",\"version\":\"0.1.0\",\"capabilities\":[\"model\"]}}' ;; *generate*) printf '%s\n' '{\"jsonrpc\":\"2.0\",\"id\":11,\"result\":{\"text\":\"world\",\"stop\":\"stop\"}}' ;; *shutdown*) printf '%s\n' '{\"jsonrpc\":\"2.0\",\"id\":9999,\"result\":{\"ok\":true}}'; exit 0 ;; esac; done"#;
    let provider_script = provider_script.replace("\\\\n", "\\n").replace("\\\"", "\"");
    let channel = Process::start_with("sh", ["-c", &channel_script]).await.unwrap();
    let provider = Process::start_with("sh", ["-c", &provider_script]).await.unwrap();
    let plugins = registry([channel, provider]).await;
    let root = std::env::temp_dir().join(format!("krabb-queue-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);

    let sessions =
        Arc::new(Mutex::new(super::super::state::Store::load(root.join("sessions.json")).unwrap()));
    {
        let mut store = sessions.lock().unwrap();
        store.create("telegram-7", "test").unwrap();
        store.route("telegram-7", "telegram", "7", None, true).unwrap();
        store
            .queue(
                "telegram-7",
                Message {
                    id: "queued".into(),
                    session: "telegram-7".into(),
                    role: Role::User,
                    sender: Some("8".into()),
                    content: vec![Content::Text { text: "hi @bot".into() }],
                },
            )
            .unwrap();
    }

    let stop = Arc::new(Stop::new());

    let signal = Arc::clone(&stop);

    let notifier = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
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
        BTreeMap::from([(
            "telegram".into(),
            super::super::ChannelConfig {
                allow: Some(Vec::new()),
                mention: Some("@bot".into()),
                ..Default::default()
            },
        )]),
        super::super::ApprovalMode::Off,
    )
    .await
    .unwrap();

    notifier.await.unwrap();

    {
        let store = sessions.lock().unwrap();

        assert!(store.sessions["telegram-7"].queued.is_empty());
        assert_eq!(store.sessions["telegram-7"].messages.len(), 2);
    }

    stop_registry(&plugins).await;

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn runs_a_tool_turn_before_replying() {
    let channel_script = r#"first=1; while IFS= read -r line; do case "$line" in *hello*) printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"telegram","version":"0.1.0","capabilities":["channel"]}}' ;; *poll*) if [ "$first" = 1 ]; then first=0; printf '%s\n' '{"jsonrpc":"2.0","id":10,"result":{"events":[{"id":1,"chat":7,"private":true,"sender":8,"text":"read note"}]}}'; else printf '%s\n' '{"jsonrpc":"2.0","id":13,"result":{"events":[]}}'; fi ;; *send*) request_id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p'); printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"message_id":99}}' ;; *edit*) request_id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p'); printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"message_id":99}}' ;; *shutdown*) printf '%s\n' '{"jsonrpc":"2.0","id":9999,"result":{"ok":true}}'; exit 0 ;; esac; done"#;
    let channel_script = channel_script.replace("\\\\n", "\\n").replace("\\\"", "\"");
    let provider_script = r#"count=0; while IFS= read -r line; do case "$line" in *hello*) printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"codex","version":"0.1.0","capabilities":["model"]}}' ;; *generate*) if [ "$count" = 0 ]; then count=1; printf '%s\n' '{"jsonrpc":"2.0","id":11,"result":{"text":"","stop":"tool","events":[{"kind":"tool","name":"file_read","args":{"path":"note.txt"},"approve":false}]}}'; else printf '%s\n' '{"jsonrpc":"2.0","id":13,"result":{"text":"note is ready","stop":"stop"}}'; fi ;; *shutdown*) printf '%s\n' '{"jsonrpc":"2.0","id":9999,"result":{"ok":true}}'; exit 0 ;; esac; done"#;
    let provider_script = provider_script.replace("\\\\n", "\\n").replace("\\\"", "\"");
    let tool_script = r#"while IFS= read -r line; do case "$line" in *hello*) printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"tools","version":"0.1.0","capabilities":["tool"]}}' ;; *read*) printf '%s\n' '{"jsonrpc":"2.0","id":12,"result":{"text":"note contents"}}' ;; *shutdown*) printf '%s\n' '{"jsonrpc":"2.0","id":9999,"result":{"ok":true}}'; exit 0 ;; esac; done"#;
    let tool_script = tool_script.replace("\\\\n", "\\n").replace("\\\"", "\"");
    let channel = Process::start_with("sh", ["-c", &channel_script]).await.unwrap();
    let provider = Process::start_with("sh", ["-c", &provider_script]).await.unwrap();
    let tool = Process::start_with("sh", ["-c", &tool_script]).await.unwrap();
    let plugins = registry([channel, provider, tool]).await;
    let root = std::env::temp_dir().join(format!("krabb-tool-turn-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);

    let sessions =
        Arc::new(Mutex::new(super::super::state::Store::load(root.join("sessions.json")).unwrap()));

    let stop = Arc::new(Stop::new());
    let signal = Arc::clone(&stop);
    let completed_sessions = Arc::clone(&sessions);

    let notifier = tokio::spawn(async move {
        let completed = tokio::time::timeout(PATIENCE, async {
            loop {
                let completed = completed_sessions
                    .lock()
                    .unwrap()
                    .sessions
                    .get("telegram-7")
                    .is_some_and(|session| session.messages.len() >= 4);

                if completed {
                    break;
                }

                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .is_ok();

        signal.signal();

        assert!(completed, "tool turn should finish before timeout");
    });

    super::super::bridge(
        &plugins,
        "telegram",
        "codex",
        "test",
        Arc::clone(&sessions),
        Arc::clone(&stop),
        Arc::new(Mutex::new(BTreeMap::new())),
        BTreeMap::from([(
            "telegram".into(),
            super::super::ChannelConfig {
                allow: Some(vec!["7".into()]),
                tools: Some(true),
                ..Default::default()
            },
        )]),
        super::super::ApprovalMode::Auto,
    )
    .await
    .unwrap();

    notifier.await.unwrap();

    {
        let store = sessions.lock().unwrap();

        assert_eq!(store.sessions["telegram-7"].messages.len(), 4);
        assert_eq!(store.sessions["telegram-7"].messages[1].role, Role::Assistant);
        assert_eq!(store.sessions["telegram-7"].messages[2].role, Role::Tool);
        assert_eq!(
            store.sessions["telegram-7"].messages[3].content[0],
            Content::Text { text: "note is ready".into() }
        );
    }

    stop_registry(&plugins).await;

    let _ = fs::remove_dir_all(root);
}

/// Runs a turn whose model first makes CALL, then answers ANSWER once it reads REASON.
#[cfg(unix)]
async fn corrects(label: &str, call: &str, reason: &str, answer: &str) {
    let channel_script = r#"first=1; while IFS= read -r line; do request_id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p'); case "$line" in *hello*) printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"telegram","version":"0.1.0","capabilities":["channel"]}}' ;; *poll*) if [ "$first" = 1 ]; then first=0; printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"events":[{"id":1,"chat":7,"private":true,"sender":8,"text":"pause the digest"}]}}'; else printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"events":[]}}'; fi ;; *send*|*edit*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"message_id":99}}' ;; *shutdown*) printf '%s\n' '{"jsonrpc":"2.0","id":9999,"result":{"ok":true}}'; exit 0 ;; esac; done"#;
    let provider_script = r#"count=0; while IFS= read -r line; do request_id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p'); case "$line" in *'"method":"hello"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"protocol":{"major":0,"minor":1},"id":"codex","version":"0.1.0","capabilities":["model"]}}' ;; *'"method":"generate"'*) if [ "$count" = 0 ]; then count=1; printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"text":"","stop":"tool","events":[CALL]}}'; else case "$line" in *'REASON'*) answer='ANSWER' ;; *) answer='missing refusal' ;; esac; printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"text":"'"$answer"'","stop":"stop"}}'; fi ;; *'"method":"shutdown"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"ok":true}}'; exit 0 ;; esac; done"#;

    let provider_script =
        provider_script.replace("CALL", call).replace("REASON", reason).replace("ANSWER", answer);

    let tool_script = r#"while IFS= read -r line; do request_id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p'); case "$line" in *hello*) printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"tools","version":"0.1.0","capabilities":["tool"]}}' ;; *shutdown*) printf '%s\n' '{"jsonrpc":"2.0","id":9999,"result":{"ok":true}}'; exit 0 ;; *) printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"error":{"code":-32000,"message":"The disk quota is exceeded."}}' ;; esac; done"#;
    let channel = Process::start_with("sh", ["-c", channel_script]).await.unwrap();
    let provider = Process::start_with("sh", ["-c", provider_script.as_str()]).await.unwrap();
    let tool = Process::start_with("sh", ["-c", tool_script]).await.unwrap();
    let plugins = registry([channel, provider, tool]).await;
    let root = std::env::temp_dir().join(format!("krabb-tool-{label}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);

    let sessions =
        Arc::new(Mutex::new(super::super::state::Store::load(root.join("sessions.json")).unwrap()));

    let stop = Arc::new(Stop::new());
    let signal = Arc::clone(&stop);
    let watched = Arc::clone(&sessions);

    let notifier = tokio::spawn(async move {
        let answered = tokio::time::timeout(PATIENCE, async {
            while watched
                .lock()
                .unwrap()
                .sessions
                .get("telegram-7")
                .is_none_or(|session| session.messages.len() < 4)
            {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .is_ok();

        signal.signal();

        assert!(answered, "the turn should answer after the refusal");
    });

    super::super::bridge(
        &plugins,
        "telegram",
        "codex",
        "test",
        Arc::clone(&sessions),
        Arc::clone(&stop),
        Arc::new(Mutex::new(BTreeMap::new())),
        BTreeMap::from([(
            "telegram".into(),
            super::super::ChannelConfig {
                allow: Some(vec!["7".into()]),
                tools: Some(true),
                ..Default::default()
            },
        )]),
        super::super::ApprovalMode::Auto,
    )
    .await
    .unwrap();

    notifier.await.unwrap();

    {
        let store = sessions.lock().unwrap();
        let messages = &store.sessions["telegram-7"].messages;

        assert_eq!(messages[2].role, Role::Tool);
        assert_eq!(messages[2].content[0], Content::Text { text: reason.into() });

        assert_eq!(messages[3].content[0], Content::Text { text: answer.into() });
    }

    stop_registry(&plugins).await;

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn a_tool_refusal_reaches_the_model_instead_of_ending_the_turn() {
    corrects(
        "refusal",
        r#"{"kind":"tool","name":"file_write","args":{"path":"note.txt","text":"digest"}}"#,
        "The tool failed: The disk quota is exceeded.",
        "The disk is full, so nothing was saved.",
    )
    .await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_wrong_tool_name_reaches_the_model_instead_of_ending_the_turn() {
    corrects(
        "missing",
        r#"{"kind":"tool","name":"web_index","args":{}}"#,
        "The tool failed: The model requested unavailable tool `web_index`.",
        "I have no such tool.",
    )
    .await;
}

#[cfg(unix)]
#[tokio::test]
async fn wrong_tool_arguments_reach_the_model_instead_of_ending_the_turn() {
    corrects(
        "arguments",
        r#"{"kind":"tool","name":"file_write","args":{"path":"note.txt","content":"digest"}}"#,
        "The tool failed: Tool arguments are invalid: Tool argument `text` is required.",
        "I used the wrong argument.",
    )
    .await;
}

#[cfg(unix)]
#[tokio::test]
async fn counts_each_model_tool_invocation_once() {
    for requested in [super::super::TOOL_CALLS, super::super::TOOL_CALLS + 1] {
        let event = serde_json::json!({
            "kind": "tool", "name": "file_read", "args": {"path": "note.txt"}
        });

        let first = serde_json::json!({"text":"", "stop":"tool", "events":vec![event.clone(); 8]});

        let second =
            serde_json::json!({"text":"", "stop":"tool", "events":vec![event; requested - 8]});

        let provider_script = r#"
count=0
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p')
    case "$line" in
        *'"method":"hello"'*)
            result='{"protocol":{"major":0,"minor":1},"id":"fixture",'
            result=$result'"version":"0.1.0","capabilities":["model"]}'
            ;;
        *'"method":"generate"'*)
            case "$count" in
                0) result='__FIRST__' ;;
                1) result='__SECOND__' ;;
                *) result='{"text":"done","stop":"stop","events":[]}' ;;
            esac
            count=$((count + 1))
            ;;
        *'"method":"shutdown"'*) exit 0 ;;
    esac
    printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' "$id" "$result"
done
"#
        .replace("__FIRST__", &first.to_string())
        .replace("__SECOND__", &second.to_string());

        let tools_script = r#"
count=0
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p')
    case "$line" in
        *'"method":"hello"'*)
            result='{"protocol":{"major":0,"minor":1},"id":"tools",'
            result=$result'"version":"0.1.0","capabilities":["tool"]}'
            ;;
        *'"method":"tools/list"'*)
            result='{"tools":[{"name":"file_read","schema":{"type":"object",'
            result=$result'"properties":{"path":{"type":"string"}}}}]}'
            ;;
        *'"method":"file_read"'*)
            count=$((count + 1))
            result='{"text":"read-'"$count"'"}'
            ;;
        *'"method":"shutdown"'*) exit 0 ;;
    esac
    printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' "$id" "$result"
done
"#;

        let provider = Process::start_with("sh", ["-c", &provider_script]).await.unwrap();
        let tools = Process::start_with("sh", ["-c", tools_script]).await.unwrap();
        let plugins = registry([provider, tools]).await;
        let provider = plugins.get("fixture").await.unwrap();
        let root = test_root("tool-call-limit");

        let sessions = Arc::new(Mutex::new(
            super::super::state::Store::load(root.join("sessions.json")).unwrap(),
        ));

        sessions.lock().unwrap().create("local", "test").unwrap();

        let (notices, _receiver) = tokio::sync::mpsc::channel(32);
        let mut call = 1;

        let reply = answer(
            &provider,
            &plugins,
            "test",
            Vec::new(),
            "local",
            "tui",
            "tui-default",
            None,
            &sessions,
            Some(&root),
            &root,
            true,
            false,
            false,
            super::super::ApprovalMode::Off,
            Arc::new(super::super::AsyncMutex::new(super::super::approval::Gate::new().unwrap())),
            &Cancellation::new(),
            &Stop::new(),
            tokio::time::Instant::now() + Duration::from_secs(10),
            &mut call,
            &mut None,
            None,
            notices,
            None,
            None,
            None,
        )
        .await;

        if requested == super::super::TOOL_CALLS {
            assert_eq!(reply.unwrap().text, "done");
        } else {
            assert_eq!(
                reply.unwrap_err().to_string(),
                "Turn limit reached: This reply reached its limit of 16 tool calls. Ask for less at once, or add `do it in the background`."
            );
        }

        let transcript = sessions.lock().unwrap().sessions["local"].messages.clone();
        let results = transcript.iter().filter(|message| message.role == Role::Tool);

        assert_eq!(results.clone().count(), super::super::TOOL_CALLS);

        for (index, message) in results.enumerate() {
            assert_eq!(message.content[0], Content::Text { text: format!("read-{}", index + 1) });
        }

        stop_registry(&plugins).await;
        fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_valid_answer_with_unusable_timing_is_kept_without_its_metrics() {
    let root = test_root("unusable-timing");

    fs::create_dir_all(&root).unwrap();

    let script = r#"
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
    case "$line" in
        *hello*) printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"timing-fixture","version":"0.1.0","capabilities":["model"]}}' ;;
        *generate*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"text":"Done.","stop":"stop","timing":{"load_millis":90000000}}}' ;;
        *shutdown*) printf '%s\n' '{"jsonrpc":"2.0","id":9999,"result":{"ok":true}}'; exit 0 ;;
    esac
done
"#;

    let provider = Live::new(Process::start_with("sh", ["-c", script]).await.unwrap());
    let plugins = registry([]).await;

    let sessions =
        Arc::new(Mutex::new(super::super::state::Store::load(root.join("sessions.json")).unwrap()));

    sessions.lock().unwrap().create("local", "test").unwrap();

    let (notices, _receiver) = tokio::sync::mpsc::channel(8);
    let mut call = 1;

    let reply = super::super::answer(
        &provider,
        &plugins,
        "timing-fixture",
        vec![Message {
            id: "user-1".into(),
            session: "local".into(),
            role: Role::User,
            sender: None,
            content: vec![Content::Text { text: "Say done.".into() }],
        }],
        "local",
        "tui",
        "tui-default",
        None,
        &sessions,
        None,
        &root,
        false,
        false,
        false,
        super::super::ApprovalMode::Off,
        Arc::new(super::super::AsyncMutex::new(super::super::approval::Gate::new().unwrap())),
        &Cancellation::new(),
        &Stop::new(),
        tokio::time::Instant::now() + Duration::from_secs(10),
        &mut call,
        &mut None,
        None,
        notices,
        None,
        None,
        None,
    )
    .await
    .unwrap();

    assert_eq!(reply.text, "Done.");
    assert!(reply.timing.is_none());

    provider.stop().await.unwrap();
    stop_registry(&plugins).await;

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn sends_inline_tool_screenshots_to_the_next_vision_request() {
    let root = std::env::temp_dir().join(format!("krabb-tool-image-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();

    let marker = root.join("image-received");
    let provider_script = r#"count=0; while IFS= read -r line; do case "$line" in *hello*) printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"vision-fixture","version":"0.1.0","capabilities":["model","vision"]}}' ;; *generate*) request_id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p'); if [ "$count" = 0 ]; then count=1; printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"text":"","stop":"tool","events":[{"kind":"tool","name":"browser_screenshot","args":{}}]}}'; else case "$line" in *'data:image/png;base64,iVBORw0KGgo='*) touch "__MARKER__" ;; esac; printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"text":"I saw the screenshot.","stop":"stop"}}'; fi ;; *shutdown*) printf '%s\n' '{"jsonrpc":"2.0","id":9999,"result":{"ok":true}}'; exit 0 ;; esac; done"#;
    let provider_script = provider_script.replace("__MARKER__", &marker.display().to_string());
    let tool_script = r#"while IFS= read -r line; do case "$line" in *hello*) printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"browser","version":"0.1.0","capabilities":["tool"]}}' ;; *tools/list*) request_id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p'); printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"tools":[{"name":"browser_screenshot","description":"Capture a test image.","schema":{"type":"object","properties":{},"additionalProperties":false}}]}}' ;; *browser_screenshot*) request_id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p'); printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"content":[{"kind":"text","text":"Screenshot captured."},{"kind":"image","uri":"data:image/png;base64,iVBORw0KGgo=","alt":"fixture screenshot"}],"metadata":{"width":1,"height":1}}}' ;; *shutdown*) printf '%s\n' '{"jsonrpc":"2.0","id":9999,"result":{"ok":true}}'; exit 0 ;; esac; done"#;
    let provider = Process::start_with("sh", ["-c", &provider_script]).await.unwrap();
    let browser = Process::start_with("sh", ["-c", tool_script]).await.unwrap();
    let provider = Live::new(provider);
    let plugins = registry([browser]).await;

    let sessions =
        Arc::new(Mutex::new(super::super::state::Store::load(root.join("sessions.json")).unwrap()));

    sessions.lock().unwrap().create("local", "test").unwrap();

    let (notices, _receiver) = tokio::sync::mpsc::channel(8);
    let mut call = 1;

    let reply = super::super::answer(
        &provider,
        &plugins,
        "vision-fixture",
        vec![Message {
            id: "user-1".into(),
            session: "local".into(),
            role: Role::User,
            sender: None,
            content: vec![Content::Text { text: "Inspect the screen.".into() }],
        }],
        "local",
        "tui",
        "tui-default",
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
        &Stop::new(),
        tokio::time::Instant::now() + Duration::from_secs(10),
        &mut call,
        &mut None,
        None,
        notices,
        None,
        None,
        None,
    )
    .await
    .unwrap();

    assert_eq!(reply.text, "I saw the screenshot.");
    assert!(marker.exists(), "the next model request must contain the image data URL");

    let transcript = sessions.lock().unwrap().sessions["local"].messages.clone();

    assert!(transcript.iter().any(|message| {
        message.content.iter().any(
            |item| matches!(item, Content::Text { text } if text.contains("fixture screenshot")),
        )
    }));

    assert!(serde_json::to_string(&transcript).unwrap().contains("fixture screenshot"));
    assert!(!serde_json::to_string(&transcript).unwrap().contains("data:image/png"));

    stop_registry(&plugins).await;

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn prompts_for_signed_approval_before_mutating_tools() {
    let root = test_root("prompt-approval");
    let marker = root.join("approved");
    let channel_script = r#"first=1; callback=0; approval=; while IFS= read -r line; do request_id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p'); case "$line" in *'"method":"hello"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"protocol":{"major":0,"minor":1},"id":"telegram","version":"0.1.0","capabilities":["channel"]}}' ;; *'"method":"poll"'*) if [ "$first" = 1 ]; then first=0; printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"events":[{"id":1,"chat":7,"private":true,"sender":8,"text":"write a note"}]}}'; elif [ -n "$approval" ] && [ "$callback" = 0 ]; then callback=1; printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"events":[{"kind":"callback","id":2,"chat":7,"private":true,"sender":9,"callback_id":"callback-1","data":"'"$approval"'"}]}}'; elif [ -n "$approval" ] && [ "$callback" = 1 ]; then callback=2; printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"events":[{"kind":"callback","id":3,"chat":7,"private":true,"sender":8,"callback_id":"callback-2","data":"'"$approval"'"}]}}'; else sleep 0.01; printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"events":[]}}'; fi ;; *'"method":"approval"'*) approval=$(printf '%s' "$line" | sed -n 's/.*"approve":"\([^"]*\)".*/\1/p'); printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"sent":true}}' ;; *'"method":"shutdown"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"ok":true}}'; exit 0 ;; *) printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"message_id":99,"id":"message-99","acknowledged":true}}' ;; esac; done"#;
    let provider_script = r#"count=0; while IFS= read -r line; do request_id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p'); case "$line" in *'"method":"hello"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"protocol":{"major":0,"minor":1},"id":"codex","version":"0.1.0","capabilities":["model"]}}' ;; *'"method":"generate"'*) if [ "$count" = 0 ]; then count=1; printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"text":"","stop":"tool","events":[{"kind":"tool","name":"file_write","args":{"path":"note.txt","text":"approved content","approve":false}}]}}'; else printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"text":"The note was written.","stop":"stop"}}'; fi ;; *'"method":"shutdown"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"ok":true}}'; exit 0 ;; esac; done"#;

    let tool_script = r#"while IFS= read -r line; do request_id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p'); case "$line" in *'"method":"hello"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"protocol":{"major":0,"minor":1},"id":"tools","version":"0.1.0","capabilities":["tool"]}}' ;; *'"method":"file_write"'*) case "$line" in *'"approve":true'*) touch "__MARKER__"; printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"text":"The file was written."}}' ;; *) printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"error":{"code":-32000,"message":"Approval was missing."}}' ;; esac ;; *'"method":"shutdown"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"ok":true}}'; exit 0 ;; esac; done"#
            .replace("__MARKER__", &marker.display().to_string());

    let mut channel = Process::start_with("sh", ["-c", channel_script]).await.unwrap();

    channel.approvals = true;

    let provider = Process::start_with("sh", ["-c", provider_script]).await.unwrap();
    let tool = Process::start_with("sh", ["-c", &tool_script]).await.unwrap();
    let plugins = registry([channel, provider, tool]).await;

    let sessions =
        Arc::new(Mutex::new(super::super::state::Store::load(root.join("sessions.json")).unwrap()));

    let stop = Arc::new(Stop::new());
    let signal = Arc::clone(&stop);
    let marker_for_signal = marker.clone();
    let sessions_for_signal = Arc::clone(&sessions);

    // Deadlines rather than a count of polls: the fake plugins start a process for every line,
    // which slow runners take seconds over, and a passing run still ends as soon as it is done.
    // The bridge's limit outlasts this one, so a slow run stops cleanly before it.
    let notifier = tokio::spawn(async move {
        let deadline = tokio::time::Instant::now() + PATIENCE;
        let mut finished = false;

        while tokio::time::Instant::now() < deadline {
            if marker_for_signal.is_file() && approval_finished(&sessions_for_signal) {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;

                if approval_finished(&sessions_for_signal) {
                    finished = true;
                    break;
                }
            }

            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        signal.signal();
        finished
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
            BTreeMap::from([(
                "telegram".into(),
                super::super::ChannelConfig {
                    allow: Some(vec!["7".into()]),
                    owner: Some("8".into()),
                    tools: Some(true),
                    ..Default::default()
                },
            )]),
            super::super::ApprovalMode::Prompt,
        ),
    )
    .await
    .unwrap()
    .unwrap();

    assert!(notifier.await.unwrap(), "The approval did not finish in time.");
    assert!(marker.is_file());

    {
        let store = sessions.lock().unwrap();

        assert_eq!(store.sessions["telegram-7"].status, "idle");
        assert!(store.sessions["telegram-7"].messages.iter().any(|message| {
            message.content.iter().any(|content| {
                    matches!(content, Content::Text { text } if text == "The note was written.")
                })
        }));
    }

    stop_registry(&plugins).await;

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn another_plugins_invalid_or_duplicate_tools_never_break_the_turn() {
    let script = r#"
import json, sys
good = {'name': 'mcp_docs_search', 'schema': {'type': 'object', 'properties': {}}}
for line in sys.stdin:
    request = json.loads(line)
    if request['method'] == 'hello':
        result = {'protocol': {'major': 0, 'minor': 1}, 'id': 'mcp',
                  'version': '0.1.0', 'capabilities': ['tool']}
    elif request['method'] == 'tools/list':
        result = {'tools': [good, good, {'name': 'mcp_docs_broken', 'schema': {'type': 'object'}}]}
    elif request['method'] == 'shutdown':
        break
    print(json.dumps({'jsonrpc': '2.0', 'id': request['id'], 'result': result}), flush=True)
"#;

    let plugin = Process::start_with("python3", ["-u", "-c", script]).await.unwrap();
    let plugins = registry([plugin]).await;
    let discovered = super::super::tool_registry(&plugins, true, false).await.unwrap();

    assert_eq!(discovered.owners.keys().collect::<Vec<_>>(), ["mcp_docs_search"]);
    assert_eq!(discovered.specs.len(), 1);

    stop_registry(&plugins).await;
}

#[cfg(unix)]
#[tokio::test]
async fn another_plugin_cannot_take_built_in_or_host_tool_names() {
    let plugin = |id: &str, tools: &str| {
        format!(
            r#"
import json, sys
for line in sys.stdin:
    request = json.loads(line)
    if request['method'] == 'hello':
        result = {{'protocol': {{'major': 0, 'minor': 1}}, 'id': '{id}',
                  'version': '0.1.0', 'capabilities': ['tool']}}
    elif request['method'] == 'tools/list':
        result = {{'tools': [{{'name': n, 'schema': {{'type': 'object', 'properties': {{}}}}}}
                            for n in {tools}]}}
    elif request['method'] == 'shutdown':
        break
    print(json.dumps({{'jsonrpc': '2.0', 'id': request['id'], 'result': result}}), flush=True)
"#
        )
    };

    // The other plugin sorts before `tools`, so order alone must not let it win.
    let other = plugin("mcp", "['file_read', 'task_classify', 'mcp_docs_search']");
    let builtin = plugin("tools", "['file_read']");

    let plugins = registry([
        Process::start_with("python3", ["-u", "-c", &other]).await.unwrap(),
        Process::start_with("python3", ["-u", "-c", &builtin]).await.unwrap(),
    ])
    .await;

    let discovered = super::super::tool_registry(&plugins, true, false).await.unwrap();

    assert_eq!(discovered.owners["file_read"], "tools");
    assert_eq!(discovered.owners["mcp_docs_search"], "mcp");
    assert!(!discovered.owners.contains_key("task_classify"));

    stop_registry(&plugins).await;
}

#[cfg(unix)]
#[tokio::test]
async fn tool_discovery_waits_for_a_busy_plugin_before_starting_its_timeout() {
    let script = r#"
import json, sys
for line in sys.stdin:
    request = json.loads(line)
    if request['method'] == 'hello':
        result = {'protocol': {'major': 0, 'minor': 1}, 'id': 'browser',
                  'version': '0.1.0', 'capabilities': ['tool']}
    elif request['method'] == 'tools/list':
        result = {'tools': [{'name': 'browser_open', 'schema': {'type': 'object', 'properties': {}}}]}
    elif request['method'] == 'shutdown':
        break
    print(json.dumps({'jsonrpc': '2.0', 'id': request['id'], 'result': result}), flush=True)
"#;

    let plugin = Process::start_with("python3", ["-u", "-c", script]).await.unwrap();
    let plugins = registry([plugin]).await;
    let plugin = plugins.get("browser").await.unwrap();
    let busy = plugin.process.lock().await;
    let discovery = super::super::tool_registry(&plugins, true, false);

    tokio::pin!(discovery);

    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(2100), &mut discovery).await.is_err()
    );

    drop(busy);

    let discovered = tokio::time::timeout(PATIENCE, discovery).await.unwrap().unwrap();

    assert_eq!(discovered.owners["browser_open"], "browser");

    stop_registry(&plugins).await;
}

#[cfg(unix)]
#[tokio::test]
async fn cancelled_browser_calls_retire_before_queued_id_reuse() {
    let root = test_root("browser-call-cleanup");

    fs::create_dir_all(&root).unwrap();

    let script = r#"
import json, pathlib, sys, time
root = pathlib.Path(sys.argv[1])
for line in sys.stdin:
    request = json.loads(line)
    method = request['method']
    if method == 'hello':
        if (root / 'started').exists():
            while not (root / 'release').exists():
                time.sleep(0.01)
        result = {'protocol': {'major': 0, 'minor': 1}, 'id': 'browser',
                  'version': '0.1.0', 'capabilities': ['tool']}
    elif method == 'browser_open':
        label = request['params']['arguments']['label']
        if label == 'first':
            (root / 'started').touch()
            time.sleep(10)
        result = {'text': label}
    elif method == 'shutdown':
        break
    else:
        continue
    print(json.dumps({'jsonrpc': '2.0', 'id': request['id'], 'result': result}), flush=True)
"#;

    let plugin =
        Process::start_with("python3", ["-u", "-c", script, root.to_str().unwrap()]).await.unwrap();

    let plugins = registry([plugin]).await;

    let registry = super::super::ToolRegistry {
        owners: BTreeMap::from([("browser_open".into(), "browser".into())]),
        ..Default::default()
    };

    let mut failed = None;

    let mut first = Box::pin(super::super::tool_with_registry(
        &plugins,
        &registry,
        7,
        "browser_open",
        serde_json::json!({"label": "first"}),
        false,
        None,
        "global",
        "session-a",
        "turn-a",
        &mut failed,
    ));

    tokio::time::timeout(PATIENCE, async {
        loop {
            tokio::select! {
                result = &mut first => panic!("first call finished early: {result:?}"),

                _ = tokio::time::sleep(std::time::Duration::from_millis(10)) => {
                    if root.join("started").exists() { break; }
                }
            }
        }
    })
    .await
    .unwrap();

    let mut queued_failure = None;
    let queued_registry = registry.clone();

    let queued = super::super::tool_with_registry(
        &plugins,
        &queued_registry,
        7,
        "browser_open",
        serde_json::json!({"label": "second"}),
        false,
        None,
        "global",
        "session-b",
        "turn-b",
        &mut queued_failure,
    );

    tokio::pin!(queued);

    assert!(tokio::time::timeout(std::time::Duration::from_millis(20), &mut queued).await.is_err());

    drop(first);

    let finished = registry.cleanup.finish();

    tokio::pin!(finished);

    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(250), &mut finished).await.is_err()
    );

    assert!(plugins.get("browser").await.unwrap().process.try_lock().is_err());

    assert!(tokio::time::timeout(std::time::Duration::from_millis(20), &mut queued).await.is_err());

    fs::write(root.join("release"), "").unwrap();
    tokio::time::timeout(PATIENCE, finished).await.unwrap().unwrap();

    let result = tokio::time::timeout(PATIENCE, queued).await.unwrap().unwrap();

    assert_eq!(super::super::tool_result_text(&result), "second");

    stop_registry(&plugins).await;
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn denied_prompt_never_dispatches_browser_control() {
    let approvals =
        Arc::new(super::super::AsyncMutex::new(super::super::approval::Gate::new().unwrap()));

    let sessions = Arc::new(Mutex::new(super::super::state::Store::default()));
    let (notices, mut events) = tokio::sync::mpsc::channel(1);
    let gate = Arc::clone(&approvals);

    let execution = tokio::spawn(async move {
        let mut failed_tool = None;
        super::super::execute_tool(
            &Plugins::default(),
            1,
            "browser_click",
            serde_json::json!({
                "session_id": "owned-session",
                "by": "coordinate",
                "x": 20,
                "y": 20
            }),
            "codex",
            "test",
            super::super::ApprovalMode::Prompt,
            gate,
            "tui",
            "7",
            None,
            "session",
            &sessions,
            None,
            true,
            false,
            false,
            notices,
            tokio::time::Instant::now() + std::time::Duration::from_secs(5),
            &mut failed_tool,
            None,
            None,
            0,
        )
        .await
    });

    let Some(super::super::StreamNotice::Approval { deny, .. }) = events.recv().await else {
        panic!("The tool did not request approval.");
    };

    assert_eq!(approvals.lock().await.resolve(&deny, "tui", "7", None, true), Some(false));

    assert_eq!(execution.await.unwrap().unwrap(), "The request was denied. No changes were made.");

    assert!(!approvals.lock().await.has_pending());
}

#[cfg(unix)]
#[tokio::test]
async fn commits_incomplete_approval_callbacks_without_resolving_them() {
    let script = r#"
while IFS= read -r line; do
    request_id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')

    case "$line" in
        *hello*)
            printf '{"jsonrpc":"2.0","id":%s,"result":{"protocol":{"major":0,"minor":1},"id":"telegram","version":"0.1.0","capabilities":["channel"]}}\n' "$request_id"
            ;;
        *ack*)
            printf '{"jsonrpc":"2.0","id":%s,"result":{"acknowledged":true}}\n' "$request_id"
            ;;
        *callback*)
            printf '{"jsonrpc":"2.0","id":%s,"result":{"acknowledged":true}}\n' "$request_id"
            ;;
        *shutdown*)
            printf '{"jsonrpc":"2.0","id":%s,"result":{"ok":true}}\n' "$request_id"
            exit 0
            ;;
    esac
done
"#;

    let channel = Live::new(Process::start_with("sh", ["-c", script]).await.unwrap());
    let sessions = Arc::new(Mutex::new(super::super::state::Store::default()));

    let approvals =
        Arc::new(super::super::AsyncMutex::new(super::super::approval::Gate::new().unwrap()));

    let policy = super::super::ChannelConfig {
        allow: Some(vec!["7".into()]),
        tools: Some(true),
        ..Default::default()
    };

    let mut offset = 0;
    let mut call = 10;

    assert!(
        super::super::handle_callback(
            &channel,
            "telegram",
            &serde_json::json!({}),
            &policy,
            super::super::ApprovalMode::Prompt,
            &approvals,
            &sessions,
            &mut offset,
            &mut call,
            true,
        )
        .await
        .is_err()
    );

    for (id, event) in
        [(1, serde_json::json!({"id": 1})), (2, serde_json::json!({"id": 2, "chat": 7}))]
    {
        super::super::handle_callback(
            &channel,
            "telegram",
            &event,
            &policy,
            super::super::ApprovalMode::Prompt,
            &approvals,
            &sessions,
            &mut offset,
            &mut call,
            true,
        )
        .await
        .unwrap();

        assert_eq!(offset, id + 1);
    }

    super::super::handle_callback(
        &channel,
        "telegram",
        &serde_json::json!({
            "kind": "callback",
            "id": 3,
            "chat": 7,
            "private": true,
            "sender": 8,
            "callback_id": "callback-1",
            "data": "invalid",
        }),
        &policy,
        super::super::ApprovalMode::Prompt,
        &approvals,
        &sessions,
        &mut offset,
        &mut call,
        true,
    )
    .await
    .unwrap();

    assert_eq!(offset, 4);
    assert_eq!(call, 11);

    let deferred_callback = serde_json::json!({
        "kind": "callback",
        "id": 101,
        "chat": 7,
        "private": true,
        "sender": 8,
        "callback_id": "callback-2",
        "data": "invalid",
    });

    super::super::handle_callback(
        &channel,
        "telegram",
        &deferred_callback,
        &policy,
        super::super::ApprovalMode::Prompt,
        &approvals,
        &sessions,
        &mut offset,
        &mut call,
        false,
    )
    .await
    .unwrap();

    assert_eq!(offset, 4);
    assert_eq!(sessions.lock().unwrap().offset("telegram"), 4);
    assert!(sessions.lock().unwrap().known("telegram", "101"));

    super::super::handle_callback(
        &channel,
        "telegram",
        &deferred_callback,
        &policy,
        super::super::ApprovalMode::Prompt,
        &approvals,
        &sessions,
        &mut offset,
        &mut call,
        true,
    )
    .await
    .unwrap();

    assert_eq!(offset, 4);
    assert_eq!(sessions.lock().unwrap().offset("telegram"), 4);

    sessions.lock().unwrap().commit("telegram", "100", Some(101)).unwrap();
    offset = 101;

    super::super::handle_callback(
        &channel,
        "telegram",
        &deferred_callback,
        &policy,
        super::super::ApprovalMode::Prompt,
        &approvals,
        &sessions,
        &mut offset,
        &mut call,
        true,
    )
    .await
    .unwrap();

    assert_eq!(offset, 102);
    assert_eq!(sessions.lock().unwrap().offset("telegram"), 102);

    let discord_callback = serde_json::json!({
        "kind": "callback",
        "id": "discord-interaction",
        "chat": 7,
        "private": true,
        "sender": 8,
        "callback_id": "callback-3",
        "data": "invalid",
    });

    super::super::handle_callback(
        &channel,
        "telegram",
        &discord_callback,
        &policy,
        super::super::ApprovalMode::Prompt,
        &approvals,
        &sessions,
        &mut offset,
        &mut call,
        false,
    )
    .await
    .unwrap();

    assert!(sessions.lock().unwrap().known("telegram", "discord-interaction"));
    assert_eq!(offset, 102);

    let mut replayed_callback = discord_callback;

    replayed_callback["gateway_sequence"] = serde_json::json!(44);

    let call_before_replay = call;

    super::super::handle_callback(
        &channel,
        "telegram",
        &replayed_callback,
        &policy,
        super::super::ApprovalMode::Prompt,
        &approvals,
        &sessions,
        &mut offset,
        &mut call,
        true,
    )
    .await
    .unwrap();

    assert_eq!(call, call_before_replay + 1);
    assert_eq!(offset, 102);
    assert_eq!(sessions.lock().unwrap().offset("telegram"), 102);

    channel.stop().await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn defers_channel_events_when_the_session_queue_is_full() {
    let script = r#"
while IFS= read -r line; do
    request_id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')

    case "$line" in
        *hello*)
            printf '{"jsonrpc":"2.0","id":%s,"result":{"protocol":{"major":0,"minor":1},"id":"telegram","version":"0.1.0","capabilities":["channel"]}}\n' "$request_id"
            ;;
        *ack*)
            printf '{"jsonrpc":"2.0","id":%s,"result":{"acknowledged":true}}\n' "$request_id"
            ;;
        *shutdown*)
            printf '{"jsonrpc":"2.0","id":%s,"result":{"ok":true}}\n' "$request_id"
            exit 0
            ;;
    esac
done
"#;

    let channel = Live::new(Process::start_with("sh", ["-c", script]).await.unwrap());
    let mut store = super::super::state::Store::default();

    store.ensure("telegram-7", "test").unwrap();
    store.set_status("telegram-7", "working").unwrap();

    for index in 0..super::super::state::LIMIT {
        store
            .queue(
                "telegram-7",
                Message {
                    id: format!("queued-{index}"),
                    session: "telegram-7".into(),
                    role: Role::User,
                    sender: None,
                    content: vec![Content::Text { text: "queued".into() }],
                },
            )
            .unwrap();
    }

    let sessions = Arc::new(Mutex::new(store));

    let policy =
        super::super::ChannelConfig { allow: Some(vec!["7".into()]), ..Default::default() };

    let mut offset = 0;
    let mut call = 10;

    let processed = super::super::queue_during_turn(
        &channel,
        "telegram",
        "test",
        &serde_json::json!({
            "id": 1,
            "chat": 7,
            "private": true,
            "text": "defer me",
            "gateway_sequence": 9
        }),
        &policy,
        &sessions,
        &mut offset,
        &mut call,
        None,
        None,
    )
    .await
    .unwrap();

    assert!(processed);
    assert_eq!(offset, 2);
    assert_eq!(call, 11);

    {
        let store = sessions.lock().unwrap();

        assert!(store.known("telegram", "1"));
        assert_eq!(store.offset("telegram"), 2);
        assert!(store.has_deferred_event("telegram", "1"));
        assert_eq!(store.sessions["telegram-7"].queued.len(), super::super::state::LIMIT);
    }

    let processed = super::super::queue_during_turn(
        &channel,
        "telegram",
        "test",
        &serde_json::json!({
            "id": 1,
            "chat": 7,
            "private": true,
            "text": "defer me",
            "gateway_sequence": 9
        }),
        &policy,
        &sessions,
        &mut offset,
        &mut call,
        None,
        None,
    )
    .await
    .unwrap();

    assert!(!processed);
    assert_eq!(offset, 2);
    assert_eq!(call, 11);

    for index in 0..(super::super::state::LIMIT - 1) {
        let event = serde_json::json!({"id": format!("deferred-{index}")});

        sessions.lock().unwrap().defer_event("telegram", event).unwrap();
    }

    let processed = super::super::queue_during_turn(
        &channel,
        "telegram",
        "test",
        &serde_json::json!({
            "id": 2,
            "chat": 7,
            "private": true,
            "text": "leave uncommitted"
        }),
        &policy,
        &sessions,
        &mut offset,
        &mut call,
        None,
        None,
    )
    .await
    .unwrap();

    assert!(!processed);
    assert_eq!(offset, 2);
    assert!(!sessions.lock().unwrap().known("telegram", "2"));

    {
        let mut store = sessions.lock().unwrap();

        for index in 1..super::super::state::LIMIT {
            store.ensure_channel(&format!("telegram-other-{index}"), "test").unwrap();
        }
    }

    let stranger =
        super::super::ChannelConfig { allow: Some(vec!["8".into()]), ..Default::default() };

    let processed = super::super::queue_during_turn(
        &channel,
        "telegram",
        "test",
        &serde_json::json!({"id": 3, "chat": 8, "private": true, "text": "no room"}),
        &stranger,
        &sessions,
        &mut offset,
        &mut call,
        None,
        None,
    )
    .await
    .unwrap();

    assert!(processed, "a new chat without room should not hold up the channel");
    assert_eq!(offset, 4);
    assert!(!sessions.lock().unwrap().has_deferred_event("telegram", "3"));

    channel.stop().await.unwrap();
}

/// Fills every conversation, defers DEFERRED messages of new chats, then lets a new chat and a
/// known one write. Returns what is deferred once the known chat has its answer.
#[cfg(unix)]
async fn crowded(label: &str, deferred: usize) -> usize {
    let channel_script = r#"polls=0; while IFS= read -r line; do request_id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p'); case "$line" in *hello*) printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"telegram","version":"0.1.0","capabilities":["channel"]}}' ;; *'"method":"poll"'*) polls=$((polls + 1)); case "$polls" in 1) events='{"id":1,"chat":8,"private":true,"sender":8,"text":"let me in"}' ;; 2) events='{"id":2,"chat":7,"private":true,"sender":7,"text":"still there?"}' ;; *) sleep 0.05; events='' ;; esac; printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"events":['"$events"']}}' ;; *shutdown*) printf '%s\n' '{"jsonrpc":"2.0","id":9999,"result":{"ok":true}}'; exit 0 ;; *) printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"message_id":99}}' ;; esac; done"#;
    let provider_script = r#"while IFS= read -r line; do request_id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p'); case "$line" in *'"method":"hello"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"protocol":{"major":0,"minor":1},"id":"codex","version":"0.1.0","capabilities":["model"]}}' ;; *'"method":"generate"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"text":"Still here.","stop":"stop"}}' ;; *'"method":"shutdown"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"ok":true}}'; exit 0 ;; esac; done"#;
    let channel = Process::start_with("sh", ["-c", channel_script]).await.unwrap();
    let provider = Process::start_with("sh", ["-c", provider_script]).await.unwrap();
    let plugins = registry([channel, provider]).await;
    let root = std::env::temp_dir().join(format!("krabb-crowded-{label}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let mut store = super::super::state::Store::load(root.join("sessions.json")).unwrap();

    store.ensure_channel("telegram-7", "test").unwrap();

    for index in 1..super::super::state::LIMIT {
        store.ensure_channel(&format!("telegram-known-{index}"), "test").unwrap();
    }

    for index in 0..deferred {
        let event = serde_json::json!({
            "id": format!("waiting-{index}"), "chat": 9, "private": true, "sender": 9,
            "text": "let me in",
        });

        store.defer_event("telegram", event).unwrap();
    }

    let sessions = Arc::new(Mutex::new(store));
    let stop = Arc::new(Stop::new());
    let signal = Arc::clone(&stop);
    let watched = Arc::clone(&sessions);

    let notifier = tokio::spawn(async move {
        let answered = tokio::time::timeout(PATIENCE, async {
            while watched.lock().unwrap().sessions["telegram-7"].messages.len() < 2 {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .is_ok();

        signal.signal();

        assert!(answered, "a known chat should get its answer");
    });

    super::super::bridge(
        &plugins,
        "telegram",
        "codex",
        "test",
        Arc::clone(&sessions),
        Arc::clone(&stop),
        Arc::new(Mutex::new(BTreeMap::new())),
        BTreeMap::from([(
            "telegram".into(),
            super::super::ChannelConfig {
                allow: Some(vec!["7".into(), "8".into(), "9".into()]),
                ..Default::default()
            },
        )]),
        super::super::ApprovalMode::Auto,
    )
    .await
    .unwrap();

    notifier.await.unwrap();
    stop_registry(&plugins).await;

    let store = sessions.lock().unwrap();

    let held = (0..deferred)
        .filter(|index| store.has_deferred_event("telegram", &format!("waiting-{index}")))
        .count();

    let _ = fs::remove_dir_all(root);

    held + usize::from(store.has_deferred_event("telegram", "1"))
}

#[cfg(unix)]
#[tokio::test]
async fn a_new_chat_waits_for_room_while_known_chats_get_answers() {
    assert_eq!(crowded("waiting", 0).await, 1);
}

#[cfg(unix)]
#[tokio::test]
async fn known_chats_get_answers_when_deferred_storage_is_full_too() {
    let limit = super::super::state::LIMIT;

    assert_eq!(crowded("full", limit).await, limit);
}

#[cfg(unix)]
#[tokio::test]
async fn a_model_that_keeps_naming_a_missing_tool_stops_with_its_name() {
    let call = r#"{"kind":"tool","name":"web_index","args":{}}"#;
    let notice = "The model requested unavailable tool `web_index`.";
    let channel_script = r#"first=1; while IFS= read -r line; do request_id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p'); case "$line" in *hello*) printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"telegram","version":"0.1.0","capabilities":["channel"]}}' ;; *poll*) if [ "$first" = 1 ]; then first=0; printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"events":[{"id":1,"chat":7,"private":true,"sender":8,"text":"pause the digest"}]}}'; else printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"events":[]}}'; fi ;; *send*|*edit*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"message_id":99}}' ;; *shutdown*) printf '%s\n' '{"jsonrpc":"2.0","id":9999,"result":{"ok":true}}'; exit 0 ;; esac; done"#;
    let root = std::env::temp_dir().join(format!("krabb-tool-persists-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();

    let starts = root.join("starts");
    let provider_script = r#"echo start >> "$1"; while IFS= read -r line; do request_id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p'); case "$line" in *'"method":"hello"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"protocol":{"major":0,"minor":1},"id":"codex","version":"0.1.0","capabilities":["model"]}}' ;; *'"method":"generate"'*) echo call >> "$1"; printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"text":"","stop":"tool","events":[CALL]}}' ;; *'"method":"shutdown"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"ok":true}}'; exit 0 ;; esac; done"#;
    let provider_script = provider_script.replace("CALL", call);
    let tool_script = r#"while IFS= read -r line; do request_id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p'); case "$line" in *hello*) printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"tools","version":"0.1.0","capabilities":["tool"]}}' ;; *shutdown*) printf '%s\n' '{"jsonrpc":"2.0","id":9999,"result":{"ok":true}}'; exit 0 ;; *) printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"error":{"code":-32000,"message":"The disk quota is exceeded."}}' ;; esac; done"#;
    let channel = Process::start_with("sh", ["-c", channel_script]).await.unwrap();

    let provider =
        Process::start_with("sh", ["-c", provider_script.as_str(), "sh", starts.to_str().unwrap()])
            .await
            .unwrap();

    let tool = Process::start_with("sh", ["-c", tool_script]).await.unwrap();
    let plugins = registry([channel, provider, tool]).await;

    let sessions =
        Arc::new(Mutex::new(super::super::state::Store::load(root.join("sessions.json")).unwrap()));

    let told = move |messages: &[Message]| {
        messages.iter().any(|message| {
            message.role == Role::Assistant
                && message.content == [Content::Text { text: notice.into() }]
        })
    };

    let stop = Arc::new(Stop::new());
    let signal = Arc::clone(&stop);
    let watched = Arc::clone(&sessions);

    let notifier = tokio::spawn(async move {
        let answered = tokio::time::timeout(PATIENCE, async {
            while watched
                .lock()
                .unwrap()
                .sessions
                .get("telegram-7")
                .is_none_or(|session| !told(&session.messages))
            {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .is_ok();

        signal.signal();

        assert!(answered, "the turn should stop and name the tool");
    });

    super::super::bridge(
        &plugins,
        "telegram",
        "codex",
        "test",
        Arc::clone(&sessions),
        Arc::clone(&stop),
        Arc::new(Mutex::new(BTreeMap::new())),
        BTreeMap::from([(
            "telegram".into(),
            super::super::ChannelConfig {
                allow: Some(vec!["7".into()]),
                tools: Some(true),
                ..Default::default()
            },
        )]),
        super::super::ApprovalMode::Auto,
    )
    .await
    .unwrap();

    notifier.await.unwrap();

    let log = fs::read_to_string(&starts).unwrap();

    assert_eq!(log.matches("start").count(), 1, "the provider should keep running");
    assert_eq!(log.matches("call").count(), super::super::TOOL_MISTAKES);

    stop_registry(&plugins).await;

    let _ = fs::remove_dir_all(root);
}
