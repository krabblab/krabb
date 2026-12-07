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
