use super::*;

use crate::state::{Task, TaskStatus};

use execution::{retry_schedule_finish, scheduler_call};

/// Hands every scheduled run of SCHEDULER that stopped back to it, and cancels the running
/// ones its schedule cancelled. The scheduler then keeps each report pending until it is
/// delivered, so a restart between the two loses nothing.
pub(crate) async fn sweep(
    plugins: &Plugins,
    sessions: &Arc<Mutex<state::Store>>,
    home_root: &Path,
    scheduler: (&str, &Arc<Live>),
    stop: &Stop,
    call: &mut u64,
) {
    let runs = match sessions.lock() {
        Ok(store) => store
            .tasks
            .values()
            .filter(|task| task.reporting() && owned(task, scheduler.0))
            .cloned()
            .collect::<Vec<_>>(),

        Err(_) => return,
    };

    for task in runs {
        let Some(run) = &task.schedule else { continue };

        let Some(params) = params(&task) else {
            if cancelled(scheduler.1, run.id(), stop, call).await {
                cancel(plugins, sessions, &task.id);
            }

            continue;
        };

        let finished = retry_schedule_finish(plugins, run.id(), params.clone(), stop, call).await;

        let Some((_, response)) = finished else {
            return;
        };

        let mut finish = response.result.unwrap_or_default();

        // The report reads the outcome as well as what the scheduler made of it.
        finish["success"] = params["success"].clone();
        finish["result"] = params["result"].clone();

        if finish["status"].is_null() {
            finish["status"] =
                if params["success"] == true { "completed" } else { "paused" }.into();
        }

        let saved = sessions
            .lock()
            .map_err(|_| std::io::Error::other(state::POISONED))
            .and_then(|mut store| store.finish_schedule_run(&task.id, finish.clone()));

        if let Err(error) = saved {
            warn!(task = %task.id, %error, "A scheduled run's outcome will be handed back again.");
            continue;
        }

        let mut report = run.item.clone();

        report["scheduler"] = scheduler.0.into();
        report["finish"] = finish;

        execution::deliver(plugins, sessions, home_root, &report, stop, call).await;
    }
}

/// The schedule IDs SCHEDULER still has a run in flight for, so its recovery leaves them be.
pub(crate) fn active(sessions: &Arc<Mutex<state::Store>>, scheduler: &str) -> Vec<u64> {
    let Ok(store) = sessions.lock() else { return Vec::new() };

    store
        .tasks
        .values()
        .filter(|task| task.reporting() && owned(task, scheduler))
        .filter_map(|task| task.schedule.as_ref().map(state::ScheduleRun::id))
        .collect()
}

fn owned(task: &Task, scheduler: &str) -> bool {
    task.schedule.as_ref().is_some_and(|run| run.scheduler == scheduler)
}

/// The scheduler's `finish` for a run that stopped, or none while it still runs or waits.
///
/// A blocked run ends its occurrence, since a schedule has nobody to answer it: one that may
/// have changed something pauses the schedule for review, others take the schedule's own
/// retry rules. A run cancelled with `/task cancel` pauses its schedule rather than ending it.
fn params(task: &Task) -> Option<Value> {
    let run = task.schedule.as_ref()?;

    let (success, pause, fallback) = match task.status {
        TaskStatus::Completed => (true, false, "The scheduled task finished."),
        TaskStatus::Cancelled => (false, true, "The run was cancelled, so the schedule paused."),
        TaskStatus::Failed => (false, task.uncertain, "The scheduled task failed."),
        TaskStatus::Blocked => (false, true, "The scheduled task needs review."),
        _ => return None,
    };

    let result = task
        .result
        .clone()
        .filter(|text| !text.trim().is_empty())
        .or_else(|| (!task.last_notice.trim().is_empty()).then(|| task.last_notice.clone()))
        .unwrap_or_else(|| fallback.into());

    let item = &run.item;

    Some(serde_json::json!({
        "id": run.id(),
        "run_id": item["run_id"],
        "success": success,
        "pause": pause,
        "result": result,
        "manual": item["manual"] == true,
        "retry": item["retry"],
        "attempt": item["attempt"],
        "missed": item["missed"],
        "scheduled_for": item["scheduled_for"],
        "cancelled": false
    }))
}

async fn cancelled(scheduler: &Arc<Live>, id: u64, stop: &Stop, call: &mut u64) -> bool {
    let request = *call;

    *call = call.saturating_add(1);

    let response =
        scheduler_call(scheduler, request, "cancelled", serde_json::json!({"id": id}), stop);

    matches!(response.await, Some(Ok(response)) if response.error.is_none()
        && response.result.as_ref().is_some_and(|value| value["cancelled"] == true))
}

fn cancel(plugins: &Plugins, sessions: &Arc<Mutex<state::Store>>, id: &str) {
    let cancelled = sessions
        .lock()
        .map_err(|_| std::io::Error::other(state::POISONED))
        .and_then(|mut store| store.cancel_tasks(id));

    match cancelled {
        Ok(_) => plugins.tasks.cancel(id),
        Err(error) => warn!(task = %id, %error, "A cancelled schedule's run could not be stopped."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(status: TaskStatus) -> Task {
        let item = serde_json::json!({"id":42, "run_id":7, "text":"check the backup",
            "attempt":1, "context":{"origin":{"channel":"cli", "session":"cli-default"}}});

        let workspace = std::env::temp_dir().canonicalize().unwrap();
        let mut task =
            crate::tasks::scheduled("scheduler", item, 9001, workspace, "codex", "test").unwrap();

        task.status = status;
        task
    }

    #[test]
    fn each_stopped_run_hands_the_scheduler_its_outcome() {
        let mut completed = run(TaskStatus::Completed);

        completed.result = Some("Backup verified.".into());

        let finish = params(&completed).unwrap();

        assert_eq!((finish["id"].as_u64(), finish["run_id"].as_u64()), (Some(42), Some(7)));
        assert_eq!((finish["success"] == true, finish["pause"] == true), (true, false));
        assert_eq!(finish["result"], "Backup verified.");

        // A person's cancel pauses the schedule instead of ending every later run.
        let cancelled = params(&run(TaskStatus::Cancelled)).unwrap();

        assert_eq!((cancelled["success"] == true, cancelled["pause"] == true), (false, true));
        assert_eq!(cancelled["cancelled"], false);

        // A failure retries by the schedule's rules unless it may have changed something.
        let mut failed = run(TaskStatus::Failed);

        assert_eq!(params(&failed).unwrap()["pause"], false);

        failed.uncertain = true;

        assert_eq!(params(&failed).unwrap()["pause"], true);

        let mut blocked = run(TaskStatus::Blocked);

        blocked.last_notice = "The provider is detached.".into();

        let review = params(&blocked).unwrap();

        assert_eq!(
            (review["pause"] == true, review["result"].as_str()),
            (true, Some("The provider is detached."))
        );

        for status in [TaskStatus::Queued, TaskStatus::Running, TaskStatus::Paused] {
            assert!(params(&run(status)).is_none(), "{status:?}");
        }
    }

    #[test]
    fn a_run_in_flight_survives_a_restart_and_stays_out_of_recovery() {
        let root = crate::tests::test_root("schedule-run-restart");
        let path = root.join("data/sessions/index.json");

        std::fs::create_dir_all(&root).unwrap();

        let mut store = state::Store::load(&path).unwrap();
        let task = run(TaskStatus::Queued);
        let id = task.id.clone();

        store.enqueue_task(task).unwrap();
        drop(store);

        let sessions = Arc::new(Mutex::new(state::Store::load(&path).unwrap()));

        {
            let store = sessions.lock().unwrap();
            let task = &store.tasks[&id];

            assert!(krabb_core::task::id(&id));
            assert!(task.reporting() && task.protected());
            assert_eq!(task.schedule.as_ref().map(state::ScheduleRun::id), Some(42));
        }

        assert_eq!(active(&sessions, "scheduler"), vec![42]);
        assert!(active(&sessions, "another").is_empty());

        sessions
            .lock()
            .unwrap()
            .finish_schedule_run(&id, serde_json::json!({"status":"active"}))
            .unwrap();

        assert!(active(&sessions, "scheduler").is_empty());

        let _ = std::fs::remove_dir_all(root);
    }
}
