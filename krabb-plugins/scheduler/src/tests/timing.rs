use super::*;

#[test]
fn schedules_cron_in_named_zone() {
    // 2023-11-14T22:13:20Z, in Unix seconds.
    let after = 1_700_000_000;
    let due = next("*/15 * * * *", "Europe/Rome", after).unwrap();
    let sunday = next("0 9 * * 7", "UTC", after).unwrap();
    let after_spring_transition = 1_678_597_200;
    let after_first_fall_occurrence = 1_699_163_100;
    let spring_due = next("0 2 * * *", "America/New_York", after_spring_transition).unwrap();
    let fall_due = next("30 1 * * *", "America/New_York", after_first_fall_occurrence).unwrap();

    assert_eq!(due, 1_700_000_100);
    assert!(sunday > after);
    assert_eq!(spring_due, 1_678_687_200);
    assert_eq!(fall_due, 1_699_165_800);
}

#[test]
fn cron_search_jumps_between_allowed_minutes() {
    let schedule = crate::CronSchedule::parse("5,20,50 * * * *").unwrap();

    assert_eq!(schedule.minutes_until_next(4), 1);
    assert_eq!(schedule.minutes_until_next(5), 15);
    assert_eq!(schedule.minutes_until_next(50), 15);
}

#[test]
fn validates_cron_fields_and_zones() {
    assert_eq!(parse_field("1,3-5,*/10", 0, 59).unwrap(), vec![0, 1, 3, 4, 5, 10, 20, 30, 40, 50]);

    for value in ["", "0/0", "60", "5-2", "1-99", "nope", "x-1", "1-x"] {
        assert!(parse_field(value, 0, 59).is_err(), "{value} should be rejected");
    }

    assert!(validate_cron("0 12 ? * 1-5").is_ok());
    assert!(crate::CronSchedule::parse("0 9 * * 7").unwrap().matches(&[0, 9, 19, 11, 0]));

    for value in ["* * * *", "* * * * * *", "0 0 0 0 0", "*/0 * * * *"] {
        assert!(validate_cron(value).is_err(), "{value} should be rejected");
    }

    assert!(validate_zone("UTC").is_ok());
    assert!(validate_zone("+05:30").is_ok());
    assert!(validate_zone("-03:00").is_ok());
    assert!(validate_zone("+24:00").is_err());
    assert!(validate_zone("Not/AZone").is_err());
    assert!(timezone("UTC").is_ok());
    assert!(timezone("+-1:30").is_err());

    let weekday_noon = crate::CronSchedule::parse("0 12 * * 1-5").unwrap();

    assert!(weekday_noon.matches(&[0, 12, 1, 1, 1]));
    assert!(!weekday_noon.matches(&[1, 12, 1, 1, 1]));

    let weekday_with_full_day = crate::CronSchedule::parse("0 9 */1 * 1-5").unwrap();
    let full_weekday_with_day_range = crate::CronSchedule::parse("0 9 1-5 * */1").unwrap();

    assert!(weekday_with_full_day.matches(&[0, 9, 1, 1, 1]));
    assert!(!weekday_with_full_day.matches(&[0, 9, 4, 1, 0]));
    assert!(full_weekday_with_day_range.matches(&[0, 9, 4, 1, 1]));
    assert!(!full_weekday_with_day_range.matches(&[0, 9, 7, 1, 0]));
}

#[tokio::test]
async fn repeats_interval_tasks_and_retains_completed_one_shots() {
    let tasks = tasks();

    call(
        &tasks,
        Request::call(1, "add", json!({"id": 1, "text": "repeat", "delay": 0, "repeat": 5})),
    )
    .await
    .unwrap();

    call(&tasks, Request::call(2, "add", json!({"id": 2, "text": "once", "delay": 0})))
        .await
        .unwrap();

    call(&tasks, Request::call(3, "approve", json!({"id": 1}))).await.unwrap();
    call(&tasks, Request::call(4, "approve", json!({"id": 2}))).await.unwrap();

    for task in tasks.lock().unwrap().values_mut() {
        let task = Arc::make_mut(task);

        task.due = 0;
    }

    let claimed = call(&tasks, Request::call(5, "claim", json!({"at": 1}))).await.unwrap().unwrap();

    let claimed_id = claimed.result.unwrap()["item"]["id"].as_u64().unwrap();

    assert_eq!(claimed_id, 1);

    call(
        &tasks,
        Request::call(6, "finish", json!({"id": claimed_id, "success": true, "result": "done"})),
    )
    .await
    .unwrap();

    let claimed = call(&tasks, Request::call(7, "claim", json!({"at": 1}))).await.unwrap().unwrap();

    assert_eq!(claimed.result.unwrap()["item"]["id"], 2);

    call(&tasks, Request::call(8, "finish", json!({"id": 2, "success": true, "result": "done"})))
        .await
        .unwrap();

    assert_eq!(tasks.lock().unwrap()[&2].status, "completed");
    assert_eq!(tasks.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn missed_occurrences_follow_the_configured_policy() {
    let tasks = tasks();

    for (id, missed) in [(1, "skip"), (2, "coalesce"), (3, "replay")] {
        call(
            &tasks,
            Request::call(
                id,
                "add",
                json!({"id": id, "text": "run", "delay": 0, "repeat": 10, "missed": missed}),
            ),
        )
        .await
        .unwrap();

        call(&tasks, Request::call(10 + id, "approve", json!({"id": id}))).await.unwrap();

        let mut tasks = tasks.lock().unwrap();
        let task = tasks.get_mut(&id).unwrap();

        Arc::make_mut(task).due = 100;
    }

    let skipped = call(&tasks, Request::call(20, "claim", json!({"at": 200, "since": 150})))
        .await
        .unwrap()
        .unwrap();

    assert_eq!(skipped.result.unwrap()["item"]["skipped"], true);

    let reports = call(&tasks, Request::call(23, "reports", json!({})))
        .await
        .unwrap()
        .unwrap()
        .result
        .unwrap();

    assert_eq!(reports["items"][0]["id"], 1);
    assert_eq!(reports["items"][0]["run_id"], 20);
    assert_eq!(reports["items"][0]["finish"]["status"], "skipped");
    assert_eq!(tasks.lock().unwrap()[&1].due, 210);

    call(&tasks, Request::call(24, "report", json!({"id": 1, "run_id": 20}))).await.unwrap();

    let reports = call(&tasks, Request::call(25, "reports", json!({})))
        .await
        .unwrap()
        .unwrap()
        .result
        .unwrap();

    assert!(reports["items"].as_array().unwrap().is_empty());

    let coalesced = call(&tasks, Request::call(21, "claim", json!({"at": 200, "since": 150})))
        .await
        .unwrap()
        .unwrap();

    assert_eq!(coalesced.result.unwrap()["item"]["id"], 2);

    let replayed = call(&tasks, Request::call(22, "claim", json!({"at": 200, "since": 150})))
        .await
        .unwrap()
        .unwrap();

    assert_eq!(replayed.result.unwrap()["item"]["id"], 3);
    assert_eq!(tasks.lock().unwrap()[&3].replay_count, 1);
}

#[tokio::test]
async fn replay_limit_counts_occurrences_that_become_overdue_after_startup() {
    let tasks = tasks();

    call(
        &tasks,
        Request::call(
            1,
            "add",
            json!({
                "id": 1,
                "text": "run",
                "repeat": 10,
                "missed": "replay",
                "activate": true
            }),
        ),
    )
    .await
    .unwrap();

    Arc::make_mut(tasks.lock().unwrap().get_mut(&1).unwrap()).due = 160;
    call(&tasks, Request::call(2, "claim", json!({"at": 200, "since": 150}))).await.unwrap();

    assert_eq!(tasks.lock().unwrap()[&1].replay_count, 1);

    call(&tasks, Request::call(4, "finish", json!({"id": 1, "run_id": 2, "success": true})))
        .await
        .unwrap();

    call(&tasks, Request::call(5, "report", json!({"id": 1, "run_id": 2}))).await.unwrap();

    {
        let mut scheduled = tasks.lock().unwrap();
        let task = scheduled.get_mut(&1).unwrap();
        let task = Arc::make_mut(task);
        task.due = 190;
        task.replay_count = 5;
    }

    let exhausted = call(&tasks, Request::call(3, "claim", json!({"at": 200, "since": 150})))
        .await
        .unwrap()
        .unwrap();

    assert_eq!(exhausted.result.unwrap()["item"]["skipped"], true);
    assert_eq!(tasks.lock().unwrap()[&1].due, 210);
    assert_eq!(tasks.lock().unwrap()[&1].replay_count, 0);
}

#[tokio::test]
async fn keeps_tasks_when_due_response_is_too_large() {
    let tasks = tasks();
    let text = "x".repeat(TEXT_LIMIT);

    {
        let mut scheduled = tasks.lock().unwrap();

        for id in 0..33 {
            scheduled.insert(
                id,
                Arc::new(Task {
                    name: "scheduled task".into(),
                    text: text.clone().into(),
                    delay: 0,
                    due: 0,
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
    }

    assert!(call(&tasks, Request::call(1, "due", json!({"at": u64::MAX}))).await.is_err());

    assert_eq!(tasks.lock().unwrap().len(), 33);
}
