use super::*;

#[cfg(unix)]
#[tokio::test]
async fn execution_envelopes_are_sent_only_to_clients_that_request_them() {
    for negotiate in [false, true] {
        let state = pending_tui_provider("stream").await;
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
                    json!({"id":"turn","plugin":"fixture","execution":negotiate}),
                ),
                &answering,
                &mut output,
            )
            .await
        });

        let mut reader = BufReader::new(client);

        let first: IpcResponse =
            tokio::time::timeout(Duration::from_secs(5), jsonl::read(&mut reader, FRAME))
                .await
                .unwrap()
                .unwrap()
                .unwrap();

        assert_eq!(first.id, 7);

        let event = first.result.unwrap();

        if negotiate {
            assert_eq!(event["event"], krabb_core::execution::ENVELOPE);

            let budget: krabb_core::execution::Envelope =
                serde_json::from_value(event["budget"].clone()).unwrap();

            budget.validate().unwrap();

            assert_eq!(budget.total_millis, state.config.inference.envelope().as_millis() as u64);
        } else {
            assert_eq!(event["event"], "text");
            assert_eq!(event["text"], "started");
        }

        wait_for_tui_request(&state, 0).await;
        crate::cancellation(&state.cancels, "turn").request();
        tokio::time::timeout(Duration::from_secs(5), handle).await.unwrap().unwrap().unwrap();
        state.plugins.get("fixture").await.unwrap().stop().await.unwrap();
        std::fs::remove_dir_all(&state.home).unwrap();
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_broken_stream_detaches_the_turn_and_still_saves_its_reply() {
    use tokio::io::AsyncWriteExt;

    let state = pending_tui_provider("stream").await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let _client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
    let (server, _) = listener.accept().await.unwrap();
    let (_, mut output) = server.into_split();

    output.shutdown().await.unwrap();

    let cancel = crate::cancellation(&state.cancels, "turn");

    let request =
        IpcRequest::call(7, "secret", "session.answer", json!({"id": "turn", "plugin": "fixture"}));

    let release = async {
        while !state.home.join("started-0").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        std::fs::write(state.home.join("release-0"), "").unwrap();
    };

    let (answered, ()) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(super::super::session_answer(&request, &state, &mut output), release)
    })
    .await
    .unwrap();

    let _ = answered;

    assert!(!cancel.requested(), "a lost window must not cancel the turn");

    {
        let sessions = state.sessions.lock().unwrap();
        let session = &sessions.sessions["turn"];

        assert_eq!(session.status, "idle");
        assert!(!session.reservation_active);

        let replies = session
            .messages
            .iter()
            .filter(|message| message.content.iter().any(|item| item.render() == "fresh answer"))
            .count();

        assert_eq!(replies, 1, "the reply is saved once for the next window");
    }

    state.plugins.get("fixture").await.unwrap().stop().await.unwrap();

    std::fs::remove_dir_all(&state.home).unwrap();
}

#[tokio::test]
async fn writes_streamed_text_as_an_ipc_event() {
    let (client_input, mut server_output) = duplex(1024);

    write_stream_notice(
        &mut server_output,
        7,
        crate::StreamNotice::Text("A streamed reply".into()),
    )
    .await
    .unwrap();

    let response: IpcResponse =
        jsonl::read(&mut BufReader::new(client_input), FRAME).await.unwrap().unwrap();

    assert_eq!(response.id, 7);

    assert_eq!(
        response.result.unwrap(),
        json!({
            "event": "text",
            "text": "A streamed reply"
        })
    );
}

#[tokio::test]
async fn contextual_progress_remains_compatible_with_system_events() {
    let (client_input, mut server_output) = duplex(1024);

    write_stream_notice(
        &mut server_output,
        7,
        crate::StreamNotice::Progress("I'll verify the release notes.".into()),
    )
    .await
    .unwrap();

    let response: IpcResponse =
        jsonl::read(&mut BufReader::new(client_input), FRAME).await.unwrap().unwrap();

    let result = response.result.unwrap();

    assert_eq!(result["event"], "system");
    assert_eq!(result["text"], "I'll verify the release notes.");
    assert_eq!(result["progress"], true);
}

#[tokio::test]
async fn a_status_line_is_a_system_event_marked_as_status() {
    let (client_input, mut server_output) = duplex(1024);

    write_stream_notice(
        &mut server_output,
        7,
        crate::StreamNotice::Status("Still working.".into()),
    )
    .await
    .unwrap();

    let response: IpcResponse =
        jsonl::read(&mut BufReader::new(client_input), FRAME).await.unwrap().unwrap();

    assert_eq!(
        response.result.unwrap(),
        json!({"event": "system", "text": "Still working.", "status": true})
    );
}

#[tokio::test]
async fn includes_tool_arguments_in_streamed_approval_events() {
    let (client_input, mut server_output) = duplex(1024);

    write_stream_notice(
        &mut server_output,
        8,
        crate::StreamNotice::Approval {
            chat: "chat".into(),
            thread: None,
            tool: "shell_run".into(),
            arguments: "{\"command\":\"rm foo\"}".into(),
            command: Some("rm foo".into()),
            text: "Krabb requests approval to run this shell command: rm foo.".into(),
            approve: "approval-id.signature".into(),
            deny: "deny-id.signature".into(),
            always: None,
            deadline: tokio::time::Instant::now(),
        },
    )
    .await
    .unwrap();

    let response: IpcResponse =
        jsonl::read(&mut BufReader::new(client_input), FRAME).await.unwrap().unwrap();

    assert_eq!(
        response.result.unwrap(),
        json!({
            "event": "approval",
            "id": "approval-id",
            "text": "Krabb requests approval to run this shell command: rm foo.",
            "tool": "shell_run",
            "arguments": "{\"command\":\"rm foo\"}",
            "command": "rm foo",
            "always": false,
            "seconds": 0
        })
    );
}

#[test]
fn persists_tui_answers_in_the_session_store_before_returning() {
    let state = state_at("tui-answer");
    let path = test_store_path("tui-answer");

    {
        let mut sessions = state.sessions.lock().unwrap();
        sessions.create("tui-work", "model").unwrap();
        sessions
            .append(
                "tui-work",
                Message {
                    id: "user-1".into(),
                    session: "tui-work".into(),
                    role: Role::User,
                    sender: Some("tui".into()),
                    content: vec![Content::Text { text: "What is here?".into() }],
                },
            )
            .unwrap();
    }

    super::super::persist_client_answer(
        &state,
        "tui-work",
        krabb_core::client::TUI,
        7,
        "The project files are here.",
        None,
    )
    .unwrap();

    let sessions = crate::state::Store::load(path).unwrap();
    let messages = &sessions.sessions["tui-work"].messages;

    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].role, Role::User);
    assert_eq!(messages[1].role, Role::Assistant);

    assert_eq!(
        messages[1].content,
        vec![Content::Text { text: "The project files are here.".into() }]
    );
}

#[cfg(unix)]
#[tokio::test]
async fn tui_answers_use_configured_workspace_tools() {
    client_workspace(krabb_core::client::TUI, false).await;
}

#[cfg(unix)]
#[tokio::test]
async fn tui_worktrees_override_shared_scopes() {
    client_workspace(krabb_core::client::TUI, true).await;
}

#[cfg(unix)]
#[tokio::test]
async fn desktop_answers_use_their_own_identity_and_workspace_policy() {
    client_workspace("desktop", false).await;
}

#[cfg(unix)]
async fn client_workspace(client_id: &str, isolated: bool) {
    use krabb_core::plugin::Process;

    let mut state = state_at("tui-workspace-tools");

    let workspace = std::env::temp_dir().join(format!(
        "krabb-ipc-tui-tools-{}-{}",
        std::process::id(),
        std::thread::current().name().unwrap_or("test")
    ));

    let _ = std::fs::remove_dir_all(&workspace);

    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::create_dir_all(&state.home).unwrap();
    state.root = workspace.clone();
    state.config.clients.entry(client_id.into()).or_default();

    if isolated {
        let repository =
            krabb_file::directory(&state.home, std::path::Path::new("data/workspaces/repository"))
                .unwrap();

        crate::worktree::initialize(&repository).unwrap();

        let policy = state.config.clients.entry(client_id.into()).or_default();

        policy.worktree = true;

        policy.visibility = Some(vec![crate::sharing::Rule {
            data: vec![
                crate::sharing::Data::Context,
                crate::sharing::Data::Memory,
                crate::sharing::Data::Approvals,
            ],
            resources: vec![krabb_core::visibility::Resource::Global],
        }]);
    }

    state.client(client_id).unwrap().tools.store(true, std::sync::atomic::Ordering::Release);

    let provider_script = r#"
count=0
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p')
    case "$line" in
        *'"method":"hello"'*)
            printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"protocol":{"major":0,"minor":1},"id":"fixture","version":"0.1.0","capabilities":["model"]}}'
            ;;
        *'"method":"generate"'*)
            if [ "$count" = 0 ]; then
                count=1
                case "$line" in
                    *'"name":"file_read"'*)
                        printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"text":"","stop":"tool","events":[{"kind":"tool","name":"file_read","args":{"path":"note.txt"},"approve":false}]}}'
                        ;;
                    *)
                        printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"text":"workspace tools were not advertised","stop":"stop"}}'
                        ;;
                esac
            else
                printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"text":"The fixture note was read.","stop":"stop"}}'
            fi
            ;;
        *'"method":"shutdown"'*)
            printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"ok":true}}'
            exit 0
            ;;
    esac
done
"#;

    let tool_script = r#"
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p')
    case "$line" in
        *'"method":"hello"'*)
            printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"protocol":{"major":0,"minor":1},"id":"tools","version":"0.1.0","capabilities":["tool"]}}'
            ;;
        *'"method":"tools/list"'*)
            printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"tools":[{"name":"file_read","description":"Read a fixture file.","schema":{"type":"object","properties":{"path":{"type":"string"}},"required":["path"],"additionalProperties":false}}]}}'
            ;;
        *'"method":"file_read"'* | *'"method":"visible"'*)
            printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"text":"fixture note contents"}}'
            ;;
        *'"method":"shutdown"'*)
            printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"ok":true}}'
            exit 0
            ;;
    esac
done
"#;

    let provider = Process::start_with("sh", ["-c", provider_script]).await.unwrap();
    let tool = Process::start_with("sh", ["-c", tool_script]).await.unwrap();

    state.plugins.insert(crate::Live::new(provider)).await;
    state.plugins.insert(crate::Live::new(tool)).await;

    let session = "tui-tools-smoke";
    let owner = "tui-tools-owner";

    {
        let mut sessions = state.sessions.lock().unwrap();
        sessions.create(session, "fixture").unwrap();
        sessions.reserve(session, owner.into()).unwrap();
        sessions
            .append_reserved(
                session,
                owner,
                Message {
                    id: "user-1".into(),
                    session: session.into(),
                    role: Role::User,
                    sender: Some(client_id.into()),
                    content: vec![Content::Text { text: "Read note.txt.".into() }],
                },
            )
            .unwrap();
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();

    let address = listener.local_addr().unwrap();
    let client = TcpStream::connect(address).await.unwrap();
    let (server, _) = listener.accept().await.unwrap();
    let (_, mut output) = server.into_split();

    let request = IpcRequest::call(
        7,
        "secret",
        "session.answer",
        json!({"id": session, "plugin": "fixture", "client":client_id}),
    );

    super::super::session_answer(&request, &state, &mut output).await.unwrap();
    drop(output);

    let mut input = BufReader::new(client);
    let mut final_response = None;

    while let Some(response) = jsonl::read::<IpcResponse>(&mut input, FRAME).await.unwrap() {
        if response.result.as_ref().is_some_and(|result| result["done"] == true) {
            final_response = Some(response);
        }
    }

    let response = final_response.expect("TUI turn should return a final response");

    assert_eq!(response.result.unwrap()["text"], "The fixture note was read.");

    assert_eq!(
        state.sessions.lock().unwrap().sessions[session].source,
        Some(crate::sharing::Principal::Client(client_id.into()))
    );

    let messages = state.sessions.lock().unwrap().sessions[session].messages.clone();

    assert_eq!(messages.len(), 4);
    assert_eq!(messages[2].role, Role::Tool);
    assert_eq!(messages[2].content[0].render(), "fixture note contents");
    assert_eq!(messages[3].content[0].render(), "The fixture note was read.");

    let directory = state.sessions.lock().unwrap().sessions[session].isolated.clone();

    if isolated {
        assert_eq!(
            directory,
            Some(std::fs::canonicalize(&state.home).unwrap().join("worktrees").join(session))
        );
    } else {
        assert!(directory.is_none());
    }

    for (_, plugin) in state.plugins.all().await {
        plugin.stop().await.unwrap();
    }

    let _ = std::fs::remove_dir_all(workspace);
    let _ = std::fs::remove_dir_all(&state.home);
}

#[cfg(unix)]
#[tokio::test]
async fn tui_cancellation_retires_model_responses_before_reusing_request_ids() {
    let state = state_at("tui-model-cancel");
    let _ = std::fs::remove_dir_all(&state.home);

    std::fs::create_dir_all(&state.home).unwrap();

    let script = r#"
import json, pathlib, sys, time
started = pathlib.Path(sys.argv[1]) / 'started'
for line in sys.stdin:
    request = json.loads(line)
    method = request['method']
    if method == 'hello':
        result = {'protocol': {'major': 0, 'minor': 1}, 'id': 'fixture',
                  'version': '0.1.0', 'capabilities': ['model']}
    elif method == 'generate':
        if not started.exists():
            started.touch()
            time.sleep(2)
            text = 'cancelled answer'
        else:
            text = 'fresh answer'
        result = {'text': text, 'stop': 'stop'}
    elif method == 'shutdown':
        break
    else:
        result = {}
    print(json.dumps({'jsonrpc': '2.0', 'id': request['id'], 'result': result}), flush=True)
"#;

    let process = krabb_core::plugin::Process::start_with(
        "python3",
        ["-u", "-c", script, state.home.to_str().unwrap()],
    )
    .await
    .unwrap();

    state.plugins.insert(crate::Live::new(process)).await;
    state.sessions.lock().unwrap().create("model-cancel", "fixture").unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
    let (server, _) = listener.accept().await.unwrap();
    let (_, mut output) = server.into_split();

    let request = IpcRequest::call(
        1,
        "secret",
        "session.answer",
        json!({"id": "model-cancel", "plugin": "fixture"}),
    );

    for turn in 0..2 {
        {
            let mut sessions = state.sessions.lock().unwrap();
            sessions.reserve("model-cancel", "owner".into()).unwrap();
            sessions
                .append_reserved(
                    "model-cancel",
                    "owner",
                    Message {
                        id: format!("user-{turn}"),
                        session: "model-cancel".into(),
                        role: Role::User,
                        sender: Some("tui".into()),
                        content: vec![Content::Text { text: format!("Prompt {turn}") }],
                    },
                )
                .unwrap();
        }

        let answer = super::super::session_answer(&request, &state, &mut output);

        tokio::pin!(answer);

        if turn == 0 {
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    tokio::select! {
                        result = &mut answer => panic!("turn finished early: {result:?}"),

                        _ = tokio::time::sleep(Duration::from_millis(10)) => {
                            if state.home.join("started").exists() { break; }
                        }
                    }
                }
            })
            .await
            .unwrap();

            let cancel =
                IpcRequest::call(2, "secret", "session.cancel", json!({"id": "model-cancel"}));

            let (response, result) = tokio::join!(cancel_request(&cancel, &state), answer);

            assert_eq!(response.result.unwrap()["status"], "cancelled");

            result.unwrap();
        } else {
            tokio::time::timeout(Duration::from_secs(5), answer).await.unwrap().unwrap();
        }
    }

    let messages = state.sessions.lock().unwrap().sessions["model-cancel"].messages.clone();

    let replies = messages
        .iter()
        .filter(|message| message.role == Role::Assistant)
        .map(|message| message.content[0].render())
        .collect::<Vec<_>>();

    assert_eq!(
        replies,
        ["Task cancelled. This does not undo effects of earlier actions.", "fresh answer"]
    );

    drop(client);
    state.plugins.get("fixture").await.unwrap().stop().await.unwrap();
    std::fs::remove_dir_all(&state.home).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn tui_cancellation_stops_an_approved_host_shell_before_acknowledging() {
    let mut state = state_at("tui-shell-cancel");
    let _ = std::fs::remove_dir_all(&state.home);

    std::fs::create_dir_all(&state.home).unwrap();
    state.root = state.home.clone();
    state.config.approval = "prompt".into();
    state
        .client(krabb_core::client::TUI)
        .unwrap()
        .tools
        .store(true, std::sync::atomic::Ordering::Release);

    state
        .client(krabb_core::client::TUI)
        .unwrap()
        .shell
        .store(true, std::sync::atomic::Ordering::Release);

    let script = r#"
import json, os, subprocess, sys

role, root = sys.argv[1:]

for line in sys.stdin:
    request = json.loads(line)
    if "id" not in request:
        continue
    method = request["method"]
    if method == "hello":
        result = {"protocol": {"major": 0, "minor": 1}, "id": role,
                  "version": "0.1.0", "capabilities": ["model" if role == "fixture" else "tool"]}
    elif method == "generate":
        result = {"text": "", "stop": "tool", "events": [{"kind": "tool", "name": "shell_run",
                  "args": {"command": "touch started; sleep 2; echo changed > result"},
                  "approve": True}]}
    elif method == "tools/list" and role == "browser":
        result = {"tools": []}
    elif method == "tools/list":
        result = {"tools": [{"name": "shell_run", "description": "Run a fixture shell command.",
                  "schema": {"type": "object", "properties": {"command": {"type": "string"}},
                             "required": ["command"], "additionalProperties": False}}]}
    elif method == "shell_run":
        assert request["params"]["approve"] is True
        subprocess.run(request["params"]["command"], shell=True, cwd=root, preexec_fn=os.setpgrp)
        result = {"text": "finished"}
    elif method == "shutdown":
        break
    else:
        result = {"pid": os.getpid()}
    print(json.dumps({"jsonrpc": "2.0", "id": request["id"], "result": result}), flush=True)
"#;

    for role in ["fixture", "tools", "browser"] {
        let process = krabb_core::plugin::Process::start_with(
            "python3",
            ["-u", "-c", script, role, state.home.to_str().unwrap()],
        )
        .await
        .unwrap();

        state.plugins.insert(crate::Live::new(process)).await;
    }

    let browser = state.plugins.get("browser").await.unwrap();

    let identity = browser
        .call(krabb_core::types::Request::call(80, "identity", json!({})))
        .await
        .unwrap()
        .result;

    {
        let mut sessions = state.sessions.lock().unwrap();
        sessions.create("shell-cancel", "fixture").unwrap();
        sessions.reserve("shell-cancel", "owner".into()).unwrap();
        sessions
            .append_reserved(
                "shell-cancel",
                "owner",
                Message {
                    id: "user-1".into(),
                    session: "shell-cancel".into(),
                    role: Role::User,
                    sender: Some("tui".into()),
                    content: vec![Content::Text { text: "Run the shell command.".into() }],
                },
            )
            .unwrap();
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();

    let client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
    let (server, _) = listener.accept().await.unwrap();
    let (_, mut output) = server.into_split();
    let state = Arc::new(state);
    let answering = Arc::clone(&state);

    let turn = tokio::spawn(async move {
        let request = IpcRequest::call(
            7,
            "secret",
            "session.answer",
            json!({"id": "shell-cancel", "plugin": "fixture"}),
        );

        super::super::session_answer(&request, &answering, &mut output).await.unwrap();
    });

    let approval = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(approval) = state.pending.lock().await.list().unwrap().first() {
                break approval.id.clone();
            }

            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    {
        let mut sessions = state.sessions.lock().unwrap();
        let session = sessions.sessions.get_mut("shell-cancel").unwrap();
        session.reservation_until = Some(0);

        assert!(session.reservation_active);
        assert!(session.has_live_tui_reservation());
    }

    assert!(
        dispatch(
            &IpcRequest::call(81, "secret", "session.reserve", json!({"id": "shell-cancel"})),
            &state,
        )
        .is_err()
    );

    assert!(
        dispatch(
            &IpcRequest::call(
                82,
                "secret",
                "session.release",
                json!({"id": "shell-cancel", "owner": "owner"}),
            ),
            &state,
        )
        .is_err()
    );

    let approved = approval_resolve(
        &IpcRequest::call(
            8,
            "secret",
            "approval.resolve",
            json!({"id": approval, "approved": true}),
        ),
        &state,
    )
    .await;

    assert_eq!(approved.result.unwrap()["approved"], true);

    tokio::time::timeout(Duration::from_secs(5), async {
        while !state.home.join("started").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    let response = cancel_request(
        &IpcRequest::call(9, "secret", "session.cancel", json!({"id": "shell-cancel"})),
        &state,
    )
    .await;

    assert_eq!(response.result.unwrap()["status"], "cancelled");

    tokio::time::timeout(Duration::from_secs(5), turn).await.unwrap().unwrap();
    tokio::time::sleep(Duration::from_millis(2200)).await;

    assert!(!state.sessions.lock().unwrap().sessions["shell-cancel"].reservation_active);
    assert!(!state.home.join("result").exists());

    assert_eq!(
        browser
            .call(krabb_core::types::Request::call(83, "identity", json!({})))
            .await
            .unwrap()
            .result,
        identity
    );

    drop(client);

    for (_, plugin) in state.plugins.all().await {
        plugin.stop().await.unwrap();
    }

    std::fs::remove_dir_all(&state.home).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn a_refused_turn_hands_its_client_the_reason_the_conversation_stores() {
    let mut state = state_at("tui-refused");
    let _ = std::fs::remove_dir_all(&state.home);

    std::fs::create_dir_all(&state.home).unwrap();
    state.root = state.home.clone();

    let script = r#"
import json, sys
for line in sys.stdin:
    request = json.loads(line)
    method = request['method']
    answer = {'result': {}}
    if method == 'hello':
        answer = {'result': {'protocol': {'major': 0, 'minor': 1}, 'id': 'fixture',
                             'version': '0.1.0', 'capabilities': ['model']}}
    elif method == 'generate':
        answer = {'error': {'code': -32000, 'message': 'The plan is used up.',
                            'data': {'failure': {'kind': 'exhausted'}}}}
    elif method == 'shutdown':
        break
    print(json.dumps({'jsonrpc': '2.0', 'id': request['id'], **answer}), flush=True)
"#;

    let process =
        krabb_core::plugin::Process::start_with("python3", ["-u", "-c", script]).await.unwrap();

    state.plugins.insert(crate::Live::new(process)).await;

    {
        let mut sessions = state.sessions.lock().unwrap();

        sessions.create("refused", "fixture").unwrap();
        sessions.reserve("refused", "owner".into()).unwrap();
        sessions
            .append_reserved(
                "refused",
                "owner",
                Message {
                    id: "user-1".into(),
                    session: "refused".into(),
                    role: Role::User,
                    sender: Some("tui".into()),
                    content: vec![Content::Text { text: "Say hello.".into() }],
                },
            )
            .unwrap();
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();

    let client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
    let (server, _) = listener.accept().await.unwrap();
    let (_, mut output) = server.into_split();

    let request = IpcRequest::call(
        1,
        "secret",
        "session.answer",
        json!({"id": "refused", "plugin": "fixture"}),
    );

    super::super::session_answer(&request, &state, &mut output).await.unwrap();
    drop(output);

    let mut input = BufReader::new(client);
    let mut last = None;

    while let Some(response) = jsonl::read::<IpcResponse>(&mut input, FRAME).await.unwrap() {
        last = response.result;
    }

    let last = last.expect("A refused turn should still end with a final frame.");

    let stored =
        state.sessions.lock().unwrap().sessions["refused"].messages.last().unwrap().content[0]
            .render();

    assert_eq!(last["done"], true);
    assert_eq!(last["text"], "");
    assert_eq!(last["task"]["state"], "blocked");
    assert_eq!(last["task"]["reason"], stored);
    assert!(!stored.is_empty());

    state.plugins.get("fixture").await.unwrap().stop().await.unwrap();
    std::fs::remove_dir_all(&state.home).unwrap();
}
