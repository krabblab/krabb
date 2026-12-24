use super::*;

#[test]
fn scheduled_message_requires_an_explicit_bounded_destination() {
    let message = super::super::scheduled_message(&serde_json::json!({
        "channel": "telegram",
        "chat": "12345",
        "private": true,
        "thread": "topic-1",
        "text": "  Backup finished.  "
    }))
    .unwrap();

    assert_eq!(message.channel, "telegram");
    assert_eq!(message.chat, "12345");
    assert!(message.private);
    assert_eq!(message.thread.as_deref(), Some("topic-1"));
    assert_eq!(message.text, "Backup finished.");

    let destination = super::super::AuthorizedDestination {
        channel: "telegram".into(),
        chat: "12345".into(),
        private: true,
        thread: Some("topic-1".into()),
    };

    assert!(super::super::matches_authorized_destination(&message, &destination));

    assert!(!super::super::matches_authorized_destination(
        &message,
        &super::super::AuthorizedDestination { chat: "elsewhere".into(), ..destination.clone() }
    ));

    assert_ne!(
        super::super::scheduled_delivery_id("schedule-42", 11, 0),
        super::super::scheduled_delivery_id("schedule-42", 12, 0)
    );

    assert_ne!(
        super::super::scheduled_delivery_id("schedule-42", 11, 0),
        super::super::scheduled_delivery_id("schedule-42", 11, 1)
    );

    assert!(
        super::super::scheduled_message(&serde_json::json!({
            "channel": "telegram",
            "private": true,
            "text": "hello"
        }))
        .is_err()
    );

    assert!(
        super::super::scheduled_message(&serde_json::json!({
            "channel": "telegram",
            "chat": "12345",
            "private": true,
            "text": "hello\n\u{0000}"
        }))
        .is_err()
    );

    assert!(
        super::super::scheduled_message(&serde_json::json!({
            "channel": "telegram",
            "chat": "12345\n",
            "private": true,
            "text": "hello"
        }))
        .is_err()
    );
}

#[cfg(unix)]
#[tokio::test]
async fn scheduled_message_queues_through_an_installed_channel() {
    let root = test_root("scheduled-message");

    let script = r#"
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p')
    case "$line" in
        *'"method":"hello"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"protocol":{"major":0,"minor":1},"id":"telegram","version":"0.1.0","capabilities":["channel"]}}' ;;
        *'"method":"shutdown"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"ok":true}}'; exit 0 ;;
    esac
done
"#;

    let process = Process::start_with("sh", ["-c", script]).await.unwrap();
    let plugins = registry([process]).await;

    let destination = super::super::AuthorizedDestination {
        channel: "telegram".into(),
        chat: "12345".into(),
        private: true,
        thread: None,
    };

    let message_tools = super::super::scheduled_message_tools(&plugins, Some(&destination)).await;

    assert_eq!(message_tools.len(), 1);
    assert_eq!(message_tools[0].name, "message_send");
    assert_eq!(message_tools[0].schema["properties"]["channel"]["const"], "telegram");
    assert!(super::super::scheduled_message_tools(&plugins, None).await.is_empty());

    let sessions =
        Arc::new(Mutex::new(super::super::state::Store::load(root.join("sessions.json")).unwrap()));
    {
        let mut store = sessions.lock().unwrap();
        store.ensure_schedule("schedule-42", "test").unwrap();
        store
            .begin_with_roles(
                "schedule-42",
                Message {
                    id: "schedule-user".into(),
                    session: "schedule-42".into(),
                    role: Role::User,
                    sender: Some("scheduler".into()),
                    content: vec![Content::Text { text: "send a message".into() }],
                },
                Vec::new(),
            )
            .unwrap();
    }

    let (notices, _received) = tokio::sync::mpsc::channel(1);

    let mut failed_tool = None;

    let result = super::super::execute_tool(
        &plugins,
        8,
        "message_send",
        serde_json::json!({
            "channel": "telegram",
            "chat": "12345",
            "private": true,
            "thread": null,
            "text": "Backup finished."
        }),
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
        false,
        false,
        false,
        notices,
        tokio::time::Instant::now() + Duration::from_secs(1),
        &mut failed_tool,
        Some(&destination),
        Some(11),
        0,
    )
    .await
    .unwrap();

    assert_eq!(result, "Message queued for delivery through telegram.");

    let mut failed_tool = None;

    super::super::execute_tool(
        &plugins,
        8,
        "message_send",
        serde_json::json!({
            "channel": "telegram",
            "chat": "12345",
            "private": true,
            "thread": null,
            "text": "Backup finished."
        }),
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
        false,
        false,
        false,
        tokio::sync::mpsc::channel(1).0,
        tokio::time::Instant::now() + Duration::from_secs(1),
        &mut failed_tool,
        Some(&destination),
        Some(12),
        0,
    )
    .await
    .unwrap();

    {
        let store = sessions.lock().unwrap();

        assert_eq!(store.outbox.len(), 2);
        assert_ne!(store.outbox[0].id, store.outbox[1].id);
        assert_eq!(store.outbox[0].channel, "telegram");
        assert_eq!(store.outbox[0].chat, "12345");
        assert!(store.outbox[0].private);
        assert_eq!(store.outbox[0].text, "Backup finished.");
    }

    stop_registry(&plugins).await;

    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn scheduled_message_delivers_to_an_authorized_local_tui_session() {
    let root = test_root("scheduled-tui-message");

    let sessions =
        Arc::new(Mutex::new(super::super::state::Store::load(root.join("sessions.json")).unwrap()));
    {
        let mut store = sessions.lock().unwrap();
        store.ensure_schedule("schedule-51", "test").unwrap();
        store.ensure("tui-default", "test").unwrap();
        store
            .begin_with_roles(
                "schedule-51",
                Message {
                    id: "schedule-user-1700000000000".into(),
                    session: "schedule-51".into(),
                    role: Role::User,
                    sender: Some("scheduler".into()),
                    content: vec![Content::Text { text: "send a ping".into() }],
                },
                Vec::new(),
            )
            .unwrap();
    }

    let destination = super::super::AuthorizedDestination {
        channel: "tui".into(),
        chat: "tui-default".into(),
        private: false,
        thread: None,
    };

    assert_eq!(
        super::super::scheduled_message_tools(&Plugins::default(), Some(&destination)).await.len(),
        1
    );

    let mut failed_tool = None;
    let send_started = super::super::unix_timestamp_millis();

    let result = super::super::execute_tool(
        &Plugins::default(),
        1,
        "message_send",
        serde_json::json!({
            "channel": "tui",
            "chat": "tui-default",
            "private": false,
            "thread": null,
            "text": "Ping!"
        }),
        "codex",
        "test",
        super::super::ApprovalMode::Auto,
        Arc::new(super::super::AsyncMutex::new(super::super::approval::Gate::new().unwrap())),
        "scheduler",
        "51",
        None,
        "schedule-51",
        &sessions,
        None,
        false,
        false,
        false,
        tokio::sync::mpsc::channel(1).0,
        tokio::time::Instant::now() + Duration::from_secs(1),
        &mut failed_tool,
        Some(&destination),
        Some(9001),
        0,
    )
    .await
    .unwrap();

    let send_finished = super::super::unix_timestamp_millis();

    assert_eq!(result, "Message added to TUI session tui-default.");

    let message =
        sessions.lock().unwrap().sessions["tui-default"].messages.last().cloned().unwrap();

    assert_eq!(message.role, Role::Assistant);

    let (timestamp, key) =
        message.id.strip_prefix("schedule-notice-at-").unwrap().split_once('-').unwrap();

    let timestamp = timestamp.parse::<u128>().unwrap();

    assert!((send_started..=send_finished).contains(&timestamp));
    assert_eq!(key, "schedule-51-run-9001-tool-0");
    assert!(message.id.ends_with(&super::super::scheduled_delivery_id("schedule-51", 9001, 0)));
    assert_eq!(message.content, vec![Content::Text { text: "Ping!".into() }]);

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn a_clipped_streamed_answer_streams_its_limit_notice() {
    let root = test_root("clipped-stream-notice");

    let provider_script = r#"
import json, sys
for line in sys.stdin:
    request = json.loads(line)
    method = request.get('method')
    if method == 'hello':
        result = {'protocol': {'major': 0, 'minor': 1}, 'id': 'codex', 'version': '0.1.0',
                  'capabilities': ['model']}
    elif method == 'generate':
        for _ in range(5):
            event = {'kind': 'text', 'text': 'x' * 60000}
            print(json.dumps({'jsonrpc': '2.0', 'method': 'event', 'params': {'event': event}}),
                  flush=True)
        result = {'text': 'x' * 300000, 'stop': 'stop'}
    elif method == 'shutdown':
        break
    else:
        continue
    print(json.dumps({'jsonrpc': '2.0', 'id': request['id'], 'result': result}), flush=True)
"#;

    let provider = Process::start_with("python3", ["-u", "-c", provider_script]).await.unwrap();
    let plugins = registry([provider]).await;
    let provider = plugins.get("codex").await.unwrap();

    let sessions =
        Arc::new(Mutex::new(super::super::state::Store::load(root.join("sessions.json")).unwrap()));

    let question = Message {
        id: "schedule-user".into(),
        session: "schedule-53".into(),
        role: Role::User,
        sender: Some("scheduler".into()),
        content: vec![Content::Text { text: "Write a long report.".into() }],
    };

    {
        let mut store = sessions.lock().unwrap();
        store.ensure_schedule("schedule-53", "test").unwrap();
        store.begin_with_roles("schedule-53", question.clone(), Vec::new()).unwrap();
    }

    let stop = Stop::new();

    let (notices, mut received) = tokio::sync::mpsc::channel(8);

    let drain = tokio::spawn(async move {
        let mut text = String::new();

        while let Some(notice) = received.recv().await {
            if let super::super::StreamNotice::Text(part) = notice {
                text.push_str(&part);
            }
        }

        text
    });

    let mut call = 1;
    let mut failed_tool = None;

    let reply = answer(
        &provider,
        &plugins,
        "test",
        vec![question],
        "schedule-53",
        "scheduler",
        "53",
        None,
        &sessions,
        Some(&root),
        &root,
        false,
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
        Some(9003),
        None,
    )
    .await
    .unwrap();

    let delivered = drain.await.unwrap();

    assert!(reply.text.ends_with(krabb_core::types::CLIP_NOTICE));
    assert!(delivered.ends_with(krabb_core::types::CLIP_NOTICE));

    stop_registry(&plugins).await;

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn scheduled_agent_uses_the_authorized_default_tui_message_tool() {
    let root = test_root("scheduled-agent-tui-message");

    let provider_script = r#"
count=0
while IFS= read -r line; do
    request_id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p')

    case "$line" in
        *'"method":"hello"'*)
            printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"protocol":{"major":0,"minor":1},"id":"codex","version":"0.1.0","capabilities":["model"]}}'
            ;;
        *'"method":"generate"'*)
            if [ "$count" = 0 ]; then
                count=1

                case "$line" in
                    *'"name":"message_send"'*)
                        printf '%s\n' '{"jsonrpc":"2.0","method":"event","params":{"event":{"kind":"text","text":"Checking…"}}}'
                        printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"text":"Checking…","stop":"tool","events":[{"kind":"tool","name":"message_send","args":{"channel":"tui","chat":"tui-default","private":false,"thread":null,"text":"Ping!"}}]}}'
                        ;;
                    *)
                        printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"text":"I do not have a tool for sending a TUI message.","stop":"stop"}}'
                        ;;
                esac
            else
                printf '%s\n' '{"jsonrpc":"2.0","method":"event","params":{"event":{"kind":"text","text":"DONE: "}}}' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"text":"DONE: Ping sent to the TUI.","stop":"stop"}}'
            fi
            ;;
        *'"method":"shutdown"'*)
            printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"ok":true}}'
            exit 0
            ;;
    esac
done
"#;

    let provider = Process::start_with("sh", ["-c", provider_script]).await.unwrap();
    let plugins = registry([provider]).await;
    let provider = plugins.get("codex").await.unwrap();

    let sessions =
        Arc::new(Mutex::new(super::super::state::Store::load(root.join("sessions.json")).unwrap()));
    {
        let mut store = sessions.lock().unwrap();
        store.ensure_schedule("schedule-52", "test").unwrap();
        store.ensure("tui-default", "test").unwrap();
        store
            .begin_with_roles(
                "schedule-52",
                Message {
                    id: "schedule-user".into(),
                    session: "schedule-52".into(),
                    role: Role::User,
                    sender: Some("scheduler".into()),
                    content: vec![Content::Text {
                        text: "Ping me on the default TUI chat.".into(),
                    }],
                },
                Vec::new(),
            )
            .unwrap();
    }

    let destination = super::super::AuthorizedDestination {
        channel: "tui".into(),
        chat: "tui-default".into(),
        private: false,
        thread: None,
    };

    let stop = Stop::new();
    let (notices, mut received) = tokio::sync::mpsc::channel(8);

    let drain = tokio::spawn(async move {
        let mut text = String::new();

        while let Some(notice) = received.recv().await {
            if let super::super::StreamNotice::Text(part) = notice {
                text.push_str(&part);
            }
        }

        text
    });

    let mut call = 1;
    let mut failed_tool = None;

    let reply = answer(
        &provider,
        &plugins,
        "test",
        vec![Message {
            id: "schedule-instruction".into(),
            session: "schedule-52".into(),
            role: Role::User,
            sender: Some("scheduler".into()),
            content: vec![Content::Text { text: "Ping me on the default TUI chat.".into() }],
        }],
        "schedule-52",
        "scheduler",
        "52",
        None,
        &sessions,
        Some(&root),
        &root,
        false,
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
        Some(destination),
        Some(9002),
        None,
    )
    .await
    .unwrap();

    let delivered = drain.await.unwrap();

    assert_eq!(delivered, "Checking…DONE: Ping sent to the TUI.");

    assert_eq!(reply.text, "DONE: Ping sent to the TUI.");

    let message = {
        let store = sessions.lock().unwrap();
        store.sessions["tui-default"].messages.last().unwrap().clone()
    };

    assert_eq!(message.role, Role::Assistant);
    assert_eq!(message.content, vec![Content::Text { text: "Ping!".into() }]);

    stop_registry(&plugins).await;

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn bridge_delivers_outbox_messages_through_other_loaded_channels() {
    let root = test_root("scheduled-channel-delivery");
    let marker = root.join("discord-delivered");

    fs::create_dir_all(&root).unwrap();

    let primary_script = r#"
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p')
    case "$line" in
        *'"method":"hello"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"protocol":{"major":0,"minor":1},"id":"telegram","version":"0.1.0","capabilities":["channel"]}}' ;;
        *'"method":"poll"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"events":[]}}' ;;
        *'"method":"shutdown"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"ok":true}}'; exit 0 ;;
    esac
done
"#;

    let other_script = r#"
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p')
    case "$line" in
        *'"method":"hello"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"protocol":{"major":0,"minor":1},"id":"discord","version":"0.1.0","capabilities":["channel"]}}' ;;
        *'"method":"send"'*) touch '__MARKER__'; printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"message_id":9}}' ;;
        *'"method":"shutdown"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"ok":true}}'; exit 0 ;;
    esac
done
"#;

    let other_script = other_script.replace("__MARKER__", &marker.display().to_string());

    let provider_script = r#"
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p')
    case "$line" in
        *'"method":"hello"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"protocol":{"major":0,"minor":1},"id":"codex","version":"0.1.0","capabilities":["model"]}}' ;;
        *'"method":"shutdown"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"ok":true}}'; exit 0 ;;
    esac
done
"#;

    let primary = Process::start_with("sh", ["-c", primary_script]).await.unwrap();
    let other = Process::start_with("sh", ["-c", &other_script]).await.unwrap();
    let provider = Process::start_with("sh", ["-c", provider_script]).await.unwrap();
    let plugins = registry([primary, other, provider]).await;

    let sessions =
        Arc::new(Mutex::new(super::super::state::Store::load(root.join("sessions.json")).unwrap()));

    sessions
        .lock()
        .unwrap()
        .queue_delivery("delivery-1", "discord", "room-9", false, None, "Backup complete.")
        .unwrap();

    let stop = Arc::new(Stop::new());
    let signal = Arc::clone(&stop);
    let sessions_for_signal = Arc::clone(&sessions);

    let notifier = tokio::spawn(async move {
        let deadline = tokio::time::Instant::now() + PATIENCE;

        while tokio::time::Instant::now() < deadline {
            if sessions_for_signal.lock().unwrap().outbox.is_empty() {
                break;
            }

            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        signal.signal();
    });

    tokio::time::timeout(
        PATIENCE * 2,
        super::super::bridge_with_media(
            &plugins,
            "telegram",
            "codex",
            "test",
            Arc::clone(&sessions),
            Arc::clone(&stop),
            Arc::new(Mutex::new(BTreeMap::new())),
            crate::tests::configured("telegram"),
            super::super::ApprovalMode::Off,
            false,
            root.clone(),
            root.join("workspace"),
            root.join("media"),
            Arc::new(super::super::AsyncMutex::new(super::super::approval::Gate::new().unwrap())),
            10,
        ),
    )
    .await
    .unwrap()
    .unwrap();

    notifier.await.unwrap();

    assert!(marker.is_file());
    assert!(sessions.lock().unwrap().outbox.is_empty());

    stop_registry(&plugins).await;

    let _ = fs::remove_dir_all(root);
}
