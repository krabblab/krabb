use super::*;

#[test]
fn preserves_ordered_tool_calls_in_model_context() {
    let reply = ModelReply {
        timing: None,
        text: String::new(),
        stop: "tool".into(),
        input: None,
        output: None,
        context_usage: None,
        events: vec![
            Event::Tool {
                name: "read".into(),
                args: serde_json::json!({"path": "note.txt"}),
                id: Some("call-1".into()),
                thought_signature: Some("sig-1".into()),
            },
            Event::Tool {
                name: "patch".into(),
                args: serde_json::json!({"path": "note.txt"}),
                id: Some("call-2".into()),
                thought_signature: None,
            },
        ],
    };

    assert_eq!(
        model_content(&reply).unwrap(),
        vec![
            Content::ToolCall {
                name: "read".into(),
                args: serde_json::json!({"path": "note.txt"}),
                id: Some("call-1".into()),
                thought_signature: Some("sig-1".into()),
            },
            Content::ToolCall {
                name: "patch".into(),
                args: serde_json::json!({"path": "note.txt"}),
                id: Some("call-2".into()),
                thought_signature: None,
            },
        ]
    );
}

#[test]
fn rejects_oversized_tool_arguments_before_model_context() {
    let args = serde_json::json!({"patch": "x".repeat(super::super::TOOL_ARGS_LIMIT)});

    let reply = ModelReply {
        timing: None,
        text: String::new(),
        stop: "tool".into(),
        input: None,
        output: None,
        context_usage: None,
        events: vec![Event::Tool {
            name: "patch".into(),
            args: args.clone(),
            id: None,
            thought_signature: None,
        }],
    };

    assert_eq!(model_content(&reply), Err("Tool arguments exceed the size limit."));
}

#[test]
fn rejects_oversized_tool_metadata_before_model_context() {
    for (name, id, thought_signature) in [
        ("x".repeat(super::super::META_LIMIT + 1), None, None),
        ("patch".into(), Some("x".repeat(super::super::META_LIMIT + 1)), None),
        ("patch".into(), None, Some("x".repeat(super::super::META_LIMIT + 1))),
    ] {
        let reply = ModelReply {
            timing: None,
            text: String::new(),
            stop: "tool".into(),
            input: None,
            output: None,
            context_usage: None,
            events: vec![Event::Tool { name, args: serde_json::json!({}), id, thought_signature }],
        };

        assert_eq!(model_content(&reply), Err("Tool metadata exceeds the size limit."));
    }
}

#[test]
fn rejects_oversized_tool_content_before_model_context() {
    let args = serde_json::json!({
        "patch": "x".repeat(super::super::TOOL_ARGS_LIMIT.saturating_sub(32))
    });

    let reply = ModelReply {
        timing: None,
        text: String::new(),
        stop: "tool".into(),
        input: None,
        output: None,
        context_usage: None,
        events: (0..super::super::CONTENT_LIMIT)
            .map(|index| Event::Tool {
                name: "patch".into(),
                args: args.clone(),
                id: Some(format!("call-{index}")),
                thought_signature: None,
            })
            .collect(),
    };

    assert_eq!(model_content(&reply), Err("Tool content exceeds the size limit."));
}

#[test]
fn drops_accumulated_oversized_tool_arguments_from_bounded_content() {
    let args = serde_json::json!({"patch": "x".repeat(super::super::TOOL_ARGS_LIMIT)});

    let content = (0..super::super::CONTENT_LIMIT)
        .map(|_| Content::ToolCall {
            name: "patch".into(),
            args: args.clone(),
            id: None,
            thought_signature: None,
        })
        .collect();

    assert!(super::super::bound(content).is_empty());
}

#[test]
fn a_reply_reference_never_displaces_the_users_own_content() {
    let reply = krabb_core::reply::Reply::new("7".into(), None, Some("Earlier.".into())).unwrap();

    let text = |text: &str| Content::Text { text: text.into() };

    let quoted = super::super::quote(vec![text("Question.")], &reply);

    assert_eq!(quoted.len(), 2);
    assert_eq!(quoted[0].render(), reply.context());
    assert_eq!(quoted[1].render(), "Question.");

    let full = (0..super::super::CONTENT_LIMIT).map(|index| text(&index.to_string())).collect();
    let quoted = super::super::quote(full, &reply);

    assert_eq!(quoted.len(), super::super::CONTENT_LIMIT);
    assert_eq!(quoted[0].render(), format!("{}\n\n0", reply.context()));
    assert_eq!(quoted.last().unwrap().render(), (super::super::CONTENT_LIMIT - 1).to_string());

    let earlier = "Earlier context. ".repeat(64);
    let reply = krabb_core::reply::Reply::new("7".into(), None, Some(earlier)).unwrap();
    let long = "x".repeat(super::super::TEXT_LIMIT - reply.context().len() + 64);
    let quoted = super::super::quote(vec![text(&long)], &reply);
    let reference = quoted[0].render();

    assert_eq!(quoted[1].render(), long);
    assert!(reference.len() <= super::super::TEXT_LIMIT - long.len());
    assert!(reference.contains("[quoted message truncated]"), "{reference}");

    let long = "x".repeat(super::super::TEXT_LIMIT - 4);

    assert_eq!(super::super::quote(vec![text(&long)], &reply), vec![text(&long)]);
}

#[test]
fn a_thread_root_is_quoted_only_by_the_first_message_of_its_conversation() {
    let root = crate::tests::test_root("thread-root-reference");
    let mut store = crate::state::Store::load(root.join("data/sessions/index.json")).unwrap();

    store.ensure_channel("thread", "test").unwrap();

    let message = |id: &str| Message {
        id: id.into(),
        session: "thread".into(),
        role: Role::User,
        sender: Some("7".into()),
        content: vec![Content::Text { text: format!("Message {id}.") }],
    };

    let event = |id: &str, reply: &str| {
        let text = format!("Parent {reply}.");

        serde_json::json!({"id":id,"reply":{"id":reply,"text":text}})
    };

    let mut first = message("a");

    super::super::reference(&mut store, "thread", Some("T"), &event("a", "T"), &mut first).unwrap();

    assert_eq!(first.content.len(), 2);

    store.queue("thread", first.clone()).unwrap();

    let mut retry = message("a");

    super::super::reference(&mut store, "thread", Some("T"), &event("a", "T"), &mut retry).unwrap();

    assert_eq!(retry.content.len(), 2);

    let mut later = message("b");

    super::super::reference(&mut store, "thread", Some("T"), &event("b", "T"), &mut later).unwrap();

    assert_eq!(later.content.len(), 1);

    let mut quoting = message("c");

    super::super::reference(
        &mut store,
        "thread",
        Some("T"),
        &serde_json::json!({"id":"c","reply":{"id":"a"}}),
        &mut quoting,
    )
    .unwrap();

    assert_eq!(quoting.content.len(), 2);
    assert!(quoting.content[0].render().contains("Message a."));

    let references = &store.sessions["thread"].references;

    assert_eq!(
        references.iter().map(|reply| reply.id.as_str()).collect::<Vec<_>>(),
        ["a", "b", "c"]
    );

    let mut unidentified = message("d");

    super::super::reference(
        &mut store,
        "thread",
        None,
        &serde_json::json!({"id":99,"message":null}),
        &mut unidentified,
    )
    .unwrap();

    assert!(!store.sessions["thread"].references.iter().any(|reply| reply.id == "99"));

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn preserves_stream_text_events_in_model_context() {
    let reply = ModelReply {
        timing: None,
        text: String::new(),
        stop: "stop".into(),
        input: None,
        output: None,
        context_usage: None,
        events: vec![
            Event::Text { text: "Hello ".into() },
            Event::Text { text: "world".into() },
            Event::Done { text: "!".into() },
        ],
    };

    assert_eq!(assistant(&reply), "Hello world!");
}

#[test]
fn normalizes_stream_notifications() {
    let note = Request::Note {
        jsonrpc: "2.0".into(),
        method: "event".into(),
        params: serde_json::json!({"event": {"kind": "text", "text": "part"}}),
    };

    assert_eq!(super::super::stream_event(note), Some(Event::Text { text: "part".into() }));

    assert!(
        super::super::stream_event(Request::Note {
            jsonrpc: "2.0".into(),
            method: "other".into(),
            params: serde_json::json!({}),
        })
        .is_none()
    );
}

#[test]
fn merges_streamed_text_without_duplication() {
    let note = |text: &str| Request::Note {
        jsonrpc: "2.0".into(),
        method: "event".into(),
        params: serde_json::json!({"event": {"kind": "text", "text": text}}),
    };

    let mut reply = ModelReply {
        timing: None,
        text: "Hello world".into(),
        stop: "stop".into(),
        input: None,
        output: None,
        context_usage: None,
        events: Vec::new(),
    };

    super::super::merge_stream(&mut reply, vec![note("Hello "), note("world")]);

    assert_eq!(reply.text, "Hello world");
    assert!(reply.events.is_empty());

    reply.text.clear();
    super::super::merge_stream(&mut reply, vec![note("Hello "), note("world")]);

    assert_eq!(reply.text, "Hello world");
}

#[test]
fn drops_the_text_streamed_before_the_acknowledgement() {
    let streamed = "I'll look at the logs first.The disk is full.";
    let preamble = "I'll look at the logs first.".len();

    let mut text = String::from("I'll look at the logs first.\n\nThe disk is full.");
    let mut delivered = String::from(streamed);

    super::super::drop_preamble(&mut text, &mut delivered, preamble);

    assert_eq!(text, "The disk is full.");
    assert_eq!(delivered, "The disk is full.");

    let mut separated = String::from("I'll look at the logs first.\n\nThe disk is full.");
    let mut delivered = separated.clone();

    super::super::drop_preamble(&mut separated, &mut delivered, preamble);

    assert_eq!(separated, "The disk is full.");
    assert_eq!(delivered, "The disk is full.");

    let mut merged = String::from(streamed);
    let mut delivered = String::from(streamed);

    super::super::drop_preamble(&mut merged, &mut delivered, preamble);

    assert_eq!(merged, "The disk is full.");
    assert_eq!(delivered, "The disk is full.");
}

#[test]
fn keeps_a_reply_that_the_acknowledgement_does_not_split() {
    let preamble = "I'll look at the logs first.";

    let mut whole = String::from(preamble);
    let mut delivered = String::from(preamble);

    super::super::drop_preamble(&mut whole, &mut delivered, preamble.len());

    assert_eq!(whole, preamble);
    assert_eq!(delivered, preamble);

    let mut reworded = String::from("The disk is full.");
    let mut delivered = String::from("I'll look at the logs first.The disk is full.");

    super::super::drop_preamble(&mut reworded, &mut delivered, preamble.len());

    assert_eq!(reworded, "The disk is full.");
    assert!(delivered.starts_with(preamble));

    let mut alike = String::from("OK.The disk is full.");
    let mut delivered = String::from("OK.Checking.OK.The disk is full.");

    super::super::drop_preamble(&mut alike, &mut delivered, "OK.".len());

    assert_eq!(alike, "OK.The disk is full.");

    let mut unmarked = String::from("The disk is full.");
    let mut delivered = String::from("The disk is full.");

    super::super::drop_preamble(&mut unmarked, &mut delivered, 0);

    assert_eq!(unmarked, "The disk is full.");
    assert_eq!(delivered, "The disk is full.");
}

#[test]
fn bounds_model_history_by_frame_size() {
    let mut messages = vec![
        Message {
            id: "assistant-tool".into(),
            session: "test".into(),
            role: Role::Assistant,
            sender: None,
            content: vec![Content::Text { text: "x".repeat(256 * 1024) }],
        },
        Message {
            id: "tool".into(),
            session: "test".into(),
            role: Role::Tool,
            sender: Some("read".into()),
            content: vec![Content::Text { text: "x".repeat(256 * 1024) }],
        },
    ];

    messages.extend((0..40).map(|index| Message {
        id: index.to_string(),
        session: "test".into(),
        role: Role::User,
        sender: None,
        content: vec![Content::Text { text: "x".repeat(256 * 1024) }],
    }));

    let request =
        super::super::model_request(1, "model", &messages, &[], None, Protocol::CURRENT).unwrap();

    let encoded = serde_json::to_vec(&request).unwrap();

    assert!(encoded.len() < krabb_core::jsonl::MAX);

    let retained =
        serde_json::to_value(request).unwrap()["params"]["messages"].as_array().unwrap().len();

    assert!(retained < messages.len());

    let request =
        super::super::model_request(1, "model", &messages, &[], None, Protocol::CURRENT).unwrap();

    let value = serde_json::to_value(request).unwrap();
    let retained = value["params"]["messages"].as_array().unwrap();

    assert!(retained.iter().all(|message| message["role"] != "tool"));

    let current = Message {
        id: "current".into(),
        session: "test".into(),
        role: Role::User,
        sender: None,
        content: vec![Content::Text { text: "current".into() }],
    };

    let mut history = messages;

    history.push(current.clone());

    let request =
        super::super::model_request(1, "model", &history, &[], None, Protocol::CURRENT).unwrap();

    let value = serde_json::to_value(request).unwrap();
    let retained = value["params"]["messages"].as_array().unwrap();

    assert!(retained.iter().any(|message| message["id"] == "current"));

    let current = Message {
        id: "current".into(),
        session: "test".into(),
        role: Role::User,
        sender: None,
        content: vec![Content::Text { text: "x".repeat(krabb_core::jsonl::MAX) }],
    };

    assert!(
        super::super::model_request(1, "model", &[current], &[], None, Protocol::CURRENT).is_err()
    );
}

#[test]
fn supports_structured_tool_calls_in_protocol_01() {
    let messages = [Message {
        id: "assistant-tool".into(),
        session: "test".into(),
        role: Role::Assistant,
        sender: None,
        content: vec![Content::ToolCall {
            name: "read".into(),
            args: serde_json::json!({"path": "note.txt"}),
            id: Some("call-1".into()),
            thought_signature: Some("sig-1".into()),
        }],
    }];

    let current =
        super::super::model_request(1, "model", &messages, &[], None, Protocol::CURRENT).unwrap();

    assert_eq!(
        serde_json::to_value(current).unwrap()["params"]["messages"][0]["content"][0]["kind"],
        "tool_call"
    );

    let legacy = super::super::model_request(
        1,
        "model",
        &messages,
        &[],
        None,
        Protocol { major: 0, minor: 0 },
    )
    .unwrap();

    let legacy_content =
        serde_json::to_value(legacy).unwrap()["params"]["messages"][0]["content"].clone();

    assert_eq!(
        legacy_content,
        serde_json::json!([{"kind": "text", "text": "[Tool call read]: {\"path\":\"note.txt\"}"}])
    );
}

#[test]
fn marks_mutating_tools() {
    assert!(super::super::mutating("file_write", &serde_json::json!({})));
    assert!(super::super::mutating("file_patch", &serde_json::json!({})));
    assert!(super::super::mutating("shell_run", &serde_json::json!({})));
    assert!(super::super::mutating("memory_remember", &serde_json::json!({})));
    assert!(super::super::mutating("data_query", &serde_json::json!({"operation":"insert"})));
    assert!(!super::super::mutating("data_query", &serde_json::json!({"operation":"query"})));
    assert!(super::super::mutating("schedule_propose", &serde_json::json!({})));
    assert!(super::super::mutating("schedule_run", &serde_json::json!({"id": 1})));
    assert!(super::super::mutating("schedule_retry", &serde_json::json!({"id": 1})));

    assert!(super::super::mutating(
        "browser_navigate",
        &serde_json::json!({"url":"https://example.test"})
    ));

    assert!(super::super::mutating("browser_click", &serde_json::json!({"approve":true})));
    assert!(super::super::mutating("computer_type", &serde_json::json!({"text":"submit"})));

    assert!(super::super::mutating(
        "git_run",
        &serde_json::json!({"args": ["worktree", "add", "path"]})
    ));

    assert!(super::super::mutating(
        "git_run",
        &serde_json::json!({"args": ["worktree", "remove", "path"]})
    ));

    assert!(!super::super::mutating("file_read", &serde_json::json!({})));
    assert!(!super::super::mutating("browser_screenshot", &serde_json::json!({})));
    assert!(!super::super::mutating("computer_screenshot", &serde_json::json!({})));
    assert!(super::super::mutating("git_run", &serde_json::json!({"args": ["status"]})));
    assert!(super::super::requires_vision_tool("browser_screenshot"));
    assert!(super::super::requires_vision_tool("computer_screenshot"));
    assert!(!super::super::requires_vision_tool("browser_snapshot"));

    assert!(!super::super::mutating("task_list", &serde_json::json!({})));
    assert!(super::super::mutating("task_pause", &serde_json::json!({"id":"task-1"})));
}

#[test]
fn krabb_reads_the_documentation_of_its_own_version() {
    let message = super::super::runtime_context("main", &Config::default());
    let Content::Text { text } = &message.content[0] else { panic!("runtime context is text") };

    let pinned = super::super::documentation_url();

    assert!(pinned.starts_with("https://raw.githubusercontent.com/"));
    assert!(pinned.ends_with(&format!("/v{}", super::super::VERSION)));

    assert!(text.contains(&format!("{pinned}/krabb-docs/README.md")));
    assert!(text.contains(&format!("{pinned}/krabb-handbook/README.md")));
    assert!(!text.contains("latest release"));
}
