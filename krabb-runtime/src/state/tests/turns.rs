use super::*;

#[test]
fn a_channel_worker_releases_only_its_own_turns_and_requeues_their_messages() {
    let mut store = Store::default();

    for (id, channel) in [("telegram-7", "telegram"), ("discord-9", "discord")] {
        store.create(id, "model").unwrap();
        store.sessions.get_mut(id).unwrap().channel = Some(channel.into());
        store.begin(id, message(1, id)).unwrap();
    }

    store.queue_with_roles("telegram-7", message(2, "telegram-7"), Vec::new()).unwrap();

    assert_eq!(store.release("telegram").unwrap(), 1);

    let released = &store.sessions["telegram-7"];

    assert_eq!(released.status, "interrupted");
    assert!(released.inflight.is_none());

    assert_eq!(released.queued.iter().map(|item| item.id.as_str()).collect::<Vec<_>>(), ["1", "2"]);

    assert_eq!(store.sessions["discord-9"].status, "working");
    assert_eq!(store.release("telegram").unwrap(), 0);
}

#[test]
fn a_cancel_drops_only_messages_sent_just_before_it() {
    let mut store = Store::default();

    store.create("telegram-7", "model").unwrap();
    store.begin("telegram-7", message(1, "telegram-7")).unwrap();
    store.cancel("telegram-7").unwrap();
    store.sessions.get_mut("telegram-7").unwrap().updated -= super::super::CANCEL_WINDOW;

    // The cancelled reply is still running, however long ago the cancel was.

    assert!(store.cancelling("telegram-7").unwrap());

    store.clear("telegram-7", "cancelled").unwrap();

    assert!(store.cancelling("telegram-7").unwrap());
    assert_eq!(store.sessions["telegram-7"].status, "cancelled");

    store.sessions.get_mut("telegram-7").unwrap().updated -= super::super::CANCEL_WINDOW;

    assert!(!store.cancelling("telegram-7").unwrap());
    assert_eq!(store.sessions["telegram-7"].status, "idle");
    assert!(!store.cancelling("absent").unwrap());
}

#[test]
fn scheduled_results_preserve_session_state_and_delivery_privacy() {
    let root = std::env::temp_dir().join(format!("krabb-schedule-state-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(&root).unwrap();

    let mut store = Store::load(root.join("sessions.json")).unwrap();

    store.create("origin", "model").unwrap();
    store
        .append_notice(
            "origin",
            Message {
                id: "notice".into(),
                session: "origin".into(),
                role: Role::System,
                sender: None,
                content: vec![Content::Text { text: "completed".into() }],
            },
        )
        .unwrap();

    assert_eq!(store.sessions["origin"].status, "idle");
    assert_eq!(store.sessions["origin"].messages.last().unwrap().id, "notice");

    store.queue_delivery("schedule-1", "telegram", "-123", false, None, "completed").unwrap();

    assert!(!store.outbox.last().unwrap().private);

    drop(store);

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn queues_and_takes_messages_with_a_bound() {
    let root = std::env::temp_dir().join(format!("krabb-state-queue-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let path = root.join("sessions.json");
    let mut store = Store::load(&path).unwrap();

    store.create("main", "model").unwrap();
    store.queue("main", message(1, "main")).unwrap();

    assert_eq!(store.sessions["main"].queued.len(), 1);
    assert_eq!(store.take("main").unwrap().unwrap().id, "1");
    assert!(store.take("main").unwrap().is_none());
    assert!(store.queue("missing", message(2, "missing")).is_err());
    assert!(store.take("missing").is_err());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn starting_a_retained_queued_event_clears_it_atomically() {
    let root =
        std::env::temp_dir().join(format!("krabb-state-queued-deferred-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);

    let path = root.join("sessions.json");
    let mut store = Store::load(&path).unwrap();

    store.create("main", "model").unwrap();
    store.set_status("main", "working").unwrap();
    store.queue("main", message(7, "main")).unwrap();
    store
        .defer_event("telegram", serde_json::json!({"id": 7, "chat": 11, "text": "retry"}))
        .unwrap();

    let mut recovered = Store::load(&path).unwrap();

    recovered.begin_queued_with_roles("main", message(7, "main"), Vec::new(), "telegram").unwrap();

    let recovered = Store::load(&path).unwrap();

    assert!(recovered.deferred_event("telegram", &Default::default()).is_none());
    assert_eq!(recovered.sessions["main"].queued[0].id, "7");

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn queued_events_do_not_take_over_a_live_tui_reservation() {
    let root =
        std::env::temp_dir().join(format!("krabb-state-queued-reservation-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);

    let path = root.join("sessions.json");
    let mut store = Store::load(&path).unwrap();

    store.create("main", "model").unwrap();
    store.reserve("main", "tui-owner".into()).unwrap();
    store.queue("main", message(7, "main")).unwrap();

    let error = store
        .begin_queued_with_roles("main", message(7, "main"), Vec::new(), "telegram")
        .unwrap_err();

    assert_eq!(error.kind(), std::io::ErrorKind::WouldBlock);
    assert!(store.sessions["main"].has_live_tui_reservation());
    assert_eq!(store.sessions["main"].reservation_owner.as_deref(), Some("tui-owner"));
    assert_eq!(store.sessions["main"].queued[0].id, "7");

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn recovers_inflight_work_and_rejects_active_deletion() {
    let root = std::env::temp_dir().join(format!("krabb-state-inflight-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);
    let path = root.join("sessions.json");
    let mut store = Store::load(&path).unwrap();

    store.create("main", "model").unwrap();
    store.begin_with_roles("main", message(1, "main"), vec!["moderator".into()]).unwrap();

    assert_eq!(store.sessions["main"].messages[0].id, "1");
    assert!(store.remove("main").is_err());

    let recovered = Store::load(path).unwrap();

    assert_eq!(recovered.sessions["main"].status, "interrupted");
    assert_eq!(recovered.sessions["main"].queued[0].id, "1");
    assert_eq!(recovered.sessions["main"].queue_roles["1"], vec!["moderator"]);
    assert!(recovered.sessions["main"].inflight.is_none());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn preserves_tui_reservations_during_store_load() {
    let root = std::env::temp_dir().join(format!("krabb-state-reservation-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);
    let path = root.join("sessions.json");
    let mut store = Store::load(&path).unwrap();

    store.create("main", "model").unwrap();
    store.reserve("main", "owner-token".into()).unwrap();

    let mut recovered = Store::load(path).unwrap();

    assert_eq!(recovered.sessions["main"].status, "working");
    assert_eq!(recovered.sessions["main"].reservation_owner.as_deref(), Some("owner-token"));

    recovered.append_reserved("main", "owner-token", message(2, "main")).unwrap();

    assert_eq!(recovered.sessions["main"].messages[0].id, "2");

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn marks_mutating_tui_turns_unsafe_under_the_reservation_lease() {
    let mut store = Store::default();

    store.create("main", "model").unwrap();
    store.reserve("main", "owner-token".into()).unwrap();

    store.phase("main", "unsafe").unwrap();

    assert_eq!(store.sessions["main"].phase, "unsafe");
    assert!(store.sessions["main"].has_live_tui_reservation());
}

#[test]
fn does_not_replay_unsafe_inflight_work() {
    let root = std::env::temp_dir().join(format!("krabb-state-unsafe-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);
    let path = root.join("sessions.json");
    let mut store = Store::load(&path).unwrap();

    store.create("main", "model").unwrap();
    store.begin("main", message(1, "main")).unwrap();
    store.phase("main", "unsafe").unwrap();

    let recovered = Store::load(path).unwrap();
    let session = &recovered.sessions["main"];

    assert!(session.queued.is_empty());
    assert!(session.inflight.is_none());
    assert_eq!(session.status, "interrupted");

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn treats_legacy_leases_as_unsafe() {
    let root = std::env::temp_dir().join(format!("krabb-state-legacy-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);
    let path = root.join("sessions.json");
    let mut store = Store::load(&path).unwrap();

    store.create("main", "model").unwrap();
    store.begin("main", message(1, "main")).unwrap();

    let mut value = serde_json::to_value(&store).unwrap();

    value["sessions"]["main"].as_object_mut().unwrap().remove("phase");
    std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();

    let recovered = Store::load(path).unwrap();

    assert!(recovered.sessions["main"].queued.is_empty());
    assert!(recovered.sessions["main"].inflight.is_none());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn preserves_full_queue_during_safe_recovery() {
    let root = std::env::temp_dir().join(format!("krabb-state-recovery-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);
    let path = root.join("sessions.json");
    let mut store = Store::load(&path).unwrap();

    store.create("main", "model").unwrap();

    for id in 0..LIMIT {
        store.queue("main", message(id, "main")).unwrap();
    }

    {
        let session = store.sessions.get_mut("main").unwrap();
        session.inflight = Some(message(999, "main"));
        session.phase = "safe".into();
        session.status = "working".into();
    }

    store.save().unwrap();

    let recovered = Store::load(path).unwrap();
    let session = &recovered.sessions["main"];

    assert_eq!(session.queued.len(), LIMIT + 1);
    assert_eq!(session.queued.first().unwrap().id, "999");
    assert_eq!(session.queued.last().unwrap().id, "99");

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn cancels_without_retrying_inflight_work() {
    let root = std::env::temp_dir().join(format!("krabb-state-cancel-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);
    let path = root.join("sessions.json");
    let mut store = Store::load(&path).unwrap();

    assert!(store.begin("missing", message(1, "missing")).is_err());

    store.create("main", "model").unwrap();
    store.begin("main", message(1, "main")).unwrap();

    assert!(store.begin("main", message(2, "main")).is_err());

    store.queue_with_roles("main", message(2, "main"), vec!["moderator".into()]).unwrap();

    assert_eq!(store.sessions["main"].queue_roles["2"], vec!["moderator"]);

    store.cancel("main").unwrap();

    assert!(store.sessions["main"].inflight.is_some());
    assert!(store.sessions["main"].queued.is_empty());
    assert!(store.sessions["main"].queue_roles.is_empty());

    store.set_status("main", "working").unwrap();

    assert_eq!(store.sessions["main"].status, "cancelled");
    assert!(store.phase("main", "invalid").is_err());

    store.clear("main", "cancelled").unwrap();

    assert!(store.sessions["main"].queued.is_empty());
    assert!(store.sessions["main"].inflight.is_none());
    assert_eq!(store.sessions["main"].status, "cancelled");

    store.begin("main", message(2, "main")).unwrap();
    store.reply("main", message(3, "main"), "delivery", "telegram", "7", None, "done").unwrap();

    assert!(store.sessions["main"].inflight.is_none());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn does_not_restore_a_canceled_lease() {
    let root =
        std::env::temp_dir().join(format!("krabb-state-canceled-recovery-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);
    let path = root.join("sessions.json");
    let mut store = Store::load(&path).unwrap();

    store.create("main", "model").unwrap();
    store.begin("main", message(1, "main")).unwrap();
    store.cancel("main").unwrap();

    let recovered = Store::load(path).unwrap();
    let session = &recovered.sessions["main"];

    assert_eq!(session.status, "interrupted");
    assert!(session.inflight.is_none());
    assert!(session.queued.is_empty());

    let _ = std::fs::remove_dir_all(root);
}
