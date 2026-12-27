use super::*;

#[tokio::test]
async fn a_clients_disabled_command_is_saved_as_its_system_reply() {
    let mut state = state_at("disabled-terminal-command");

    state.home =
        std::env::temp_dir().join(format!("krabb-ipc-disabled-command-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&state.home);

    std::fs::create_dir_all(&state.home).unwrap();
    state.config.clients.entry("desktop".into()).or_default().shell = Some(false);

    dispatch(
        &IpcRequest::call(
            1,
            "secret",
            "session.ensure",
            json!({"id": "terminal", "model": "test-model"}),
        ),
        &state,
    )
    .unwrap();

    let owner = dispatch(
        &IpcRequest::call(2, "secret", "session.reserve", json!({"id": "terminal"})),
        &state,
    )
    .unwrap()
    .result
    .unwrap()["owner"]
        .as_str()
        .unwrap()
        .to_owned();

    let user = Message {
        id: "tui-user-1".into(),
        session: "terminal".into(),
        role: Role::User,
        sender: Some("desktop".into()),
        content: vec![Content::Text { text: "!pwd".into() }],
    };

    dispatch(
        &IpcRequest::call(
            3,
            "secret",
            "session.append_reserved",
            json!({"id": "terminal", "owner": owner.clone(), "message": user}),
        ),
        &state,
    )
    .unwrap();

    let listener = match TcpListener::bind(("127.0.0.1", 0)).await {
        Ok(listener) => listener,
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => return,
        Err(error) => panic!("listener failed: {error}"),
    };

    let port = listener.local_addr().unwrap().port();

    std::fs::write(state.home.join("ipc.token"), "secret").unwrap();
    std::fs::write(state.home.join("ipc.port"), port.to_string()).unwrap();

    let state = Arc::new(state);
    let task_state = Arc::clone(&state);
    let task = tokio::spawn(async move { super::super::serve(listener, task_state).await });

    let stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let (input, mut output) = stream.into_split();

    jsonl::write(
        &mut output,
        &IpcRequest::call(
            4,
            "secret",
            "session.command",
            json!({"id": "terminal", "owner": owner, "client": "desktop"}),
        ),
    )
    .await
    .unwrap();

    let response: IpcResponse =
        jsonl::read(&mut BufReader::new(input), FRAME).await.unwrap().unwrap();

    let text = response.result.unwrap()["text"].as_str().unwrap().to_owned();

    assert!(text.contains("Shell access is disabled in the running daemon."));
    assert!(text.contains("`clients.desktop.shell`"));

    let messages = state.sessions.lock().unwrap().sessions["terminal"].messages.clone();

    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].content[0].render(), "!pwd");
    assert_eq!(messages[1].role, Role::Assistant);
    assert!(messages[1].id.starts_with("desktop-system-command-"));
    assert_eq!(messages[1].content[0].render(), text);

    state.stop.signal();
    task.await.unwrap().unwrap();

    let _ = std::fs::remove_dir_all(&state.home);
}

#[tokio::test]
async fn a_turn_that_cannot_be_prepared_is_answered_with_an_error() {
    let mut state = state_at("unprepared-answer");

    dispatch(
        &IpcRequest::call(
            1,
            "secret",
            "session.ensure",
            json!({"id": "conversation", "model": "test-model"}),
        ),
        &state,
    )
    .unwrap();

    let owner = dispatch(
        &IpcRequest::call(2, "secret", "session.reserve", json!({"id": "conversation"})),
        &state,
    )
    .unwrap()
    .result
    .unwrap()["owner"]
        .as_str()
        .unwrap()
        .to_owned();

    let user = Message {
        id: "tui-user-1".into(),
        session: "conversation".into(),
        role: Role::User,
        sender: Some("tui".into()),
        content: vec![Content::Text { text: "Hello.".into() }],
    };

    dispatch(
        &IpcRequest::call(
            3,
            "secret",
            "session.append_reserved",
            json!({"id": "conversation", "owner": owner, "message": user}),
        ),
        &state,
    )
    .unwrap();

    let provider = krabb_core::plugin::Process::start_with("sh", ["-c", r#"
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/^{"jsonrpc":"2.0","id":\([0-9][0-9]*\).*/\1/p')

    case "$line" in
        *'"method":"hello"'*)
            printf '{"jsonrpc":"2.0","id":%s,"result":{"protocol":{"major":0,"minor":1},"id":"fixture","version":"0.1.0","capabilities":["model"]}}\n' "$id"
            ;;
        *'"method":"shutdown"'*) exit 0 ;;
    esac
done
"#])
    .await
    .unwrap();

    state.plugins.insert(crate::Live::new(provider)).await;

    let home = state.home.with_extension("blocked");

    std::fs::write(&home, "not a directory").unwrap();
    state.home.clone_from(&home);
    state.config.clients.entry("tui".into()).or_default().worktree = true;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
    let (socket, _) = listener.accept().await.unwrap();
    let (_, mut output) = socket.into_split();

    let request = IpcRequest::call(
        4,
        "secret",
        "session.answer",
        json!({"id": "conversation", "plugin": "fixture"}),
    );

    super::super::session_answer(&request, &state, &mut output).await.unwrap();

    let response: IpcResponse =
        jsonl::read(&mut BufReader::new(client), FRAME).await.unwrap().unwrap();

    let error = response.error.unwrap();

    assert_eq!(error.code, -32000, "{}", error.message);
    assert!(!error.message.is_empty());
    assert!(!state.sessions.lock().unwrap().sessions["conversation"].reservation_active);

    let _ = std::fs::remove_file(&home);
}

#[test]
fn a_busy_session_reports_the_shared_busy_message_to_clients() {
    let state = state_at("busy-contract");

    let ensure = json!({"id": "conversation", "model": "test-model"});

    dispatch(&IpcRequest::call(1, "secret", "session.ensure", ensure), &state).unwrap();

    let reserve = json!({"id": "conversation"});

    dispatch(&IpcRequest::call(2, "secret", "session.reserve", reserve.clone()), &state).unwrap();

    let busy = match dispatch(&IpcRequest::call(3, "secret", "session.reserve", reserve), &state) {
        Ok(response) => response.error.unwrap().message,
        Err(error) => error.to_string(),
    };

    assert!(busy.contains(krabb_core::types::SESSION_BUSY), "{busy}");
}

#[tokio::test]
async fn command_replies_reach_clients_as_text_and_as_the_same_structured_reply() {
    let state = state_at("command-reply");
    let params = json!({"client": "tui", "session": "tui-reply", "text": "/status"});
    let request = IpcRequest::call(1, "secret", "command.run", params);
    let result = super::super::command(&request, &state).await.result.unwrap();

    let reply: krabb_text::reply::Reply = serde_json::from_value(result["reply"].clone()).unwrap();

    assert_eq!(result["handled"], true);
    assert_eq!(result["text"], reply.text());
    assert_eq!(reply.title, Some(format!("Krabb {}", crate::VERSION)));
    assert!(reply.branches[0].label.starts_with("Intelligence: "), "{reply:?}");
    assert!(result["text"].as_str().unwrap().contains("\n└─ Conversation: new conversation"));
}

#[tokio::test]
async fn a_command_that_may_ask_a_model_says_how_long_it_may_take() {
    let mut state = state_at("command-allowance");

    state.config.limits.reply_seconds = Some(900);

    let state = Arc::new(state);
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let task_state = Arc::clone(&state);
    let task = tokio::spawn(async move { super::super::serve(listener, task_state).await });

    for asks in [true, false] {
        let stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let (input, mut output) = stream.into_split();
        let mut input = BufReader::new(input);

        let params = json!({
            "client": "tui", "session": "tui-allowance", "text": "/status", "execution": asks
        });

        jsonl::write(&mut output, &IpcRequest::call(1, "secret", "command.run", params))
            .await
            .unwrap();

        if asks {
            let first: IpcResponse = jsonl::read(&mut input, FRAME).await.unwrap().unwrap();

            assert_eq!(first.result.unwrap()["budget"]["total_millis"], 1_200_000);
        }

        let reply: IpcResponse = jsonl::read(&mut input, FRAME).await.unwrap().unwrap();

        assert_eq!(reply.result.unwrap()["handled"], true);
    }

    state.stop.signal();
    task.await.unwrap().unwrap();

    let _ = std::fs::remove_dir_all(&state.home);
}
