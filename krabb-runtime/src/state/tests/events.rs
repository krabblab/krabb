use super::*;

#[test]
fn retains_deferred_events_across_offset_commits() {
    let root = std::env::temp_dir().join(format!("krabb-state-deferred-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);

    let path = root.join("sessions.json");
    let mut store = Store::load(&path).unwrap();
    let event = serde_json::json!({"id": 7, "chat": 11, "text": "keep me"});

    store.defer_event("telegram", event.clone()).unwrap();
    store.commit_retained("telegram", "7", Some(8)).unwrap();

    let mut recovered = Store::load(&path).unwrap();

    assert_eq!(recovered.offset("telegram"), 8);
    assert!(recovered.known("telegram", "7"));
    assert_eq!(recovered.deferred_event("telegram"), Some(event));

    recovered.commit("telegram", "7", Some(8)).unwrap();

    assert_eq!(Store::load(&path).unwrap().deferred_event("telegram"), None);

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn records_deferred_acknowledgements_until_the_event_is_committed() {
    let root =
        std::env::temp_dir().join(format!("krabb-state-deferred-ack-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);

    let path = root.join("sessions.json");
    let mut store = Store::load(&path).unwrap();

    store.defer_event("telegram", serde_json::json!({"id": "7"})).unwrap();
    store.commit_retained("telegram", "7", Some(8)).unwrap();
    store.mark_deferred_acknowledged("telegram", "7").unwrap();

    let mut recovered = Store::load(&path).unwrap();

    assert!(recovered.deferred_acknowledged("telegram", "7"));

    recovered.commit("telegram", "7", Some(8)).unwrap();

    let recovered = Store::load(&path).unwrap();

    assert!(!recovered.deferred_acknowledged("telegram", "7"));
    assert!(recovered.deferred_event("telegram").is_none());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn defers_events_only_when_the_serialized_state_fits_the_byte_limit() {
    let mut store = Store::default();

    let event = serde_json::json!({
        "id": "large",
        "payload": "x".repeat(super::super::BYTE_LIMIT as usize)
    });

    let error = store.defer_event("telegram", event).unwrap_err();

    assert_eq!(error.kind(), std::io::ErrorKind::WouldBlock);
    assert!(store.deferred_event("telegram").is_none());
}

#[test]
fn tracks_offsets_seen_and_dead_deliveries() {
    let root = std::env::temp_dir().join(format!("krabb-state-tracking-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);
    let path = root.join("sessions.json");
    let mut store = Store::load(&path).unwrap();

    store.create("main", "model").unwrap();

    assert_eq!(store.offset("telegram"), 0);

    store.commit("telegram", "first", Some(4)).unwrap();

    assert_eq!(store.offset("telegram"), 4);

    store.commit("telegram", "older", Some(2)).unwrap();

    assert_eq!(store.offset("telegram"), 4);

    store.commit("telegram", "accepted", Some(5)).unwrap();

    assert!(store.known("telegram", "accepted"));
    assert_eq!(store.offset("telegram"), 5);
    assert!(store.known("telegram", "first"));

    store.reply("main", message(1, "main"), "delivery", "telegram", "7", None, "hello").unwrap();

    store.retry("delivery").unwrap();

    assert_eq!(store.attempts("delivery"), Some(1));

    store.dead("delivery").unwrap();

    assert!(store.outbox.is_empty());
    assert_eq!(store.dead.len(), 1);

    store.dead("missing").unwrap();

    for id in 0..LIMIT {
        store
            .reply(
                "main",
                message(id, "main"),
                format!("delivery-{id}"),
                "telegram",
                "7",
                None,
                "hello",
            )
            .unwrap();
    }

    assert!(
        store
            .reply("main", message(999, "main"), "overflow", "telegram", "7", None, "hello")
            .is_err()
    );

    while store.sessions["main"].queued.len() < LIMIT {
        let id = store.sessions["main"].queued.len();

        store.queue("main", message(id, "main")).unwrap();
    }

    assert!(store.queue("main", message(10_001, "main")).is_err());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn keeps_new_seen_keys_when_trimming_by_age() {
    let mut store = Store::default();

    for id in 1..=10_000 {
        store.seen.insert(format!("telegram\0{id:05}"), id as u64);
    }

    store.commit("telegram", "00000", None).unwrap();

    assert!(store.known("telegram", "00000"));
    assert_eq!(store.seen.len(), 10_000);
    assert!(!store.known("telegram", "00001"));
    assert!(store.known("telegram", "09999"));
}

#[test]
fn a_deferred_event_waits_only_while_its_chat_finds_no_room() {
    let mut store = Store::default();

    for (id, chat) in [("new", 8), ("known", 7)] {
        let event = serde_json::json!({"id": id, "chat": chat});

        store.defer_event("telegram", event).unwrap();
    }

    let next = |store: &Store| store.deferred_event("telegram").unwrap()["id"].clone();

    store.ensure_channel("telegram-7", "model").unwrap();

    for index in 2..super::super::LIMIT {
        store.ensure_channel(&format!("telegram-other-{index}"), "model").unwrap();
    }

    assert_eq!(next(&store), "new");

    store.ensure_channel("telegram-last", "model").unwrap();

    assert_eq!(next(&store), "known");

    store.sessions.remove("telegram-last");

    assert_eq!(next(&store), "new");

    // A later message of the same chat may have taken the free place first.
    store.ensure_channel("telegram-8", "model").unwrap();

    assert!(store.full());
    assert_eq!(next(&store), "new");
}
