use super::*;

use crate::state::{Task, TaskStatus};

use execution::scheduler_call;

/// Where a scheduled run's outcome goes: the scheduler that claimed it.
pub(crate) struct Owner<'a> {
    pub id: &'a str,
    pub scheduler: &'a Arc<Live>,
}

/// Hands every scheduled run of OWNER that stopped back to it, and cancels the running ones
/// its schedule cancelled. A refused hand-back waits for the next sweep, so one schedule
/// never holds up the others.
pub(crate) async fn sweep(
    plugins: &Plugins,
    sessions: &Arc<Mutex<state::Store>>,
    home_root: &Path,
    owner: &Owner<'_>,
    stop: &Stop,
    call: &mut u64,
) {
    let runs = match sessions.lock() {
        Ok(store) => store
            .tasks
            .values()
            .filter(|task| task.reporting() && owned(task, owner.id))
            .cloned()
            .collect::<Vec<_>>(),

        Err(_) => return,
    };

    for task in runs {
        let Some(run) = &task.schedule else { continue };

        let Some(params) = params(&task) else {
            let stopping = task.status == TaskStatus::Cancelling;

            if !stopping && cancelled(owner.scheduler, run.id(), stop, call).await {
                cancel(plugins, sessions, &task.id);
            }

            continue;
        };

        if task.status == TaskStatus::Blocked {
            let ended = sessions
                .lock()
                .map_err(|_| std::io::Error::other(state::POISONED))
                .and_then(|mut store| store.end_blocked_schedule_run(&task.id));

            // A person answered or resumed it meanwhile, so it runs on instead.
            if !matches!(ended, Ok(true)) {
                continue;
            }
        }

        let Some(finish) = hand_back(owner, params, stop, call).await else { continue };

        let saved = sessions
            .lock()
            .map_err(|_| std::io::Error::other(state::POISONED))
            .and_then(|mut store| store.finish_schedule_run(&task.id, finish.clone()));

        if let Err(error) = saved {
            warn!(task = %task.id, %error, "A scheduled run's outcome will be handed back again.");
            continue;
        }

        deliver(plugins, sessions, home_root, owner, &run.item, finish, stop, call).await;
    }
}

/// Ends the claimed run ITEM that could not become a task, pausing its schedule with REASON,
/// so its owner sees why instead of the run silently doing something else; false when the
/// scheduler did not take it, so its recovery has to.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn refuse(
    plugins: &Plugins,
    sessions: &Arc<Mutex<state::Store>>,
    home_root: &Path,
    owner: &Owner<'_>,
    item: &Value,
    reason: &str,
    stop: &Stop,
    call: &mut u64,
) -> bool {
    let params = outcome(item, false, true, reason);

    let Some(finish) = hand_back(owner, params, stop, call).await else { return false };

    deliver(plugins, sessions, home_root, owner, item, finish, stop, call).await;
    true
}

/// Sends PARAMS to the scheduler once and returns its answer, with the outcome the report
/// also reads; none when it refused, so the caller tries again later.
async fn hand_back(owner: &Owner<'_>, params: Value, stop: &Stop, call: &mut u64) -> Option<Value> {
    let request = *call;

    *call = call.saturating_add(1);

    let answer = scheduler_call(owner.scheduler, request, "finish", params.clone(), stop).await;

    let mut finish = match answer {
        Some(Ok(response)) if response.error.is_none() => response.result.unwrap_or_default(),

        Some(Ok(response)) => {
            let error = response.error.map(|error| error.message).unwrap_or_default();

            warn!(schedule = %params["id"], plugin = owner.id, %error, "A scheduled run's outcome was refused.");
            return None;
        }

        Some(Err(error)) => {
            warn!(schedule = %params["id"], plugin = owner.id, %error, "A scheduled run's outcome was not saved.");
            return None;
        }

        None => return None,
    };

    finish["success"] = params["success"].clone();
    finish["result"] = params["result"].clone();

    if finish["status"].is_null() {
        finish["status"] = if params["success"] == true { "completed" } else { "paused" }.into();
    }

    Some(finish)
}

#[allow(clippy::too_many_arguments)]
async fn deliver(
    plugins: &Plugins,
    sessions: &Arc<Mutex<state::Store>>,
    home_root: &Path,
    owner: &Owner<'_>,
    item: &Value,
    finish: Value,
    stop: &Stop,
    call: &mut u64,
) {
    let mut report = item.clone();

    report["scheduler"] = owner.id.into();
    report["finish"] = finish;

    execution::deliver(plugins, sessions, home_root, &report, stop, call).await;
}

/// Ends the runs of every scheduler the plugin lock no longer records, and returns them. The
/// lock is read rather than the plugin folders, so a folder that cannot be listed never looks
/// like an uninstall, and nothing is ended when the lock cannot be read.
pub(crate) fn end_orphaned(home_root: &Path, store: &mut state::Store) -> Vec<String> {
    let installed = match crate::load_lock_at(home_root) {
        Ok(lock) => lock.plugins.into_keys().collect::<Vec<_>>(),

        Err(error) => {
            warn!(%error, "The plugin lock is unreadable, so runs of uninstalled schedulers wait.");
            return Vec::new();
        }
    };

    match store.end_orphaned_schedule_runs(&installed) {
        Ok(ended) => {
            if !ended.is_empty() {
                info!(runs = ended.len(), "Runs of an uninstalled scheduler were ended.");
            }

            ended
        }

        Err(error) => {
            warn!(%error, "Runs of an uninstalled scheduler could not be ended.");
            Vec::new()
        }
    }
}

/// How many of SCHEDULER's runs take a slot: a paused one waits for its owner and does not,
/// while a pausing one still holds a worker.
pub(crate) fn running(sessions: &Arc<Mutex<state::Store>>, scheduler: &str) -> usize {
    let Ok(store) = sessions.lock() else { return 0 };

    store
        .tasks
        .values()
        .filter(|task| task.reporting() && owned(task, scheduler))
        .filter(|task| task.status != TaskStatus::Paused)
        .count()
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
        TaskStatus::Cancelled => (false, true, "The run was cancelled."),
        TaskStatus::Failed => (false, task.uncertain || run.review, "The scheduled task failed."),
        TaskStatus::Blocked => (false, true, "The scheduled task needs review."),
        _ => return None,
    };

    let result = task
        .result
        .clone()
        .filter(|text| !text.trim().is_empty())
        .or_else(|| (!task.last_notice.trim().is_empty()).then(|| task.last_notice.clone()))
        .unwrap_or_else(|| fallback.into());

    Some(outcome(&run.item, success, pause, &result))
}

fn outcome(item: &Value, success: bool, pause: bool, result: &str) -> Value {
    serde_json::json!({
        "id": item["id"],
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
    })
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
    fn runs_of_an_uninstalled_scheduler_end_and_free_their_conversation() {
        let root = crate::tests::test_root("schedule-run-uninstalled");
        let path = root.join("data/sessions/index.json");

        let _ = std::fs::remove_dir_all(&root);

        std::fs::create_dir_all(&root).unwrap();

        let mut store = state::Store::load(&path).unwrap();

        // Runs that report to a conversation, which a command-line schedule has not.
        let reporting = |lease, status| {
            let item = serde_json::json!({"id":42, "run_id":lease, "text":"check the backup",
                "context":{"origin":{"channel":"tui", "session":"tui-default"}}});

            let workspace = std::env::temp_dir().canonicalize().unwrap();
            let mut task =
                crate::tasks::scheduled("scheduler", item, lease, workspace, "codex", "test")
                    .unwrap();

            task.status = status;
            task
        };

        let running = reporting(9001, TaskStatus::Queued);
        let mut finished = reporting(9002, TaskStatus::Completed);
        let mut notifying = reporting(9003, TaskStatus::Reporting);

        finished.result = Some("Backup verified.".into());
        notifying.result = Some("Disk checked.".into());

        let (running_id, finished_id, notifying_id) =
            (running.id.clone(), finished.id.clone(), notifying.id.clone());

        store.create("tui-default", "test").unwrap();
        store.enqueue_task(running).unwrap();
        store.enqueue_task(finished).unwrap();
        store.enqueue_task(notifying).unwrap();

        // While its scheduler is installed, the run keeps its conversation.

        assert!(store.end_orphaned_schedule_runs(&["scheduler".into()]).unwrap().is_empty());
        assert!(store.remove("tui-default").is_err());

        let mut ended = store.end_orphaned_schedule_runs(&[]).unwrap();

        ended.sort();

        let mut expected = vec![running_id.clone(), finished_id.clone(), notifying_id.clone()];

        expected.sort();

        assert_eq!(ended, expected);

        // Saved, so a restart does not bring the runs back.
        drop(store);

        let mut store = state::Store::load(&path).unwrap();

        let stopped = &store.tasks[&running_id];

        assert_eq!(stopped.status, TaskStatus::Cancelled);
        assert!(!stopped.reporting() && !stopped.protected());
        assert!(stopped.result.as_deref().is_some_and(|text| text.contains("uninstalled")));
        assert_eq!(
            stopped.schedule.as_ref().unwrap().finish.as_ref().unwrap()["status"],
            "cancelled"
        );

        // A run that already finished keeps its own outcome.
        let done = &store.tasks[&finished_id];

        assert_eq!(done.status, TaskStatus::Completed);
        assert_eq!(done.result.as_deref(), Some("Backup verified."));
        assert_eq!(done.schedule.as_ref().unwrap().finish.as_ref().unwrap()["status"], "completed");

        // One that was reporting completes rather than waiting on a notice forever.
        let reported = &store.tasks[&notifying_id];

        assert_eq!(reported.status, TaskStatus::Completed);
        assert!(!reported.protected());

        store.remove("tui-default").unwrap();

        let _ = std::fs::remove_dir_all(root);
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

    #[test]
    fn only_its_own_controls_stop_a_run_and_a_blocked_one_keeps_asking_for_review() {
        let root = crate::tests::test_root("schedule-run-controls");

        std::fs::create_dir_all(&root).unwrap();

        let mut store = state::Store::load(root.join("data/sessions/index.json")).unwrap();
        let task = run(TaskStatus::Queued);
        let (id, chat) = (task.id.clone(), task.origin.session.clone());

        store.enqueue_task(task).unwrap();

        // Cancelling the chat a schedule reports to leaves the schedule's run alone.

        assert!(store.cancel_tasks(&chat).unwrap().is_empty());
        assert_eq!(store.cancel_tasks(&id).unwrap(), vec![id.clone()]);

        let mut blocked = run(TaskStatus::Blocked);

        blocked.id = "task-9002".into();
        store.enqueue_task(blocked).unwrap();

        assert!(store.end_blocked_schedule_run("task-9002").unwrap());
        assert!(!store.end_blocked_schedule_run("task-9002").unwrap());

        let ended = &store.tasks["task-9002"];

        assert_eq!(ended.status, TaskStatus::Failed);
        assert_eq!(params(ended).unwrap()["pause"], true);

        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn a_schedule_without_a_workspace_runs_in_the_resolved_default_one() {
        let root = crate::tests::test_root("schedule-run-workspace");

        std::fs::create_dir_all(&root).unwrap();

        let root = root.canonicalize().unwrap();
        let real = root.join("real");
        let linked = root.join("linked");

        std::fs::create_dir_all(&real).unwrap();
        std::os::unix::fs::symlink(&real, &linked).unwrap();

        let context = serde_json::json!({"workspace": null});
        let workspace = execution::scheduled_workspace(&context, &linked).unwrap();

        // The worker checks each step that the workspace is still this resolved path.

        assert_eq!(workspace, real);
        assert_eq!(workspace.canonicalize().unwrap(), workspace);

        std::fs::remove_dir_all(&real).unwrap();

        assert!(execution::scheduled_workspace(&context, &linked).is_err());

        let _ = std::fs::remove_dir_all(root);
    }
}
