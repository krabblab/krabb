use super::*;

#[test]
fn extracts_text_stream_events() {
    let event = krabb_core::types::Request::Note {
        jsonrpc: "2.0".into(),
        method: "event".into(),
        params: serde_json::json!({"event": {"kind": "text", "text": "part"}}),
    };

    assert_eq!(super::stream_text(event), Some("part".into()));

    assert!(
        super::stream_text(krabb_core::types::Request::call(1, "event", serde_json::json!({})))
            .is_none()
    );
}

/// Streams RESULTS from a fixture daemon through a TUI answer, returning its events.
async fn streamed_events(results: Vec<serde_json::Value>) -> Vec<super::EngineEvent> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let root = std::env::temp_dir().join(format!(
        "krabb-tui-progress-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();

    std::fs::create_dir_all(root.join("run")).unwrap();
    std::fs::write(root.join("run/ipc.token"), "fixture-token").unwrap();

    std::fs::write(root.join("run/ipc.port"), listener.local_addr().unwrap().port().to_string())
        .unwrap();

    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();

        let mut socket = BufReader::new(socket);
        let mut request = String::new();

        socket.read_line(&mut request).await.unwrap();

        let request: serde_json::Value = serde_json::from_str(&request).unwrap();

        assert_eq!(request["params"][krabb_core::execution::ENVELOPE], true);

        let envelope = json!({
            "event": krabb_core::execution::ENVELOPE, "budget": {"total_millis": 900_000}
        });

        for result in std::iter::once(envelope).chain(results) {
            let frame = json!({"jsonrpc":"2.0", "id":1, "result":result});

            socket.get_mut().write_all(format!("{frame}\n").as_bytes()).await.unwrap();
        }
    });

    let (events, mut receiver) = tokio::sync::mpsc::unbounded_channel();

    super::control_with_stream(
        root.to_str().unwrap(),
        "session.answer",
        json!({"id":"main"}),
        Some(events),
    )
    .await
    .unwrap_or_else(|_| panic!("stream control failed"));

    server.await.unwrap();
    std::fs::remove_dir_all(root).unwrap();

    let mut received = Vec::new();

    while let Ok(event) = receiver.try_recv() {
        received.push(event);
    }

    received
}

#[tokio::test]
async fn separates_tool_progress_and_preserves_a_nonstreamed_final_answer() {
    let events = streamed_events(vec![
        json!({"event":"text", "text":"I'll check that."}),
        json!({"event":"tool", "name":"file_read"}),
        json!({"event":"tool", "name":"file_read"}),
        json!({"event":"system", "progress":true, "text":"I'll check the file."}),
        json!({"done":true, "text":"Here is the complete answer."}),
    ])
    .await;

    assert_eq!(
        events,
        [
            super::EngineEvent::AssistantText("I'll check that.".into()),
            super::EngineEvent::DraftDiscarded,
            super::EngineEvent::Progress("I'll check the file.".into()),
            super::EngineEvent::AssistantText("Here is the complete answer.".into()),
        ]
    );
}

#[tokio::test]
async fn a_plan_streamed_after_its_progress_line_shows_once() {
    let events = streamed_events(vec![
        json!({"event":"tool", "name":"route"}),
        json!({"event":"system", "progress":true, "text":"I'll check the news."}),
        json!({"event":"text", "text":"I'll check the news."}),
        json!({"done":true, "text":"Here are the headlines."}),
    ])
    .await;

    assert_eq!(
        events,
        [
            super::EngineEvent::Progress("I'll check the news.".into()),
            super::EngineEvent::AssistantText("Here are the headlines.".into()),
        ]
    );

    let events = streamed_events(vec![
        json!({"event":"text", "text":"Here are "}),
        json!({"done":true, "text":"Here are the headlines."}),
    ])
    .await;

    assert_eq!(
        events,
        [
            super::EngineEvent::AssistantText("Here are ".into()),
            super::EngineEvent::AssistantText("the headlines.".into()),
        ]
    );
}

#[tokio::test]
async fn a_reply_streamed_after_a_repeated_plan_finishes_without_being_typed_again() {
    let events = streamed_events(vec![
        json!({"event":"tool", "name":"task_classify"}),
        json!({"event":"system", "progress":true, "text":"I'll check the news."}),
        json!({"event":"text", "text":"I'll check "}),
        json!({"event":"text", "text":"the news."}),
        json!({"event":"text", "text":"\n\n"}),
        json!({"event":"text", "text":"Here are "}),
        json!({"event":"text", "text":"the headlines."}),
        json!({"done":true, "text":"Here are the headlines."}),
    ])
    .await;

    assert_eq!(
        events,
        [
            super::EngineEvent::Progress("I'll check the news.".into()),
            super::EngineEvent::AssistantText("Here are ".into()),
            super::EngineEvent::AssistantText("the headlines.".into()),
        ]
    );
}

#[tokio::test]
async fn a_reply_that_starts_with_the_plans_first_word_keeps_it() {
    let events = streamed_events(vec![
        json!({"event":"system", "progress":true, "text":"Run"}),
        json!({"event":"text", "text":"Run"}),
        json!({"event":"text", "text":"ning tests now."}),
        json!({"done":true, "text":"Running tests now."}),
    ])
    .await;

    assert_eq!(
        events,
        [
            super::EngineEvent::Progress("Run".into()),
            super::EngineEvent::AssistantText("Running tests now.".into()),
        ]
    );

    let events = streamed_events(vec![
        json!({"event":"system", "progress":true, "text":"Checking the logs."}),
        json!({"event":"text", "text":"Checking"}),
        json!({"done":true}),
    ])
    .await;

    assert_eq!(
        events,
        [
            super::EngineEvent::Progress("Checking the logs.".into()),
            super::EngineEvent::AssistantText("Checking".into()),
        ]
    );
}

#[tokio::test]
async fn a_plan_and_its_reply_in_one_chunk_show_the_reply_alone() {
    let events = streamed_events(vec![
        json!({"event":"system", "progress":true, "text":"I'll check the news."}),
        json!({"event":"text", "text":"I'll check the news.\n\nHere are the headlines."}),
        json!({"done":true, "text":"Here are the headlines."}),
    ])
    .await;

    assert_eq!(
        events,
        [
            super::EngineEvent::Progress("I'll check the news.".into()),
            super::EngineEvent::AssistantText("Here are the headlines.".into()),
        ]
    );
}

#[tokio::test]
async fn a_reply_that_later_quotes_the_plan_keeps_it() {
    let events = streamed_events(vec![
        json!({"event":"system", "progress":true, "text":"Check the news."}),
        json!({"event":"text", "text":"Steps:\n"}),
        json!({"event":"text", "text":"Check the news."}),
        json!({"done":true, "text":"Steps:\nCheck the news."}),
    ])
    .await;

    assert_eq!(
        events,
        [
            super::EngineEvent::Progress("Check the news.".into()),
            super::EngineEvent::AssistantText("Steps:\n".into()),
            super::EngineEvent::AssistantText("Check the news.".into()),
        ]
    );
}

#[tokio::test]
async fn text_that_only_starts_like_the_plan_is_shown_whole() {
    let events = streamed_events(vec![
        json!({"event":"system", "progress":true, "text":"I'll check the news."}),
        json!({"event":"text", "text":"I'll check "}),
        json!({"event":"text", "text":"the weather instead."}),
        json!({"done":true, "text":"I'll check the weather instead."}),
    ])
    .await;

    assert_eq!(
        events,
        [
            super::EngineEvent::Progress("I'll check the news.".into()),
            super::EngineEvent::AssistantText("I'll check the weather instead.".into()),
        ]
    );
}

#[tokio::test]
async fn a_plan_streamed_after_an_acknowledgement_that_ended_a_draft_shows_once() {
    let events = streamed_events(vec![
        json!({"event":"text", "text":"Let me look."}),
        json!({"event":"system", "progress":true, "text":"I'll check the news."}),
        json!({"event":"tool", "name":"task_classify"}),
        json!({"event":"text", "text":"I'll check the news. Here are the headlines."}),
        json!({"done":true, "text":"Here are the headlines."}),
    ])
    .await;

    assert_eq!(
        events,
        [
            super::EngineEvent::AssistantText("Let me look.".into()),
            super::EngineEvent::Progress("I'll check the news.".into()),
            super::EngineEvent::DraftDiscarded,
            super::EngineEvent::AssistantText("Here are the headlines.".into()),
        ]
    );
}

#[tokio::test]
async fn a_plan_shows_once_when_the_acknowledgement_overtakes_the_opening() {
    let events = streamed_events(vec![
        json!({"event":"system", "progress":true, "text":"I'll check the news."}),
        json!({"event":"text", "text":"Let me look."}),
        json!({"event":"tool", "name":"task_classify"}),
        json!({"event":"text", "text":"I'll check the news. Here are the headlines."}),
        json!({"done":true, "text":"Here are the headlines."}),
    ])
    .await;

    assert_eq!(
        events,
        [
            super::EngineEvent::Progress("I'll check the news.".into()),
            super::EngineEvent::AssistantText("Let me look.".into()),
            super::EngineEvent::DraftDiscarded,
            super::EngineEvent::AssistantText("Here are the headlines.".into()),
        ]
    );
}

#[tokio::test]
async fn host_lines_during_a_reply_are_never_reply_text() {
    let events = streamed_events(vec![
        json!({"event":"system", "status":true, "text":"Still working."}),
        json!({"event":"text", "text":"Here it is."}),
        json!({"event":"system", "text":"Earlier conversation compacted for continuity."}),
        json!({"done":true, "text":"Here it is."}),
    ])
    .await;

    assert_eq!(
        events,
        [
            super::EngineEvent::Status("Still working.".into()),
            super::EngineEvent::AssistantText("Here it is.".into()),
            super::EngineEvent::ControlNotice(
                "Earlier conversation compacted for continuity.".into()
            ),
        ]
    );
}

#[tokio::test]
async fn a_reply_that_replaces_the_draft_takes_its_place_at_once() {
    let events = streamed_events(vec![
        json!({"event":"text", "text":"Draft wording."}),
        json!({"done":true, "text":"Final wording."}),
    ])
    .await;

    assert_eq!(
        events,
        [
            super::EngineEvent::AssistantText("Draft wording.".into()),
            super::EngineEvent::DraftReplaced("Final wording.".into()),
        ]
    );
}

#[tokio::test]
async fn one_shot_turns_deny_approvals_at_once_and_say_where_to_approve() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let root = std::env::temp_dir().join(format!(
        "krabb-tui-unattended-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();

    std::fs::create_dir_all(root.join("run")).unwrap();
    std::fs::write(root.join("run/ipc.token"), "fixture-token").unwrap();

    std::fs::write(root.join("run/ipc.port"), listener.local_addr().unwrap().port().to_string())
        .unwrap();

    let server = tokio::spawn(async move {
        let (turn, _) = listener.accept().await.unwrap();

        let mut turn = BufReader::new(turn);
        let mut request = String::new();

        turn.read_line(&mut request).await.unwrap();

        let approval = json!({"event":"approval", "id":"approval-1", "tool":"file_write"});
        let frame = json!({"jsonrpc":"2.0", "id":1, "result":approval});

        turn.get_mut().write_all(format!("{frame}\n").as_bytes()).await.unwrap();

        let (resolve, _) = listener.accept().await.unwrap();
        let mut resolve = BufReader::new(resolve);
        let mut request = String::new();

        resolve.read_line(&mut request).await.unwrap();

        let request: serde_json::Value = serde_json::from_str(&request).unwrap();
        let frame = json!({"jsonrpc":"2.0", "id":1, "result":{"resolved":true}});

        resolve.get_mut().write_all(format!("{frame}\n").as_bytes()).await.unwrap();

        let done = json!({"done":true, "text":"I could not write the file."});
        let frame = json!({"jsonrpc":"2.0", "id":1, "result":done});

        turn.get_mut().write_all(format!("{frame}\n").as_bytes()).await.unwrap();
        request
    });

    let reply = super::daemon_unattended_control(
        root.to_str().unwrap().to_owned(),
        "session.answer".into(),
        json!({"id":"main"}),
    )
    .await
    .unwrap_or_else(|_| panic!("unattended control failed"));

    let request = server.await.unwrap();

    assert_eq!(request["method"], "approval.resolve");
    assert_eq!(request["params"], json!({"id":"approval-1", "approved":false}));

    assert_eq!(
        reply["text"],
        "I could not write the file.\n\nKrabb denied a tool action, because `krabb tui \
             --once` cannot ask for approval.\nApprove actions in the interactive terminal with \
             `krabb tui`."
    );

    assert_eq!(super::unattended_reply("Done.", 0), "Done.");
    assert!(super::unattended_reply("", 2).starts_with("Krabb denied 2 tool actions, "));

    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn a_one_shot_prompt_the_daemon_refuses_fails_with_the_reason_from_the_socket() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let root = std::env::temp_dir().join(format!("krabb-tui-refused-{}", super::schedule_id()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();

    std::fs::create_dir_all(root.join("run")).unwrap();
    std::fs::write(root.join("run/ipc.token"), "fixture-token").unwrap();

    std::fs::write(root.join("run/ipc.port"), listener.local_addr().unwrap().port().to_string())
        .unwrap();

    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();

        let mut socket = BufReader::new(socket);
        let mut request = String::new();

        socket.read_line(&mut request).await.unwrap();

        let task = json!({"id":"task-1", "state":"blocked", "reason":"Turn limit reached."});
        let done = json!({"done":true, "text":"", "task":task});
        let frame = json!({"jsonrpc":"2.0", "id":1, "result":done});

        socket.get_mut().write_all(format!("{frame}\n").as_bytes()).await.unwrap();
    });

    async fn host(
        home: String,
        method: String,
        params: serde_json::Value,
    ) -> krabb_core::Result<serde_json::Value> {
        if method == "session.answer" {
            return super::daemon_unattended_control(home, method, params).await;
        }

        mock_control(home, method, params).await
    }

    let error = super::run_once(
        root.display().to_string(),
        "codex".into(),
        "model".into(),
        None,
        "default".into(),
        "Say hello.".into(),
        host,
    )
    .await
    .unwrap_err();

    server.await.unwrap();
    std::fs::remove_dir_all(root).unwrap();

    assert!(matches!(error, krabb_core::Error::Denied(reason) if reason == "Turn limit reached."));
}
