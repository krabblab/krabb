use super::*;

#[test]
fn progress_is_saved_only_inside_a_conversation_turn() {
    let mut store = Store::default();

    store.create("main", "model").unwrap();
    store.ensure_task("task-1", "model").unwrap();

    assert!(store.append_progress("absent", "Checking.").is_err());

    store.append_progress("main", "Checking.").unwrap();
    store.begin("task-1", message(1, "task-1")).unwrap();
    store.append_progress("task-1", "Checking.").unwrap();

    assert!(store.sessions["main"].messages.is_empty());
    assert_eq!(store.sessions["task-1"].messages.len(), 1);

    store.begin("main", message(2, "main")).unwrap();
    store.append_progress("main", "Checking.").unwrap();
    store.clear("main", "idle").unwrap();
    store.reserve("main", "tui".into()).unwrap();
    store.append_progress("main", "Still checking.").unwrap();

    let texts = store.sessions["main"]
        .messages
        .iter()
        .map(|message| (message.role.clone(), message.content.clone()))
        .collect::<Vec<_>>();

    assert_eq!(
        texts,
        [
            (Role::User, vec![Content::Text { text: "hello".into() }]),
            (Role::Assistant, vec![Content::Text { text: "Checking.".into() }]),
            (Role::Assistant, vec![Content::Text { text: "Still checking.".into() }]),
        ]
    );
}

#[test]
fn stores_reserved_compacted_context_without_replacing_history() {
    let root = std::env::temp_dir().join(format!("krabb-replace-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(&root).unwrap();

    let path = root.join("sessions.json");
    let mut store = Store::load(&path).unwrap();

    store.create("main", "local").unwrap();
    store.append("main", message(1, "main")).unwrap();
    store.reserve("main", "owner".into()).unwrap();

    assert_eq!(
        store.set_compacted_context_reserved("main", "other", Vec::new()).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );

    store.set_compacted_context_reserved("main", "owner", vec![message(2, "main")]).unwrap();

    assert_eq!(store.sessions["main"].messages, vec![message(1, "main")]);
    assert_eq!(store.sessions["main"].compacted_context, Some(vec![message(2, "main")]));

    drop(store);

    let restored = Store::load(&path).unwrap();

    assert_eq!(restored.sessions["main"].messages, vec![message(1, "main")]);
    assert_eq!(restored.sessions["main"].compacted_context, Some(vec![message(2, "main")]));

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn sessions_persist_and_bound_history() {
    let root = std::env::temp_dir().join(format!("krabb-state-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);
    let path = root.join("sessions.json");
    let mut store = Store::load(&path).unwrap();

    store.create("main", "local").unwrap();

    let limit = krabb_core::session::MESSAGE_HISTORY_LIMIT;

    for id in 0..=limit {
        store.push("main", message(id, "main")).unwrap();
    }

    assert_eq!(store.sessions["main"].messages.len(), limit);

    let loaded = Store::load(path.clone()).unwrap();

    assert_eq!(loaded.sessions["main"].messages.len(), limit);
    assert_eq!(loaded.sessions["main"].status, "idle");

    let mut store = loaded;

    store.set_status("main", "working").unwrap();

    let recovered = Store::load(path.clone()).unwrap();

    assert_eq!(recovered.sessions["main"].status, "interrupted");
    assert!(!std::fs::metadata(path).unwrap().permissions().readonly());

    let large = root.join("large.json");

    std::fs::write(&large, vec![b'x'; 32 * 1024 * 1024 + 1]).unwrap();

    assert!(Store::load(large).is_err());

    let _ = std::fs::remove_dir_all(root);
}

/// A command such as `krabb purge` opens the file without knowing the setting.
#[test]
fn only_the_setting_shortens_a_long_history() {
    let root = std::env::temp_dir().join(format!("krabb-history-setting-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let path = root.join("sessions.json");
    let mut store = Store::load(&path).unwrap();

    store.limits.messages = 1_200;
    store.create("main", "local").unwrap();

    for id in 0..1_100 {
        store.push("main", message(id, "main")).unwrap();
    }

    let mut loaded = Store::load(&path).unwrap();

    assert_eq!(loaded.sessions["main"].messages.len(), 1_100);

    loaded.limits.messages = 100;
    loaded.push("main", message(1_100, "main")).unwrap();

    assert_eq!(loaded.sessions["main"].messages.len(), 100);
    assert_eq!(loaded.sessions["main"].messages[99].id, message(1_100, "main").id);

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn compacts_tool_call_groups_atomically() {
    let mut messages = vec![
        Message {
            id: "assistant".into(),
            session: "main".into(),
            role: Role::Assistant,
            sender: None,
            content: vec![Content::Text { text: "[Tool call read]: {}".into() }],
        },
        Message {
            id: "tool".into(),
            session: "main".into(),
            role: Role::Tool,
            sender: Some("read".into()),
            content: vec![Content::Text { text: "result".into() }],
        },
    ];

    let limit = krabb_core::session::MESSAGE_HISTORY_LIMIT;

    messages.extend((0..limit - 1).map(|id| message(id, "main")));
    compact_messages(&mut messages, 1_000);

    assert_eq!(messages.len(), limit - 1);
    assert!(messages.iter().all(|message| message.role != Role::Tool));
}

#[test]
fn rewinds_history_and_keeps_the_summary_of_what_remains() {
    let mut store = Store::default();

    store.create("main", "local").unwrap();

    for id in 0..4 {
        store.push("main", message(id, "main")).unwrap();
    }

    {
        let session = store.sessions.get_mut("main").unwrap();

        session.compacted_through = Some("3".into());
        session.compacted_context = Some(vec![message(9, "main"), message(3, "main")]);
    }

    let control = |id: &str| super::super::dialog::Control {
        id: id.into(),
        sender: "7".into(),
        input: "/again".into(),
        reply: "question".into(),
    };

    store.rewind("main", 3, control("first")).unwrap();

    let session = &store.sessions["main"];

    assert_eq!(session.messages.len(), 3);
    assert_eq!(session.compacted_through.as_deref(), Some(message(2, "main").id.as_str()));
    assert_eq!(session.compacted_context, Some(vec![message(9, "main")]));
    assert_eq!(session.commands.last().unwrap().id, "first");

    store.sessions.get_mut("main").unwrap().compacted_through = Some("0".into());
    store.rewind("main", 2, control("second")).unwrap();

    assert_eq!(store.sessions["main"].compacted_through.as_deref(), Some("0"));
    assert!(store.rewind("missing", 0, control("third")).is_err());
}

#[test]
fn compacts_history_that_outgrows_the_byte_budget() {
    let text = "x".repeat(256 * 1024);

    let mut messages = (0..80)
        .map(|id| {
            let mut message = message(id, "main");

            message.content = vec![Content::Text { text: text.clone() }];
            message
        })
        .collect::<Vec<_>>();

    compact_messages(&mut messages, 1_000);

    assert!(messages.iter().map(message_bytes).sum::<u64>() <= HISTORY_BYTES);
    assert!(messages.len() < 80);
    assert_eq!(messages.last().unwrap().id, message(79, "main").id);

    let mut oversized = message(80, "main");

    oversized.content = vec![Content::Text { text: "x".repeat(HISTORY_BYTES as usize) }];
    messages.push(oversized);
    compact_messages(&mut messages, 1_000);

    assert_eq!(messages.len(), 1, "the newest turn survives an oversized reply");
    assert_eq!(messages[0].id, message(80, "main").id);

    let mut result = message(82, "main");

    result.role = Role::Assistant;
    result.content = vec![Content::Text { text: "x".repeat(HISTORY_BYTES as usize / 2) }];
    messages = vec![message(80, "main"), message(81, "main"), result.clone(), result];
    compact_messages(&mut messages, 1_000);

    assert_eq!(messages.len(), 2, "the turn's question and newest message stay");
    assert_eq!(messages[0].id, message(81, "main").id);
    assert_eq!(messages[1].role, Role::Assistant);
}
