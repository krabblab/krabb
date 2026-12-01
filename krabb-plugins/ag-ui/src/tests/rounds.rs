use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use super::{reply, test_security};
use crate::*;

/// Runs BODY through the endpoint with REPLIES answering each model generation in turn, and
/// returns the response with the model requests it saw.
async fn run(
    threads: threads::Threads,
    method: &str,
    path: &str,
    body: &str,
    replies: Vec<ModelReply>,
) -> (String, Vec<Value>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let mut client = TcpStream::connect(address).await.unwrap();
    let (server, _) = listener.accept().await.unwrap();

    let mut replies = VecDeque::from(replies);
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&requests);

    let handler =
        tokio::spawn(handle_connection(server, test_security(), threads, move |params, _| {
            seen.lock().unwrap().push(params);

            let reply = replies.pop_front().expect("a reply for each generation");

            async move { Ok(reply) }
        }));

    let request = format!(
        "{method} {path} HTTP/1.1\r\nAuthorization: Bearer test-token\r\nHost: localhost\r\n\
         Content-Length: {}\r\n\r\n{body}",
        body.len()
    );

    client.write_all(request.as_bytes()).await.unwrap();

    let mut response = Vec::new();

    client.read_to_end(&mut response).await.unwrap();
    handler.await.unwrap().unwrap();

    let requests = requests.lock().unwrap().clone();

    (String::from_utf8(response).unwrap(), requests)
}

fn state_change(operations: Value) -> ModelReply {
    ModelReply {
        events: vec![Event::Tool {
            name: state::TOOL.into(),
            args: json!({"operations": operations}),
            id: Some("change".into()),
            thought_signature: None,
        }],
        ..reply("")
    }
}

fn folder(name: &str) -> std::path::PathBuf {
    let folder = std::env::temp_dir().join(format!("krabb-ag-ui-{name}-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&folder);

    folder
}

#[tokio::test]
async fn state_changes_reach_the_frontend_as_deltas_and_the_model_continues() {
    let body = r#"{"threadId":"t","runId":"r","state":{"count":0},
                   "messages":[{"id":"u","role":"user","content":"count up"}]}"#;

    let replies = vec![
        state_change(json!([{"op": "replace", "path": "/count", "value": 1}])),
        reply("Counted."),
    ];

    let (response, requests) = run(threads::Threads::off(), "POST", "/", body, replies).await;

    assert!(response.contains(r#""type":"STATE_DELTA""#), "{response}");
    assert!(response.contains("Counted."), "{response}");
    assert!(!response.contains("TOOL_CALL_START"), "{response}");
    assert_eq!(response.matches("RUN_FINISHED").count(), 1, "{response}");
    assert!(!response.contains("pendingToolCallIds"), "{response}");

    let offered = requests[0]["tools"].as_array().unwrap();

    assert!(offered.iter().any(|tool| tool["name"] == state::TOOL));

    // The model's second turn sees its call and the plugin's answer.
    let messages = requests[1]["messages"].to_string();

    assert!(messages.contains("The state is updated."), "{messages}");
    assert!(messages.contains(r#"\"count\":1"#), "{messages}");
}

#[tokio::test]
async fn a_refused_change_is_reported_to_the_model_and_rounds_are_bounded() {
    let body = r#"{"threadId":"t","runId":"r","state":{},
                   "messages":[{"id":"u","role":"user","content":"loop"}]}"#;

    let replies = (0..run::STATE_ROUNDS)
        .map(|_| state_change(json!([{"op": "remove", "path": "/missing"}])))
        .collect();

    let (response, requests) = run(threads::Threads::off(), "POST", "/", body, replies).await;

    assert_eq!(requests.len(), run::STATE_ROUNDS);
    assert!(!response.contains("STATE_DELTA"), "{response}");
    assert_eq!(response.matches("RUN_FINISHED").count(), 1, "{response}");
    assert!(requests[1]["messages"].to_string().contains("was not changed"));
}

#[tokio::test]
async fn threads_keep_messages_and_state_between_runs() {
    let place = folder("runs");
    let threads = threads::Threads::at(place.clone());

    let first = r#"{"threadId":"t","runId":"r1",
                    "messages":[{"id":"u1","role":"user","content":"hello"}]}"#;

    let replies = vec![
        state_change(json!([{"op": "add", "path": "/seen", "value": true}])),
        reply("Hi there."),
    ];

    run(threads.clone(), "POST", "/", first, replies).await;

    // The frontend sends only its new message and gets the rest of the thread back.
    let second = r#"{"threadId":"t","runId":"r2",
                     "messages":[{"id":"u2","role":"user","content":"again"}]}"#;

    let (response, requests) =
        run(threads.clone(), "POST", "/", second, vec![reply("Hello again.")]).await;

    assert!(response.contains("MESSAGES_SNAPSHOT"), "{response}");
    assert!(response.contains(r#""snapshot":{"seen":true}"#), "{response}");

    let messages = requests[0]["messages"].to_string();

    for earlier in ["hello", "Hi there.", "again"] {
        assert!(messages.contains(earlier), "{earlier} missing from {messages}");
    }

    // Reconnecting with nothing new replays the thread without asking the model.
    let reconnect = r#"{"threadId":"t","runId":"r3","messages":[]}"#;

    let (response, requests) = run(threads.clone(), "POST", "/", reconnect, Vec::new()).await;

    assert!(requests.is_empty());
    assert!(response.contains("Hello again.") && response.contains("RUN_FINISHED"), "{response}");

    let (removed, _) = run(threads.clone(), "DELETE", "/threads/t", "", Vec::new()).await;

    assert!(removed.starts_with("HTTP/1.1 204"), "{removed}");

    let (forgotten, _) = run(threads, "POST", "/", reconnect, Vec::new()).await;

    assert!(forgotten.contains(r#""messages":[]"#), "{forgotten}");

    let _ = std::fs::remove_dir_all(place);
}

#[tokio::test]
async fn a_state_change_beside_a_frontend_tool_still_applies_and_keeps_one_call_id() {
    let place = folder("mixed");
    let threads = threads::Threads::at(place.clone());

    let body = r#"{"threadId":"t","runId":"r","state":{"step":1},
                   "tools":[{"name":"confirm"}],
                   "messages":[{"id":"u","role":"user","content":"next step"}]}"#;

    let mixed = ModelReply {
        events: vec![
            Event::Tool {
                name: state::TOOL.into(),
                args: json!({"operations": [{"op": "replace", "path": "/step", "value": 2}]}),
                id: None,
                thought_signature: None,
            },
            Event::Tool {
                name: "confirm".into(),
                args: json!({}),
                id: None,
                thought_signature: None,
            },
        ],
        ..reply("")
    };

    let (response, requests) = run(threads.clone(), "POST", "/", body, vec![mixed]).await;

    // The frontend answers its tool first, so the model is not continued yet.

    assert_eq!(requests.len(), 1);

    // A frontend's stream ends at the run's closing event, so the change must come first.
    let delta = response.find("STATE_DELTA").expect("a state delta");

    assert!(delta < response.find("RUN_FINISHED").unwrap(), "{response}");
    assert!(response.contains(r#""pendingToolCallIds":["r-message-tool-1"]"#), "{response}");

    let kept = threads.load("t").unwrap();

    assert_eq!(kept.state, Some(json!({"step": 2})));

    let stored = serde_json::to_string(&kept.messages).unwrap();

    assert!(stored.contains(r#""id":"r-message-tool-1""#), "{stored}");
    assert!(stored.contains(r#""toolCallId":"r-message-tool-0""#), "{stored}");

    let _ = std::fs::remove_dir_all(place);
}

#[tokio::test]
async fn a_failed_round_changes_no_state() {
    let place = folder("failed");
    let threads = threads::Threads::at(place.clone());

    let body = r#"{"threadId":"t","runId":"r","state":{"step":1},
                   "messages":[{"id":"u","role":"user","content":"next"}]}"#;

    let mut failed = state_change(json!([{"op": "replace", "path": "/step", "value": 2}]));

    failed.events.push(Event::Error { message: "overloaded".into() });

    let (response, _) = run(threads.clone(), "POST", "/", body, vec![failed]).await;

    assert!(!response.contains("STATE_DELTA"), "{response}");
    assert!(response.contains("RUN_ERROR"), "{response}");
    assert_eq!(threads.load("t").unwrap().state, Some(json!({"step": 1})));

    let _ = std::fs::remove_dir_all(place);
}

#[test]
fn a_final_call_with_new_details_is_the_streamed_one() {
    let run = RunInput::parse(&json!({"threadId":"t","runId":"r",
                                      "messages":[{"role":"user","content":"go"}]}))
    .unwrap();

    let streamed = Event::Tool {
        name: "confirm".into(),
        args: json!({"ok": true}),
        id: None,
        thought_signature: None,
    };

    let mut stream = RunStream::new(&run, 0);
    let mut events = stream.push(serde_json::to_value(&streamed).unwrap()).unwrap();

    let final_call = Event::Tool {
        name: "confirm".into(),
        args: json!({"ok": true}),
        id: Some("provider-id".into()),
        thought_signature: None,
    };

    events.extend(stream.fallback(&ModelReply { events: vec![final_call], ..reply("") }).unwrap());

    let starts = events.iter().filter(|event| event["type"] == "TOOL_CALL_START").count();

    assert_eq!(starts, 1);
    assert_eq!(stream.calls[0].0, "r-message-tool-0");
}
