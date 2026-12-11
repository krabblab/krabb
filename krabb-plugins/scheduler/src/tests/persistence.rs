use super::*;

#[tokio::test]
async fn schedule_validates_requests_and_missing_tasks() {
    let tasks = tasks();

    assert!(call(&tasks, Request::call(1, "add", json!({"text": "check"}))).await.is_err());

    assert!(
        call(
            &tasks,
            Request::call(9, "add", json!({"id": 9, "text": "x".repeat(TEXT_LIMIT + 1)})),
        )
        .await
        .is_err()
    );

    assert!(call(&tasks, Request::call(2, "add", json!({"id": 4}))).await.is_err());

    assert!(
        call(&tasks, Request::call(3, "add", json!({"id": 4, "text": "check", "cron": "bad"})))
            .await
            .is_err()
    );

    assert!(
        call(&tasks, Request::call(4, "add", json!({"id": 4, "text": "check", "zone": "local"})))
            .await
            .is_err()
    );

    assert!(
        call(
            &tasks,
            Request::call(10, "add", json!({"id": 10, "text": "check", "repeat": 31_536_001}),),
        )
        .await
        .is_err()
    );

    assert!(
        call(
            &tasks,
            Request::call(
                11,
                "add",
                json!({"id": 11, "text": "check", "repeat": 300, "cron": "0 9 * * *", "zone": "UTC"}),
            ),
        )
        .await
        .is_err()
    );

    let cron = call(
        &tasks,
        Request::call(
            5,
            "add",
            json!({"id": 5, "text": "check", "cron": "* * * * *", "zone": "UTC"}),
        ),
    )
    .await
    .unwrap()
    .unwrap();

    assert_eq!(cron.result.unwrap()["id"], 5);

    let exact_time = now().saturating_add(600);

    let exact = call(
        &tasks,
        Request::call(6, "add", json!({"id": 6, "text": "check", "at": exact_time, "zone": "UTC"})),
    )
    .await
    .unwrap()
    .unwrap();

    assert_eq!(exact.result.unwrap()["id"], 6);
    assert_eq!(tasks.lock().unwrap()[&6].due, exact_time);

    assert!(
        call(&tasks, Request::call(7, "add", json!({"id": 7, "text": "check", "zone": "+24:00"})))
            .await
            .is_err()
    );

    assert!(
        call(
            &tasks,
            Request::call(8, "add", json!({"id": 7, "text": "check", "zone": "Europe/../Rome"}))
        )
        .await
        .is_err()
    );

    assert!(call(&tasks, Request::call(9, "remove", json!({}))).await.is_err());

    let removed =
        call(&tasks, Request::call(10, "remove", json!({"id": 4}))).await.unwrap().unwrap();

    assert_eq!(removed.result.unwrap()["deleted"], false);
    assert!(call(&tasks, Request::call(7, "unknown", json!({}))).await.unwrap().is_none());

    let note = Request::Note { jsonrpc: "2.0".into(), method: "list".into(), params: json!({}) };

    assert!(call(&tasks, note).await.unwrap().is_none());
}

#[tokio::test]
async fn restores_schedule_when_persistence_fails() {
    let root = std::env::temp_dir().join(format!("krabb-scheduler-blocker-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(&root).unwrap();

    let blocker = root.join("blocker");

    std::fs::write(&blocker, "file").unwrap();

    let tasks = tasks();

    assert!(
        call_at(
            &tasks,
            Request::call(1, "add", json!({"id": 1, "text": "later"})),
            Some(&blocker.join("state")),
        )
        .await
        .is_err()
    );

    assert!(tasks.lock().unwrap().is_empty());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn schedule_persists_and_recovers_tasks() {
    let path = std::env::temp_dir().join(format!("krabb-scheduler-{}.json", std::process::id()));

    let _ = std::fs::remove_file(&path);
    let tasks = tasks();

    tasks.lock().unwrap().insert(
        1,
        Arc::new(Task {
            name: "check".into(),
            text: "check".into(),
            delay: 2,
            due: 2,
            repeat: 0,
            cron: None,
            zone: "UTC".into(),
            status: "active".into(),
            context: Arc::new(serde_json::Value::Null),
            last_result: None,
            last_outcome: None,
            missed: "skip".into(),
            on_failure: "pause".into(),
            replay_count: 0,
            retries: 0,
            attempts: 0,
            retry_at: None,
            manual_run: false,
            manual_retry: false,
            manual_origin: false,
            cancel_requested: false,
            pause_requested: false,
            run_id: None,
            finished_run_id: None,
            finish_result: None,
            report_pending: false,
            imported_timer_id: None,
            claim: None,
        }),
    );

    let template = tasks.lock().unwrap()[&1].clone();

    for id in 2..=LIMIT as u64 + 1 {
        let mut task = template.clone();

        Arc::make_mut(&mut task).due = id;
        tasks.lock().unwrap().insert(id, task);
    }

    persist_at(Some(&path), &tasks).unwrap();

    let loaded = load_at(Some(&path)).unwrap();

    assert_eq!(loaded.lock().unwrap()[&1].text.as_ref(), "check");
    assert_eq!(loaded.lock().unwrap().len(), LIMIT + 1);

    std::fs::write(&path, "broken").unwrap();

    assert!(load_at(Some(&path)).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"broken");

    std::fs::File::create(&path).unwrap().set_len(BYTE_LIMIT as u64 + 1).unwrap();

    assert!(load_at(Some(&path)).is_err());
    assert_eq!(std::fs::metadata(&path).unwrap().len(), BYTE_LIMIT as u64 + 1);
    assert!(persist_at(Some(&path.with_file_name("missing-dir/item")), &tasks).is_err());

    let _ = std::fs::remove_file(path);
}

#[test]
fn startup_prepares_private_state_directory() {
    let root = std::env::temp_dir().join(format!("krabb-scheduler-startup-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(&root).unwrap();

    let schedule_path = root.join("data/schedules/schedules.json");

    crate::prepare_state_directory(Some(&schedule_path)).unwrap();

    let data = root.join("data");
    let schedules = data.join("schedules");

    assert!(data.is_dir());
    assert!(schedules.is_dir());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        assert_eq!(std::fs::metadata(data).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(std::fs::metadata(schedules).unwrap().permissions().mode() & 0o777, 0o700);
    }

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn missing_legacy_names_are_generated_uniquely_and_persisted() {
    let root = std::env::temp_dir().join(format!("krabb-scheduler-names-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(&root).unwrap();

    let path = root.join("schedules.json");

    crate::save_file(
        &path,
        br#"{"1":{"text":"first","delay":60},"2":{"text":"second","delay":60}}"#,
    )
    .unwrap();

    let loaded = load_at(Some(&path)).unwrap();

    let names =
        loaded.lock().unwrap().values().map(|task| task.name.clone()).collect::<BTreeSet<_>>();

    assert_eq!(names.len(), 2);
    assert!(names.iter().all(|name| crate::valid_schedule_name(name)));

    let persisted: Tasks = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();

    assert!(persisted.values().all(|task| !task.name.is_empty()));

    let reloaded = load_at(Some(&path)).unwrap();

    let reloaded_names =
        reloaded.lock().unwrap().values().map(|task| task.name.clone()).collect::<BTreeSet<_>>();

    assert_eq!(reloaded_names, names);

    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn imports_legacy_timer_tasks_as_active_scheduler_tasks() {
    let root =
        std::env::temp_dir().join(format!("krabb-scheduler-migration-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(&root).unwrap();

    let scheduler_path = root.join("data/schedules/schedules.json");
    let timer_path = root.join("timer.json");

    std::fs::create_dir_all(scheduler_path.parent().unwrap()).unwrap();

    crate::save_file(
        &scheduler_path,
        br#"{"42":{"text":"existing","delay":0,"due":2000,"repeat":0,"cron":null,"zone":"UTC","status":"pending"}}"#,
    )
    .unwrap();

    crate::save_file(
        &timer_path,
        br#"{"42":{"text":"remind me","delay":60,"due":1234,"repeat":300,"cron":null,"zone":"UTC"}}"#,
    )
    .unwrap();

    let loaded = load_with_legacy_at(Some(&scheduler_path), Some(&timer_path)).unwrap();

    {
        let guard = loaded.lock().unwrap();
        let task = guard.values().find(|task| task.text.as_ref() == "remind me").unwrap();

        assert_eq!(task.text.as_ref(), "remind me");
        assert_eq!(task.delay, 60);
        assert_eq!(task.due, 1234);
        assert_eq!(task.repeat, 300);
        assert_eq!(task.status, "active");
        assert_eq!(task.missed, "coalesce");
        assert_eq!(guard.len(), 2);
        assert_eq!(guard[&42].text.as_ref(), "existing");
    }

    let loaded_again = load_with_legacy_at(Some(&scheduler_path), Some(&timer_path)).unwrap();

    assert_eq!(loaded_again.lock().unwrap().len(), 2);

    assert!(
        loaded_again
            .lock()
            .unwrap()
            .values()
            .any(|task| { task.text.as_ref() == "remind me" && task.status == "active" })
    );

    let imported_id = loaded_again
        .lock()
        .unwrap()
        .iter()
        .find_map(|(id, task)| (task.text.as_ref() == "remind me").then_some(*id))
        .unwrap();

    call_at(
        &loaded_again,
        Request::call(1, "remove", json!({"id": imported_id})),
        Some(&scheduler_path),
    )
    .await
    .unwrap();

    let after_removal = load_with_legacy_at(Some(&scheduler_path), Some(&timer_path)).unwrap();

    assert_eq!(after_removal.lock().unwrap().len(), 1);

    assert!(!after_removal.lock().unwrap().values().any(|task| task.text.as_ref() == "remind me"));

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn handles_disabled_persistence() {
    let _ = path();

    assert!(load_at(None).unwrap().lock().unwrap().is_empty());

    persist_at(None, &tasks()).unwrap();
}

#[cfg(unix)]
#[test]
fn ignores_shared_state_files() {
    use std::os::unix::fs::PermissionsExt;

    let path =
        std::env::temp_dir().join(format!("krabb-scheduler-shared-{}.json", std::process::id()));

    let _ = std::fs::remove_file(&path);

    std::fs::write(&path, "{}").unwrap();

    let mut permissions = std::fs::metadata(&path).unwrap().permissions();

    permissions.set_mode(0o644);
    std::fs::set_permissions(&path, permissions).unwrap();

    assert!(load_at(Some(&path)).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"{}");

    let _ = std::fs::remove_file(path);
}

fn legacy_root(name: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("krabb-scheduler-{name}-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(&root).unwrap();

    root
}

fn denial(result: krabb_core::Result<Arc<Mutex<Tasks>>>) -> String {
    match result {
        Ok(_) => panic!("loading must be refused"),
        Err(error) => error.to_string(),
    }
}

#[test]
fn schedule_file_loads_alone_without_a_distinct_legacy_file() {
    let root = legacy_root("legacy-alone");
    let schedule_path = root.join("schedules.json");

    crate::save_file(&schedule_path, br#"{"3":{"name":"kept","text":"kept","delay":60}}"#).unwrap();

    let disabled = load_with_legacy_at(None, Some(&root.join("timer.json"))).unwrap();

    assert!(disabled.lock().unwrap().is_empty());

    let same = load_with_legacy_at(Some(&schedule_path), Some(&schedule_path)).unwrap();

    assert_eq!(same.lock().unwrap()[&3].text.as_ref(), "kept");

    let missing =
        load_with_legacy_at(Some(&schedule_path), Some(&root.join("timer.json"))).unwrap();

    assert_eq!(missing.lock().unwrap()[&3].name, "kept");
    assert!(!root.join("timer-migration-complete").exists());

    let empty = load_with_legacy_at(Some(&root.join("absent.json")), None).unwrap();

    assert!(empty.lock().unwrap().is_empty());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn completed_timer_migration_is_not_repeated_and_a_corrupt_marker_is_refused() {
    let root = legacy_root("legacy-marker");
    let schedule_path = root.join("schedules.json");
    let timer_path = root.join("timer.json");
    let marker = root.join("timer-migration-complete");

    crate::save_file(&timer_path, br#"{"7":{"text":"old timer","delay":60}}"#).unwrap();
    crate::save_file(&marker, b"1").unwrap();

    let loaded = load_with_legacy_at(Some(&schedule_path), Some(&timer_path)).unwrap();

    assert!(loaded.lock().unwrap().is_empty());
    assert!(!schedule_path.exists());

    crate::save_file(&marker, b"0").unwrap();

    let corrupt = denial(load_with_legacy_at(Some(&schedule_path), Some(&timer_path)));

    assert!(corrupt.contains("migration marker"), "{corrupt}");
    assert!(corrupt.contains("corrupt"), "{corrupt}");

    crate::save_file(&marker, b"11").unwrap();

    let oversized = denial(load_with_legacy_at(Some(&schedule_path), Some(&timer_path)));

    assert!(oversized.contains("Could not load timer migration marker"), "{oversized}");
    assert!(!schedule_path.exists());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn timer_migration_refuses_unreadable_state_without_writing_anything() {
    let root = legacy_root("legacy-corrupt");
    let schedule_path = root.join("schedules.json");
    let timer_path = root.join("timer.json");
    let marker = root.join("timer-migration-complete");

    crate::save_file(&timer_path, br#"{"7":{"text":"old timer","delay":60}}"#).unwrap();
    crate::save_file(&schedule_path, b"broken").unwrap();

    let schedule = denial(load_with_legacy_at(Some(&schedule_path), Some(&timer_path)));

    assert!(schedule.contains("Scheduler state"), "{schedule}");
    assert!(schedule.contains("corrupt"), "{schedule}");
    assert_eq!(std::fs::read(&schedule_path).unwrap(), b"broken");

    std::fs::remove_file(&schedule_path).unwrap();
    crate::save_file(&timer_path, [0xff, 0xfe]).unwrap();

    let encoding = denial(load_with_legacy_at(Some(&schedule_path), Some(&timer_path)));

    assert!(encoding.contains("not valid UTF-8"), "{encoding}");

    crate::save_file(&timer_path, b"[1, 2").unwrap();

    let legacy = denial(load_with_legacy_at(Some(&schedule_path), Some(&timer_path)));

    assert!(legacy.contains("Legacy timer state"), "{legacy}");
    assert!(legacy.contains("corrupt"), "{legacy}");
    assert!(!schedule_path.exists());
    assert!(!marker.exists());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn timer_migration_refuses_more_timers_than_the_scheduler_can_hold() {
    let root = legacy_root("legacy-limit");
    let schedule_path = root.join("schedules.json");
    let timer_path = root.join("timer.json");

    let entries = |start: usize, count: usize| {
        let tasks = (start..start + count)
            .map(|id| {
                (id.to_string(), json!({"name": format!("task-{id}"), "text": "x", "delay": 60}))
            })
            .collect::<serde_json::Map<_, _>>();

        serde_json::to_vec(&tasks).unwrap()
    };

    crate::save_file(&timer_path, entries(1, LIMIT + 1)).unwrap();

    let oversized = denial(load_with_legacy_at(Some(&schedule_path), Some(&timer_path)));

    assert!(oversized.contains("exceeds the scheduler task limit"), "{oversized}");

    crate::save_file(&schedule_path, entries(1, LIMIT)).unwrap();
    crate::save_file(&timer_path, entries(LIMIT + 1, 1)).unwrap();

    let full = denial(load_with_legacy_at(Some(&schedule_path), Some(&timer_path)));

    assert!(full.contains("cannot be fully imported"), "{full}");
    assert!(!root.join("timer-migration-complete").exists());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn timer_migration_skips_imported_timers_and_renumbers_colliding_ids() {
    let root = legacy_root("legacy-collision");
    let schedule_path = root.join("schedules.json");
    let timer_path = root.join("timer.json");

    crate::save_file(
        &schedule_path,
        br#"{"1":{"name":"owned","text":"owned","delay":60},"9":{"name":"earlier","text":"earlier import","delay":60,"imported_timer_id":5}}"#,
    )
    .unwrap();

    crate::save_file(
        &timer_path,
        br#"{"1":{"text":"collides","delay":60},"5":{"text":"already imported","delay":60}}"#,
    )
    .unwrap();

    let loaded = load_with_legacy_at(Some(&schedule_path), Some(&timer_path)).unwrap();

    {
        let guard = loaded.lock().unwrap();

        assert_eq!(guard.len(), 3);
        assert_eq!(guard[&1].text.as_ref(), "owned");
        assert_eq!(guard[&2].text.as_ref(), "collides");
        assert_eq!(guard[&2].imported_timer_id, Some(1));
        assert_eq!(guard[&9].text.as_ref(), "earlier import");
        assert!(!guard.values().any(|task| task.text.as_ref() == "already imported"));
    }

    let persisted = load_at(Some(&schedule_path)).unwrap();

    assert_eq!(persisted.lock().unwrap().len(), 3);
    assert_eq!(std::fs::read(root.join("timer-migration-complete")).unwrap(), b"1");

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn loading_refuses_scheduler_state_that_is_not_utf8() {
    let root = legacy_root("encoding");
    let path = root.join("schedules.json");

    crate::save_file(&path, [0xff, 0xfe]).unwrap();

    let error = denial(load_at(Some(&path)));

    assert!(error.contains("not valid UTF-8"), "{error}");

    let with_legacy = denial(load_with_legacy_at(Some(&path), None));

    assert!(with_legacy.contains("not valid UTF-8"), "{with_legacy}");

    crate::save_file(&path, b"{").unwrap();

    let corrupt = denial(load_with_legacy_at(Some(&path), None));

    assert!(corrupt.contains("corrupt"), "{corrupt}");
    assert_eq!(std::fs::read(&path).unwrap(), b"{");

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn state_directory_preparation_refuses_paths_that_are_not_real_directories() {
    let root = legacy_root("state-directory");

    crate::prepare_state_directory(None).unwrap();

    let invalid = crate::prepare_state_directory(Some(std::path::Path::new("schedules.json")))
        .unwrap_err()
        .to_string();

    assert!(invalid.contains("path is invalid"), "{invalid}");

    std::fs::write(root.join("data"), "file").unwrap();

    let file = crate::prepare_state_directory(Some(&root.join("data/schedules/schedules.json")))
        .unwrap_err()
        .to_string();

    assert!(file.contains("must be a real directory"), "{file}");

    #[cfg(unix)]
    {
        let target = root.join("elsewhere");
        let link = root.join("linked");

        std::fs::create_dir(&target).unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let symlink = crate::prepare_state_directory(Some(&link.join("schedules/schedules.json")))
            .unwrap_err()
            .to_string();

        assert!(symlink.contains("must be a real directory"), "{symlink}");
        assert!(!target.join("schedules").exists());
    }

    let _ = std::fs::remove_dir_all(root);
}
