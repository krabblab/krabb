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
