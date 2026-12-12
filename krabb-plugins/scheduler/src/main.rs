#![forbid(unsafe_code)]

mod access;
mod cron;
mod storage;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use krabb_core::{
    plugin::serve_with,
    types::{Capability, Hello, Protocol, Request, Response},
};

use cron::{next, validate_cron, validate_zone};
use krabb_file::{load as load_file, save as save_file};

#[cfg(test)]
use cron::{CronSchedule, parse_field, timezone};

use storage::*;

use serde_json::json;

const LIMIT: usize = 1_000;
const LIST_PAGE_SIZE: usize = 20;
const REPORT_PAGE_SIZE: usize = 20;
const CONTEXT_LIMIT: usize = 16 * 1024;
const TEXT_LIMIT: usize = 256 * 1024;
const BYTE_LIMIT: usize = 32 * 1024 * 1024;
const FRAME_HEADROOM: usize = 64 * 1024;

#[derive(Clone, serde::Deserialize, serde::Serialize)]
struct Task {
    #[serde(default)]
    name: String,
    text: Arc<str>,
    delay: u64,
    #[serde(default)]
    due: u64,
    #[serde(default)]
    repeat: u64,
    #[serde(default)]
    cron: Option<String>,
    #[serde(default = "zone")]
    zone: String,
    #[serde(default = "pending")]
    status: String,
    #[serde(default)]
    context: Arc<serde_json::Value>,
    #[serde(default)]
    last_result: Option<String>,
    #[serde(default)]
    last_outcome: Option<String>,
    #[serde(default = "skip_missed")]
    missed: String,
    #[serde(default = "pause_failure")]
    on_failure: String,
    #[serde(default)]
    replay_count: u8,
    #[serde(default)]
    retries: u8,
    #[serde(default)]
    attempts: u8,
    #[serde(default)]
    retry_at: Option<u64>,
    #[serde(default)]
    manual_run: bool,
    #[serde(default)]
    manual_retry: bool,
    #[serde(default)]
    manual_origin: bool,
    #[serde(default)]
    cancel_requested: bool,
    #[serde(default)]
    pause_requested: bool,
    #[serde(default)]
    run_id: Option<u64>,
    #[serde(default)]
    finished_run_id: Option<u64>,
    #[serde(default)]
    finish_result: Option<serde_json::Value>,
    #[serde(default)]
    report_pending: bool,
    #[serde(default)]
    imported_timer_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    claim: Option<Claim>,
}

/// What a claim changed, so `release` can undo a claim the host never received.
#[derive(Clone, serde::Deserialize, serde::Serialize)]
struct Claim {
    manual_run: bool,
    manual_retry: bool,
    manual_origin: bool,
    retry_at: Option<u64>,
    attempts: u8,
    replay_count: u8,
}

type Tasks = BTreeMap<u64, Arc<Task>>;

impl Task {
    fn ready_for_claim_at(&self, at: u64) -> bool {
        self.status == "active"
            && !self.report_pending
            && (self.manual_run || self.retry_at.map_or(self.due <= at, |retry_at| retry_at <= at))
    }
}

fn pending() -> String {
    "pending".into()
}

fn skip_missed() -> String {
    "skip".into()
}

fn pause_failure() -> String {
    "pause".into()
}

fn schedule_name() -> String {
    const ADJECTIVES: &[&str] = &[
        "bouncy", "cheeky", "cosmic", "cranky", "dizzy", "fluffy", "funky", "goofy", "grumpy",
        "jazzy", "jolly", "loopy", "mighty", "mushy", "noisy", "odd", "peppy", "quirky", "sleepy",
        "snazzy", "spicy", "squishy", "wobbly", "zippy",
    ];

    const CREATURES: &[&str] = &[
        "alpaca", "badger", "capybara", "krabb", "duck", "ferret", "gecko", "goose", "hamster",
        "kiwi", "lemur", "lobster", "meerkat", "narwhal", "otter", "panda", "penguin", "puffin",
        "raccoon", "seal", "shrew", "sloth", "squid", "walrus",
    ];

    let mut random = [0_u8; 2];

    if getrandom::fill(&mut random).is_err() {
        return "wobbly-walrus".into();
    }

    format!(
        "{}-{}",
        ADJECTIVES[usize::from(random[0]) % ADJECTIVES.len()],
        CREATURES[usize::from(random[1]) % CREATURES.len()]
    )
}

fn valid_schedule_name(name: &str) -> bool {
    let mut characters = name.bytes();

    name.len() <= 80
        && characters.next().is_some_and(|character| character.is_ascii_alphanumeric())
        && characters.all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, b'-' | b'_' | b'.')
        })
}

fn unique_schedule_name(names: &BTreeSet<String>) -> String {
    for _ in 0..32 {
        let name = schedule_name();

        if !names.contains(&name) {
            return name;
        }
    }

    let base = schedule_name();
    let mut suffix = 2;

    loop {
        let name = format!("{base}-{suffix}");

        if !names.contains(&name) {
            return name;
        }

        suffix += 1;
    }
}

fn normalize_schedule_names(tasks: &mut Tasks) -> bool {
    let mut names = BTreeSet::new();
    let mut changed = false;

    for shared_task in tasks.values_mut() {
        let task = Arc::make_mut(shared_task);

        if !valid_schedule_name(&task.name) || names.contains(&task.name) {
            task.name = unique_schedule_name(&names);
            changed = true;
        }

        names.insert(task.name.clone());
    }

    changed
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    krabb_log::run_plugin("scheduler", plugin_main()).await
}

async fn plugin_main() -> krabb_core::Result<()> {
    prepare_state_directory(path().as_deref())?;

    let tasks = load()?;
    let recovered = Arc::new(AtomicBool::new(false));

    serve_with(
        Hello {
            formats: vec![],
            protocol: Protocol::CURRENT,
            id: "scheduler".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            capabilities: vec![Capability::Scheduler],
            commands: vec![],
        },
        move |request| {
            let tasks = Arc::clone(&tasks);
            let recovered = Arc::clone(&recovered);

            async move { gated(&tasks, &recovered, request, path().as_deref()).await }
        },
    )
    .await
}

#[cfg(test)]
async fn call(tasks: &Arc<Mutex<Tasks>>, request: Request) -> krabb_core::Result<Option<Response>> {
    call_at(tasks, request, path().as_deref()).await
}

/// Answers REQUEST, but hands out no work until this process has recovered the runs an
/// earlier one left running, so a restart never claims a run twice or loses one.
async fn gated(
    tasks: &Arc<Mutex<Tasks>>,
    recovered: &AtomicBool,
    request: Request,
    location: Option<&Path>,
) -> krabb_core::Result<Option<Response>> {
    let method = match &request {
        Request::Call { method, .. } => method.clone(),
        Request::Note { .. } => String::new(),
    };

    if let Request::Call { id, .. } = &request
        && method == "claim"
        && !recovered.load(Ordering::Acquire)
    {
        return checked_response(*id, json!({"item": null, "recover": true})).map(Some);
    }

    let response = call_at(tasks, request, location).await?;

    if method == "recover" && response.as_ref().is_some_and(|response| response.error.is_none()) {
        recovered.store(true, Ordering::Release);
    }

    Ok(response)
}

async fn call_at(
    tasks: &Arc<Mutex<Tasks>>,
    request: Request,
    location: Option<&Path>,
) -> krabb_core::Result<Option<Response>> {
    let (id, method, params) = match request {
        Request::Call { id, method, params, .. } => (id, method, params),
        Request::Note { .. } => return Ok(None),
    };

    let caller = if method == "control" {
        Some(params.get("caller").filter(|value| value.is_object()).ok_or_else(|| {
            krabb_core::Error::Denied("Schedule control requires a trusted caller.".into())
        })?)
    } else {
        None
    };

    if let Some(caller) = caller {
        access::validate(caller)?;
    }

    let method = if caller.is_some() {
        match params["action"].as_str() {
            Some(
                action @ ("list" | "pause" | "resume" | "run" | "retry" | "remove" | "update"),
            ) => action,
            _ => return Err(krabb_core::Error::Denied("Invalid schedule control action.".into())),
        }
    } else {
        method.as_str()
    };

    let result = match method {
        "add" => {
            let id = params["id"]
                .as_u64()
                .ok_or_else(|| krabb_core::Error::Denied("add.id is required.".into()))?;
            let text = params["text"]
                .as_str()
                .ok_or_else(|| krabb_core::Error::Denied("add.text is required.".into()))?;

            if text.len() > TEXT_LIMIT {
                return Err(krabb_core::Error::Denied(
                    "Scheduler text must be smaller than 256 KiB.".into(),
                ));
            }

            if let Some(value) = params["context"].get("destinations") {
                let destinations: Vec<krabb_core::schedule::Destination> =
                    serde_json::from_value(value.clone())?;
                krabb_core::schedule::validate_destinations(&destinations)
                    .map_err(krabb_core::Error::Denied)?;

                if !params["context"]["message_destination"].is_null() {
                    return Err(krabb_core::Error::Denied(
                        "Choose destinations or message_destination, not both.".into(),
                    ));
                }
            }

            let tasks_guard = tasks
                .lock()
                .map_err(|_| krabb_core::Error::Denied("Scheduler lock is poisoned.".into()))?;
            let name = params
                .get("name")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    let names =
                        tasks_guard.values().map(|task| task.name.clone()).collect::<BTreeSet<_>>();
                    unique_schedule_name(&names)
                });

            if !valid_schedule_name(&name) {
                return Err(krabb_core::Error::Denied(
                    "Schedule names must start with a letter or number and contain only letters, numbers, hyphens, underscores, or dots (up to 80 characters).".into(),
                ));
            }

            if tasks_guard.values().any(|task| task.name == name) {
                return Err(krabb_core::Error::Denied(format!(
                    "A schedule named {name} already exists."
                )));
            }

            drop(tasks_guard);

            let context = params.get("context").cloned().unwrap_or_default();

            if serde_json::to_vec(&context)?.len() > CONTEXT_LIMIT {
                return Err(krabb_core::Error::Denied("Scheduler context exceeds 16 KiB.".into()));
            }

            let delay = params["delay"].as_u64().unwrap_or(0);
            let repeat = params["repeat"].as_u64().unwrap_or(0);
            let cron = params["cron"].as_str().map(str::to_owned);
            let at = params["at"].as_u64();
            let retries = params["retries"].as_u64().unwrap_or_default();
            let status = if params["activate"] == true { "active" } else { "pending" };

            if delay > 31_536_000 || repeat > 31_536_000 {
                return Err(krabb_core::Error::Denied(
                    "Scheduler delays and intervals cannot exceed one year.".into(),
                ));
            }

            if at.is_some() && cron.is_some() {
                return Err(krabb_core::Error::Denied(
                    "Choose either an exact run time or a recurring cron schedule.".into(),
                ));
            }

            if cron.is_some() && repeat > 0 {
                return Err(krabb_core::Error::Denied(
                    "Choose either a cron schedule or a fixed repeat interval.".into(),
                ));
            }

            if at.is_some_and(|value| value < now().saturating_add(5)) {
                return Err(krabb_core::Error::Denied(
                    "Exact scheduled times must be at least five seconds in the future.".into(),
                ));
            }

            if retries > 5 {
                return Err(krabb_core::Error::Denied(
                    "Scheduled tasks can be configured for at most five retries.".into(),
                ));
            }

            if let Some(value) = &cron {
                validate_cron(value)?;
            }

            let configured_zone = std::env::var("KRABB_TIMEZONE").ok();
            let zone =
                params["zone"].as_str().or(configured_zone.as_deref()).unwrap_or("UTC").to_owned();

            if cron.is_some() && params["zone"].as_str().is_none() && configured_zone.is_none() {
                return Err(krabb_core::Error::Denied("A timezone is required for cron schedules, so ask the user or configure scheduler.timezone.".into()));
            }

            validate_zone(&zone)?;
            let configured_missed = std::env::var("KRABB_MISSED_RUNS").ok();
            let missed = params["missed"]
                .as_str()
                .or(configured_missed.as_deref())
                .unwrap_or("skip")
                .to_owned();

            if !matches!(missed.as_str(), "skip" | "coalesce" | "replay") {
                return Err(krabb_core::Error::Denied(
                    "Missed-run policy must be skip, coalesce, or replay.".into(),
                ));
            }

            let on_failure = params["on_failure"].as_str().unwrap_or("pause").to_owned();

            if !matches!(on_failure.as_str(), "pause" | "continue") {
                return Err(krabb_core::Error::Denied(
                    "Failure policy must be pause or continue.".into(),
                ));
            }

            if on_failure == "continue" && cron.is_none() && repeat == 0 {
                return Err(krabb_core::Error::Denied(
                    "Failure policy continue requires a recurring schedule.".into(),
                ));
            }

            let due = if let Some(at) = at {
                at
            } else {
                cron.as_deref().map_or_else(
                    || Ok(now().saturating_add(delay)),
                    |value| next(value, &zone, now()),
                )?
            };

            let previous = {
                let mut tasks = tasks
                    .lock()
                    .map_err(|_| krabb_core::Error::Denied("Scheduler lock is poisoned.".into()))?;

                if tasks.contains_key(&id) {
                    return Err(krabb_core::Error::Denied(format!(
                        "Schedule ID {id} already exists."
                    )));
                }

                if tasks.values().any(|task| task.name == name) {
                    return Err(krabb_core::Error::Denied(format!(
                        "A schedule named {name} already exists."
                    )));
                }

                if tasks.len() >= LIMIT {
                    return Err(krabb_core::Error::Denied(format!(
                        "The scheduler already has {LIMIT} tasks, so remove one before adding another."
                    )));
                }

                let previous = tasks.clone();
                tasks.insert(
                    id,
                    Arc::new(Task {
                        name: name.clone(),
                        text: Arc::from(text),
                        delay,
                        due,
                        repeat,
                        cron: cron.clone(),
                        zone: zone.clone(),
                        status: status.into(),
                        context: Arc::new(context),
                        last_result: None,
                        last_outcome: None,
                        missed,
                        on_failure: on_failure.clone(),
                        replay_count: 0,
                        retries: retries as u8,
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

                previous
            };

            if let Err(error) = persist_at(location, tasks) {
                if let Ok(mut tasks) = tasks.lock() {
                    *tasks = previous;
                }

                return Err(error);
            }

            json!({"id": id, "name": name, "due": due, "cron": cron, "repeat": repeat, "zone": zone, "retries": retries, "on_failure": on_failure, "status": status})
        }

        "update" => {
            if params["approved"] != true {
                return Err(krabb_core::Error::Denied(
                    "Destination changes require approval.".into(),
                ));
            }

            let id = params["id"]
                .as_u64()
                .ok_or_else(|| krabb_core::Error::Denied("id is required.".into()))?;

            let destinations: Vec<krabb_core::schedule::Destination> =
                serde_json::from_value(params["destinations"].clone())?;

            krabb_core::schedule::validate_destinations(&destinations)
                .map_err(krabb_core::Error::Denied)?;

            let mut tasks = tasks
                .lock()
                .map_err(|_| krabb_core::Error::Denied("Scheduler lock is poisoned.".into()))?;

            let current = tasks
                .get(&id)
                .ok_or_else(|| krabb_core::Error::Denied("Scheduled task was not found.".into()))?;

            authorize_control(current, caller)?;

            if current.status == "running" || current.report_pending {
                return Err(krabb_core::Error::Denied(
                    "Wait for the current run and its report before changing destinations.".into(),
                ));
            }

            let mut next = tasks.clone();
            let task = Arc::make_mut(next.get_mut(&id).expect("task was checked"));

            let context = Arc::make_mut(&mut task.context);

            if !context.is_object() {
                *context = json!({});
            }

            context["destinations"] = serde_json::to_value(&destinations)?;
            context.as_object_mut().expect("context is an object").remove("message_destination");
            let result = json!({"id":id,"status":task.status,"destinations":destinations});
            persist_locked_at(location, &next)?;
            *tasks = next;
            result
        }

        "receipt" => {
            let task_id = params["id"]
                .as_u64()
                .ok_or_else(|| krabb_core::Error::Denied("receipt.id is required.".into()))?;

            let run_id = params["run_id"]
                .as_u64()
                .ok_or_else(|| krabb_core::Error::Denied("receipt.run_id is required.".into()))?;

            let tasks = tasks
                .lock()
                .map_err(|_| krabb_core::Error::Denied("Scheduler lock is poisoned.".into()))?;

            let reported = tasks.get(&task_id).is_none_or(|task| {
                task.finished_run_id.is_some_and(|finished| {
                    finished > run_id || (finished == run_id && !task.report_pending)
                })
            });

            json!({"reported":reported})
        }

        "reports" => {
            let tasks = tasks
                .lock()
                .map_err(|_| krabb_core::Error::Denied("Scheduler lock is poisoned.".into()))?;
            let after = params["after"].as_u64();
            let items = tasks
                .iter()
                .filter(|(task_id, task)| {
                    task.report_pending && after.is_none_or(|after| **task_id > after)
                })
                .take(REPORT_PAGE_SIZE)
                .map(|(task_id, task)| {
                    json!({
                        "id": task_id,
                        "name": task.name,
                        "run_id": task.finished_run_id,
                        "context": task.context,
                        "result": task.last_result,
                        "finish": task.finish_result
                    })
                })
                .collect::<Vec<_>>();

            json!({"items": items})
        }

        "report" => {
            let task_id = params["id"]
                .as_u64()
                .ok_or_else(|| krabb_core::Error::Denied("report.id is required.".into()))?;
            let run_id = params["run_id"]
                .as_u64()
                .ok_or_else(|| krabb_core::Error::Denied("report.run_id is required.".into()))?;
            let mut tasks = tasks
                .lock()
                .map_err(|_| krabb_core::Error::Denied("Scheduler lock is poisoned.".into()))?;
            let Some(task) = tasks.get(&task_id) else {
                return Err(krabb_core::Error::Denied("Scheduled task was not found.".into()));
            };

            if task.finished_run_id != Some(run_id) {
                return Err(krabb_core::Error::Denied(
                    "report.run_id does not match the finished execution.".into(),
                ));
            }

            if !task.report_pending {
                return Ok(Some(checked_response(id, json!({"id": task_id, "reported": true}))?));
            }

            let mut next_tasks = tasks.clone();
            let task = next_tasks
                .get_mut(&task_id)
                .ok_or_else(|| krabb_core::Error::Denied("Scheduled task was not found.".into()))?;
            let task = Arc::make_mut(task);
            task.report_pending = false;
            persist_locked_at(location, &next_tasks)?;
            *tasks = next_tasks;
            json!({"id": task_id, "reported": true})
        }

        "list" => {
            let tasks = tasks
                .lock()
                .map_err(|_| krabb_core::Error::Denied("Scheduler lock is poisoned.".into()))?;
            let page = params["page"].as_u64().unwrap_or(1);

            if page == 0 {
                return Err(krabb_core::Error::Denied("List page must be at least 1.".into()));
            }

            let visible = tasks
                .iter()
                .filter(|(_, task)| authorize_control(task, caller).is_ok())
                .collect::<Vec<_>>();
            let total = visible.len();
            let pages = total.max(1).div_ceil(LIST_PAGE_SIZE);

            if page > pages as u64 {
                return Err(krabb_core::Error::Denied(format!(
                    "List page {page} is outside the available range 1–{pages}."
                )));
            }

            let start = (page as usize - 1).saturating_mul(LIST_PAGE_SIZE);
            let items = visible
                .into_iter()
                .skip(start)
                .take(LIST_PAGE_SIZE)
                .map(|(id, task)| {
                    json!({
                        "id": id,
                        "name": if task.name.is_empty() {
                            format!("schedule-{id}")
                        } else {
                            task.name.clone()
                        },

                        "text": task.text.chars().take(1_000).collect::<String>(),
                        "delay": task.delay,
                        "due": task.due,
                        "repeat": task.repeat,
                        "cron": task.cron,
                        "zone": task.zone,
                        "status": task.status,
                        "pause_requested": task.pause_requested,
                        "last_outcome": task.last_outcome,
                        "context": task.context,
                        "missed": task.missed,
                        "on_failure": task.on_failure,
                        "retries": task.retries,
                        "attempts": task.attempts,
                        "retry_at": task.retry_at,
                        "run_requested": task.manual_run,
                    })
                })
                .collect::<Vec<_>>();
            let from = if total == 0 { 0 } else { start + 1 };

            let to = start + items.len();

            json!({"items": items, "total": total, "page": page, "pages": pages, "from": from, "to": to})
        }

        "claim" => {
            let at = params["at"].as_u64().unwrap_or_else(now);
            let since = params["since"].as_u64().unwrap_or_default();
            let mut tasks = tasks
                .lock()
                .map_err(|_| krabb_core::Error::Denied("Scheduler lock is poisoned.".into()))?;
            let due = tasks
                .iter()
                .filter(|(_, task)| task.ready_for_claim_at(at))
                .min_by_key(|(_, task)| task.due)
                .map(|(id, task)| (*id, task.clone()));

            let Some((task_id, task)) = due else {
                return checked_response(id, json!({"item": null})).map(Some);
            };

            let mut next_tasks = tasks.clone();
            let run_id = params["lease"].as_u64().unwrap_or(id);
            let scheduled_run = !task.manual_run && task.retry_at.is_none() && !task.manual_retry;
            let was_missed = scheduled_run && since > 0 && task.due < since;
            let was_overdue = scheduled_run && task.due < at;
            let was_retry = task.retry_at.is_some() || task.manual_retry;
            let manual_origin = task.manual_origin || (task.manual_run && !task.manual_retry);
            let replay_exhausted =
                scheduled_run && task.missed == "replay" && task.replay_count >= 5;

            if (was_missed && task.missed == "skip") || replay_exhausted {
                let report_run_id = params["lease"].as_u64().unwrap_or(id);
                let result = "Missed occurrence skipped because the daemon was offline.";

                if task.cron.is_some() || task.repeat > 0 {
                    let next_due = task.cron.as_deref().map_or_else(
                        || Ok(at.saturating_add(task.repeat)),
                        |cron| next(cron, &task.zone, at),
                    )?;
                    let current = next_tasks.get_mut(&task_id).ok_or_else(|| {
                        krabb_core::Error::Denied("Scheduled task was not found.".into())
                    })?;
                    let current = Arc::make_mut(current);
                    current.due = next_due;
                    current.replay_count = 0;
                    current.last_result = Some(result.into());
                    current.last_outcome = Some("skipped".into());
                } else {
                    let current = next_tasks.get_mut(&task_id).ok_or_else(|| {
                        krabb_core::Error::Denied("Scheduled task was not found.".into())
                    })?;
                    let current = Arc::make_mut(current);
                    current.status = "skipped".into();
                    current.last_result = Some(result.into());
                    current.last_outcome = Some("skipped".into());
                }

                let current = next_tasks.get_mut(&task_id).ok_or_else(|| {
                    krabb_core::Error::Denied("Scheduled task was not found.".into())
                })?;
                let current = Arc::make_mut(current);
                current.finished_run_id = Some(report_run_id);
                current.finish_result = Some(json!({
                    "status": "skipped",
                    "success": false,
                    "finished_at": at,
                    "scheduled_for": task.due,
                    "result": result
                }));
                current.report_pending = true;

                let response = checked_response(
                    id,
                    json!({"item": {"id": task_id, "name": task.name, "text": task.text, "context": task.context, "scheduled_for": task.due, "skipped_at": at, "run_id": report_run_id, "skipped": true, "missed": task.missed}}),
                )?;
                persist_locked_at(location, &next_tasks)?;
                *tasks = next_tasks;
                return Ok(Some(response));
            }

            if let Some(current) = next_tasks.get_mut(&task_id) {
                let current = Arc::make_mut(current);
                current.claim = Some(Claim {
                    manual_run: current.manual_run,
                    manual_retry: current.manual_retry,
                    manual_origin: current.manual_origin,
                    retry_at: current.retry_at,
                    attempts: current.attempts,
                    replay_count: current.replay_count,
                });

                current.status = "running".into();
                current.run_id = Some(run_id);
                current.manual_origin |= current.manual_run && !current.manual_retry;
                current.manual_run = false;
                current.manual_retry = false;
                current.retry_at = None;
                current.attempts = current.attempts.saturating_add(1);

                if was_overdue && current.missed == "replay" {
                    current.replay_count = current.replay_count.saturating_add(1);
                }
            }

            let response = checked_response(
                id,
                json!({"item": {"id": task_id, "name": task.name, "text": task.text, "zone": task.zone, "cron": task.cron, "repeat": task.repeat, "context": task.context, "scheduled_for": task.due, "missed": task.missed, "manual": manual_origin, "retry": was_retry, "attempt": task.attempts.saturating_add(1), "run_id": run_id}}),
            )?;
            persist_locked_at(location, &next_tasks)?;
            *tasks = next_tasks;
            return Ok(Some(response));
        }

        "finish" => {
            let task_id = params["id"]
                .as_u64()
                .ok_or_else(|| krabb_core::Error::Denied("finish.id is required.".into()))?;
            let success = params["success"].as_bool().unwrap_or(false);
            let result = params["result"].as_str().unwrap_or_default();
            let mut tasks = tasks
                .lock()
                .map_err(|_| krabb_core::Error::Denied("Scheduler lock is poisoned.".into()))?;
            let Some(current) = tasks.get(&task_id) else {
                return Err(krabb_core::Error::Denied("Scheduled task was not found.".into()));
            };

            let run_id = params["run_id"]
                .as_u64()
                .or(current.run_id)
                .ok_or_else(|| krabb_core::Error::Denied("finish.run_id is required.".into()))?;

            if current.finished_run_id == Some(run_id)
                && let Some(result) = current.finish_result.clone()
            {
                return checked_response(id, result).map(Some);
            }

            if current.status != "running" {
                return Err(krabb_core::Error::Denied("Scheduled task is not running.".into()));
            }

            if current.run_id != Some(run_id) {
                return Err(krabb_core::Error::Denied(
                    "finish.run_id does not match the active execution.".into(),
                ));
            }

            let mut next_tasks = tasks.clone();
            let task = next_tasks
                .get_mut(&task_id)
                .ok_or_else(|| krabb_core::Error::Denied("Scheduled task was not found.".into()))?;
            let task = Arc::make_mut(task);

            task.last_result = Some(result.chars().take(2_000).collect());

            let manual_run = params["manual"].as_bool().unwrap_or(false);
            let cancelled = task.cancel_requested || params["cancelled"] == true;
            let pause_requested = task.pause_requested || params["pause"] == true;
            let scheduled_for = task.due;

            if cancelled {
                task.status = "cancelled".into();
                task.pause_requested = false;
            } else if pause_requested {
                task.status = "paused".into();
                task.retry_at = None;
                task.manual_run = false;
                task.manual_retry = false;
                task.pause_requested = false;
            } else if success && (task.cron.is_some() || task.repeat > 0) {
                let current_time = now();

                if !manual_run {
                    let next_due = task.cron.as_deref().map_or_else(
                        || Ok(task.due.saturating_add(task.repeat)),
                        |cron| next(cron, &task.zone, task.due),
                    )?;
                    task.due = if task.missed == "replay" && next_due <= current_time {
                        if task.replay_count < 5 {
                            next_due
                        } else {
                            task.replay_count = 0;
                            task.cron.as_deref().map_or_else(
                                || Ok(current_time.saturating_add(task.repeat)),
                                |cron| next(cron, &task.zone, current_time),
                            )?
                        }
                    } else {
                        task.replay_count = 0;
                        task.cron.as_deref().map_or_else(
                            || Ok(current_time.saturating_add(task.repeat)),
                            |cron| next(cron, &task.zone, current_time),
                        )?
                    };
                } else if task.due <= current_time {
                    task.replay_count = 0;
                    task.due = task.cron.as_deref().map_or_else(
                        || Ok(current_time.saturating_add(task.repeat)),
                        |cron| next(cron, &task.zone, current_time),
                    )?;
                }

                task.status = "active".into();
                task.attempts = 0;
                task.retry_at = None;
                task.manual_run = false;
                task.manual_origin = false;
            } else if success {
                task.status = "completed".into();
            } else if task.attempts <= task.retries {
                let backoff = 5_u64.saturating_mul(1_u64 << task.attempts.saturating_sub(1).min(6));
                task.retry_at = Some(now().saturating_add(backoff));
                task.status = "active".into();
                task.manual_run = false;
            } else if task.on_failure == "continue" && (task.cron.is_some() || task.repeat > 0) {
                let current_time = now();
                task.due = task.cron.as_deref().map_or_else(
                    || Ok(current_time.saturating_add(task.repeat)),
                    |cron| next(cron, &task.zone, current_time),
                )?;
                task.replay_count = 0;
                task.status = "active".into();
                task.attempts = 0;
                task.retry_at = None;
                task.manual_run = false;
                task.manual_retry = false;
                task.manual_origin = false;
            } else {
                task.status = "paused".into();
                task.retry_at = None;
                task.manual_run = false;
            }

            let status = task.status.clone();
            task.last_outcome = Some(
                if cancelled {
                    "cancelled"
                } else if success {
                    "completed"
                } else if status == "active" && task.retry_at.is_some() {
                    "retrying"
                } else if status == "active" {
                    "continuing"
                } else {
                    "failed"
                }
                .into(),
            );
            let result = json!({
                "finished": true,
                "status": status,
                "due": task.due,
                "scheduled_for": scheduled_for,
                "retry_at": task.retry_at,
                "attempts": task.attempts,
                "retries": task.retries,
                "on_failure": task.on_failure,
                "success": success,
                "cancelled": cancelled,
                "finished_at": now(),
                "manual": manual_run,
                "retry": params["retry"] == true,
                "attempt": task.attempts,
                "missed": task.missed,
                "scheduled_for": scheduled_for,
                "result": result
            });

            task.finished_run_id = Some(run_id);
            task.finish_result = Some(result.clone());
            task.report_pending = true;

            persist_locked_at(location, &next_tasks)?;
            *tasks = next_tasks;
            result
        }

        "cancelled" => {
            let task_id = params["id"]
                .as_u64()
                .ok_or_else(|| krabb_core::Error::Denied("id is required.".into()))?;
            let tasks = tasks
                .lock()
                .map_err(|_| krabb_core::Error::Denied("Scheduler lock is poisoned.".into()))?;
            json!({"cancelled": tasks.get(&task_id).is_some_and(|task| task.cancel_requested)})
        }

        "approve" | "pause" | "resume" | "run" | "retry" => {
            let task_id = params["id"]
                .as_u64()
                .ok_or_else(|| krabb_core::Error::Denied("id is required.".into()))?;
            let mut tasks = tasks
                .lock()
                .map_err(|_| krabb_core::Error::Denied("Scheduler lock is poisoned.".into()))?;
            let Some(current) = tasks.get(&task_id) else {
                return Err(krabb_core::Error::Denied("Scheduled task was not found.".into()));
            };

            authorize_control(current, caller)?;

            let status = match method {
                "approve" if current.status == "pending" => "active",
                "pause" if current.status == "active" => "paused",
                "pause" if current.status == "running" => "running",
                "resume" if current.status == "paused" => "active",

                "run" if matches!(current.status.as_str(), "active" | "completed" | "skipped") => {
                    "active"
                }

                "retry" if matches!(current.status.as_str(), "paused" | "skipped") => "active",

                "approve" => {
                    return Err(krabb_core::Error::Denied(
                        "Only pending tasks can be approved.".into(),
                    ));
                }

                "pause" => {
                    return Err(krabb_core::Error::Denied(
                        "Only active or running tasks can be paused.".into(),
                    ));
                }

                "run" => {
                    return Err(krabb_core::Error::Denied(
                        "Only active schedules or completed and skipped one-time tasks can be run now."
                            .into(),
                    ));
                }

                "retry" => {
                    return Err(krabb_core::Error::Denied(
                        "Only paused or skipped schedules can be retried.".into(),
                    ));
                }

                _ => {
                    return Err(krabb_core::Error::Denied(
                        "Only paused tasks can be resumed.".into(),
                    ));
                }
            };

            let mut next_tasks = tasks.clone();
            let task = next_tasks
                .get_mut(&task_id)
                .ok_or_else(|| krabb_core::Error::Denied("Scheduled task was not found.".into()))?;
            let task = Arc::make_mut(task);

            match method {
                "run" => {
                    task.manual_run = true;
                    task.manual_retry = false;
                    task.manual_origin = true;
                    task.cancel_requested = false;
                    task.retry_at = None;
                    task.attempts = 0;
                    task.pause_requested = false;
                }

                "retry" => {
                    task.manual_run = true;
                    task.manual_retry = true;
                    task.cancel_requested = false;
                    task.retry_at = None;
                    task.attempts = 0;
                    task.pause_requested = false;
                }

                "resume" => {
                    task.attempts = 0;
                    task.retry_at = None;
                    task.manual_run = false;
                    task.manual_retry = false;
                    task.manual_origin = false;
                    task.cancel_requested = false;
                    task.pause_requested = false;
                }

                "pause" => {
                    if current.status == "running" {
                        task.pause_requested = true;
                    } else {
                        task.attempts = 0;
                        task.retry_at = None;
                        task.manual_run = false;
                        task.manual_retry = false;
                        task.manual_origin = false;
                        task.pause_requested = false;
                    }
                }

                _ => {}
            }

            task.status = status.into();
            let pause_requested = task.pause_requested;
            persist_locked_at(location, &next_tasks)?;
            *tasks = next_tasks;
            json!({"id": task_id, "status": status, "pause_requested": pause_requested})
        }

        "recover" => {
            let active = params["active"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(serde_json::Value::as_u64)
                .collect::<BTreeSet<_>>();
            let mut tasks = tasks
                .lock()
                .map_err(|_| krabb_core::Error::Denied("Scheduler lock is poisoned.".into()))?;
            let mut next_tasks = tasks.clone();
            let mut recovered = 0;
            let mut cancelled = 0;

            next_tasks.retain(|id, task| match task.status.as_str() {
                "running" if !active.contains(id) => {
                    recovered += 1;

                    if task.cancel_requested {
                        cancelled += 1;
                        return false;
                    }

                    let task = Arc::make_mut(task);
                    task.status = "paused".into();
                    task.retry_at = None;
                    task.manual_run = false;
                    task.manual_retry = false;
                    task.cancel_requested = false;
                    task.pause_requested = false;
                    task.last_result =
                        Some("Execution was interrupted, so review it before resuming.".into());
                    task.last_outcome = Some("failed".into());
                    let run_id = task.run_id.take().unwrap_or(*id);
                    task.finished_run_id = Some(run_id);
                    task.finish_result = Some(json!({
                        "finished": true,
                        "status": "paused",
                        "success": false,
                        "cancelled": false,
                        "finished_at": now(),
                        "scheduled_for": task.due,
                        "result": task.last_result
                    }));
                    task.report_pending = true;
                    true
                }

                _ => true,
            });

            if recovered > 0 || cancelled > 0 {
                persist_locked_at(location, &next_tasks)?;
                *tasks = next_tasks;
            }

            json!({"recovered": recovered, "cancelled": cancelled})
        }

        "due" => {
            let at = params["at"].as_u64().unwrap_or_else(now);
            let tasks = tasks
                .lock()
                .map_err(|_| krabb_core::Error::Denied("Scheduler lock is poisoned.".into()))?;
            json!({"items": tasks.iter().filter(|(_, task)| task.status == "active" && task.due <= at).map(|(id, task)| json!({"id": id, "text": task.text, "due": task.due})).collect::<Vec<_>>()})
        }

        "release" => {
            let lease = params["lease"]
                .as_u64()
                .ok_or_else(|| krabb_core::Error::Denied("release.lease is required.".into()))?;
            let mut tasks = tasks
                .lock()
                .map_err(|_| krabb_core::Error::Denied("Scheduler lock is poisoned.".into()))?;
            let mut next_tasks = tasks.clone();
            let mut released = false;

            for task in next_tasks.values_mut() {
                if task.status != "running" || task.run_id != Some(lease) {
                    continue;
                }

                let task = Arc::make_mut(task);
                let Some(claim) = task.claim.take() else {
                    continue;
                };

                task.status = "active".into();
                task.run_id = None;
                task.manual_run = claim.manual_run;
                task.manual_retry = claim.manual_retry;
                task.manual_origin = claim.manual_origin;
                task.retry_at = claim.retry_at;
                task.attempts = claim.attempts;
                task.replay_count = claim.replay_count;
                released = true;
            }

            if released {
                persist_locked_at(location, &next_tasks)?;
                *tasks = next_tasks;
            }

            json!({"released": released})
        }

        "remove" => {
            let id = params["id"]
                .as_u64()
                .ok_or_else(|| krabb_core::Error::Denied("remove.id is required.".into()))?;
            let mut tasks = tasks
                .lock()
                .map_err(|_| krabb_core::Error::Denied("Scheduler lock is poisoned.".into()))?;

            if let Some(task) = tasks.get(&id) {
                authorize_control(task, caller)?;
            }

            let mut next_tasks = tasks.clone();
            let cancel_requested = if let Some(task) = next_tasks.get_mut(&id)
                && task.status == "running"
            {
                Arc::make_mut(task).cancel_requested = true;
                true
            } else {
                false
            };

            let deleted = !cancel_requested && next_tasks.remove(&id).is_some();

            persist_locked_at(location, &next_tasks)?;
            *tasks = next_tasks;

            if cancel_requested {
                json!({"deleted": false, "cancel_requested": true})
            } else {
                json!({"deleted": deleted})
            }
        }

        _ => return Ok(None),
    };

    let response = checked_response(id, result)?;

    Ok(Some(response))
}

fn authorize_control(task: &Task, caller: Option<&serde_json::Value>) -> krabb_core::Result<()> {
    access::authorize(&task.context["origin"], caller)
}

fn checked_response(id: u64, result: serde_json::Value) -> krabb_core::Result<Response> {
    let response = Response::ok(id, result);

    if serde_json::to_vec(&response)?.len().saturating_add(1 + FRAME_HEADROOM)
        > krabb_core::jsonl::MAX
    {
        return Err(krabb_core::Error::Denied(
            "Scheduler response exceeds the protocol frame limit.".into(),
        ));
    }

    Ok(response)
}

fn zone() -> String {
    "UTC".into()
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |value| value.as_secs())
}

#[cfg(test)]
mod tests;
