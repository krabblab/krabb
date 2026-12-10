use super::*;

#[test]
fn a_full_outbox_gives_way_to_its_oldest_uncertain_delivery() {
    let mut store = Store::default();

    for index in 0..LIMIT {
        store.queue_delivery(format!("d-{index}"), "telegram", "7", false, None, "x").unwrap();
    }

    let refused = store.queue_delivery("blocked", "telegram", "7", false, None, "x");

    assert_eq!(refused.unwrap_err().kind(), std::io::ErrorKind::WouldBlock);

    for id in ["d-3", "d-5"] {
        store.uncertain(id, "The channel did not answer.").unwrap();
    }

    store.outbox.iter_mut().find(|delivery| delivery.id == "d-5").unwrap().updated = 1;

    store.queue_delivery("next", "telegram", "7", false, None, "x").unwrap();

    assert_eq!(store.outbox.len(), LIMIT);
    assert!(store.outbox.iter().any(|delivery| delivery.id == "next"));
    assert!(store.outbox.iter().any(|delivery| delivery.id == "d-3"));

    assert_eq!(store.dead.iter().map(|delivery| delivery.id.as_str()).collect::<Vec<_>>(), ["d-5"]);
}

#[test]
fn outbox_persists_retries_and_acknowledgements() {
    let root = std::env::temp_dir().join(format!("krabb-state-outbox-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);
    let path = root.join("sessions.json");
    let mut store = Store::load(&path).unwrap();

    store.create("main", "model").unwrap();
    store.reply("main", message(1, "main"), "delivery", "telegram", "7", None, "hello").unwrap();

    store
        .reply("main", message(2, "main"), "delivery", "telegram", "7", None, "duplicate")
        .unwrap();

    assert_eq!(store.outbox[0].attempts, 0);
    assert_eq!(store.outbox.len(), 1);

    store.retry("delivery").unwrap();

    assert_eq!(store.outbox[0].attempts, 1);

    let loaded = Store::load(&path).unwrap();

    assert_eq!(loaded.outbox[0].text, "hello");

    let mut loaded = loaded;

    loaded.delivered("missing", &serde_json::Value::Null).unwrap();
    loaded.delivered("delivery", &serde_json::Value::Null).unwrap();

    assert!(loaded.outbox.is_empty());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn interrupted_streams_are_uncertain_and_not_replayed() {
    for relative in ["sessions.json", "data/sessions/index.json"] {
        let root = std::env::temp_dir()
            .join(format!("krabb-state-stream-recovery-{}", std::process::id()));

        let path = root.join(relative);
        let mut store = Store::load(&path).unwrap();

        store.create("main", "model").unwrap();
        store.begin("main", message(1, "main")).unwrap();
        store.queue_delivery("discord-1", "discord", "7", true, None, "Working…").unwrap();

        store
            .change(|store| {
                let session = store.sessions.get_mut("main").unwrap();

                session.phase = "unsafe".into();
                session.stream_delivery = Some("discord-1".into());
                store.outbox[0].message_id = Some("9".into());
                store.outbox[0].status = DeliveryStatus::Streaming;
            })
            .unwrap();

        let loaded = Store::load(&path).unwrap();

        assert_eq!(loaded.sessions["main"].status, "interrupted");
        assert!(loaded.sessions["main"].queued.is_empty());
        assert!(loaded.sessions["main"].stream_delivery.is_none());
        assert_eq!(loaded.outbox[0].status, DeliveryStatus::Uncertain);
        assert_eq!(loaded.outbox[0].message_id.as_deref(), Some("9"));

        let _ = std::fs::remove_dir_all(root);
    }
}

#[test]
fn replies_persist_transcript_and_delivery_together() {
    let root = std::env::temp_dir().join(format!("krabb-state-reply-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let path = root.join("sessions.json");
    let mut store = Store::load(&path).unwrap();

    store.create("main", "model").unwrap();
    store.reply("main", message(1, "main"), "delivery", "telegram", "7", None, "hello").unwrap();

    let loaded = Store::load(path).unwrap();

    assert_eq!(loaded.sessions["main"].messages.len(), 1);
    assert_eq!(loaded.outbox[0].text, "hello");

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn retrying_a_missing_delivery_reports_not_found() {
    let mut store = Store::default();
    let error = store.retry_delivery("missing").unwrap_err();

    assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    assert_eq!(error.to_string(), "Delivery was not found.");
}

#[test]
fn restart_drops_unsent_progress_notices_but_keeps_real_deliveries() {
    let root = crate::tests::test_root("progress-notices");
    let path = root.join("data/sessions/index.json");
    let mut store = Store::load(&path).unwrap();

    store.create("main", "model").unwrap();
    store.queue_delivery("event-progress", "telegram", "7", true, None, "Working.").unwrap();
    store.sending("event-progress").unwrap();
    store.queue_delivery("event", "telegram", "7", true, None, "Answer.").unwrap();
    store.forget_delivery("missing").unwrap();

    let recovered = Store::load(&path).unwrap();

    assert_eq!(recovered.outbox.len(), 1);
    assert_eq!(recovered.outbox[0].id, "event");

    store.forget_delivery("event-progress").unwrap();

    assert_eq!(store.outbox.len(), 1);
}

#[test]
fn recovers_sending_deliveries_as_uncertain() {
    for relative in ["sessions.json", "data/sessions/index.json"] {
        let root =
            std::env::temp_dir().join(format!("krabb-state-delivery-{}", std::process::id()));

        let _ = std::fs::remove_dir_all(&root);
        let path = root.join(relative);
        let mut store = Store::load(&path).unwrap();

        store.create("main", "model").unwrap();
        store
            .reply("main", message(1, "main"), "delivery", "telegram", "7", None, "hello")
            .unwrap();

        store.sending("delivery").unwrap();

        let recovered = Store::load(&path).unwrap();

        assert_eq!(recovered.outbox[0].status, DeliveryStatus::Uncertain);
        assert!(recovered.outbox[0].last_error.is_some());

        let _ = std::fs::remove_dir_all(root);
    }
}
