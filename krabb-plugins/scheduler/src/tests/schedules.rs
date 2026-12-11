use super::*;

#[tokio::test]
async fn task_clones_share_large_immutable_fields() {
    let tasks = tasks();
    let context = json!({"value": "x".repeat(crate::CONTEXT_LIMIT - 20)});
    let context_for_request = context.clone();

    call(
        &tasks,
        Request::call(
            1,
            "add",
            json!({"id": 1, "text": "x".repeat(crate::TEXT_LIMIT), "context": context_for_request}),
        ),
    )
    .await
    .unwrap();

    let tasks = tasks.lock().unwrap();
    let task = tasks.get(&1).unwrap();
    let map_snapshot = tasks.clone();
    let clone = Task::clone(task.as_ref());

    assert!(Arc::ptr_eq(task, map_snapshot.get(&1).unwrap()));
    assert!(Arc::ptr_eq(&task.text, &clone.text));
    assert!(Arc::ptr_eq(&task.context, &clone.context));
    assert_eq!(serde_json::to_value(task).unwrap()["text"], "x".repeat(crate::TEXT_LIMIT));
    assert_eq!(serde_json::to_value(task).unwrap()["context"], context);
}

#[tokio::test]
async fn task_snapshots_copy_on_write_only_changed_tasks() {
    let tasks = tasks();

    for id in 1..=2 {
        call(
            &tasks,
            Request::call(10 + id, "add", json!({"id": id, "text": "task", "activate": true})),
        )
        .await
        .unwrap();
    }

    let snapshot = tasks.lock().unwrap().clone();

    {
        let mut live = tasks.lock().unwrap();
        Arc::make_mut(live.get_mut(&1).unwrap()).status = "paused".into();
    }

    let live = tasks.lock().unwrap();

    assert_eq!(snapshot[&1].status, "active");
    assert_eq!(live[&1].status, "paused");
    assert!(!Arc::ptr_eq(&snapshot[&1], &live[&1]));
    assert!(Arc::ptr_eq(&snapshot[&2], &live[&2]));
}

#[tokio::test]
async fn schedule_proposals_require_approval_and_execute_once() {
    let tasks = tasks();

    let added =
        call(&tasks, Request::call(1, "add", json!({"id": 4, "text": "check", "delay": 0, "cron": "*/5 * * * *", "zone": "Europe/Rome"})))
            .await
            .unwrap()
            .unwrap();

    assert_eq!(added.result.unwrap()["id"], 4);

    let listed = call(&tasks, Request::call(2, "list", json!({}))).await.unwrap().unwrap();

    let listed = listed.result.unwrap();

    assert_eq!(listed["items"][0]["text"], "check");
    assert_eq!(listed["items"][0]["status"], "pending");

    call(&tasks, Request::call(3, "approve", json!({"id": 4}))).await.unwrap();

    let claimed = call(&tasks, Request::call(4, "claim", json!({"at": u64::MAX})))
        .await
        .unwrap()
        .unwrap()
        .result
        .unwrap();

    assert_eq!(claimed["item"]["text"], "check");
    assert_eq!(claimed["item"]["name"], listed["items"][0]["name"]);

    call(&tasks, Request::call(5, "finish", json!({"id": 4, "success": true, "result": "done"})))
        .await
        .unwrap();

    assert!(tasks.lock().unwrap().contains_key(&4));

    let removed =
        call(&tasks, Request::call(6, "remove", json!({"id": 4}))).await.unwrap().unwrap();

    assert_eq!(removed.result.unwrap()["deleted"], true);
}

#[tokio::test]
async fn repeated_finish_calls_return_the_saved_result_without_reapplying_it() {
    let tasks = tasks();

    call(
        &tasks,
        Request::call(
            1,
            "add",
            json!({"id": 30, "text": "send a report", "delay": 0, "activate": true}),
        ),
    )
    .await
    .unwrap();

    let claim = call(&tasks, Request::call(2, "claim", json!({"at": u64::MAX, "lease": 9001})))
        .await
        .unwrap()
        .unwrap()
        .result
        .unwrap();

    assert_eq!(claim["item"]["run_id"], 9001);
    assert!(claim["item"]["scheduled_for"].as_u64().is_some());
    assert_eq!(claim["item"]["attempt"], 1);

    let release = |id, lease| call(&tasks, Request::call(id, "release", json!({"lease": lease})));

    let other = release(20, 1).await.unwrap().unwrap().result.unwrap();

    assert_eq!(other["released"], false);
    assert_eq!(tasks.lock().unwrap()[&30].status, "running");

    let released = release(21, 9001).await.unwrap().unwrap().result.unwrap();

    assert_eq!(released["released"], true);
    assert_eq!(tasks.lock().unwrap()[&30].status, "active");
    assert_eq!(tasks.lock().unwrap()[&30].attempts, 0);

    let claim = call(&tasks, Request::call(22, "claim", json!({"at": u64::MAX, "lease": 9001})))
        .await
        .unwrap()
        .unwrap()
        .result
        .unwrap();

    assert_eq!(claim["item"]["attempt"], 1);

    let first = call(
        &tasks,
        Request::call(
            3,
            "finish",
            json!({"id": 30, "run_id": 9001, "success": true, "result": "sent"}),
        ),
    )
    .await
    .unwrap()
    .unwrap()
    .result
    .unwrap();

    let duplicate = call(
        &tasks,
        Request::call(
            4,
            "finish",
            json!({"id": 30, "run_id": 9001, "success": false, "result": "uncertain"}),
        ),
    )
    .await
    .unwrap()
    .unwrap()
    .result
    .unwrap();

    assert_eq!(duplicate, first);
    assert_eq!(first["attempt"], 1);
    assert_eq!(first["manual"], false);
    assert!(first["scheduled_for"].as_u64().is_some());
    assert!(first["finished_at"].as_u64().is_some());
    assert_eq!(tasks.lock().unwrap()[&30].last_result.as_deref(), Some("sent"));
    assert_eq!(tasks.lock().unwrap()[&30].status, "completed");

    let reports = call(&tasks, Request::call(5, "reports", json!({})))
        .await
        .unwrap()
        .unwrap()
        .result
        .unwrap();

    assert_eq!(reports["items"][0]["id"], 30);
    assert!(reports["items"][0]["name"].as_str().is_some());
    assert_eq!(reports["items"][0]["run_id"], 9001);

    call(&tasks, Request::call(6, "report", json!({"id": 30, "run_id": 9001}))).await.unwrap();

    let missing_parent = std::env::temp_dir()
        .join(format!("krabb-scheduler-report-{}", std::process::id()))
        .join("missing/state.json");

    let repeated_report = call_at(
        &tasks,
        Request::call(8, "report", json!({"id": 30, "run_id": 9001})),
        Some(&missing_parent),
    )
    .await
    .unwrap()
    .unwrap()
    .result
    .unwrap();

    assert_eq!(repeated_report["reported"], true);

    let reports = call(&tasks, Request::call(7, "reports", json!({})))
        .await
        .unwrap()
        .unwrap()
        .result
        .unwrap();

    assert!(reports["items"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn pending_reports_are_returned_in_bounded_id_pages() {
    let tasks = tasks();

    let mut task = Task {
        name: "check".into(),
        text: "check".into(),
        delay: 0,
        due: 1,
        repeat: 0,
        cron: None,
        zone: "UTC".into(),
        status: "completed".into(),
        context: Arc::new(json!({"value": "x".repeat(crate::CONTEXT_LIMIT - 20)})),
        last_result: Some("done".into()),
        last_outcome: Some("completed".into()),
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
        finished_run_id: Some(1),
        finish_result: Some(json!({"success": true, "result": "done"})),
        report_pending: true,
        imported_timer_id: None,
        claim: None,
    };

    for id in 1..=45 {
        task.finished_run_id = Some(id);
        tasks.lock().unwrap().insert(id, Arc::new(task.clone()));
    }

    let first = call(&tasks, Request::call(1, "reports", json!({})))
        .await
        .unwrap()
        .unwrap()
        .result
        .unwrap();

    let first_items = first["items"].as_array().unwrap();

    assert_eq!(first_items.len(), 20);
    assert_eq!(first_items.first().unwrap()["id"], 1);
    assert_eq!(first_items.last().unwrap()["id"], 20);

    let second = call(&tasks, Request::call(2, "reports", json!({"after": 20})))
        .await
        .unwrap()
        .unwrap()
        .result
        .unwrap();

    let second_items = second["items"].as_array().unwrap();

    assert_eq!(second_items.len(), 20);
    assert_eq!(second_items.first().unwrap()["id"], 21);
    assert_eq!(second_items.last().unwrap()["id"], 40);
    assert!(serde_json::to_vec(&second).unwrap().len() < krabb_core::jsonl::MAX);
}

#[tokio::test]
async fn recurring_task_waits_for_report_acknowledgement_before_next_run() {
    let tasks = tasks();

    call(
        &tasks,
        Request::call(
            1,
            "add",
            json!({"id": 46, "text": "check", "delay": 0, "repeat": 10, "activate": true}),
        ),
    )
    .await
    .unwrap();

    let first = call(&tasks, Request::call(2, "claim", json!({"at": u64::MAX})))
        .await
        .unwrap()
        .unwrap()
        .result
        .unwrap()["item"]
        .clone();

    let run_id = first["run_id"].as_u64().unwrap();

    call(
        &tasks,
        Request::call(
            3,
            "finish",
            json!({"id": 46, "run_id": run_id, "success": true, "result": "done"}),
        ),
    )
    .await
    .unwrap();

    let blocked = call(&tasks, Request::call(4, "claim", json!({"at": u64::MAX})))
        .await
        .unwrap()
        .unwrap()
        .result
        .unwrap();

    assert!(blocked["item"].is_null());

    call(&tasks, Request::call(5, "report", json!({"id": 46, "run_id": run_id}))).await.unwrap();

    let next = call(&tasks, Request::call(6, "claim", json!({"at": u64::MAX})))
        .await
        .unwrap()
        .unwrap()
        .result
        .unwrap();

    assert_eq!(next["item"]["id"], 46);
    assert_ne!(next["item"]["run_id"], run_id);
}

#[tokio::test]
async fn explicit_schedule_creation_activates_the_task_immediately() {
    let tasks = tasks();

    let added = call(
        &tasks,
        Request::call(
            1,
            "add",
            json!({"id": 5, "name": "daily-ping", "text": "notify", "delay": 60, "activate": true}),
        ),
    )
    .await
    .unwrap()
    .unwrap();

    let added = added.result.unwrap();

    assert_eq!(added["status"], "active");
    assert_eq!(added["name"], "daily-ping");

    let claimed =
        call(&tasks, Request::call(2, "claim", json!({"at": u64::MAX}))).await.unwrap().unwrap();

    assert_eq!(claimed.result.unwrap()["item"]["id"], 5);
}

#[tokio::test]
async fn unnamed_schedules_get_a_random_adjective_creature_name() {
    let tasks = tasks();

    let added = call(
        &tasks,
        Request::call(
            1,
            "add",
            json!({"id": 6, "text": "write a backup", "delay": 60, "activate": true}),
        ),
    )
    .await
    .unwrap()
    .unwrap()
    .result
    .unwrap();

    let name = added["name"].as_str().unwrap();

    assert!(name.contains('-'));
    assert!(name.chars().all(|character| character.is_ascii_lowercase() || character == '-'));

    let listed =
        call(&tasks, Request::call(2, "list", json!({}))).await.unwrap().unwrap().result.unwrap();

    assert_eq!(listed["items"][0]["name"], name);
}

#[test]
fn generated_schedule_names_use_the_funny_word_dictionary() {
    let name = crate::schedule_name();

    assert!(name.contains('-'));
    assert!(name.chars().all(|character| character.is_ascii_lowercase() || character == '-'));
    assert!(name.len() <= 32);
}

#[test]
fn schedule_names_are_unique_selectable_and_reject_spaces() {
    assert!(crate::valid_schedule_name("mighty-raccoon"));
    assert!(crate::valid_schedule_name("backup_2.daily"));
    assert!(crate::valid_schedule_name(&"a".repeat(80)));
    assert!(!crate::valid_schedule_name("my backup"));
    assert!(!crate::valid_schedule_name("-backup"));
    assert!(!crate::valid_schedule_name(&"a".repeat(81)));
    assert!(!crate::valid_schedule_name("mïghty-raccoon"));

    let names = BTreeSet::from(["mighty-raccoon".to_owned()]);

    assert_ne!(crate::unique_schedule_name(&names), "mighty-raccoon");
}

#[tokio::test]
async fn listing_is_paginated_bounded_and_rejects_invalid_pages() {
    let tasks = tasks();

    for id in 1..=21 {
        let text = if id == 1 { "x".repeat(5_000) } else { format!("task {id}") };

        call_at(
            &tasks,
            Request::call(
                id,
                "add",
                json!({"id": id, "text": text, "delay": 60, "activate": true}),
            ),
            None,
        )
        .await
        .unwrap();
    }

    let first = call_at(&tasks, Request::call(30, "list", json!({"page": 1})), None)
        .await
        .unwrap()
        .unwrap()
        .result
        .unwrap();

    assert_eq!(first["total"], 21);
    assert_eq!(first["page"], 1);
    assert_eq!(first["pages"], 2);
    assert_eq!(first["from"], 1);
    assert_eq!(first["to"], 20);
    assert_eq!(first["items"][0]["text"].as_str().unwrap().len(), 1_000);

    let second = call_at(&tasks, Request::call(31, "list", json!({"page": 2})), None)
        .await
        .unwrap()
        .unwrap()
        .result
        .unwrap();

    assert_eq!(second["from"], 21);
    assert_eq!(second["to"], 21);
    assert_eq!(second["items"].as_array().unwrap().len(), 1);

    assert!(call_at(&tasks, Request::call(32, "list", json!({"page": 0})), None).await.is_err());

    assert!(call_at(&tasks, Request::call(33, "list", json!({"page": 3})), None).await.is_err());
}

#[tokio::test]
async fn adding_tasks_never_overwrites_or_evicts_existing_schedules() {
    let tasks = tasks();

    for id in 1..=LIMIT as u64 {
        tasks.lock().unwrap().insert(
            id,
            Arc::new(Task {
                name: format!("task {id}"),
                text: format!("task {id}").into(),
                delay: 60,
                due: id,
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
    }

    let error =
        call(&tasks, Request::call(1, "add", json!({"id": LIMIT as u64 + 1, "text": "new task"})))
            .await
            .unwrap_err();

    assert!(error.to_string().contains("so remove one before adding another"));
    assert_eq!(tasks.lock().unwrap().len(), LIMIT);
    assert_eq!(tasks.lock().unwrap()[&1].text.as_ref(), "task 1");

    let error = call(&tasks, Request::call(2, "add", json!({"id": 1, "text": "replace task"})))
        .await
        .unwrap_err();

    assert!(error.to_string().contains("already exists"));
    assert_eq!(tasks.lock().unwrap()[&1].text.as_ref(), "task 1");
}

#[tokio::test]
async fn adding_refuses_conflicting_or_out_of_range_options_without_saving() {
    let tasks = tasks();

    call(&tasks, Request::call(1, "add", json!({"id": 1, "name": "taken", "text": "first"})))
        .await
        .unwrap();

    let destinations =
        json!([{"channel": "telegram", "chat": "1", "private": true, "thread": null}]);

    let cases = [
        (
            json!({"context": {"destinations": destinations, "message_destination": {"chat": "1"}}}),
            "not both",
        ),
        (json!({"name": "has space"}), "Schedule names must start"),
        (json!({"name": "taken"}), "already exists"),
        (json!({"context": {"note": "x".repeat(16 * 1024)}}), "context exceeds 16 KiB"),
        (
            json!({"at": now().saturating_add(600), "cron": "0 9 * * *", "zone": "UTC"}),
            "exact run time or a recurring cron",
        ),
        (json!({"at": now()}), "at least five seconds in the future"),
        (json!({"retries": 6}), "at most five retries"),
        (json!({"missed": "later"}), "skip, coalesce, or replay"),
        (json!({"on_failure": "retry"}), "pause or continue"),
        (json!({"on_failure": "continue"}), "requires a recurring schedule"),
    ];

    for (index, (overrides, expected)) in cases.into_iter().enumerate() {
        let mut params = json!({"id": 2, "text": "second"});

        for (key, value) in overrides.as_object().unwrap() {
            params[key] = value.clone();
        }

        let error = call(&tasks, Request::call(index as u64 + 2, "add", params))
            .await
            .unwrap_err()
            .to_string();

        assert!(error.contains(expected), "{expected}: {error}");
    }

    assert_eq!(tasks.lock().unwrap().keys().copied().collect::<Vec<_>>(), vec![1]);
}
