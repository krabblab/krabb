use super::record::{Hold, Kind};
use super::*;
use crate::tests::PATIENCE;

fn home(label: &str) -> PathBuf {
    let root = crate::tests::test_root(label);

    std::fs::create_dir_all(&root).unwrap();
    root
}

#[test]
fn a_pin_names_a_release_line() {
    assert!(pinned("0.2.3", "0.2"));
    assert!(pinned("0.2.0-rc.1", "0.2.0"));
    assert!(pinned("0.2", "0.2"));
    assert!(!pinned("0.20.1", "0.2"));
    assert!(!pinned("0.3.0", "0.2"));
}

#[test]
fn failed_checks_back_off_up_to_a_day() {
    assert!((BACKOFF..2 * BACKOFF).contains(&backoff(1)));
    assert!((2 * BACKOFF..3 * BACKOFF).contains(&backoff(2)));
    assert!((BACKOFF_LIMIT..BACKOFF_LIMIT + BACKOFF).contains(&backoff(40)));
}

#[test]
fn a_check_that_cannot_be_saved_still_waits_before_the_next() {
    let root = home("update-unsaved");
    let now = 1_000_000;

    record::change(&root, |record| record.next_check = now - 1).unwrap();

    let record = unsaved(&root, now);

    assert!(record.next_check >= now + BACKOFF);
    assert_eq!(record::load(&root).next_check, now - 1);
}

#[test]
fn an_outcome_is_recorded_once_per_version_and_holds_what_needs_a_person() {
    let root = home("update-outcomes");

    record::report(&root, Kind::Approval, "0.3.0", "Needs approval.").unwrap();
    record::change(&root, |record| record.outcome.as_mut().unwrap().reported = true).unwrap();
    record::report(&root, Kind::Approval, "0.3.0", "Needs approval.").unwrap();

    let held = record::load(&root);

    assert_eq!(held.held, Some(Hold::Approval));
    assert!(held.outcome.as_ref().unwrap().reported, "a repeat is not reported again");
    assert!(held.waiting(0).unwrap().contains("approve"));

    record::report(&root, Kind::Updated, "0.3.0", "Updated.").unwrap();

    let updated = record::load(&root);
    let _ = std::fs::remove_dir_all(&root);

    assert_eq!(updated.held, None);
    assert_eq!(updated.waiting(0), None);
}

#[test]
fn snoozing_and_pausing_hold_scheduled_updates() {
    let paused = Record { paused: true, ..Record::default() };
    let snoozed = Record { snoozed: 100, ..Record::default() };

    assert!(paused.waiting(0).unwrap().contains("--resume"));
    assert!(snoozed.waiting(50).unwrap().contains("snoozed"));
    assert_eq!(snoozed.waiting(100), None);
}

fn scheduled(window: &str) -> Config {
    toml::from_str(&format!(
        "timezone = \"Europe/Rome\"\n[updates]\nkrabb = \"auto\"\nwindow = \"{window}\"\n"
    ))
    .unwrap()
}

fn rome(text: &str) -> u64 {
    let zone = jiff::tz::TimeZone::get("Europe/Rome").unwrap();

    let at = text.parse::<jiff::civil::DateTime>().unwrap().to_zoned_datetime(zone).unwrap();

    u64::try_from(at.timestamp().as_second()).unwrap()
}

#[test]
fn outside_its_window_an_update_waits_for_the_next_one() {
    let root = home("update-outside");
    let record = Record { available: Some("9.0.0".into()), ..Record::default() };

    let wait = start(&root, &scheduled("03:00-05:00"), &record, rome("2026-06-01T12:00"));
    let attempted = record::load(&root).attempted;
    let _ = std::fs::remove_dir_all(&root);

    assert_eq!(wait, 15 * 3_600);
    assert_eq!(attempted, 0);
}

#[test]
fn a_window_tries_once_and_missed_windows_never_replay() {
    let root = home("update-once");
    let config = scheduled("03:00-05:00");
    let opened = rome("2026-06-01T03:00");

    // Already tried in this window: a daemon waking from sleep inside it does not try again.
    let record = Record { available: Some("9.0.0".into()), attempted: opened, ..Record::default() };

    let wait = start(&root, &config, &record, rome("2026-06-01T04:00"));

    assert_eq!(wait, 23 * 3_600);
    assert_eq!(record::load(&root).attempted, 0, "nothing new was recorded");

    // Waking days later, after every window passed, waits for the next one.
    let late = start(&root, &config, &record, rome("2026-06-05T12:00"));
    let _ = std::fs::remove_dir_all(&root);

    assert_eq!(late, 15 * 3_600);
}

#[test]
fn a_held_update_does_not_start_in_its_window() {
    let root = home("update-held");

    let record =
        Record { available: Some("9.0.0".into()), held: Some(Hold::Failed), ..Record::default() };

    start(&root, &scheduled("03:00-05:00"), &record, rome("2026-06-01T03:30"));

    let attempted = record::load(&root).attempted;
    let _ = std::fs::remove_dir_all(&root);

    assert_eq!(attempted, 0);
}

#[test]
fn an_open_window_starts_the_update_once() {
    let root = home("update-open");
    let record = Record { available: Some("9.0.0".into()), ..Record::default() };

    start(&root, &scheduled("03:00-05:00"), &record, rome("2026-06-01T03:30"));

    let attempted = record::load(&root).attempted;
    let _ = std::fs::remove_dir_all(&root);

    assert_eq!(attempted, rome("2026-06-01T03:00"));
}

#[test]
fn update_settings_are_checked() {
    let valid = |text: &str| toml::from_str::<Config>(text).unwrap().validate();

    assert!(valid("[updates]\nkrabb = \"auto\"\npin = \"0.2\"\nnotify = \"tui\"\n").is_ok());
    assert!(valid("[updates]\nkrabb = \"sometimes\"\n").is_err());
    assert!(valid("[updates]\nwindow = \"3am\"\n").is_err());
    assert!(valid("[updates]\nwait = 0\n").is_err());
    assert!(valid("[updates]\npin = \"latest\"\n").is_err());
    assert!(valid("[updates]\nnotify = \"telegram\"\n").is_err());
    assert!(valid("[updates]\ntimezone = \"Mars/Olympus\"\n").is_err());
}

#[test]
fn status_says_what_scheduled_updates_will_do() {
    let mut value =
        serde_json::json!({"mode": "auto", "window": "03:00-05:00", "available": "9.0.0"});

    assert_eq!(command::line(&value).unwrap(), "Updates: Krabb 9.0.0 installs in 03:00-05:00");

    value["waiting"] = "paused until `krabb update --resume`".into();

    assert!(command::line(&value).unwrap().ends_with("paused until `krabb update --resume`"));

    let quiet = serde_json::json!({"mode": "check", "window": "03:00-05:00"});

    assert_eq!(command::line(&quiet), None);
}

#[test]
fn a_notice_goes_to_the_owners_private_chat_in_the_named_channel_only() {
    let root = home("update-notice");
    let mut store = state::Store::load(root.join("data/sessions/index.json")).unwrap();

    for (id, chat, private) in
        [("telegram-7", "7", true), ("telegram-9", "9", true), ("telegram-g", "7", false)]
    {
        store.ensure(id, "model").unwrap();

        let session = store.sessions.get_mut(id).unwrap();

        session.channel = Some("telegram".into());
        session.chat = Some(chat.into());
        session.private = private;
    }

    let config: Config =
        toml::from_str("[channels.telegram]\nowner = \"7\"\n[updates]\nnotify = \"telegram\"\n")
            .unwrap();

    let outcome = record::Outcome {
        kind: Kind::Updated,
        version: "9.0.0".into(),
        text: "Krabb updated itself to 9.0.0 in its window.".into(),
        at: 1,
        reported: false,
    };

    let sessions = Mutex::new(store);

    notice::send(&config, &sessions, "telegram", &outcome);
    notice::send(&config, &sessions, "telegram", &outcome);

    let store = sessions.into_inner().unwrap();
    let _ = std::fs::remove_dir_all(&root);

    assert_eq!(store.outbox.len(), 1, "one message, sent once");

    assert_eq!(
        (store.outbox[0].channel.as_str(), store.outbox[0].chat.as_str()),
        ("telegram", "7")
    );

    assert!(store.outbox[0].private);
}

#[test]
fn an_update_asked_for_in_a_conversation_answers_there_and_never_holds_the_schedule() {
    let root = home("update-answer");
    let mut store = state::Store::load(root.join("data/sessions/index.json")).unwrap();

    for (id, chat) in [("telegram-7", "7"), ("telegram-9", "9")] {
        store.ensure(id, "model").unwrap();

        let session = store.sessions.get_mut(id).unwrap();

        session.channel = Some("telegram".into());
        session.chat = Some(chat.into());
        session.private = true;
    }

    let config: Config =
        toml::from_str("[channels.telegram]\nowner = \"7\"\n[updates]\nnotify = \"telegram\"\n")
            .unwrap();

    let sessions = Mutex::new(store);

    record::answer(&root, "telegram-9", Kind::Failed, "", "Krabb could not update: offline.")
        .unwrap();

    assert_eq!(record::load(&root).held, None, "a person's update never holds the schedule");

    report(&root, &config, &sessions);
    report(&root, &config, &sessions);

    // The same outcome again still reaches the conversation that asked a second time.
    record::answer(&root, "telegram-9", Kind::Failed, "", "Krabb could not update: offline.")
        .unwrap();

    report(&root, &config, &sessions);

    let store = sessions.into_inner().unwrap();
    let _ = std::fs::remove_dir_all(&root);

    assert_eq!(store.outbox.len(), 2, "once per request, never to the notify target");
    assert!(store.outbox.iter().all(|delivery| delivery.chat == "9"));
    assert!(store.outbox[0].text.contains("could not update"));
}

#[test]
fn conversations_and_the_schedule_each_keep_their_own_outcome() {
    let root = home("update-apart");

    record::report(&root, Kind::Failed, "9.0.0", "Failed.").unwrap();
    record::answer(&root, "telegram-7", Kind::Updated, VERSION, "Already up to date.").unwrap();
    record::answer(&root, "telegram-9", Kind::Failed, "", "Busy.").unwrap();

    let saved = record::load(&root);

    assert_eq!(saved.held, Some(Hold::Failed), "finding Krabb current installed nothing");
    assert_eq!(saved.answers.len(), 2);

    record::report(&root, Kind::Approval, "9.1.0", "Waiting for you.").unwrap();
    record::answer(&root, "telegram-7", Kind::Updated, "9.1.0", "Updated.").unwrap();

    let saved = record::load(&root);
    let _ = std::fs::remove_dir_all(&root);

    assert_eq!(saved.outcome.unwrap().text, "Waiting for you.");
    assert_eq!(saved.held, None, "an installed release clears the hold");
    assert_eq!(saved.answers["telegram-7"].text, "Updated.");
    assert_eq!(saved.answers["telegram-9"].text, "Busy.");
}

#[test]
fn a_pass_without_answers_leaves_the_record_alone_and_answers_stay_bounded() {
    let root = home("update-quiet");
    let sessions = Mutex::new(state::Store::load(root.join("data/sessions/index.json")).unwrap());

    report(&root, &Config::default(), &sessions);

    assert!(!root.join("updates/schedule.json").exists(), "nothing to say, nothing written");

    for index in 0..20 {
        record::answer(&root, &format!("telegram-{index}"), Kind::Failed, "", "Busy.").unwrap();
    }

    let answers = record::load(&root).answers;
    let _ = std::fs::remove_dir_all(&root);

    assert_eq!(answers.len(), 16);
    assert!(!answers.contains_key("telegram-0"), "the oldest go first");
    assert!(answers.contains_key("telegram-19"));
}

#[tokio::test(start_paused = true)]
async fn a_conversation_hears_its_own_update_or_that_it_never_reported() {
    let root = home("update-follow");
    let mut store = state::Store::load(root.join("data/sessions/index.json")).unwrap();

    store.ensure("telegram-7", "model").unwrap();

    let session = store.sessions.get_mut("telegram-7").unwrap();

    session.channel = Some("telegram".into());
    session.chat = Some("7".into());

    let sessions = Arc::new(Mutex::new(store));

    let follow =
        |started| follow(root.clone(), Arc::clone(&sessions), "telegram-7".into(), started);

    // Another conversation's outcome is not this one's.
    record::answer(&root, "telegram-9", Kind::Failed, "", "Not yours.").unwrap();

    let silent = tokio::spawn(follow(0));

    tokio::time::sleep(FOLLOW_LIMIT + FOLLOW_EVERY).await;
    silent.await.unwrap();

    record::answer(&root, "telegram-7", Kind::Failed, "", "Krabb could not update: busy.").unwrap();
    follow(0).await;

    let store = sessions.lock().unwrap();
    let texts = store.outbox.iter().map(|delivery| delivery.text.as_str()).collect::<Vec<_>>();
    let answers = record::load(&root).answers;
    let _ = std::fs::remove_dir_all(&root);

    assert!(answers.is_empty(), "sent answers are forgotten: {answers:?}");
    assert_eq!(texts.len(), 2, "{texts:?}");
    assert!(texts[0].starts_with("The update did not report back."), "{texts:?}");
    assert_eq!(texts[1], "Krabb could not update: busy.");
}

#[test]
fn a_repeated_failure_after_resuming_holds_the_schedule_again() {
    let root = home("update-refail");

    record::report(&root, Kind::Failed, "9.0.0", "Failed.").unwrap();
    record::change(&root, |record| record.outcome.as_mut().unwrap().reported = true).unwrap();
    record::change(&root, |record| record.held = None).unwrap();
    record::report(&root, Kind::Failed, "9.0.0", "Failed again.").unwrap();

    let saved = record::load(&root);
    let _ = std::fs::remove_dir_all(&root);
    let outcome = saved.outcome.unwrap();

    assert_eq!(saved.held, Some(Hold::Failed));
    assert_eq!(outcome.text, "Failed again.");
    assert!(outcome.reported, "already sent for this version");
}

#[test]
fn outcomes_never_carry_credentials_from_a_release_address() {
    let root = home("update-redacted");

    let text = "Download failed: https://user:token@example.com/krabb.tar.gz (403) and \
                https://example.com/ok";

    record::report(&root, Kind::Deferred, "", text).unwrap();

    let saved = record::load(&root).outcome.unwrap().text;
    let _ = std::fs::remove_dir_all(&root);

    assert!(!saved.contains("token"), "{saved}");
    assert!(saved.contains("https://example.com/krabb.tar.gz"), "{saved}");
    assert!(saved.contains("https://example.com/ok"), "{saved}");
}

#[test]
fn a_release_rolled_back_from_is_skipped_until_a_newer_one() {
    let skipped = Record {
        available: Some("9.0.0".into()),
        skipped: Some("9.0.0".into()),
        ..Record::default()
    };

    assert!(skipped.waiting(0).unwrap().contains("rolled back"));

    let newer = Record { available: Some("9.0.1".into()), ..skipped };

    assert_eq!(newer.waiting(0), None);
}

#[test]
fn a_version_already_installed_starts_nothing() {
    let root = home("update-installed");
    let record = Record { available: Some(VERSION.into()), ..Record::default() };

    start(&root, &scheduled("03:00-05:00"), &record, rome("2026-06-01T03:30"));

    let attempted = record::load(&root).attempted;
    let _ = std::fs::remove_dir_all(&root);

    assert_eq!(attempted, 0);
}

#[test]
fn a_pinned_home_is_told_the_version_to_install() {
    assert_eq!(super::command("0.2.3", Some("0.2")), "krabb update 0.2.3");
    assert_eq!(super::command("0.3.0", None), "krabb update");
}

#[tokio::test]
async fn a_stop_never_waits_for_a_release_check() {
    let stop = Arc::new(crate::Stop::new());

    let (entered, inside) = tokio::sync::oneshot::channel();
    let entered = Mutex::new(Some(entered));
    let (release, held) = std::sync::mpsc::channel::<()>();
    let held = Mutex::new(held);

    let looping = tokio::spawn(paced(Arc::clone(&stop), move || {
        if let Some(entered) = entered.lock().unwrap().take() {
            let _ = entered.send(());
        }

        let _ = held.lock().unwrap().recv();
        NAP
    }));

    inside.await.unwrap();
    stop.signal();

    let stopped = tokio::time::timeout(PATIENCE, looping).await;

    // The held pass must end before the runtime can shut down.
    drop(release);

    stopped.expect("the loop waited for the check").unwrap();
}

#[tokio::test]
async fn a_stopped_daemon_starts_no_pass() {
    let stop = Arc::new(crate::Stop::new());
    let passes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = Arc::clone(&passes);

    stop.signal();

    paced(stop, move || {
        counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        NAP
    })
    .await;

    assert_eq!(passes.load(std::sync::atomic::Ordering::SeqCst), 0);
}

#[test]
fn an_update_notice_names_the_channels_that_accept_no_messages() {
    let root = home("update-closed");
    let mut store = state::Store::load(root.join("data/sessions/index.json")).unwrap();

    store.ensure("telegram-7", "model").unwrap();

    let session = store.sessions.get_mut("telegram-7").unwrap();

    session.channel = Some("telegram".into());
    session.chat = Some("7".into());
    session.private = true;

    let text = "[channels.telegram]\nowner = \"7\"\n[updates]\nnotify = \"telegram\"\n";
    let config: Config = toml::from_str(text).unwrap();

    let entry: crate::Entry = serde_json::from_value(serde_json::json!({
        "source": "fixture", "revision": "", "hash": "", "version": "0.1.0",
        "protocol": crate::Protocol::CURRENT, "capabilities": ["channel"], "permissions": [],
    }))
    .unwrap();

    let plugins =
        ["discord", "line", "signal", "telegram"].map(|id| (id.to_owned(), entry.clone()));

    let saved = format!("{text}[channels.line]\nallow = [\"C1\"]\n[channels.signal]\nallow = []\n");

    std::fs::write(root.join("config.toml"), saved).unwrap();
    crate::save_lock_at(&root, &crate::Lock { plugins: plugins.into() }).unwrap();

    let sessions = Mutex::new(store);

    // The text is what an update that started from an earlier release saves.
    record::report(&root, Kind::Updated, "9.0.0", "Krabb updated itself.").unwrap();
    record::answer(&root, "telegram-7", Kind::Updated, "9.0.0", "Krabb is updated.").unwrap();
    report(&root, &config, &sessions);

    record::report(&root, Kind::Failed, "9.1.0", "The update failed.").unwrap();
    report(&root, &config, &sessions);

    let store = sessions.into_inner().unwrap();
    let texts = store.outbox.iter().map(|delivery| delivery.text.as_str()).collect::<Vec<_>>();
    let _ = std::fs::remove_dir_all(&root);

    assert_eq!(texts.len(), 3);

    for text in &texts[..2] {
        assert!(text.contains("says who may write: discord."), "{text}");
        assert!(text.contains(&crate::admission::opening("discord")), "{text}");
        assert!(text.contains(&crate::admission::groups_notice("line")), "{text}");
        assert!(text.contains("take direct messages from everybody: signal."), "{text}");
    }

    assert_eq!(texts[2], "The update failed.");
}
