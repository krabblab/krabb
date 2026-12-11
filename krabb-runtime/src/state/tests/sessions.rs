use super::*;

#[test]
fn missing_tasks_and_conversations_report_one_message_each() {
    let store = Store::default();

    assert_eq!(store.task("task-1").unwrap_err().to_string(), "Task not found.");
    assert_eq!(store.session("absent").unwrap_err().to_string(), "Conversation not found.");
}

#[test]
fn a_local_client_keeps_a_channel_conversation_routed_to_its_channel() {
    let root = crate::tests::test_root("client-channel-routing");

    let mut store = Store::load(root.join("data/sessions/index.json")).unwrap();

    store.create("telegram-7", "model").unwrap();
    store.route("telegram-7", "telegram", "7", None, true).unwrap();
    store.client("telegram-7", krabb_core::client::TUI).unwrap();

    let session = &store.sessions["telegram-7"];

    assert_eq!(session.channel.as_deref(), Some("telegram"));
    assert_eq!(session.chat.as_deref(), Some("7"));
    assert!(session.private);
    assert_eq!(session.source, Some(krabb_core::scope::Principal::Channel("telegram".into())));
}

#[test]
fn attaching_the_same_client_again_writes_nothing() {
    let root = crate::tests::test_root("client-attach-unchanged");
    let path = root.join("data/sessions/index.json");
    let mut store = Store::load(&path).unwrap();

    store.create("main", "model").unwrap();
    store.client("main", "desktop").unwrap();

    let directory = path.parent().unwrap().to_path_buf();
    let backup = directory.with_extension("backup");

    std::fs::rename(&directory, &backup).unwrap();
    std::fs::write(&directory, "blocked").unwrap();

    let unchanged = store.client("main", "desktop");
    let changed = store.client("main", "phone");

    std::fs::remove_file(&directory).unwrap();
    std::fs::rename(&backup, &directory).unwrap();

    assert!(unchanged.is_ok());
    assert!(changed.is_err());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn sessions_fork_and_validate_ids() {
    let root = std::env::temp_dir().join(format!("krabb-state-fork-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let mut store = Store::load(root.join("sessions.json")).unwrap();

    store.create("main", "local").unwrap();
    store.push("main", message(1, "main")).unwrap();
    store.fork("main", "copy").unwrap();

    assert_eq!(store.sessions["copy"].messages.len(), 1);
    assert!(valid("copy-2"));
    assert!(!valid("../escape"));

    store.remove("copy").unwrap();

    for id in 0..LIMIT - 1 {
        store.create(format!("session-{id}"), "local").unwrap();
    }

    assert!(store.fork("main", "copy").is_err());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn work_sessions_never_fill_the_conversations_a_channel_may_open() {
    let mut store = Store::default();

    for id in 0..WORK_SESSION_LIMIT {
        store.ensure_schedule(format!("schedule-{id}"), "local").unwrap();
    }

    for id in 0..LIMIT - 1 {
        store.create(format!("user-{id}"), "local").unwrap();
    }

    assert!(store.sessions.len() > LIMIT);
    assert!(!store.full());

    store.create("last", "local").unwrap();

    assert!(store.full());
}

#[test]
fn scheduled_sessions_have_bounded_capacity_without_using_user_slots() {
    let mut store = Store::default();

    for id in 0..LIMIT {
        store.create(format!("user-{id}"), "local").unwrap();
    }

    for id in 0..WORK_SESSION_LIMIT {
        store.ensure_schedule(format!("schedule-{id}"), "local").unwrap();
    }

    assert_eq!(store.sessions.len(), LIMIT + WORK_SESSION_LIMIT);
    assert!(store.create("another-user", "local").is_err());

    store.ensure_schedule("schedule-1000", "local").unwrap();

    assert!(!store.sessions.contains_key("schedule-0"));
    assert!(store.sessions.contains_key("schedule-1000"));
    assert!(store.sessions.contains_key("user-0"));
    assert_eq!(store.work_session_count(), WORK_SESSION_LIMIT);
    assert_eq!(store.user_session_count(), LIMIT);
}

#[test]
fn scheduled_session_identity_is_persisted_and_reserved() {
    let root = std::env::temp_dir().join(format!("krabb-state-schedule-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);
    let path = root.join("sessions.json");
    let mut store = Store::load(&path).unwrap();

    assert!(store.create("schedule-42", "local").is_err());
    assert!(store.ensure("schedule-42", "local").is_err());

    store.create("user-session", "local").unwrap();

    let mut user_session = store.sessions.remove("user-session").unwrap();

    user_session.id = "schedule-42".into();
    store.sessions.insert(user_session.id.clone(), user_session);
    store.save().unwrap();

    let mut store = Store::load(&path).unwrap();

    assert_eq!(store.sessions["schedule-42"].kind, super::super::SessionKind::Conversation);
    assert!(store.ensure_schedule("schedule-42", "local").is_err());

    store.remove("schedule-42").unwrap();
    store.ensure_schedule("schedule-42", "local").unwrap();

    let loaded = Store::load(&path).unwrap();

    assert_eq!(loaded.sessions["schedule-42"].kind, super::super::SessionKind::Schedule);
    assert!(store.ensure_schedule("schedule-42", "local").is_ok());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn renames_sessions_and_updates_their_message_routes() {
    let root = std::env::temp_dir().join(format!("krabb-state-rename-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);
    let mut store = Store::load(root.join("sessions.json")).unwrap();

    store.create("old", "local").unwrap();
    store.push("old", message(1, "old")).unwrap();

    store.rename_session("old", "new").unwrap();

    assert!(!store.sessions.contains_key("old"));
    assert_eq!(store.sessions["new"].id, "new");
    assert_eq!(store.sessions["new"].messages[0].session, "new");
    assert!(store.rename_session("missing", "other").is_err());
    assert!(store.rename_session("new", "new").is_err());
    assert!(store.rename_session("new", "../escape").is_err());

    store.create("taken", "local").unwrap();

    assert!(store.rename_session("new", "taken").is_err());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn channel_models_follow_defaults_unless_pinned_and_preserve_history() {
    let root = crate::tests::test_root("channel-models");
    let path = root.join("sessions.json");
    let mut store = Store::load(&path).unwrap();
    let id = "telegram-7";

    store.ensure_channel(id, "first").unwrap();
    store.route(id, "telegram", "7", None, true).unwrap();
    store.sessions.get_mut(id).unwrap().messages.push(message(1, id));
    store.ensure_channel(id, "second").unwrap();

    assert_eq!(store.sessions[id].model, "second");
    assert!(!store.sessions[id].pinned);
    assert_eq!(store.sessions[id].messages.len(), 1);

    store.set_model(id, "chosen").unwrap();

    let mut store = Store::load(&path).unwrap();

    store.ensure_channel(id, "third").unwrap();

    assert_eq!(store.sessions[id].model, "chosen");
    assert!(store.sessions[id].pinned);

    store.fork(id, "copy").unwrap();

    assert!(store.sessions["copy"].pinned);

    store.set_model(id, "inherit").unwrap();
    store.set_status(id, "working").unwrap();
    store.ensure_channel(id, "third").unwrap();

    assert_eq!(store.sessions[id].model, "chosen");

    store.set_status(id, "idle").unwrap();
    store.ensure_channel(id, "third").unwrap();

    let store = Store::load(&path).unwrap();

    assert_eq!(store.sessions[id].model, "third");
    assert!(!store.sessions[id].pinned);
    assert_eq!(store.sessions[id].messages.len(), 1);

    let mut legacy = serde_json::to_value(&store.sessions[id]).unwrap();

    legacy.as_object_mut().unwrap().remove("pinned");

    let legacy: Session = serde_json::from_value(legacy).unwrap();

    assert!(!legacy.pinned);
    assert_eq!(legacy.messages.len(), 1);

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn local_sessions_keep_explicit_models() {
    let root = crate::tests::test_root("fixed-models");
    let mut store = Store::load(root.join("sessions.json")).unwrap();

    store.create("local", "chosen").unwrap();
    store.ensure("local", "other").unwrap();

    assert_eq!(store.sessions["local"].model, "chosen");
    assert!(store.set_model("local", "inherit").is_err());
    assert!(store.sessions["local"].pinned);

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn channel_backed_sessions_cannot_be_renamed() {
    let root =
        std::env::temp_dir().join(format!("krabb-state-rename-channel-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);
    let mut store = Store::load(root.join("sessions.json")).unwrap();

    store.create("telegram-123", "local").unwrap();
    store.route("telegram-123", "telegram", "123", None, true).unwrap();

    let error = store.rename_session("telegram-123", "renamed").unwrap_err();

    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    assert!(store.sessions.contains_key("telegram-123"));
    assert!(!store.sessions.contains_key("renamed"));

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn archives_and_restores_sessions_without_deleting_them() {
    let root = std::env::temp_dir().join(format!("krabb-state-archive-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);
    let path = root.join("sessions.json");
    let mut store = Store::load(&path).unwrap();

    store.create("saved", "local").unwrap();

    store.archive_session("saved", true).unwrap();

    assert!(store.sessions["saved"].archived);

    let mut store = Store::load(&path).unwrap();

    store.archive_session("saved", false).unwrap();

    assert!(!store.sessions["saved"].archived);
    assert!(store.archive_session("missing", true).is_err());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn load_bounds_session_count() {
    let path = std::env::temp_dir().join(format!("krabb-state-bound-{}.json", std::process::id()));

    let _ = std::fs::remove_file(&path);
    let mut sessions = serde_json::Map::new();

    for id in 0..=LIMIT {
        let id = format!("session-{id}");

        sessions.insert(
            id.clone(),
            serde_json::json!({
                "id": id,
                "model": "model",
                "messages": [],
                "status": "idle",
                "created": 0,
                "updated": 0
            }),
        );
    }

    std::fs::write(&path, serde_json::to_vec(&serde_json::json!({"sessions": sessions})).unwrap())
        .unwrap();

    let store = Store::load(&path).unwrap();

    assert_eq!(store.sessions.len(), LIMIT);

    let _ = std::fs::remove_file(path);
}

#[test]
fn rejects_invalid_state_operations() {
    let root = std::env::temp_dir().join(format!("krabb-state-errors-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(&root).unwrap();

    let malformed = root.join("broken.json");

    std::fs::write(&malformed, "not json").unwrap();

    assert!(Store::load(malformed).is_err());

    let invalid = root.join("invalid.json");

    std::fs::write(
        &invalid,
        r#"{"sessions":{"Bad":{"id":"Bad","model":"model","messages":[],"status":"idle","created":0,"updated":0}}}"#,
    )
    .unwrap();

    assert!(Store::load(invalid).is_err());

    let path = root.join("sessions.json");
    let mut store = Store::load(&path).unwrap();

    assert!(store.create("Bad", "model").is_err());
    assert!(store.create("blank", "").is_err());

    store.ensure("main", "model").unwrap();
    store.ensure("main", "other").unwrap();
    store.set_model("main", "next").unwrap();

    assert_eq!(store.sessions["main"].model, "next");
    assert!(store.set_model("main", "").is_err());
    assert!(store.set_model("missing", "next").is_err());

    store.set_workspace("main", Some("/tmp")).unwrap();

    assert_eq!(store.sessions["main"].workspace.as_deref(), Some("/tmp"));

    store.fork("main", "workspace-copy").unwrap();

    assert_eq!(store.sessions["workspace-copy"].workspace.as_deref(), Some("/tmp"));

    store.set_workspace("main", None).unwrap();

    assert!(store.sessions["main"].workspace.is_none());
    assert!(store.set_workspace("main", Some(" ")).is_err());
    assert!(store.set_workspace("missing", None).is_err());
    assert!(store.create("main", "model").is_err());
    assert!(store.push("missing", message(1, "missing")).is_err());
    assert!(store.set_status("missing", "working").is_err());
    assert!(store.fork("missing", "copy").is_err());
    assert!(store.fork("main", "bad_id").is_err());

    store.fork("main", "copy").unwrap();

    assert!(store.fork("main", "copy").is_err());
    assert!(store.cancel("missing").is_err());
    assert!(store.remove("missing").is_err());

    store.remove("copy").unwrap();

    assert!(!store.sessions.contains_key("copy"));

    let blocker = root.join("blocker");

    std::fs::write(&blocker, "file").unwrap();

    let mut failed = Store::load(blocker.join("sessions.json")).unwrap();

    assert!(failed.create("safe", "model").is_err());

    failed.sessions.insert(
        "safe".into(),
        Session {
            kind: super::super::SessionKind::Conversation,
            id: "safe".into(),
            context: None,
            source: None,
            model: "model".into(),
            pinned: true,
            scheduled: false,
            origin: None,
            workspace: None,
            isolated: None,
            directory: None,
            archived: false,
            channel: None,
            chat: None,
            thread: None,
            private: true,
            messages: Vec::new(),
            original: None,
            reference: None,
            commands: Default::default(),
            references: Vec::new(),
            compacted_through: None,
            compacted_context: None,
            context_usage: None,
            queued: Vec::new(),
            queue_roles: BTreeMap::new(),
            inflight: None,
            reservation_until: None,
            reservation_owner: None,
            reservation_active: false,
            starting: None,
            inflight_roles: Vec::new(),
            stream_delivery: None,
            phase: "safe".into(),
            status: "idle".into(),
            created: 0,
            updated: 0,
        },
    );

    assert!(
        failed
            .reply("safe", message(1, "safe"), "delivery", "telegram", "7", None, "hello")
            .is_err()
    );

    assert!(failed.sessions["safe"].messages.is_empty());
    assert!(failed.outbox.is_empty());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn persists_context_usage_and_clears_it_when_model_changes() {
    let root = std::env::temp_dir().join(format!("krabb-context-usage-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);
    let path = root.join("sessions.json");
    let mut store = Store::load(&path).unwrap();

    store.create("main", "codex/model").unwrap();
    store.set_context_usage("main", ContextUsage { used: 12345, limit: 128000 }).unwrap();

    let mut loaded = Store::load(&path).unwrap();

    assert_eq!(
        loaded.sessions["main"].context_usage,
        Some(ContextUsage { used: 12345, limit: 128000 })
    );

    loaded.set_model("main", "other/model").unwrap();

    assert_eq!(loaded.sessions["main"].context_usage, None);

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn validates_worktree_cleanup_inputs() {
    let root = std::env::temp_dir().join(format!("krabb-state-worktree-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);

    assert!(super::super::remove_worktree(&root, "../escape").is_err());
    assert!(super::super::remove_worktree(&root, "safe").is_ok());
}
