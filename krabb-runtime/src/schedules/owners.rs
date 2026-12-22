//! Each schedule belongs to the scheduler that holds it: lists merge across every scheduler,
//! and controls reach the owner.

use super::*;

/// Pages searched in each scheduler for a schedule, by its ID or its name.
const OWNER_PAGES: u64 = 64;

/// How long finding a schedule, or the scheduler that holds it, may take in all, so one
/// scheduler that reports endless pages cannot stall the turn.
const OWNER_LIMIT: std::time::Duration = std::time::Duration::from_secs(10);
const OWNER_CALL: std::time::Duration = std::time::Duration::from_secs(5);

/// Joins one list page from each scheduler; every item names the scheduler that holds it.
pub(crate) fn merge(pages: Vec<(String, Value)>) -> Value {
    let mut items = Vec::new();
    let mut total = 0_u64;
    let mut count = 0_u64;
    let mut skipped = 0_u64;
    let mut page = 1;

    for (scheduler, value) in pages {
        total = total.saturating_add(value["total"].as_u64().unwrap_or_default());
        count = count.max(value["pages"].as_u64().unwrap_or(1));
        page = value["page"].as_u64().unwrap_or(page);
        skipped = skipped.saturating_add(value["from"].as_u64().unwrap_or(1).saturating_sub(1));

        for item in value["items"].as_array().into_iter().flatten() {
            let mut item = item.clone();

            item["scheduler"] = scheduler.as_str().into();
            items.push(item);
        }
    }

    let from = if items.is_empty() { 0 } else { skipped + 1 };

    let to = skipped + items.len() as u64;

    serde_json::json!({
        "items": items, "total": total, "page": page, "pages": count.max(1), "from": from, "to": to,
    })
}

/// Lists one page from every scheduler through `method`, `list` or a caller's `control`. One
/// scheduler answers as it always has; with more, a page beyond one's range only drops it.
pub(crate) async fn list(
    plugins: &Plugins,
    id: u64,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    let members = plugins.members(&Capability::Scheduler).await;

    if members.also.is_empty() {
        let (_, scheduler) = members.primary.ok_or("The scheduler plugin is not installed.")?;

        return answer(&scheduler, id, method, params, false).await;
    }

    let mut pages = Vec::new();
    let mut failure = None;

    for (scheduler_id, scheduler) in members.all() {
        let additional =
            members.primary.as_ref().is_none_or(|(primary, _)| primary != scheduler_id);

        match answer(scheduler, id, method, params.clone(), additional).await {
            Ok(value) => pages.push((scheduler_id.clone(), value)),
            Err(error) => failure = Some(error),
        }
    }

    match (pages.is_empty(), failure) {
        (true, Some(error)) => Err(error),
        _ => Ok(merge(pages)),
    }
}

/// The scheduler holding schedule `id`, or the primary when none lists it.
pub(crate) async fn owner(plugins: &Plugins, id: u64) -> Option<(String, Arc<Live>)> {
    let members = plugins.members(&Capability::Scheduler).await;

    if members.also.is_empty() {
        return members.primary;
    }

    // A deadline between pages, rather than cutting a call short, so no answer is left
    // waiting on a plugin's pipe.
    let deadline = tokio::time::Instant::now() + OWNER_LIMIT;
    let mut holders = Vec::new();

    for (scheduler_id, scheduler) in members.all() {
        let additional =
            members.primary.as_ref().is_none_or(|(primary, _)| primary != scheduler_id);

        if holds(scheduler, id, additional, deadline).await {
            holders.push((scheduler_id.clone(), Arc::clone(scheduler)));
        }
    }

    chosen(holders, members.primary)
}

/// The scheduler a control for an ID reaches among the schedulers holding it. Schedule IDs are
/// only unique within one scheduler, so when several hold it the primary wins, and among
/// additional ones alone none does, so a control never lands on a schedule no one meant.
fn chosen<T>(holders: Vec<(String, T)>, primary: Option<(String, T)>) -> Option<(String, T)> {
    match holders.len() {
        0 => primary,
        1 => holders.into_iter().next(),

        _ => {
            let primary = primary?;

            holders.into_iter().find(|(id, _)| *id == primary.0)
        }
    }
}

/// The schedule SELECTOR names among those the CALLER can control: its name or its ID as
/// text, with the scheduler holding it and what to call it in a prompt. A selector two
/// schedules answer to, or a search some scheduler could not finish, is refused rather than
/// guessed.
pub(crate) async fn named(
    plugins: &Plugins,
    id: u64,
    caller: &Value,
    selector: &str,
) -> Result<(String, u64, String), String> {
    let selector = selector.trim();
    let number = selector.parse::<u64>().ok();
    let members = plugins.members(&Capability::Scheduler).await;

    if selector.is_empty() {
        return Err("Name the schedule, or give its ID.".into());
    }

    if members.primary.is_none() && members.also.is_empty() {
        return Err("The scheduler plugin is not installed.".into());
    }

    let deadline = tokio::time::Instant::now() + OWNER_LIMIT;
    let incomplete = || format!("Krabb could not search every schedule for {selector}.");
    let mut found = Vec::new();

    // Each scheduler is paged to its own end, since their page counts differ.
    for (scheduler_id, scheduler) in members.all() {
        let additional =
            members.primary.as_ref().is_none_or(|(primary, _)| primary != scheduler_id);

        for page in 1..=OWNER_PAGES {
            let params = serde_json::json!({"action": "list", "page": page, "caller": caller});
            let value = answer(scheduler, id, "control", params, additional).await?;

            for item in value["items"].as_array().into_iter().flatten() {
                let schedule = item["id"].as_u64();
                let matches = item["name"].as_str() == Some(selector) || number == schedule;

                if let (true, Some(schedule)) = (matches, schedule) {
                    found.push((scheduler_id.clone(), schedule, label(item, schedule, selector)));
                }
            }

            if page >= value["pages"].as_u64().unwrap_or(1) {
                break;
            }

            if page == OWNER_PAGES || tokio::time::Instant::now() >= deadline {
                return Err(incomplete());
            }
        }
    }

    match found.as_slice() {
        [schedule] => Ok(schedule.clone()),
        [] => Err(format!("No schedule {selector} was found.")),
        _ => Err(format!("Several schedules answer to {selector}; name one exactly.")),
    }
}

/// What a prompt calls schedule ID: its name, with the ID unless SELECTOR was that name, since
/// another schedule may share it.
fn label(item: &Value, id: u64, selector: &str) -> String {
    match item["name"].as_str().filter(|name| !name.is_empty()) {
        Some(name) if name == selector => name.into(),
        Some(name) => format!("{name} ({id})"),
        None => id.to_string(),
    }
}

async fn holds(
    scheduler: &Live,
    id: u64,
    additional: bool,
    deadline: tokio::time::Instant,
) -> bool {
    for page in 1..=OWNER_PAGES {
        if tokio::time::Instant::now() >= deadline {
            return false;
        }

        let params = serde_json::json!({"page": page});

        let Ok(value) = answer(scheduler, page, "list", params, additional).await else {
            return false;
        };

        let items = value["items"].as_array().into_iter().flatten();

        if items.into_iter().any(|item| item["id"].as_u64() == Some(id)) {
            return true;
        }

        if page >= value["pages"].as_u64().unwrap_or(1) {
            return false;
        }
    }

    false
}

/// SCHEDULER's answer to METHOD. Only an ADDITIONAL scheduler is restarted when it runs out of
/// time; the primary keeps its runs in flight and only reports the timeout.
async fn answer(
    scheduler: &Live,
    id: u64,
    method: &str,
    params: Value,
    additional: bool,
) -> Result<Value, String> {
    let request = Request::call(id, method, params);
    let timed_out = || format!("Scheduler {method} call timed out.");

    let response = if additional {
        scheduler.call_within(request, OWNER_CALL).await.ok_or_else(timed_out)?
    } else {
        tokio::time::timeout(OWNER_CALL, scheduler.call(request)).await.map_err(|_| timed_out())?
    }
    .map_err(|error| error.to_string())?;

    if let Some(error) = response.error {
        return Err(error.message);
    }

    response.result.ok_or_else(|| "Scheduler returned no result.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn holder(id: &str) -> (String, u8) {
        (id.into(), 0)
    }

    #[test]
    fn a_shared_schedule_id_reaches_the_primary_or_no_scheduler() {
        let primary = Some(holder("scheduler"));

        assert_eq!(super::chosen(Vec::new(), primary.clone()), primary);
        assert_eq!(super::chosen(vec![holder("cron")], primary.clone()), Some(holder("cron")));

        let shared = vec![holder("cron"), holder("scheduler")];

        assert_eq!(super::chosen(shared, primary.clone()), primary);
        assert_eq!(super::chosen(vec![holder("cron"), holder("timer")], primary), None);
    }

    #[test]
    fn merged_pages_name_their_scheduler_and_add_up() {
        let page = |ids: &[u64], total: u64, pages: u64, from: u64| {
            let items = ids.iter().map(|id| serde_json::json!({"id": id})).collect::<Vec<_>>();
            serde_json::json!({"items": items, "total": total, "page": 2, "pages": pages,
                               "from": from, "to": from + ids.len() as u64 - 1})
        };

        let merged = merge(vec![
            ("scheduler".into(), page(&[21, 22], 22, 2, 21)),
            ("cron".into(), page(&[7], 27, 3, 21)),
        ]);

        let owners = merged["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| (item["id"].as_u64().unwrap(), item["scheduler"].as_str().unwrap()))
            .collect::<Vec<_>>();

        assert_eq!(owners, [(21, "scheduler"), (22, "scheduler"), (7, "cron")]);
        assert_eq!(merged["total"], 49);
        assert_eq!(merged["pages"], 3);
        assert_eq!(merged["page"], 2);
        assert_eq!((merged["from"].as_u64(), merged["to"].as_u64()), (Some(41), Some(43)));

        let empty = merge(Vec::new());

        assert_eq!((empty["from"].as_u64(), empty["pages"].as_u64()), (Some(0), Some(1)));
    }
}
