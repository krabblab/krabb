use super::*;

#[tokio::test]
async fn manual_runs_and_configured_retries_are_durable_and_bounded() {
    let tasks = tasks();

    call_at(
        &tasks,
        Request::call(1, "add", json!({"id": 10, "text": "notify", "delay": 3600, "retries": 1})),
        None,
    )
    .await
    .unwrap();

    call_at(&tasks, Request::call(2, "approve", json!({"id": 10})), None).await.unwrap();
    call_at(&tasks, Request::call(3, "run", json!({"id": 10})), None).await.unwrap();

    let run = call_at(&tasks, Request::call(4, "claim", json!({"at": 1, "since": 1})), None)
        .await
        .unwrap()
        .unwrap()
        .result
        .unwrap()["item"]
        .clone();

    assert_eq!(run["manual"], true);
    assert_eq!(run["attempt"], 1);

    call_at(
        &tasks,
        Request::call(5, "finish", json!({"id": 10, "success": false, "result": "failed"})),
        None,
    )
    .await
    .unwrap();

    call_at(&tasks, Request::call(6, "report", json!({"id": 10, "run_id": run["run_id"]})), None)
        .await
        .unwrap();

    let retry_at = tasks.lock().unwrap()[&10].retry_at.unwrap();

    assert_eq!(tasks.lock().unwrap()[&10].status, "active");

    let listing = call_at(&tasks, Request::call(6, "list", json!({"page": 1})), None)
        .await
        .unwrap()
        .unwrap()
        .result
        .unwrap();

    assert_eq!(listing["items"][0]["last_outcome"], "retrying");
    assert!(listing["items"][0].get("last_result").is_none());

    let not_due = call_at(
        &tasks,
        Request::call(7, "claim", json!({"at": retry_at - 1, "since": retry_at - 1})),
        None,
    )
    .await
    .unwrap()
    .unwrap()
    .result
    .unwrap();

    assert!(not_due["item"].is_null());

    let retry = call_at(
        &tasks,
        Request::call(8, "claim", json!({"at": retry_at, "since": retry_at})),
        None,
    )
    .await
    .unwrap()
    .unwrap()
    .result
    .unwrap()["item"]
        .clone();

    assert_eq!(retry["retry"], true);
    assert_eq!(retry["attempt"], 2);

    call_at(
        &tasks,
        Request::call(8, "finish", json!({"id": 10, "success": false, "result": "failed again"})),
        None,
    )
    .await
    .unwrap();

    assert_eq!(tasks.lock().unwrap()[&10].status, "paused");

    call_at(&tasks, Request::call(9, "report", json!({"id": 10, "run_id": retry["run_id"]})), None)
        .await
        .unwrap();

    call_at(&tasks, Request::call(10, "retry", json!({"id": 10})), None).await.unwrap();

    let manually_retried =
        call_at(&tasks, Request::call(11, "claim", json!({"at": 1, "since": 1})), None)
            .await
            .unwrap()
            .unwrap()
            .result
            .unwrap()["item"]
            .clone();

    assert_eq!(manually_retried["manual"], true);
    assert_eq!(manually_retried["attempt"], 1);
}

#[tokio::test]
async fn uncertain_failures_pause_without_using_configured_retries() {
    let tasks = tasks();

    call_at(
        &tasks,
        Request::call(
            1,
            "add",
            json!({"id": 11, "text": "send a message", "delay": 3600, "retries": 3}),
        ),
        None,
    )
    .await
    .unwrap();

    call_at(&tasks, Request::call(2, "approve", json!({"id": 11})), None).await.unwrap();
    call_at(&tasks, Request::call(3, "run", json!({"id": 11})), None).await.unwrap();
    call_at(&tasks, Request::call(4, "claim", json!({"at": now(), "since": now()})), None)
        .await
        .unwrap();

    let finished = call_at(
        &tasks,
        Request::call(
            5,
            "finish",
            json!({
                "id": 11,
                "success": false,
                "pause": true,
                "result": "The message may already have been sent."
            }),
        ),
        None,
    )
    .await
    .unwrap()
    .unwrap()
    .result
    .unwrap();

    assert_eq!(finished["status"], "paused");
    assert!(finished["retry_at"].is_null());
    assert_eq!(tasks.lock().unwrap()[&11].attempts, 1);
    assert_eq!(tasks.lock().unwrap()[&11].retries, 3);

    let later = now() + 3600;

    let claimed =
        call_at(&tasks, Request::call(6, "claim", json!({"at": later, "since": later})), None)
            .await
            .unwrap()
            .unwrap()
            .result
            .unwrap();

    assert!(claimed["item"].is_null());
    assert_eq!(tasks.lock().unwrap()[&11].attempts, 1);
}

#[tokio::test]
async fn pausing_a_running_schedule_waits_for_the_current_run_to_finish() {
    let tasks = tasks();

    call_at(
        &tasks,
        Request::call(
            1,
            "add",
            json!({"id": 12, "text": "send a message", "repeat": 10, "activate": true}),
        ),
        None,
    )
    .await
    .unwrap();

    let running =
        call_at(&tasks, Request::call(2, "claim", json!({"at": now(), "since": now()})), None)
            .await
            .unwrap()
            .unwrap()
            .result
            .unwrap()["item"]
            .clone();

    let run_id = running["run_id"].as_u64().unwrap();

    let paused = call_at(&tasks, Request::call(3, "pause", json!({"id": 12})), None)
        .await
        .unwrap()
        .unwrap()
        .result
        .unwrap();

    assert_eq!(paused["status"], "running");
    assert_eq!(paused["pause_requested"], true);

    let listed = call_at(&tasks, Request::call(4, "list", json!({})), None)
        .await
        .unwrap()
        .unwrap()
        .result
        .unwrap();

    assert_eq!(listed["items"][0]["pause_requested"], true);

    let finished = call_at(
        &tasks,
        Request::call(
            5,
            "finish",
            json!({"id": 12, "run_id": run_id, "success": true, "result": "sent"}),
        ),
        None,
    )
    .await
    .unwrap()
    .unwrap()
    .result
    .unwrap();

    assert_eq!(finished["status"], "paused");
    assert!(!tasks.lock().unwrap()[&12].pause_requested);

    let due = call_at(&tasks, Request::call(6, "due", json!({"at": u64::MAX})), None)
        .await
        .unwrap()
        .unwrap()
        .result
        .unwrap();

    assert!(due["items"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn configured_continue_skips_a_failed_occurrence_and_keeps_the_next_run() {
    let tasks = tasks();

    call_at(
        &tasks,
        Request::call(
            1,
            "add",
            json!({
                "id": 31,
                "text": "check the backup",
                "delay": 0,
                "repeat": 5,
                "on_failure": "continue",
                "activate": true
            }),
        ),
        None,
    )
    .await
    .unwrap();

    let original_due = tasks.lock().unwrap()[&31].due;

    call_at(&tasks, Request::call(2, "claim", json!({"at": now()})), None).await.unwrap();

    let finished = call_at(
        &tasks,
        Request::call(
            3,
            "finish",
            json!({"id": 31, "success": false, "result": "Provider unavailable."}),
        ),
        None,
    )
    .await
    .unwrap()
    .unwrap()
    .result
    .unwrap();

    assert_eq!(finished["status"], "active");
    assert!(finished["retry_at"].is_null());
    assert!(finished["due"].as_u64().unwrap() > original_due);
    assert_eq!(finished["on_failure"], "continue");
    assert_eq!(tasks.lock().unwrap()[&31].status, "active");
}

#[tokio::test]
async fn removing_a_running_schedule_requests_cancellation_and_stops_future_runs() {
    let tasks = tasks();

    call_at(
        &tasks,
        Request::call(
            1,
            "add",
            json!({"id": 20, "text": "create a backup", "delay": 60, "activate": true}),
        ),
        None,
    )
    .await
    .unwrap();

    call_at(&tasks, Request::call(2, "claim", json!({"at": u64::MAX})), None).await.unwrap();

    let remove = call_at(&tasks, Request::call(3, "remove", json!({"id": 20})), None)
        .await
        .unwrap()
        .unwrap()
        .result
        .unwrap();

    assert_eq!(remove["cancel_requested"], true);
    assert_eq!(tasks.lock().unwrap()[&20].status, "running");
    assert!(tasks.lock().unwrap()[&20].cancel_requested);

    let cancelled = call_at(&tasks, Request::call(4, "cancelled", json!({"id": 20})), None)
        .await
        .unwrap()
        .unwrap()
        .result
        .unwrap();

    assert_eq!(cancelled["cancelled"], true);

    let finish = call_at(
        &tasks,
        Request::call(
            5,
            "finish",
            json!({"id": 20, "success": false, "cancelled": true, "result": "cancelled"}),
        ),
        None,
    )
    .await
    .unwrap()
    .unwrap()
    .result
    .unwrap();

    assert_eq!(finish["status"], "cancelled");
    assert_eq!(tasks.lock().unwrap()[&20].status, "cancelled");
}

#[tokio::test]
async fn recovery_does_not_replay_a_schedule_cancelled_during_interruption() {
    let tasks = tasks();

    call_at(
        &tasks,
        Request::call(
            1,
            "add",
            json!({"id": 21, "text": "create a backup", "delay": 60, "activate": true}),
        ),
        None,
    )
    .await
    .unwrap();

    call_at(&tasks, Request::call(2, "claim", json!({"at": u64::MAX})), None).await.unwrap();
    call_at(&tasks, Request::call(3, "remove", json!({"id": 21})), None).await.unwrap();

    let recovered = call_at(&tasks, Request::call(4, "recover", json!({})), None)
        .await
        .unwrap()
        .unwrap()
        .result
        .unwrap();

    assert_eq!(recovered["recovered"], 1);
    assert_eq!(recovered["cancelled"], 1);
    assert!(!tasks.lock().unwrap().contains_key(&21));
}

#[tokio::test]
async fn recovery_preserves_runs_owned_by_live_daemon_workers() {
    let tasks = tasks();

    call_at(
        &tasks,
        Request::call(
            1,
            "add",
            json!({"id": 22, "text": "create a backup", "delay": 60, "activate": true}),
        ),
        None,
    )
    .await
    .unwrap();

    call_at(&tasks, Request::call(2, "claim", json!({"at": u64::MAX, "lease": 7})), None)
        .await
        .unwrap();

    let recovered = call_at(&tasks, Request::call(3, "recover", json!({"active": [22]})), None)
        .await
        .unwrap()
        .unwrap()
        .result
        .unwrap();

    assert_eq!(recovered["recovered"], 0);
    assert_eq!(tasks.lock().unwrap()[&22].status, "running");

    let finish = call_at(
        &tasks,
        Request::call(4, "finish", json!({"id": 22, "run_id": 7, "success": true})),
        None,
    )
    .await
    .unwrap()
    .unwrap()
    .result
    .unwrap();

    assert_eq!(finish["status"], "completed");
}

#[tokio::test]
async fn recovery_reports_interrupted_run_once() {
    let tasks = tasks();

    call_at(
        &tasks,
        Request::call(
            1,
            "add",
            json!({"id": 23, "text": "create a backup", "delay": 60, "activate": true}),
        ),
        None,
    )
    .await
    .unwrap();

    call_at(&tasks, Request::call(2, "claim", json!({"at": u64::MAX, "lease": 700})), None)
        .await
        .unwrap();

    call_at(&tasks, Request::call(3, "recover", json!({})), None).await.unwrap();

    let reports = call_at(&tasks, Request::call(4, "reports", json!({})), None)
        .await
        .unwrap()
        .unwrap()
        .result
        .unwrap();

    assert_eq!(reports["items"][0]["run_id"], 700);
    assert_eq!(reports["items"][0]["finish"]["status"], "paused");
    assert_eq!(reports["items"][0]["finish"]["success"], false);

    call_at(&tasks, Request::call(5, "report", json!({"id": 23, "run_id": 700})), None)
        .await
        .unwrap();

    let reports = call_at(&tasks, Request::call(6, "reports", json!({})), None)
        .await
        .unwrap()
        .unwrap()
        .result
        .unwrap();

    assert!(reports["items"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn rejects_retry_limits_above_five() {
    let tasks = tasks();

    assert!(
        call(&tasks, Request::call(1, "add", json!({"id": 1, "text": "check", "retries": 6})),)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn running_a_recurring_task_now_keeps_its_regular_due_time() {
    let tasks = tasks();

    call_at(
        &tasks,
        Request::call(1, "add", json!({"id": 12, "text": "check", "delay": 3600, "repeat": 3600})),
        None,
    )
    .await
    .unwrap();

    let original_due = tasks.lock().unwrap()[&12].due;

    call_at(&tasks, Request::call(2, "approve", json!({"id": 12})), None).await.unwrap();
    call_at(&tasks, Request::call(3, "run", json!({"id": 12})), None).await.unwrap();

    let run = call_at(&tasks, Request::call(4, "claim", json!({"at": 1, "since": 1})), None)
        .await
        .unwrap()
        .unwrap()
        .result
        .unwrap()["item"]
        .clone();

    assert_eq!(run["manual"], true);

    call_at(
        &tasks,
        Request::call(
            5,
            "finish",
            json!({"id": 12, "success": true, "manual": true, "result": "done"}),
        ),
        None,
    )
    .await
    .unwrap();

    let scheduled = tasks.lock().unwrap();

    assert_eq!(scheduled[&12].due, original_due);
    assert_eq!(scheduled[&12].status, "active");
}

#[tokio::test]
async fn manually_running_a_due_recurring_task_consumes_that_occurrence() {
    let tasks = tasks();

    call_at(
        &tasks,
        Request::call(
            1,
            "add",
            json!({"id": 14, "text": "check", "delay": 0, "repeat": 60, "activate": true}),
        ),
        None,
    )
    .await
    .unwrap();

    call_at(&tasks, Request::call(2, "run", json!({"id": 14})), None).await.unwrap();

    let first = call_at(&tasks, Request::call(3, "claim", json!({"at": u64::MAX})), None)
        .await
        .unwrap()
        .unwrap()
        .result
        .unwrap()["item"]
        .clone();

    assert_eq!(first["manual"], true);

    call_at(
        &tasks,
        Request::call(
            4,
            "finish",
            json!({"id": 14, "success": true, "manual": true, "result": "done"}),
        ),
        None,
    )
    .await
    .unwrap();

    let scheduled = tasks.lock().unwrap();

    assert!(scheduled[&14].due > now());
    assert_eq!(scheduled[&14].status, "active");
}

#[tokio::test]
async fn running_a_one_time_task_now_retains_its_completion() {
    let tasks = tasks();

    call_at(
        &tasks,
        Request::call(1, "add", json!({"id": 13, "text": "send a message", "delay": 3600})),
        None,
    )
    .await
    .unwrap();

    call_at(&tasks, Request::call(2, "approve", json!({"id": 13})), None).await.unwrap();
    call_at(&tasks, Request::call(3, "run", json!({"id": 13})), None).await.unwrap();
    call_at(&tasks, Request::call(4, "claim", json!({"at": 1, "since": 1})), None).await.unwrap();

    let finished = call_at(
        &tasks,
        Request::call(
            5,
            "finish",
            json!({"id": 13, "success": true, "manual": true, "result": "sent"}),
        ),
        None,
    )
    .await
    .unwrap()
    .unwrap();

    assert_eq!(finished.result.unwrap()["status"], "completed");
    assert_eq!(tasks.lock().unwrap()[&13].status, "completed");
}

#[tokio::test]
async fn missed_one_time_task_is_retained_as_skipped_for_review() {
    let tasks = tasks();

    call_at(
        &tasks,
        Request::call(
            1,
            "add",
            json!({"id": 44, "text": "send the report", "delay": 0, "missed": "skip"}),
        ),
        None,
    )
    .await
    .unwrap();

    call_at(&tasks, Request::call(2, "approve", json!({"id": 44})), None).await.unwrap();
    Arc::make_mut(tasks.lock().unwrap().get_mut(&44).unwrap()).due = 100;

    let skipped =
        call_at(&tasks, Request::call(3, "claim", json!({"at": 200, "since": 150})), None)
            .await
            .unwrap()
            .unwrap()
            .result
            .unwrap();

    assert_eq!(skipped["item"]["skipped"], true);
    assert_eq!(skipped["item"]["skipped_at"], 200);
    assert_eq!(tasks.lock().unwrap()[&44].status, "skipped");

    assert!(
        tasks.lock().unwrap()[&44]
            .last_result
            .as_deref()
            .is_some_and(|result| result.contains("daemon was offline"))
    );
}

#[tokio::test]
async fn completed_and_skipped_one_time_tasks_can_be_run_again() {
    let tasks = tasks();

    call_at(
        &tasks,
        Request::call(
            1,
            "add",
            json!({"id": 60, "text": "create a report", "delay": 0, "activate": true}),
        ),
        None,
    )
    .await
    .unwrap();

    call_at(&tasks, Request::call(2, "claim", json!({"at": u64::MAX})), None).await.unwrap();

    call_at(
        &tasks,
        Request::call(3, "finish", json!({"id": 60, "success": true, "result": "done"})),
        None,
    )
    .await
    .unwrap();

    call_at(&tasks, Request::call(4, "report", json!({"id": 60, "run_id": 2})), None)
        .await
        .unwrap();

    call_at(&tasks, Request::call(4, "run", json!({"id": 60})), None).await.unwrap();

    let completed = call_at(&tasks, Request::call(5, "claim", json!({"at": u64::MAX})), None)
        .await
        .unwrap()
        .unwrap()
        .result
        .unwrap();

    assert_eq!(completed["item"]["manual"], true);
    assert!(completed["item"]["skipped"].is_null());

    call_at(
        &tasks,
        Request::call(
            6,
            "add",
            json!({
                "id": 61,
                "text": "send the report",
                "delay": 0,
                "missed": "skip",
                "activate": true
            }),
        ),
        None,
    )
    .await
    .unwrap();

    Arc::make_mut(tasks.lock().unwrap().get_mut(&61).unwrap()).due = 100;
    call_at(&tasks, Request::call(7, "claim", json!({"at": 200, "since": 150})), None)
        .await
        .unwrap();

    call_at(&tasks, Request::call(8, "report", json!({"id": 61, "run_id": 7})), None)
        .await
        .unwrap();

    call_at(&tasks, Request::call(9, "run", json!({"id": 61})), None).await.unwrap();

    let skipped =
        call_at(&tasks, Request::call(10, "claim", json!({"at": 200, "since": 150})), None)
            .await
            .unwrap()
            .unwrap()
            .result
            .unwrap();

    assert_eq!(skipped["item"]["id"], 61);
    assert_eq!(skipped["item"]["manual"], true);
    assert!(skipped["item"]["skipped"].is_null());
}

#[tokio::test]
async fn skipped_one_time_task_can_be_retried_after_daemon_downtime() {
    let tasks = tasks();

    call_at(
        &tasks,
        Request::call(
            1,
            "add",
            json!({
                "id": 62,
                "text": "send the reminder",
                "delay": 0,
                "missed": "skip",
                "activate": true
            }),
        ),
        None,
    )
    .await
    .unwrap();

    Arc::make_mut(tasks.lock().unwrap().get_mut(&62).unwrap()).due = 100;
    call_at(&tasks, Request::call(2, "claim", json!({"at": 200, "since": 150})), None)
        .await
        .unwrap();

    assert_eq!(tasks.lock().unwrap()[&62].status, "skipped");

    call_at(&tasks, Request::call(3, "report", json!({"id": 62, "run_id": 2})), None)
        .await
        .unwrap();

    call_at(&tasks, Request::call(4, "retry", json!({"id": 62})), None).await.unwrap();

    let claimed =
        call_at(&tasks, Request::call(5, "claim", json!({"at": 200, "since": 150})), None)
            .await
            .unwrap()
            .unwrap()
            .result
            .unwrap();

    assert_eq!(claimed["item"]["id"], 62);
    assert_eq!(claimed["item"]["retry"], true);
    assert_eq!(claimed["item"]["manual"], false);
    assert!(claimed["item"]["skipped"].is_null());

    call_at(
        &tasks,
        Request::call(6, "finish", json!({"id": 62, "success": true, "result": "sent"})),
        None,
    )
    .await
    .unwrap();

    assert_eq!(tasks.lock().unwrap()[&62].status, "completed");
}

#[tokio::test]
async fn a_fresh_process_hands_out_no_run_until_it_has_recovered() {
    let tasks = tasks();
    let recovered = std::sync::atomic::AtomicBool::new(false);

    call_at(&tasks, Request::call(1, "add", json!({"id": 10, "text": "notify", "delay": 1})), None)
        .await
        .unwrap();

    call_at(&tasks, Request::call(2, "approve", json!({"id": 10})), None).await.unwrap();

    let claim = |recovery| {
        Request::call(
            3,
            "claim",
            json!({"at": 4_102_444_800_u64, "since": 1, "recovery": recovery}),
        )
    };

    let early =
        gated(&tasks, &recovered, claim(true), None).await.unwrap().unwrap().result.unwrap();

    assert_eq!(early, json!({"item": null, "recover": true}));
    assert_eq!(tasks.lock().unwrap()[&10].status, "active");

    gated(&tasks, &recovered, Request::call(4, "recover", json!({"active": []})), None)
        .await
        .unwrap();

    let claimed =
        gated(&tasks, &recovered, claim(true), None).await.unwrap().unwrap().result.unwrap();

    assert_eq!(claimed["item"]["id"], 10);
    assert!(claimed.get("recover").is_none());
}

#[tokio::test]
async fn an_older_host_that_never_recovers_on_request_still_gets_its_runs() {
    let tasks = tasks();
    let recovered = std::sync::atomic::AtomicBool::new(false);

    call_at(&tasks, Request::call(1, "add", json!({"id": 10, "text": "notify", "delay": 1})), None)
        .await
        .unwrap();

    call_at(&tasks, Request::call(2, "approve", json!({"id": 10})), None).await.unwrap();

    let claim = Request::call(3, "claim", json!({"at": 4_102_444_800_u64, "since": 1}));
    let claimed = gated(&tasks, &recovered, claim, None).await.unwrap().unwrap().result.unwrap();

    assert_eq!(claimed["item"]["id"], 10);
}
