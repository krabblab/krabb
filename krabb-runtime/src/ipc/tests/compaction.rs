use super::*;

#[test]
fn compaction_keeps_the_two_newest_user_turns() {
    let messages = (0..4)
        .map(|index| Message {
            id: format!("user-{index}"),
            session: "main".into(),
            role: Role::User,
            sender: None,
            content: vec![Content::Text { text: format!("turn {index}") }],
        })
        .collect::<Vec<_>>();

    assert_eq!(compaction_boundary(&messages), Some(2));
    assert_eq!(compaction_boundary(&messages[2..]), None);
}

#[test]
fn skips_a_compaction_when_the_last_message_is_a_compaction_result() {
    let message = |id: &str, role, text: &str| Message {
        id: id.into(),
        session: "main".into(),
        role,
        sender: None,
        content: vec![Content::Text { text: text.into() }],
    };

    let mut messages = vec![message(
        "tui-system-interaction-assistant-1709164860000-1",
        Role::Assistant,
        "Compacted 11 older messages into a summary; kept 5 recent messages.",
    )];

    assert!(last_interaction_was_compaction(&messages));

    messages.push(message("tui-user-1709164900000-2", Role::User, "New topic"));

    assert!(!last_interaction_was_compaction(&messages));

    messages.push(message("tui-assistant-1709164960000-2", Role::Assistant, "New reply"));

    assert!(!last_interaction_was_compaction(&messages));
}

#[cfg(unix)]
#[tokio::test]
async fn failed_compaction_retires_requests_before_reusing_ids() {
    for mode in ["timeout", "deadline", "cancel"] {
        let state = pending_tui_provider(mode).await;
        let compacting = Arc::clone(&state);

        let deadline = tokio::time::Instant::now()
            + Duration::from_secs(if mode == "deadline" { 1 } else { 300 });

        let task = tokio::spawn(async move {
            let provider = compacting.plugins.get("fixture").await.unwrap();
            super::super::compact_reserved(
                &compacting,
                "turn",
                "owner",
                &provider,
                7,
                true,
                deadline,
            )
            .await
            .err()
            .expect("compaction must fail")
        });

        wait_for_tui_request(&state, 0).await;

        if mode == "cancel" {
            crate::cancellation(&state.cancels, "turn").request();
        } else {
            advance_tui_time(if mode == "timeout" { 301 } else { 2 }).await;
        }

        tokio::time::timeout(Duration::from_secs(5), task).await.unwrap().unwrap();

        assert!(state.sessions.lock().unwrap().sessions["turn"].compacted_context.is_none());

        let provider = state.plugins.get("fixture").await.unwrap();

        let reply = tokio::time::timeout(
            Duration::from_secs(5),
            provider.call(krabb_core::types::Request::call(7, "generate", json!({}))),
        )
        .await
        .unwrap()
        .unwrap();

        assert_eq!(reply.result.unwrap()["text"], "fresh answer");

        provider.stop().await.unwrap();
        std::fs::remove_dir_all(&state.home).unwrap();
    }
}

#[cfg(unix)]
#[tokio::test]
async fn automatic_compaction_and_generation_share_the_turn_deadline() {
    let state = pending_tui_provider("budget").await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
    let (server, _) = listener.accept().await.unwrap();
    let (_, mut output) = server.into_split();
    let answering = Arc::clone(&state);

    let handle = tokio::spawn(async move {
        super::super::session_answer(
            &IpcRequest::call(
                7,
                "secret",
                "session.answer",
                json!({"id": "turn", "plugin": "fixture"}),
            ),
            &answering,
            &mut output,
        )
        .await
    });

    for index in 0..2 {
        wait_for_tui_request(&state, index).await;
        advance_tui_time(110).await;
        std::fs::write(state.home.join(format!("release-{index}")), "").unwrap();
    }

    wait_for_tui_request(&state, 2).await;
    advance_tui_time(81).await;
    tokio::time::timeout(Duration::from_secs(5), handle).await.unwrap().unwrap().unwrap();

    let mut reader = BufReader::new(client);

    let response = loop {
        let response: IpcResponse = jsonl::read(&mut reader, FRAME).await.unwrap().unwrap();

        if response.result.as_ref().is_some_and(|result| result["done"] == true) {
            break response;
        }

        assert!(response.error.is_none());
        assert_eq!(response.result.unwrap()["event"], "system");
    };

    assert_eq!(response.result.unwrap()["task"]["state"], "waiting");

    {
        let sessions = state.sessions.lock().unwrap();
        let session = &sessions.sessions["turn"];

        assert!(session.compacted_context.is_some());
        assert_eq!(session.messages.len(), 5);
        assert!(
            session.messages.last().unwrap().content[0]
                .render()
                .starts_with("The request failed. Its saved task will retry no earlier than ")
        );

        assert_eq!(sessions.tasks.len(), 1);
        assert!(sessions.tasks.values().all(|task| task.result.is_none()));
        let task = sessions.tasks.values().next().unwrap();

        assert_eq!(task.failures, 1);
        assert_eq!(task.retry.as_ref().unwrap().failure.kind, krabb_core::failure::Kind::TimedOut);

        assert!(task.retry.as_ref().unwrap().at > crate::unix_seconds());

        assert_eq!(session.status, "idle");
        assert!(!session.reservation_active);
    }

    assert!(!state.cancels.lock().unwrap().contains_key("turn"));

    state.plugins.get("fixture").await.unwrap().stop().await.unwrap();
    std::fs::remove_dir_all(&state.home).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn compacts_reserved_history_with_the_selected_model() {
    use std::os::unix::fs::PermissionsExt;

    let state = state_at("session-compact");

    std::fs::create_dir_all(&state.home).unwrap();

    let session_path = test_store_path("session-compact");

    {
        let mut store = state.sessions.lock().unwrap();
        store.create("tui-work", "codex").unwrap();

        for index in 0..4 {
            store
                .append(
                    "tui-work",
                    Message {
                        id: format!("user-{index}"),
                        session: "tui-work".into(),
                        role: Role::User,
                        sender: Some("tui".into()),
                        content: vec![Content::Text { text: format!("goal {index}") }],
                    },
                )
                .unwrap();
            store
                .append(
                    "tui-work",
                    Message {
                        id: format!("assistant-{index}"),
                        session: "tui-work".into(),
                        role: Role::Assistant,
                        sender: None,
                        content: vec![Content::Text { text: format!("answer {index}") }],
                    },
                )
                .unwrap();
        }

        store.reserve("tui-work", "owner".into()).unwrap();
    }

    let binary = PathBuf::from(format!("/tmp/krabb-ipc-compact-{}", std::process::id()));

    let script = r##"#!/bin/sh
while IFS= read -r line; do
    case "$line" in
        *hello*) printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"codex","version":"0.1.0","capabilities":["model"]}}' ;;
        *generate*) touch __STARTED__; while [ ! -e __CONTINUE__ ]; do sleep 0.01; done; printf '%s\n' '{"jsonrpc":"2.0","id":7,"result":{"text":"Keep the user goals and choices.","stop":"stop"}}' ;;
        *shutdown*) printf '%s\n' '{"jsonrpc":"2.0","id":9999,"result":{"ok":true}}'; exit 0 ;;
    esac
done"##;

    let script = script
        .replace("__STARTED__", &state.home.join("started").display().to_string())
        .replace("__CONTINUE__", &state.home.join("continue").display().to_string());

    std::fs::write(&binary, script).unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();

    let process = krabb_core::plugin::Process::start(&binary).await.unwrap();

    state.plugins.insert(crate::Live::new(process)).await;

    let provider = state.plugins.get("codex").await.unwrap();

    let transcript = state.sessions.lock().unwrap().sessions["tui-work"].messages.clone();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
    let (server, _) = listener.accept().await.unwrap();
    let (_, mut output) = server.into_split();

    let request = IpcRequest::call(
        7,
        "secret",
        "session.compact",
        json!({"id": "tui-work", "owner": "owner", "plugin": "codex"}),
    );

    let compact = super::super::session_compact(&request, &state, &mut output);

    tokio::pin!(compact);

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            tokio::select! {
                result = &mut compact => panic!("compaction finished early: {result:?}"),

                _ = tokio::time::sleep(Duration::from_millis(10)) => {
                    if state.home.join("started").exists() { break; }
                }
            }
        }
    })
    .await
    .unwrap();

    {
        let mut sessions = state.sessions.lock().unwrap();
        let session = sessions.sessions.get_mut("tui-work").unwrap();
        session.reservation_until = Some(0);

        assert!(session.reservation_active);
    }

    assert!(
        dispatch(
            &IpcRequest::call(8, "secret", "session.reserve", json!({"id": "tui-work"})),
            &state,
        )
        .is_err()
    );

    std::fs::write(state.home.join("continue"), "").unwrap();
    tokio::time::timeout(Duration::from_secs(5), compact).await.unwrap().unwrap();

    let response: IpcResponse =
        jsonl::read(&mut BufReader::new(client), FRAME).await.unwrap().unwrap();

    let response = response.result.unwrap();

    assert_eq!(response["compacted"], true);

    let result = {
        let sessions = state.sessions.lock().unwrap();
        let session = &sessions.sessions["tui-work"];

        assert!(!session.reservation_active);

        super::super::CompactResult {
            messages: session.compacted_context.clone().unwrap(),
            removed: response["removed"].as_u64().unwrap() as usize,
        }
    };

    assert_eq!(result.removed, 4);
    assert_eq!(result.messages.len(), 5);

    assert_eq!(
        result.messages[0].content[0].render(),
        "Earlier conversation summary:\nKeep the user goals and choices."
    );

    assert_eq!(result.messages[1].id, "user-2");
    assert_eq!(result.messages[4].id, "assistant-3");

    let mut continued = {
        let sessions = state.sessions.lock().unwrap();
        let session = &sessions.sessions["tui-work"];

        assert_eq!(session.messages, transcript);
        assert_eq!(session.compacted_context.as_deref(), Some(result.messages.as_slice()));
        assert_eq!(session.compacted_through.as_deref(), transcript.last().map(|m| m.id.as_str()));

        session.clone()
    };

    let following = Message {
        id: "user-4".into(),
        session: "tui-work".into(),
        role: Role::User,
        sender: Some("tui".into()),
        content: vec![Content::Text { text: "continue".into() }],
    };

    continued.messages.push(following.clone());

    let context = super::super::model_context(&continued);

    assert_eq!(context.len(), result.messages.len() + 1);
    assert_eq!(context.last(), Some(&following));

    assert!(matches!(
        super::super::compact_reserved(
            &state,
            "tui-work",
            "owner",
            &provider,
            8,
            false,
            tokio::time::Instant::now() + crate::TURN_LIMIT,
        )
        .await,
        Ok(super::super::CompactOutcome::AlreadyCompacted)
    ));

    if let Some(plugin) = state.plugins.remove("codex").await {
        plugin.stop().await.unwrap();
    }

    let _ = std::fs::remove_file(binary);
    let _ = std::fs::remove_file(session_path);

    std::fs::remove_dir_all(&state.home).unwrap();
}
