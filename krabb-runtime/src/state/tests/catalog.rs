use super::*;

#[test]
fn catalog_publishes_reply_and_delivery_as_one_snapshot() {
    for committed in [false, true] {
        let root = std::env::temp_dir()
            .join(format!("krabb-snapshot-{}-{committed}", std::process::id(),));

        let _ = std::fs::remove_dir_all(&root);
        let path = root.join("data/sessions/index.json");
        let mut store = Store::load(&path).unwrap();

        store.create("main", "model").unwrap();
        store.begin("main", message(1, "main")).unwrap();
        store.path = None;
        store.reply("main", message(2, "main"), "reply", "telegram", "7", None, "answer").unwrap();

        let staged = super::super::stage_catalog(&path, &store).unwrap();

        if committed {
            super::super::save_json(&path, &staged).unwrap();
        }

        let recovered = Store::load(&path).unwrap();
        let session = &recovered.sessions["main"];

        assert!(session.inflight.is_none());
        assert_eq!(recovered.outbox.len(), usize::from(committed));
        assert_eq!(session.queued.len(), usize::from(!committed));

        assert_eq!(
            session.messages.iter().filter(|message| message.id == "2").count(),
            usize::from(committed)
        );

        let _ = std::fs::remove_dir_all(root);
    }
}

#[test]
fn a_failed_save_restores_retired_task_receipts() {
    let root = std::env::temp_dir().join(format!("krabb-retired-rollback-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);
    let path = root.join("data/sessions/index.json");
    let mut store = Store::load(&path).unwrap();

    store.create("main", "model").unwrap();

    let directory = root.join("data/sessions");
    let backup = root.join("data/backup");

    std::fs::rename(&directory, &backup).unwrap();
    std::fs::write(&directory, "not a directory").unwrap();

    let result = store.change(|store| {
        store.retired.push(super::super::tasks::retired::Retired {
            session: "main".into(),
            source: crate::sharing::Principal::Client("tui".into()),
            request: "request".into(),
            task: "task".into(),
            state: super::super::TaskStatus::Completed,
        });
    });

    assert!(result.is_err());
    assert!(store.retired.is_empty());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn catalog_reads_legacy_indexes_and_ignores_them_after_snapshot_commit() {
    let root = std::env::temp_dir().join(format!("krabb-index-upgrade-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);
    let path = root.join("data/sessions/index.json");
    let mut store = Store::load(&path).unwrap();

    store.create("main", "model").unwrap();
    store.commit("telegram", "event", Some(9)).unwrap();
    store.reply("main", message(2, "main"), "reply", "telegram", "7", None, "answer").unwrap();

    let mut index = super::super::stage_catalog(&path, &store).unwrap();
    let state = path.parent().unwrap().join("state");

    super::super::save_json(&state.join("clients/runtime.json"), &index.clients.take().unwrap())
        .unwrap();
    super::super::save_json(
        &state.join("deliveries/index.json"),
        &index.deliveries.take().unwrap(),
    )
    .unwrap();

    index.version = 1;
    super::super::save_json(&path, &index).unwrap();

    let mut loaded = Store::load(&path).unwrap();

    assert_eq!(loaded.outbox.len(), 1);
    assert_eq!(loaded.offset("telegram"), 9);

    loaded.outbox.clear();
    loaded.save().unwrap();
    std::fs::write(state.join("clients/runtime.json"), b"invalid legacy file").unwrap();

    let upgraded = Store::load(&path).unwrap();

    assert!(upgraded.outbox.is_empty());
    assert_eq!(upgraded.offset("telegram"), 9);

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn catalog_recovers_safe_turns_without_replaying_mutations() {
    let root = std::env::temp_dir().join(format!("krabb-catalog-restart-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);
    let path = root.join("data/sessions/index.json");
    let mut store = Store::load(&path).unwrap();

    for id in ["safe", "unsafe", "cancelled"] {
        store.create(id, "model").unwrap();
        store.begin(id, message(1, id)).unwrap();
    }

    store.phase("unsafe", "unsafe").unwrap();
    store.sessions.get_mut("cancelled").unwrap().status = "cancelled".into();
    store.save().unwrap();

    let recovered = Store::load(&path).unwrap();

    assert_eq!(recovered.sessions["safe"].queued.len(), 1);

    for id in ["safe", "unsafe", "cancelled"] {
        assert!(recovered.sessions[id].inflight.is_none());
        assert_eq!(recovered.sessions[id].status, "interrupted");
    }

    assert!(recovered.sessions["unsafe"].queued.is_empty());
    assert!(recovered.sessions["cancelled"].queued.is_empty());
    assert_eq!(Store::load(&path).unwrap().sessions["safe"].queued.len(), 1);

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn legacy_schedule_sessions_are_migrated_when_loaded() {
    let root =
        std::env::temp_dir().join(format!("krabb-state-legacy-schedule-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);

    let flat_path = root.join("sessions.json");
    let mut flat = Store::load(&flat_path).unwrap();

    flat.ensure_schedule("schedule-42", "local").unwrap();
    flat.save().unwrap();

    let mut flat_document: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&flat_path).unwrap()).unwrap();

    let legacy = flat_document["sessions"]["schedule-42"].as_object_mut().unwrap();

    legacy.remove("kind");

    assert!(legacy.get("scheduled").is_none());

    save_file(&flat_path, serde_json::to_vec(&flat_document).unwrap()).unwrap();

    let mut loaded_flat = Store::load(&flat_path).unwrap();

    assert_eq!(loaded_flat.sessions["schedule-42"].kind, super::super::SessionKind::Schedule);
    assert!(loaded_flat.ensure_schedule("schedule-42", "local").is_ok());

    let catalog_path = root.join("data/sessions/index.json");
    let mut catalog = Store::load(&catalog_path).unwrap();

    catalog.ensure_schedule("schedule-43", "local").unwrap();
    catalog.save().unwrap();

    let mut index: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&catalog_path).unwrap()).unwrap();

    let key = index["sessions"]["schedule-43"].as_str().unwrap().to_owned();

    let record_path = catalog_path.parent().unwrap().join("records").join(format!("{key}.json"));

    let mut record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&record_path).unwrap()).unwrap();

    record.as_object_mut().unwrap().remove("kind");

    let record = serde_json::to_vec(&record).unwrap();
    let migrated_key = super::super::session_record_key(&record);

    save_file(
        catalog_path.parent().unwrap().join("records").join(format!("{migrated_key}.json")),
        &record,
    )
    .unwrap();

    index["sessions"]["schedule-43"] = migrated_key.into();
    save_file(&catalog_path, serde_json::to_vec(&index).unwrap()).unwrap();

    let mut loaded_catalog = Store::load(&catalog_path).unwrap();

    assert_eq!(loaded_catalog.sessions["schedule-43"].kind, super::super::SessionKind::Schedule);
    assert!(loaded_catalog.ensure_schedule("schedule-43", "local").is_ok());

    loaded_catalog.create("user-session", "local").unwrap();

    let mut conversation = loaded_catalog.sessions.remove("user-session").unwrap();

    conversation.id = "schedule-44".into();
    loaded_catalog.sessions.insert(conversation.id.clone(), conversation);
    loaded_catalog.save().unwrap();

    assert_eq!(
        Store::load(&catalog_path).unwrap().sessions["schedule-44"].kind,
        super::super::SessionKind::Conversation
    );

    let _ = std::fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn state_files_are_private() {
    use std::os::unix::fs::PermissionsExt;

    let path = std::env::temp_dir().join(format!("krabb-state-mode-{}.json", std::process::id()));

    let _ = std::fs::remove_file(&path);
    let mut store = Store::load(&path).unwrap();

    store.create("main", "model").unwrap();

    assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);

    let _ = std::fs::remove_file(path);
}

#[test]
fn migrates_legacy_delivery_routes_from_sessions() {
    let root =
        std::env::temp_dir().join(format!("krabb-state-legacy-delivery-{}", std::process::id()));

    let path = root.join("sessions.json");

    let document = serde_json::json!({
        "sessions": {
            "signal-group": {
                "id": "signal-group",
                "model": "model",
                "channel": "signal",
                "chat": "group-id",
                "private": false,
                "messages": [],
                "status": "idle",
                "created": 0,
                "updated": 0
            }
        },

        "outbox": [{
            "id": "signal-event",
            "channel": "signal",
            "chat": "group-id",
            "text": "hello",
            "attempts": 0,
            "created": 0
        }]
    });

    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(&path, serde_json::to_vec(&document).unwrap()).unwrap();

    let store = Store::load(&path).unwrap();

    assert!(!store.outbox[0].private);

    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();

    assert_eq!(saved["outbox"][0]["private"], false);

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn quarantines_unresolved_legacy_delivery_routes() {
    let root = std::env::temp_dir()
        .join(format!("krabb-state-unresolved-delivery-{}", std::process::id()));

    let path = root.join("sessions.json");

    let session = serde_json::json!({
        "id": "signal-group",
        "model": "model",
        "channel": "signal",
        "chat": "group-id",
        "private": false,
        "messages": [],
        "status": "idle",
        "created": 0,
        "updated": 0
    });

    let delivery = serde_json::json!({
        "id": "signal-event",
        "channel": "signal",
        "chat": "group-id",
        "text": "hello",
        "attempts": 0,
        "created": 0
    });

    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(&root).unwrap();

    std::fs::write(
        &path,
        serde_json::to_vec(&serde_json::json!({
            "sessions": {},
            "outbox": [delivery.clone()]
        }))
        .unwrap(),
    )
    .unwrap();

    let store = Store::load(&path).unwrap();

    assert_eq!(store.outbox[0].status, DeliveryStatus::Uncertain);
    assert!(store.outbox[0].last_error.is_some());

    std::fs::write(
        &path,
        serde_json::to_vec(&serde_json::json!({
            "sessions": {
                "signal-group": session,
                "signal-copy": {
                    "id": "signal-copy",
                    "model": "model",
                    "channel": "signal",
                    "chat": "group-id",
                    "private": false,
                    "messages": [],
                    "status": "idle",
                    "created": 0,
                    "updated": 0
                }
            },

            "outbox": [delivery]
        }))
        .unwrap(),
    )
    .unwrap();

    let store = Store::load(&path).unwrap();

    assert_eq!(store.outbox[0].status, DeliveryStatus::Uncertain);
    assert!(store.outbox[0].last_error.is_some());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn stores_sessions_in_opaque_records_and_round_trips_catalog_state() {
    let root = std::env::temp_dir().join(format!("krabb-catalog-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let path = root.join("data/sessions/index.json");
    let mut store = Store::load(&path).unwrap();

    store.create("private-session-name", "model").unwrap();
    store.append("private-session-name", message(1, "private-session-name")).unwrap();
    store.commit("telegram", "event", Some(9)).unwrap();
    store
        .reply(
            "private-session-name",
            message(2, "private-session-name"),
            "telegram-event",
            "telegram",
            "chat",
            None,
            "reply",
        )
        .unwrap();

    let index = std::fs::read_to_string(&path).unwrap();
    let catalog: serde_json::Value = serde_json::from_str(&index).unwrap();
    let digest = catalog["sessions"]["private-session-name"].as_str().unwrap();

    assert_eq!(digest.len(), 64);
    assert!(root.join(format!("data/sessions/records/{digest}.json")).is_file());

    let loaded = Store::load(&path).unwrap();

    assert_eq!(loaded.sessions["private-session-name"].messages.len(), 2);
    assert_eq!(loaded.offset("telegram"), 9);
    assert_eq!(loaded.outbox.len(), 1);
    assert!(root.join("data/sessions/state/deliveries/records").is_dir());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn catalog_rejects_oversized_session_records_without_replacing_saved_catalog() {
    let root = std::env::temp_dir().join(format!("krabb-catalog-size-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);

    let path = root.join("data/sessions/index.json");
    let mut store = Store::load(&path).unwrap();

    store.create("main", "model").unwrap();

    store.sessions.get_mut("main").unwrap().messages.push(Message {
        id: "oversized".into(),
        session: "main".into(),
        role: Role::User,
        sender: None,
        content: vec![Content::Text { text: "x".repeat(super::super::BYTE_LIMIT as usize) }],
    });

    let error = store.save().unwrap_err();

    assert_eq!(error.kind(), std::io::ErrorKind::FileTooLarge);

    let loaded = Store::load(&path).unwrap();

    assert!(loaded.sessions["main"].messages.is_empty());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn catalog_save_succeeds_when_post_commit_record_cleanup_fails() {
    let root = std::env::temp_dir().join(format!("krabb-catalog-cleanup-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);
    let path = root.join("data/sessions/index.json");
    let mut store = Store::load(&path).unwrap();
    let records = path.parent().unwrap().join("records");

    std::fs::create_dir_all(records.parent().unwrap()).unwrap();
    std::fs::write(&records, b"not a directory").unwrap();

    store.commit("telegram", "event", Some(9)).unwrap();

    let index = std::fs::read_to_string(&path).unwrap();
    let catalog: serde_json::Value = serde_json::from_str(&index).unwrap();
    let loaded = Store::load(&path).unwrap();

    assert_eq!(catalog["version"], 16);
    assert_eq!(catalog["sessions"], serde_json::json!({}));
    assert_eq!(store.offset("telegram"), 9);
    assert_eq!(loaded.offset("telegram"), 9);

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn catalog_saves_reclaim_superseded_and_unreferenced_records() {
    let root = std::env::temp_dir().join(format!("krabb-deep-remove-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);
    let path = root.join("data/sessions/index.json");
    let mut store = Store::load(&path).unwrap();

    store.create("regular", "model").unwrap();

    let regular_bytes = serde_json::to_vec(&store.sessions["regular"]).unwrap();
    let regular_key = super::super::session_record_key(&regular_bytes);
    let regular_record = root.join(format!("data/sessions/records/{regular_key}.json"));

    assert!(regular_record.is_file());

    store.append("regular", message(1, "regular")).unwrap();

    assert!(!regular_record.exists());

    let current_bytes = serde_json::to_vec(&store.sessions["regular"]).unwrap();
    let current_key = super::super::session_record_key(&current_bytes);
    let current_record = root.join(format!("data/sessions/records/{current_key}.json"));

    assert!(current_record.is_file());

    store.remove("regular").unwrap();

    assert!(current_record.is_file());

    store.create("deep", "model").unwrap();

    assert!(current_record.is_file());

    let deep_bytes = serde_json::to_vec(&store.sessions["deep"]).unwrap();
    let deep_key = super::super::session_record_key(&deep_bytes);
    let deep_record = root.join(format!("data/sessions/records/{deep_key}.json"));

    store.append("deep", message(2, "deep")).unwrap();

    assert!(!deep_record.exists());

    std::fs::write(&deep_record, deep_bytes).unwrap();

    let current_bytes = serde_json::to_vec(&store.sessions["deep"]).unwrap();
    let current_key = super::super::session_record_key(&current_bytes);
    let current_record = root.join(format!("data/sessions/records/{current_key}.json"));

    assert!(current_record.is_file());

    store.remove_deep("deep").unwrap();

    assert!(!deep_record.exists());
    assert!(!current_record.exists());
    assert!(!store.sessions.contains_key("deep"));

    store.create("delivery", "model").unwrap();
    store
        .reply("delivery", message(3, "delivery"), "delivery", "telegram", "chat", None, "text")
        .unwrap();

    let delivery_bytes = serde_json::to_vec(&store.outbox[0]).unwrap();
    let delivery_key = super::super::session_record_key(&delivery_bytes);

    let delivery_record =
        root.join(format!("data/sessions/state/deliveries/records/{delivery_key}.json"));

    assert!(delivery_record.is_file());

    store.set_status("delivery", "idle").unwrap();

    assert!(delivery_record.is_file());

    store.outbox.clear();
    store.save().unwrap();

    assert!(!delivery_record.exists());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn imports_legacy_and_offline_sessions_once_without_overwriting_collisions() {
    let root = std::env::temp_dir().join(format!("krabb-migrate-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let legacy_path = root.join("sessions.json");
    let mut legacy = Store::load(&legacy_path).unwrap();

    legacy.create("shared", "daemon-model").unwrap();
    legacy.save().unwrap();

    let offline = root.join("data/plugins/tui/sessions.json");

    save_file(
        &offline,
        serde_json::to_vec(&serde_json::json!({
            "sessions": {
                "shared": {
                    "id": "shared", "model": "offline-model", "status": "idle",
                    "messages": [], "created": 1, "updated": 1
                },

                "local-only": {
                    "id": "local-only", "model": "offline-model", "status": "idle",
                    "messages": [], "created": 1, "updated": 1
                }
            }
        }))
        .unwrap(),
    )
    .unwrap();

    let catalog = root.join("data/sessions/index.json");
    let imported = Store::load(&catalog).unwrap();

    assert_eq!(imported.sessions["shared"].model, "daemon-model");
    assert_eq!(imported.sessions["tui-shared"].model, "offline-model");
    assert_eq!(imported.sessions["tui-local-only"].model, "offline-model");
    assert!(legacy_path.is_file());
    assert!(offline.is_file());

    let _ = std::fs::remove_dir_all(root);
}
