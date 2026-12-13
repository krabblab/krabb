//! Runs due schedules inside the daemon and reports their results.

use crate::*;

#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_scheduler(
    plugins: Plugins,
    sessions: Arc<Mutex<state::Store>>,
    stop: Arc<Stop>,
    home_root: PathBuf,
    config: Config,
    configured_workspace: PathBuf,
    default_provider: String,
    default_model: String,
) {
    let mut scheduler_call_id = 1_u64 << 62;
    let started_at = unix_seconds();
    let mut recovered_scheduler: Option<(Arc<Live>, u64)> = None;
    let mut recover_failures = 0_u32;
    let mut restarts = 0_u32;

    loop {
        let mut changes = plugins.changes();
        let lifecycle = Arc::new(Arc::clone(&plugins.lifecycle).read_owned().await);
        let Some((scheduler_id, scheduler)) = claimable(&plugins).await else {
            // A scheduler that stopped serving still takes back the runs it claimed.
            if let Some((id, scheduler)) = plugins.find(Capability::Scheduler).await {
                let owner = schedules::finish::Owner { id: &id, scheduler: &scheduler };

                schedules::finish::sweep(
                    &plugins,
                    &sessions,
                    &home_root,
                    &owner,
                    &stop,
                    &mut scheduler_call_id,
                )
                .await;

                process_pending_schedule_reports(
                    &plugins,
                    &sessions,
                    &home_root,
                    &stop,
                    &mut scheduler_call_id,
                )
                .await;
            }

            drop(lifecycle);

            tokio::select! {
                _ = stop.notified() => return,
                _ = changes.changed() => continue,
                _ = tokio::time::sleep(std::time::Duration::from_secs(1)) => continue,
            }
        };

        // Taken before the generation is read, so a restart right after still wakes this loop.
        let mut restarted = scheduler.restarts();
        let generation = scheduler.restart_generation();
        let needs_recovery = !recovered(recovered_scheduler.as_ref(), &scheduler);

        if needs_recovery {
            let Some(result) = scheduler_call(
                &scheduler,
                scheduler_call_id,
                "recover",
                serde_json::json!({"active": schedules::finish::active(&sessions, &scheduler_id)}),
                &stop,
            )
            .await
            else {
                return;
            };

            match result {
                Ok(response) if response.error.is_none() && response.result.is_some() => {
                    recovered_scheduler = Some((Arc::clone(&scheduler), generation));
                    recover_failures = 0;
                    restarts = 0;
                }

                Ok(response) => {
                    let error = response.error.map_or_else(
                        || "Scheduler returned no result.".into(),
                        |error| error.message,
                    );
                    warn!(plugin = scheduler_id, error = %error, "Scheduler recovery check failed.");

                    scheduler_call_id = scheduler_call_id.saturating_add(1);
                    tokio::select! {
                        _ = stop.notified() => return,

                        _ = tokio::time::sleep(std::time::Duration::from_secs(1)) => {}

                        _ = changes.changed() => {}
                    }

                    continue;
                }

                Err(error) => {
                    warn!(plugin = scheduler_id, error = %diagnostic(sentence(error.to_string())), "Scheduler recovery check failed.");

                    scheduler_call_id = scheduler_call_id.saturating_add(1);
                    recover_failures = recover_failures.saturating_add(1);

                    if recover_failures >= SCHEDULER_RESTART_FAILURES {
                        drop(lifecycle);
                        recover_failures = 0;

                        if !recovery::plugin(
                            &plugins,
                            &scheduler_id,
                            &scheduler,
                            &mut restarts,
                            &stop,
                        )
                        .await
                        {
                            return;
                        }

                        continue;
                    }

                    tokio::select! {
                        _ = stop.notified() => return,

                        _ = tokio::time::sleep(std::time::Duration::from_secs(1)) => {}

                        _ = changes.changed() => {}
                    }

                    continue;
                }
            }

            scheduler_call_id = scheduler_call_id.saturating_add(1);
        }

        schedules::finish::sweep(
            &plugins,
            &sessions,
            &home_root,
            &schedules::finish::Owner { id: &scheduler_id, scheduler: &scheduler },
            &stop,
            &mut scheduler_call_id,
        )
        .await;

        process_pending_schedule_reports(
            &plugins,
            &sessions,
            &home_root,
            &stop,
            &mut scheduler_call_id,
        )
        .await;

        let mut claimed_work = false;

        let mut live = schedules::finish::running(&sessions, &scheduler_id);

        while live < config.concurrency.schedules() {
            let Some((scheduler_id, scheduler)) = claimable(&plugins).await else {
                break;
            };

            // A process that restarted since its recovery recovers again before handing out
            // work, so a run it held before the restart is never claimed twice or dropped.
            if !recovered(recovered_scheduler.as_ref(), &scheduler) {
                break;
            }

            let lease = match schedule_id() {
                Ok(lease) => lease,

                Err(error) => {
                    warn!(%error, "Could not generate a scheduler lease ID.");
                    return;
                }
            };

            let Some(claimed) = scheduler_call(
                &scheduler,
                scheduler_call_id,
                "claim",
                // Tells the scheduler this host recovers when asked, so it may refuse a claim
                // until then; an older host never asks and keeps the earlier behavior.
                serde_json::json!({
                    "at": unix_seconds(),
                    "since": started_at,
                    "lease": lease,
                    "recovery": true
                }),
                &stop,
            )
            .await
            else {
                return;
            };

            scheduler_call_id = scheduler_call_id.saturating_add(1);

            let task = match claimed {
                Ok(response) if response.error.is_none() => {
                    let result = response.result.unwrap_or_default();

                    if result["recover"] == true {
                        recovered_scheduler = None;
                        break;
                    }

                    result.get("item").cloned().filter(|value| !value.is_null())
                }

                Ok(response) => {
                    warn!(plugin = scheduler_id, error = %response.error.map_or_else(|| "Scheduler returned no result.".into(), |error| error.message), "Scheduler task claim failed.");
                    recovered_scheduler = None;
                    None
                }

                Err(error) => {
                    warn!(plugin = scheduler_id, error = %diagnostic(sentence(error.to_string())), "Scheduler task claim failed.");
                    recovered_scheduler = None;

                    if stop.is_signaled() {
                        return;
                    }

                    let released = scheduler_call(
                        &scheduler,
                        scheduler_call_id,
                        "release",
                        serde_json::json!({"lease": lease}),
                        &stop,
                    )
                    .await;

                    scheduler_call_id = scheduler_call_id.saturating_add(1);

                    if let Some(Err(error)) = released {
                        warn!(plugin = scheduler_id, error = %diagnostic(sentence(error.to_string())), "Scheduler could not release a timed-out claim.");
                    }

                    None
                }
            };

            let Some(mut task) = task else {
                break;
            };

            task["scheduler"] = scheduler_id.as_str().into();
            claimed_work = true;
            let task_id = task["id"].as_u64().unwrap_or_default();

            if task["skipped"] == true {
                process_skipped_schedule(
                    &plugins,
                    &sessions,
                    &home_root,
                    &task,
                    &stop,
                    &mut scheduler_call_id,
                )
                .await;
                info!(schedule = task_id, "Missed scheduled occurrence skipped by policy.");
                continue;
            }

            let owner = schedules::finish::Owner { id: &scheduler_id, scheduler: &scheduler };

            match enqueue(
                &sessions,
                &scheduler_id,
                &task,
                lease,
                &configured_workspace,
                (&default_provider, &default_model),
            ) {
                Ok(()) => {
                    live += 1;
                    plugins.tasks.wake.notify_one();
                }

                Err(reason) => {
                    warn!(schedule = task_id, %reason, "A scheduled run cannot run as captured.");

                    let ended = schedules::finish::refuse(
                        &plugins,
                        &sessions,
                        &home_root,
                        &owner,
                        &task,
                        &reason,
                        &stop,
                        &mut scheduler_call_id,
                    )
                    .await;

                    // Recovery pauses a claim no task holds, so it runs again on the next tick.
                    if !ended {
                        recovered_scheduler = None;
                    }
                }
            }
        }

        drop(lifecycle);

        tokio::select! {
            _ = stop.notified() => return,

            _ = tokio::time::sleep(if claimed_work {
                std::time::Duration::from_millis(10)
            } else {
                std::time::Duration::from_secs(1)

            }) => {}

            _ = changes.changed() => {}

            _ = restarted.changed() => {}

        }
    }
}

/// Saves the claimed run as a background task, which the worker then runs, or says why it
/// cannot run as captured, such as a workspace that is gone.
fn enqueue(
    sessions: &Arc<Mutex<state::Store>>,
    scheduler: &str,
    item: &Value,
    lease: u64,
    configured_workspace: &Path,
    (provider, model): (&str, &str),
) -> Result<(), String> {
    let workspace = scheduled_workspace(&item["context"], configured_workspace)
        .map_err(|error| sentence(error.to_string()))?;

    let task = crate::tasks::scheduled(scheduler, item.clone(), lease, workspace, provider, model)
        .map_err(|error| sentence(error.to_string().trim_start_matches("PAUSED: ").to_owned()))?;

    let mut store = sessions.lock().map_err(|_| state::POISONED.to_owned())?;

    store.enqueue_task(task).map_err(|error| sentence(error.to_string()))
}

/// The scheduler this loop claims from: the primary, or for an owned loop its scheduler
/// while it still serves. An owned loop that stops serving keeps finishing what it claimed.
async fn claimable(plugins: &Plugins) -> Option<(String, Arc<Live>)> {
    let (id, scheduler) = plugins.find(Capability::Scheduler).await?;

    if plugins.owner.is_some() && !plugins.serves(&Capability::Scheduler, &id).await {
        return None;
    }

    Some((id, scheduler))
}

/// Whether SCHEDULER is the very process, in the same generation, that last recovered.
fn recovered(last: Option<&(Arc<Live>, u64)>, scheduler: &Arc<Live>) -> bool {
    last.is_some_and(|(previous, generation)| {
        Arc::ptr_eq(previous, scheduler) && *generation == scheduler.restart_generation()
    })
}

/// Runs one schedule loop per scheduler that serves, so each claims and finishes its own
/// schedules. Loops start as schedulers join and idle once they stop serving.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn supervise(
    plugins: Plugins,
    sessions: Arc<Mutex<state::Store>>,
    stop: Arc<Stop>,
    home_root: PathBuf,
    config: Config,
    configured_workspace: PathBuf,
    default_provider: String,
    default_model: String,
) {
    let mut loops = tokio::task::JoinSet::new();
    let mut started = BTreeSet::new();

    loop {
        let mut changes = plugins.changes();
        let members = plugins.members(&Capability::Scheduler).await;

        for (id, _) in members.all() {
            if !started.insert(id.clone()) {
                continue;
            }

            info!(plugin = %id, "Schedule loop started.");
            loops.spawn(run_scheduler(
                plugins.owned_by(id),
                Arc::clone(&sessions),
                Arc::clone(&stop),
                home_root.clone(),
                config.clone(),
                configured_workspace.clone(),
                default_provider.clone(),
                default_model.clone(),
            ));
        }

        tokio::select! {
            _ = stop.notified() => break,

            _ = changes.changed() => {}
        }
    }

    while loops.join_next().await.is_some() {}
}

pub(crate) async fn process_pending_schedule_reports(
    plugins: &Plugins,
    sessions: &Arc<Mutex<state::Store>>,
    home_root: &Path,
    stop: &Stop,
    call: &mut u64,
) -> bool {
    schedules::reconcile(plugins, sessions, stop, call).await;
    let mut after = None;

    loop {
        let Some((scheduler_id, scheduler)) = plugins.find(Capability::Scheduler).await else {
            return false;
        };

        let request_id = *call;
        *call = call.saturating_add(1);

        let Some(Ok(response)) = scheduler_call(
            &scheduler,
            request_id,
            "reports",
            serde_json::json!({"after": after}),
            stop,
        )
        .await
        else {
            return false;
        };

        if let Some(error) = response.error {
            warn!(plugin = scheduler_id, error = %error.message, "Pending schedule reports could not be loaded.");

            return error.code == -32601;
        }

        let reports =
            response.result.unwrap_or_default()["items"].as_array().cloned().unwrap_or_default();

        if reports.is_empty() {
            return false;
        }

        let Some(next_after) = reports.last().and_then(|report| report["id"].as_u64()) else {
            warn!(plugin = scheduler_id, "Pending schedule report page had no valid final ID.");
            return false;
        };

        if after.is_some_and(|after| next_after <= after) {
            warn!(plugin = scheduler_id, "Pending schedule report page did not advance.");
            return false;
        }

        after = Some(next_after);

        for mut report in reports {
            report["scheduler"] = scheduler_id.as_str().into();

            deliver(plugins, sessions, home_root, &report, stop, call).await;
        }
    }
}

/// Delivers a finished run's REPORT, the claim with the scheduler's `finish` answer, and
/// acknowledges it once delivered, so the scheduler stops keeping it pending.
pub(crate) async fn deliver(
    plugins: &Plugins,
    sessions: &Arc<Mutex<state::Store>>,
    home_root: &Path,
    report: &Value,
    stop: &Stop,
    call: &mut u64,
) {
    let task_id = report["id"].as_u64().unwrap_or_default();
    let run_id = report["run_id"].as_u64();
    let finish = &report["finish"];
    let success = finish["success"] == true;
    let status = finish["status"].as_str().unwrap_or("paused");
    let has_retry = finish["retry_at"].as_u64().is_some();
    let status_text = if status == "active" && !success {
        if has_retry { "retrying" } else { "continuing" }
    } else {
        status
    };

    let result = finish["result"].as_str().unwrap_or_default();
    let report_text = if status_text == "cancelled" && success {
        format!(
            "The task finished before cancellation took effect. Future runs were cancelled. Result: {result}"
        )
    } else if status_text == "retrying" {
        format!(
            "{result}\nRetry scheduled for {}.",
            krabb_date::format_datetime(finish["retry_at"].as_u64().unwrap_or_default())
        )
    } else if status_text == "continuing" {
        format!(
            "{result}\nThis occurrence was skipped after retries. The next run is scheduled for {}.",
            krabb_date::format_datetime(finish["due"].as_u64().unwrap_or_default())
        )
    } else {
        result.to_owned()
    };

    scheduler_log(home_root, report, status_text, &report_text, Some(finish));

    if !matches!(
        report_scheduled_result(
            home_root,
            report,
            task_id,
            run_id,
            finish["finished_at"].as_u64(),
            status_text,
            &report_text,
            sessions,
        ),
        ScheduleReportOutcome::Retry
    ) {
        acknowledge_schedule_report(plugins, sessions, task_id, run_id, stop, call).await;
    }
}

pub(crate) async fn process_skipped_schedule(
    plugins: &Plugins,
    sessions: &Arc<Mutex<state::Store>>,
    home_root: &Path,
    task: &Value,
    stop: &Stop,
    call: &mut u64,
) {
    if process_pending_schedule_reports(plugins, sessions, home_root, stop, call).await {
        let task_id = task["id"].as_u64().unwrap_or_default();
        let result = "This occurrence was skipped because the daemon was offline.";
        scheduler_log(home_root, task, "skipped", result, None);
        report_scheduled_result(
            home_root,
            task,
            task_id,
            None,
            task["skipped_at"].as_u64(),
            "skipped",
            result,
            sessions,
        );
    }
}

pub(crate) async fn acknowledge_schedule_report(
    plugins: &Plugins,
    sessions: &Arc<Mutex<state::Store>>,
    task_id: u64,
    run_id: Option<u64>,
    stop: &Stop,
    call: &mut u64,
) {
    let Some(run_id) = run_id else {
        return;
    };

    let Some((_, scheduler)) = plugins.find(Capability::Scheduler).await else {
        return;
    };

    let request_id = *call;
    *call = call.saturating_add(1);
    let Some(Ok(response)) = scheduler_call(
        &scheduler,
        request_id,
        "report",
        serde_json::json!({"id": task_id, "run_id": run_id}),
        stop,
    )
    .await
    else {
        return;
    };

    if let Some(error) = response.error {
        warn!(schedule = task_id, error = %error.message, "Schedule report acknowledgement failed.");
    } else if let Ok(mut store) = sessions.lock()
        && let Err(error) = store.report_run(task_id, run_id)
    {
        warn!(schedule = task_id, error = %error, "Schedule acknowledgement will be reconciled after restart.");
    }
}

pub(crate) fn scheduled_result_heading(status: &str) -> &'static str {
    match status {
        // A repeating schedule stays active after a run that succeeded.
        "completed" | "active" => "Scheduled task completed",
        "skipped" => "Scheduled task skipped",
        "retrying" => "Scheduled task failed, retry queued",
        "continuing" => "Scheduled task failed, next run remains active",
        "cancelled" => "Scheduled task cancelled",
        _ => "Scheduled task paused",
    }
}

pub(crate) async fn scheduler_call(
    scheduler: &Live,
    id: u64,
    method: &str,
    params: serde_json::Value,
    stop: &Stop,
) -> Option<krabb_core::Result<Response>> {
    tokio::select! {
        _ = stop.notified() => None,

        result = tokio::time::timeout(
            SCHEDULER_CALL_TIME,
            scheduler.call(Request::call(id, method, params)),
        ) => Some(result.unwrap_or_else(|_| {
            Err(krabb_core::Error::Protocol(format!(
                "Scheduler {method} call timed out."
            )))
        })),
    }
}

pub(crate) fn scheduled_workspace(
    context: &serde_json::Value,
    configured_workspace: &Path,
) -> std::result::Result<PathBuf, krabb_core::Error> {
    // Resolved either way, since each step checks that the path is still the resolved one.
    let path = context["workspace"].as_str().map_or(configured_workspace, Path::new);

    let workspace = std::fs::canonicalize(path).map_err(|error| {
        krabb_core::Error::Denied(format!("The schedule workspace is unavailable: {error}."))
    })?;

    if !workspace.is_dir() {
        return Err(krabb_core::Error::Denied("The schedule workspace is not a directory.".into()));
    }

    Ok(workspace)
}

pub(crate) fn current_schedule_workspace() -> Result<PathBuf, std::io::Error> {
    let workspace = std::env::current_dir()?.canonicalize()?;

    if !workspace.is_dir() {
        return Err(std::io::Error::other("The current directory is unavailable."));
    }

    Ok(workspace)
}

pub(crate) fn scheduled_policy(
    workspace: &Path,
    origin: &serde_json::Value,
    shell_enabled: bool,
) -> String {
    let discovery = if shell_enabled {
        concat!(
            "Workspace file tools stay inside the captured workspace. Because local shell access is ",
            "enabled, you may also explore the daemon machine when a requested folder, file, or ",
            "binary is not there. Check the current directory and home first, then search by name ",
            "across other readable locations before declaring it absent. For binaries, check PATH ",
            "with command -v or type -a, then search likely install locations if needed. Use bounded, ",
            "read-only discovery commands such as find and file; suppress permission errors and skip ",
            "/proc, /sys, /dev, and /run. Inspect only paths relevant to the instruction and do not ",
            "read credentials, secret stores, or unrelated private files. Do not make changes outside ",
            "the captured workspace unless the scheduled instruction explicitly requests that ",
            "specific change."
        )
    } else {
        concat!(
            "Workspace file tools stay inside the captured workspace. Shell access is unavailable, ",
            "so search the captured workspace with the list and search tools; if the requested path ",
            "or item is not there, explain that the required discovery capability is unavailable ",
            "rather than guessing."
        )
    };

    format!(
        concat!(
            "This is an authorized scheduled task. Follow only the scheduled instruction and use ",
            "only capabilities enabled for this task and current configuration. The captured ",
            "workspace root is {workspace}. Resolve paths against actual entries instead ",
            "of guessing. If the ",
            "requested folder is the workspace itself, use the workspace root; do not append its ",
            "name again. For a request to send or describe a folder's contents, inspect the folder ",
            "first and read only files relevant to the request. Do not claim a path is unavailable ",
            "before searching for it. {discovery} Do not ask for interactive approval. Send messages ",
            "only when the instruction explicitly names an installed channel and recipient, or says ",
            "to use its originating conversation. The originating conversation metadata is {origin}. ",
            "Use that exact destination when the instruction says this conversation or channel; ",
            "never infer a different recipient or send extra messages. When the requested action is ",
            "complete, call checkpoint with state complete and the full result as its message. If ",
            "you cannot complete it, a required capability or detail is missing, or the outcome of ",
            "a side effect is uncertain, call checkpoint with state blocked and the reason. Do not ",
            "report success without a complete checkpoint."
        ),
        workspace = workspace.display(),
        discovery = discovery,
        origin = origin
    )
}

pub(crate) async fn lock_workspace(
    workspace_locks: &WorkspaceLocks,
    workspace: PathBuf,
) -> tokio::sync::OwnedMutexGuard<()> {
    let workspace = std::fs::canonicalize(&workspace).unwrap_or(workspace);
    let lock = {
        let mut locks = workspace_locks.lock().await;
        locks.retain(|_, lock| Arc::strong_count(lock) > 1);
        Arc::clone(locks.entry(workspace).or_default())
    };

    lock.lock_owned().await
}

pub(crate) fn schedule_log_filename(name: &str, task_id: u64) -> String {
    let safe_name = name
        .chars()
        .filter(|character| character.is_ascii_alphanumeric() || "-_.".contains(*character))
        .take(80)
        .collect::<String>();
    let name = if safe_name.is_empty() { "schedule" } else { &safe_name };

    format!("{name}-{task_id}.jsonl")
}

pub(crate) fn schedule_log_path(home_root: &Path, task_id: u64) -> std::io::Result<PathBuf> {
    let directory = crate::home::at(home_root, "logs/schedules");
    let suffix = format!("-{task_id}.jsonl");
    let entries = match std::fs::read_dir(&directory) {
        Ok(entries) => entries,

        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(directory.join(format!("{task_id}.jsonl")));
        }

        Err(error) => return Err(error),
    };

    if let Some(path) = entries.filter_map(|entry| entry.ok()).find_map(|entry| {
        let path = entry.path();
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with(&suffix))
            .then_some(path)
    }) {
        return Ok(path);
    }

    Ok(directory.join(format!("{task_id}.jsonl")))
}

pub(crate) static SCHEDULE_LOG_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(crate) const SCHEDULE_HISTORY_LIMIT: u64 = 256 * 1024;

pub(crate) fn schedule_history_tail(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut file = std::fs::File::open(path)?;
    let length = file.metadata()?.len();
    let start = length.saturating_sub(SCHEDULE_HISTORY_LIMIT);

    file.seek(SeekFrom::Start(start))?;

    let mut reader = BufReader::new(file);

    if start > 0 {
        let mut previous = [0_u8; 1];

        reader.get_mut().seek(SeekFrom::Start(start - 1))?;
        reader.get_mut().read_exact(&mut previous)?;
        reader.get_mut().seek(SeekFrom::Start(start))?;

        if previous[0] != b'\n' {
            let mut remaining = SCHEDULE_HISTORY_LIMIT;

            loop {
                let (count, ended_record) = {
                    let buffer = reader.fill_buf()?;

                    if buffer.is_empty() {
                        return Ok(Vec::new());
                    }

                    match buffer.iter().position(|byte| *byte == b'\n') {
                        Some(index) => (index + 1, true),
                        None => (buffer.len(), false),
                    }
                };

                reader.consume(count);
                remaining = remaining.saturating_sub(count as u64);

                if ended_record {
                    break;
                }

                if remaining == 0 {
                    return Ok(Vec::new());
                }
            }
        }
    }

    let mut tail = Vec::new();

    reader.read_to_end(&mut tail)?;

    Ok(tail)
}

pub(crate) fn scheduler_log(
    home_root: &Path,
    task: &Value,
    status: &str,
    text: &str,
    finish: Option<&Value>,
) {
    let task_id = task["id"].as_u64().unwrap_or_default();
    let run_id = task["run_id"].as_u64();
    let name = task["name"].as_str().unwrap_or_default();
    let directory = crate::home::at(home_root, "logs/schedules");
    let filename = schedule_log_filename(name, task_id);
    let path = directory.join(filename);
    let legacy = directory.join(format!("{task_id}.jsonl"));

    if !path.exists()
        && legacy.exists()
        && let Err(error) = std::fs::rename(&legacy, &path)
    {
        warn!(
            schedule = task_id,
            error = %diagnostic(sentence(error.to_string())),
            "Legacy schedule log could not be renamed."
        );
    }

    let context = &task["context"];

    let empty_finish = Value::Null;
    let finish = finish.unwrap_or(&empty_finish);

    let _guard = match SCHEDULE_LOG_LOCK.lock() {
        Ok(guard) => guard,

        Err(_) => {
            warn!(schedule = task_id, "Schedule history lock is poisoned.");
            return;
        }
    };

    if let Some(run_id) = run_id {
        match schedule_history_tail(&path) {
            Ok(history)
                if history.split(|byte| *byte == b'\n').any(|line| {
                    serde_json::from_slice::<Value>(line).is_ok_and(|entry| {
                        entry["schedule"]["id"].as_u64() == Some(task_id)
                            && entry["run"]["id"].as_u64() == Some(run_id)
                    })
                }) =>
            {
                return;
            }

            Ok(_) => {}

            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}

            Err(error) => {
                warn!(schedule = task_id, error = %diagnostic(sentence(error.to_string())), "Schedule history could not be checked for a duplicate run.");
                return;
            }
        }
    }

    let entry = serde_json::json!({
        "schema_version": 1,
        "timestamp": jiff::Timestamp::now().to_string(),
        "schedule": {
            "id": task_id,
            "name": name,
            "timezone": task["zone"]
        },

        "run": {
            "id": task["run_id"].as_u64(),
            "status": status,
            "success": finish.get("success").and_then(Value::as_bool),
            "attempt": finish["attempt"].as_u64().or_else(|| task["attempt"].as_u64()).or_else(|| finish["attempts"].as_u64()),
            "attempts": finish["attempts"].as_u64(),
            "retry_limit": finish["retries"].as_u64(),
            "manual": finish["manual"].as_bool().or_else(|| task["manual"].as_bool()),
            "retry": finish["retry"].as_bool().or_else(|| task["retry"].as_bool()),
            "missed_policy": finish.get("missed").filter(|value| !value.is_null()).unwrap_or(&task["missed"]),
            "scheduled_for": task["scheduled_for"].as_u64().or_else(|| finish["scheduled_for"].as_u64()),
            "next_run_at": (finish["status"] == "active" && finish["retry_at"].is_null())
                .then(|| finish["due"].as_u64())
                .flatten(),
            "retry_at": finish["retry_at"].as_u64()
        },

        "agent": {
            "provider": context["provider"],
            "model": context["model"],
            "workspace": context["workspace"]
        },

        "result": clip(redact_diagnostic(text), 4_000)
    });

    let mut content = entry.to_string();

    content.push('\n');

    match append_jsonl_file(&path, content.as_bytes()) {
        Ok(()) => match std::fs::metadata(&path) {
            Ok(metadata) if metadata.len() > SCHEDULE_HISTORY_LIMIT => {
                match schedule_history_tail(&path) {
                    Ok(history) => {
                        if let Err(error) = save_file(&path, history) {
                            warn!(schedule = task_id, error = %diagnostic(sentence(error.to_string())), "Schedule history could not be rotated.");
                        }
                    }

                    Err(error) => {
                        warn!(schedule = task_id, error = %diagnostic(sentence(error.to_string())), "Schedule history could not be read for rotation.");
                    }
                }
            }

            Ok(_) => {}

            Err(error) => {
                warn!(schedule = task_id, error = %diagnostic(sentence(error.to_string())), "Schedule history size could not be checked.");
            }
        },

        Err(error) => {
            warn!(schedule = task_id, error = %diagnostic(sentence(error.to_string())), "Schedule history could not be written.");
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ScheduleReportOutcome {
    Delivered,
    Retry,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn report_scheduled_result(
    home: &Path,
    task: &serde_json::Value,
    task_id: u64,
    run_id: Option<u64>,
    finished_at: Option<u64>,
    status: &str,
    text: &str,
    sessions: &Arc<Mutex<state::Store>>,
) -> ScheduleReportOutcome {
    let mut store = match sessions.lock() {
        Ok(store) => store,
        Err(_) => return ScheduleReportOutcome::Retry,
    };

    match schedules::publish(home, task, task_id, run_id, finished_at, status, text, &mut store) {
        Ok(()) => ScheduleReportOutcome::Delivered,

        Err(error) => {
            warn!(schedule = task_id, error = %diagnostic(sentence(error.to_string())), "Schedule result remains pending delivery publication.");
            ScheduleReportOutcome::Retry
        }
    }
}
