//! Schedule commands, history, parsing, and the schedule list.

use super::*;

pub(super) async fn schedule_command<C, F>(
    home: String,
    command: &str,
    session: String,
    provider: String,
    model: String,
    workspace: Option<String>,
    host: C,
) -> String
where
    C: Fn(String, String, Value) -> F + Copy,
    F: Future<Output = krabb_core::Result<Value>>,
{
    if command.is_empty() || command == "help" {
        return schedule_help().into();
    }

    let mut parts = command.splitn(3, ' ');
    let action = parts.next().unwrap_or_default();
    let remaining = command.strip_prefix(action).unwrap_or_default().trim();
    let result = match action {
        "list" => {
            let requested = parts.next();

            if parts.next().is_some() {
                return "Usage: /schedule list [PAGE].\n> ".into();
            }

            let page = match requested.map(str::parse::<u64>).transpose() {
                Ok(Some(page)) if page > 0 => page,
                Ok(None) => 1,
                _ => return "Usage: /schedule list [PAGE].\n> ".into(),
            };

            capability(home, "scheduler", "list", serde_json::json!({"page": page}), host)
                .await
                .map(|value| format_schedules(&value))
        }

        "add" => match parse_schedule_add(remaining, &home) {
            Ok((mut params, instruction)) => {
                let id = schedule_id();
                params["id"] = Value::from(id);
                params["text"] = Value::String(instruction.clone());
                params["activate"] = Value::Bool(true);
                let destinations = params["context"]["destinations"].take();
                params["context"] = serde_json::json!({
                    "provider": provider.clone(),
                    "model": model.clone(),
                    "workspace": workspace.clone(),
                    "tools": configured_tui_tools(&home),
                    "shell": configured_tui_shell(&home),
                    "origin": {"channel": "tui", "session": session}
                });

                if !destinations.is_null() {
                    params["context"]["destinations"] = destinations;
                }

                capability(home.clone(), "scheduler", "add", params, host).await.map(|value| {
                    let next_run = value["due"]
                        .as_u64()
                        .map(|due| {
                            krabb_date::format_datetime_in_timezone(
                                due,
                                value["zone"].as_str().unwrap_or("UTC"),
                            )
                        })
                        .unwrap_or_else(|| "unknown time".into());
                    let name = value["name"].as_str().unwrap_or("Scheduled task");
                    let tools_access =
                        if value["context"]["tools"] == true { "enabled" } else { "disabled" };

                    let shell_access =
                        if value["context"]["tools"] == true && value["context"]["shell"] == true {
                            "enabled"
                        } else {
                            "disabled"
                        };

                    let frequency = if let Some(repeat) =
                        value["repeat"].as_u64().filter(|repeat| *repeat > 0)
                    {
                        format!("\nFrequency: every {}", krabb_date::format_duration(repeat))
                    } else if let Some(cron) = value["cron"].as_str() {
                        format!("\nFrequency: {cron} ({})", value["zone"].as_str().unwrap_or("UTC"))
                    } else {
                        String::new()
                    };

                    format!(
                        "Schedule {name} ({id}) is active.\n\nInstruction: \
                            {instruction}\nProvider: {provider}\nModel: {model}\nWorkspace: \
                            {}\nTools: {tools_access}\nShell: {shell_access}\nNext run: \
                            {next_run}{frequency}\n\nCheck it with /schedule list\nPause it with \
                            /schedule pause {id}\n> ",
                        workspace.as_deref().unwrap_or("configured workspace")
                    )
                })
            }

            Err(error) => Ok(format!("{error}\n> ")),
        },

        "update" => {
            let tokens = match schedule_tokens(remaining) {
                Ok(tokens) => tokens,
                Err(error) => return format!("{error}\n> "),
            };

            let Some(selector) = tokens.first() else {
                return "Usage: /schedule update ID|NAME --to channel:private|group:chat[:thread] ... | --clear.\n> ".into();
            };

            let destinations = match schedule_destinations(&tokens[1..]) {
                Ok(destinations) => destinations,
                Err(error) => return format!("{error}\n> "),
            };

            match schedule_selector(&home, selector, host).await {
                Ok((id, name)) => capability(
                    home,
                    "scheduler",
                    "update",
                    serde_json::json!({
                        "id":id,"destinations":destinations,"approved":true
                    }),
                    host,
                )
                .await
                .map(|_| format!("Schedule {name} ({id}) destinations updated.\n> ")),
                Err(error) => Ok(format!("{error}\n> ")),
            }
        }

        "history" => {
            let mut arguments = remaining.split_whitespace();
            let selector = arguments.next();
            let page_value = arguments.next();
            let page = match page_value.map(str::parse::<usize>).transpose() {
                Ok(Some(page)) if page > 0 => page,
                Ok(None) => 1,
                _ => return "Usage: /schedule history ID|NAME [PAGE].\n> ".into(),
            };

            if selector.is_none() || arguments.next().is_some() {
                Ok("Usage: /schedule history ID|NAME [PAGE].\n> ".into())
            } else {
                let selector = selector.unwrap_or_default();

                match schedule_history_selector(&home, selector, host).await {
                    Ok((id, name)) => read_schedule_history(&home, id, page)
                        .map(|(records, total, path)| {
                            if page > total.div_ceil(SCHEDULE_HISTORY_PAGE_SIZE).max(1) {
                                return format!(
                                    "Schedule history has {} page(s), so page {page} is out of \
                                    range.\n> ",
                                    total.div_ceil(SCHEDULE_HISTORY_PAGE_SIZE).max(1)
                                );
                            }

                            format_schedule_history(&records, total, id, &name, page, &path)
                        })
                        .map_err(krabb_core::Error::Denied),
                    Err(error) => Ok(format!("{error}\n> ")),
                }
            }
        }

        "remove" => match parts.next() {
            Some(selector) if parts.next().is_none() => {
                match schedule_selector(&home, selector, host).await {
                    Ok((id, name)) => {
                        capability(home, "scheduler", "remove", serde_json::json!({"id": id}), host)
                            .await
                            .map(|value| {
                                if value["cancel_requested"] == true {
                                    format!(
                                        "Cancellation requested for schedule {name} \
                                            ({id}).\nIts current action will be interrupted, and \
                                            a side effect may already have happened.\n> "
                                    )
                                } else if value["deleted"] == true {
                                    format!("Schedule {name} ({id}) was removed.\n> ")
                                } else {
                                    format!("Schedule {name} ({id}) was not found.\n> ")
                                }
                            })
                    }

                    Err(error) => Ok(format!("{error}\n> ")),
                }
            }

            _ => Ok("Usage: /schedule remove <id-or-name>.\n> ".into()),
        },

        "approve" | "pause" | "resume" | "run" | "retry" => {
            let selector = parts.next();

            if selector.is_none() || parts.next().is_some() {
                Ok(format!("Usage: /schedule {action} ID|NAME.\n> "))
            } else {
                let selector = selector.unwrap_or_default();

                match schedule_selector(&home, selector, host).await {
                    Ok((id, name)) => {
                        capability(home, "scheduler", action, serde_json::json!({"id": id}), host)
                            .await
                            .map(|value| match action {
                                "run" => format!(
                                    "Schedule {name} ({id}) queued to run now.\nCheck \
                                             its result with /schedule list.\n> "
                                ),
                                "retry" => format!("Schedule {name} ({id}) retry queued.\n> "),

                                _ => {
                                    let status = value["status"].as_str().unwrap_or(action);
                                    format!("Schedule {name} ({id}) is {status}.\n> ")
                                }
                            })
                    }

                    Err(error) => Ok(format!("{error}\n> ")),
                }
            }
        }

        _ => Ok("Unknown schedule command.\nRun /schedule help for usage.\n> ".into()),
    };

    result.unwrap_or_else(|error| {
        format!("Scheduler action failed: {}.\n> ", sentence(error.to_string()))
    })
}

#[cfg(test)]
pub(super) async fn schedule_selector_id<C, F>(
    home: &str,
    selector: &str,
    host: C,
) -> Result<u64, String>
where
    C: Fn(String, String, Value) -> F + Copy,
    F: Future<Output = krabb_core::Result<Value>>,
{
    schedule_selector(home, selector, host).await.map(|(id, _)| id)
}

async fn schedule_selector<C, F>(
    home: &str,
    selector: &str,
    host: C,
) -> Result<(u64, String), String>
where
    C: Fn(String, String, Value) -> F + Copy,
    F: Future<Output = krabb_core::Result<Value>>,
{
    let id = selector.parse::<u64>().ok();

    let mut page = 1;

    loop {
        let value = capability(
            home.to_owned(),
            "scheduler",
            "list",
            serde_json::json!({"page": page}),
            host,
        )
        .await
        .map_err(|error| error.to_string())?;
        let items =
            value["items"].as_array().ok_or("The scheduler returned an invalid task list.")?;

        if let Some(item) = items
            .iter()
            .find(|item| item["name"].as_str() == Some(selector) || item["id"].as_u64() == id)
        {
            let id = item["id"].as_u64().ok_or("The schedule has an invalid ID.")?;
            let name = item["name"].as_str().unwrap_or("Scheduled task").to_owned();

            return Ok((id, name));
        }

        if page >= value["pages"].as_u64().unwrap_or(1) {
            return Err(format!("No schedule named or numbered {selector} was found."));
        }

        page += 1;
    }
}

async fn schedule_history_selector<C, F>(
    home: &str,
    selector: &str,
    host: C,
) -> Result<(u64, String), String>
where
    C: Fn(String, String, Value) -> F + Copy,
    F: Future<Output = krabb_core::Result<Value>>,
{
    if let Ok(id) = selector.parse::<u64>() {
        return Ok((id, selector.to_owned()));
    }

    let live_error = match schedule_selector(home, selector, host).await {
        Ok(schedule) => return Ok(schedule),
        Err(error) => error,
    };

    let directory = located(home, "logs/schedules");
    let prefix = format!("{selector}-");
    let entries = match std::fs::read_dir(&directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Err(live_error),
        Err(error) => return Err(format!("Could not list schedule history: {error}.")),
    };

    for entry in entries.filter_map(Result::ok) {
        let Some(filename) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };

        if let Some(id) = filename
            .strip_prefix(&prefix)
            .and_then(|suffix| suffix.strip_suffix(".jsonl"))
            .and_then(|value| value.parse::<u64>().ok())
        {
            return Ok((id, selector.to_owned()));
        }
    }

    Err(live_error)
}

pub(super) fn read_schedule_history(
    home: &str,
    id: u64,
    page: usize,
) -> Result<(Vec<Value>, usize, PathBuf), String> {
    let directory = located(home, "logs/schedules");
    let suffix = format!("-{id}.jsonl");
    let path = match std::fs::read_dir(&directory) {
        Ok(entries) => entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .find(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.ends_with(&suffix))
            })
            .unwrap_or_else(|| directory.join(format!("{id}.jsonl"))),

        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            directory.join(format!("{id}.jsonl"))
        }

        Err(error) => return Err(format!("Could not list schedule history: {error}.")),
    };

    let retained_limit = page
        .checked_mul(SCHEDULE_HISTORY_PAGE_SIZE)
        .ok_or_else(|| "Schedule history page is too large.".to_owned())?;
    let file = match std::fs::File::open(&path) {
        Ok(file) => file,

        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok((Vec::new(), 0, path));
        }

        Err(error) => return Err(format!("Could not open schedule history: {error}.")),
    };

    let mut reader = std::io::BufReader::new(file);
    let mut line = Vec::new();
    let mut records = std::collections::VecDeque::new();
    let mut line_number = 0;
    let mut total = 0_usize;

    loop {
        line.clear();

        let read = (&mut reader)
            .take(64 * 1024 + 1)
            .read_until(b'\n', &mut line)
            .map_err(|error| format!("Could not read schedule history: {error}."))?;

        if read == 0 {
            break;
        }

        line_number += 1;

        if read > 64 * 1024 {
            return Err(format!("Schedule history line {line_number} exceeds the 64 KiB limit."));
        }

        if line.last() == Some(&b'\n') {
            line.pop();
        }

        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }

        let text = std::str::from_utf8(&line).map_err(|error| {
            format!("Schedule history line {line_number} is not UTF-8: {error}.")
        })?;
        let record: Value = serde_json::from_str(text).map_err(|error| {
            format!("Schedule history line {line_number} is invalid JSON: {error}.")
        })?;

        if !record.is_object() {
            return Err(format!("Schedule history line {line_number} is not a JSON object."));
        }

        total += 1;

        if records.len() == retained_limit {
            records.pop_front();
        }

        records.push_back(record);
    }

    let skip = (page - 1).saturating_mul(SCHEDULE_HISTORY_PAGE_SIZE);
    let count = total.saturating_sub(skip).min(SCHEDULE_HISTORY_PAGE_SIZE);
    let start = records.len().saturating_sub(skip.saturating_add(count));
    let page_records = records.into_iter().skip(start).take(count).collect();

    Ok((page_records, total, path))
}

pub(super) fn format_schedule_history(
    records: &[Value],
    total: usize,
    id: u64,
    name: &str,
    page: usize,
    path: &std::path::Path,
) -> String {
    let pages = total.div_ceil(SCHEDULE_HISTORY_PAGE_SIZE).max(1);
    let start = if total == 0 { 0 } else { (page - 1) * SCHEDULE_HISTORY_PAGE_SIZE + 1 };

    let end = (start + records.len()).saturating_sub(1).min(total);
    let name = records
        .last()
        .and_then(|record| record["schedule"]["name"].as_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(name);
    let mut output =
        format!("Schedule history: {name} | {start}–{end} of {total} | page {page}/{pages}:\n");

    if records.is_empty() {
        output.push_str("No execution history has been recorded.\n");
    } else {
        output.push('\n');
        let displayed = records.iter().rev().collect::<Vec<_>>();

        for (index, record) in displayed.iter().enumerate() {
            let run = &record["run"];
            let run_id =
                run["id"].as_u64().map_or_else(|| "Run".to_owned(), |id| format!("Run {id}"));
            let outcome = run["status"]
                .as_str()
                .or_else(|| record["status"].as_str())
                .map(schedule_outcome_label)
                .unwrap_or("outcome unknown");
            let mut details = Vec::new();

            if let Some(timestamp) = record["timestamp"].as_str() {
                let recorded = timestamp
                    .parse::<jiff::Timestamp>()
                    .ok()
                    .and_then(|timestamp| u64::try_from(timestamp.as_second()).ok())
                    .map(krabb_date::format_datetime)
                    .unwrap_or_else(|| schedule_history_text(timestamp));
                details.push(format!("Recorded: {recorded}"));
            }

            let timezone = record["schedule"]["timezone"].as_str().unwrap_or("UTC");

            for (field, label) in [
                ("scheduled_for", "Scheduled for"),
                ("next_run_at", "Next run"),
                ("retry_at", "Retry at"),
            ] {
                if let Some(timestamp) = run[field].as_u64() {
                    details.push(format!(
                        "{label}: {}",
                        krabb_date::format_datetime_in_timezone(timestamp, timezone)
                    ));
                }
            }

            if let Some(attempt) = run["attempt"].as_u64() {
                details.push(format!(
                    "Attempt: {attempt} (retries configured: {})",
                    run["retry_limit"].as_u64().unwrap_or_default()
                ));
            }

            if run["manual"] == true {
                details.push("Trigger: manual run".into());
            } else if run["retry"] == true {
                details.push("Trigger: manual retry".into());
            }

            if let Some(policy) = run["missed_policy"].as_str() {
                details.push(format!("Missed-run policy: {}", schedule_history_text(policy)));
            }

            if let Some(provider) = record["agent"]["provider"].as_str() {
                let model = record["agent"]["model"].as_str().map(schedule_history_text);
                details.push(format!(
                    "Agent: {}{}",
                    schedule_history_text(provider),
                    model.map_or_else(String::new, |model| format!(" ({model})"))
                ));
            }

            if let Some(workspace) = record["agent"]["workspace"].as_str() {
                details.push(format!("Workspace: {}", schedule_history_text(workspace)));
            }

            let result = schedule_history_text(record["result"].as_str().unwrap_or_default());
            details.push(if result.is_empty() {
                "Result: (no result text)".into()
            } else {
                format!("Result: {result}")
            });

            output.push_str(&format_tree_entry(
                &format!("{run_id} | {outcome}"),
                &details,
                index + 1 == displayed.len(),
            ));

            if index + 1 < displayed.len() {
                output.push_str("\n\n");
            }
        }
    }

    output.push_str(&format!(
        "\nRaw JSONL: {}\nUse `krabb schedule history {id} --raw` to print the raw log.\n> ",
        schedule_history_text(&path.display().to_string())
    ));
    output
}

fn schedule_outcome_label(outcome: &str) -> &'static str {
    match outcome {
        "completed" => "completed successfully",
        "retrying" => "failed, retry queued",
        "continuing" => "failed, next occurrence remains scheduled",
        "cancelled" => "cancelled",
        "skipped" => "skipped",
        _ => "failed, task paused",
    }
}

fn schedule_history_text(value: &str) -> String {
    value
        .chars()
        .filter_map(|character| {
            if character.is_control() {
                character.is_whitespace().then_some(' ')
            } else if character == '—' {
                Some('-')
            } else {
                Some(character)
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn schedule_help() -> &'static str {
    r#"Schedule autonomous agent work.

Commands:
  /schedule help                           Show this help
  /schedule list [PAGE]                    List schedules and latest outcomes
  /schedule history ID|NAME [PAGE]         Show schedule run history
  /schedule add TIMING [options] TEXT      Add a one-time or recurring task
  /schedule run ID|NAME                    Run a task now
  /schedule retry ID|NAME                  Retry a paused task
  /schedule pause ID|NAME                  Pause a task
  /schedule resume ID|NAME                 Resume a paused task
  /schedule remove ID|NAME                 Cancel future runs

Timing:
  --after DURATION                         Run after a delay, such as 5m or "1 month"
  --at DATE-TIME                           Run at "YYYY-MM-DD HH:MM" locally or RFC 3339
  --every DURATION                         Repeat at a fixed interval
  --cron 'FIELDS' --timezone AREA/CITY     Repeat on a cron schedule

Options:
  --timezone AREA/CITY                     Timezone for local --at and cron
  --name NAME                              Selectable name; no spaces
  --missed skip|coalesce|replay            Handle runs missed while offline
  --retries 0..5                           Retry reported failures with backoff
  --on-failure pause|continue              Recurring task policy (default: pause)

Notes:
  Durations accept s, m, h, d, w, mo, and y units, or written units. Months are
  30 days and years are 365 days. Quote --at values containing spaces. Local
  --at uses --timezone, the configured scheduler timezone, or the machine's timezone.
  Fixed intervals start after one interval unless --after or --at sets the first
  run. Replay runs at most five missed occurrences.
  You can also describe a task
  in natural language. Tasks capture the current provider, model, workspace,
  tools, and shell settings. Schedule names contain no spaces and can replace IDs
  in commands. Requests activate immediately without a separate approval step.
  Uncertain side effects pause for review.
> "#
}

pub(super) fn schedule_destinations(
    tokens: &[String],
) -> Result<Vec<krabb_core::schedule::Destination>, String> {
    if tokens == ["--clear"] {
        return Ok(Vec::new());
    }

    if tokens.is_empty() || !tokens.len().is_multiple_of(2) {
        return Err("Use --to <destination> (repeatable), or --clear.".into());
    }

    let mut destinations = Vec::new();

    for pair in tokens.as_chunks::<2>().0 {
        if pair[0] != "--to" {
            return Err("Use --to <destination> (repeatable), or --clear.".into());
        }

        destinations.push(pair[1].parse()?);
    }

    krabb_core::schedule::validate_destinations(&destinations)?;
    Ok(destinations)
}

pub(super) fn parse_schedule_add(input: &str, home: &str) -> Result<(Value, String), String> {
    let mut tokens = schedule_tokens(input)?;

    if tokens.is_empty() {
        return Err(
            "Usage: /schedule add --after DURATION INSTRUCTION\nRun /schedule help for details."
                .into(),
        );
    }

    if !tokens[0].starts_with("--") && !tokens.iter().any(|token| token.starts_with("--")) {
        let delay = parse_schedule_seconds(&tokens[0], "--after")?;

        if tokens.len() < 2 {
            return Err(
                "Schedule delay must be between 5 seconds and 1 year, with an instruction.".into(),
            );
        }

        tokens.splice(0..1, ["--after".into(), delay.to_string()]);
    }

    let mut destinations = Vec::<krabb_core::schedule::Destination>::new();
    let mut after = None;
    let mut every = None;
    let mut at_input = None;
    let mut cron = None;
    let mut timezone = None;
    let mut missed = None;
    let mut retries = None;
    let mut on_failure = None;
    let mut schedule_name = None;
    let mut instruction_words = Vec::new();
    let mut index = 0;

    while index < tokens.len() {
        let name = tokens[index].as_str();
        index += 1;

        if name == "--" {
            instruction_words.extend_from_slice(&tokens[index..]);
            break;
        }

        if !name.starts_with("--") {
            instruction_words.push(name.to_owned());
            continue;
        }

        let value = tokens.get(index).ok_or_else(|| format!("{name} requires a value."))?.clone();
        index += 1;

        match name {
            "--to" => destinations.push(value.parse()?),
            "--after" => after = Some(parse_schedule_seconds(&value, name)?),
            "--every" => every = Some(parse_schedule_seconds(&value, name)?),

            "--at" => {
                at_input = Some(value);
            }

            "--cron" => cron = Some(value),
            "--timezone" => timezone = Some(value),

            "--missed" if matches!(value.as_str(), "skip" | "coalesce" | "replay") => {
                missed = Some(value)
            }

            "--missed" => return Err("--missed must be skip, coalesce, or replay.".into()),

            "--retries" => {
                let count = value
                    .parse::<u8>()
                    .map_err(|_| "--retries must be a number from 0 to 5.".to_owned())?;

                if count > 5 {
                    return Err("--retries must be a number from 0 to 5.".into());
                }

                retries = Some(count);
            }

            "--on-failure" if matches!(value.as_str(), "pause" | "continue") => {
                on_failure = Some(value)
            }

            "--on-failure" => return Err("--on-failure must be pause or continue.".into()),
            "--name" => schedule_name = Some(value),
            _ => return Err(format!("Unknown schedule option {name}.\nRun /schedule help.")),
        }
    }

    krabb_core::schedule::validate_destinations(&destinations)?;

    let instruction = instruction_words.join(" ").trim().to_owned();

    if instruction.is_empty() {
        return Err("A schedule instruction is required.".into());
    }

    if every.is_some() && cron.is_some() {
        return Err("Choose either --every or --cron for a recurring schedule.".into());
    }

    let selected_times = [
        after.is_some() || (every.is_some() && at_input.is_none()),
        at_input.is_some(),
        cron.is_some(),
    ]
    .into_iter()
    .filter(|selected| *selected)
    .count();

    if selected_times != 1 {
        return Err(
            "Choose one schedule time with --after, --at, or --cron, and set repetition with \
            --every."
                .into(),
        );
    }

    if on_failure.as_deref() == Some("continue") && every.is_none() && cron.is_none() {
        return Err("--on-failure continue requires a recurring schedule.".into());
    }

    let configured_timezone = std::fs::read_to_string(located(home, "config.toml"))
        .ok()
        .and_then(|source| toml::from_str::<toml::Value>(&source).ok())
        .and_then(|config| {
            // Schedules may override the person's timezone, as the host reads it. The old
            // `scheduler` place still counts until the home's next migration moves it.
            let own = config.get("schedules").and_then(|table| table.get("timezone"));
            let old = config.get("scheduler").and_then(|table| table.get("timezone"));
            let zone = own.or_else(|| config.get("timezone")).or(old)?;

            zone.as_str().map(str::to_owned)
        });

    let timezone = timezone.or(configured_timezone);

    let at = at_input
        .as_deref()
        .map(|value| krabb_date::parse_datetime(value, timezone.as_deref()))
        .transpose()?;

    if at.is_some_and(|seconds| seconds < schedule_now().saturating_add(5)) {
        return Err("--at must be at least five seconds in the future.".into());
    }

    if cron.is_some() && timezone.is_none() {
        return Err("Cron schedules need --timezone or timezone in config.toml.".into());
    }

    let delay = after.or_else(|| every.filter(|_| at.is_none()));
    let mut params = serde_json::json!({
        "delay": delay.unwrap_or_default(),
        "zone": timezone.unwrap_or_else(|| "UTC".into())
    });

    if let Some(every) = every {
        params["repeat"] = Value::from(every);
    }

    if let Some(at) = at {
        params["at"] = Value::from(at);
    }

    if let Some(cron) = cron {
        params["cron"] = Value::String(cron);
    }

    if let Some(missed) = missed {
        params["missed"] = Value::String(missed);
    }

    if let Some(retries) = retries {
        params["retries"] = Value::from(retries);
    }

    if let Some(on_failure) = on_failure {
        params["on_failure"] = Value::String(on_failure);
    }

    if let Some(name) = schedule_name {
        if name.chars().count() > 80 || !valid_schedule_name(name.trim()) {
            return Err("Schedule names must start with a letter or number and contain only letters, numbers, hyphens, underscores, or dots (up to 80 characters).".into());
        }

        params["name"] = Value::String(name.trim().to_owned());
    }

    if !destinations.is_empty() {
        params["context"] = serde_json::json!({"destinations":destinations});
    }

    Ok((params, instruction))
}

fn valid_schedule_name(name: &str) -> bool {
    let mut characters = name.chars();

    characters.next().is_some_and(|character| character.is_ascii_alphanumeric())
        && characters.all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.')
        })
}

fn parse_schedule_seconds(value: &str, option: &str) -> Result<u64, String> {
    let seconds = match value.parse::<u64>() {
        Ok(seconds) => seconds,
        Err(_) => krabb_date::parse_duration(value)
            .map_err(|_| format!("{option} needs a duration such as 5m or \"1 month\"."))?,
    };

    if !(5..=MAX_SCHEDULE_DELAY_SECONDS).contains(&seconds) {
        return Err(format!(
            "{option} must be between 5 and {MAX_SCHEDULE_DELAY_SECONDS} seconds."
        ));
    }

    Ok(seconds)
}

fn schedule_tokens(input: &str) -> Result<Vec<String>, String> {
    let mut tokens = Vec::new();
    let mut token = String::new();
    let mut quote = None;
    let mut escaped = false;
    let mut started = false;

    let mut characters = input.chars().peekable();

    while let Some(character) = characters.next() {
        if escaped {
            token.push(character);
            escaped = false;
            started = true;
            continue;
        }

        if character == '\\' {
            escaped = true;
            started = true;
            continue;
        }

        if let Some(active_quote) = quote {
            if character == active_quote
                && characters.peek().is_none_or(|next| next.is_whitespace())
            {
                quote = None;
            } else {
                token.push(character);
            }

            started = true;
            continue;
        }

        match character {
            '\'' | '"' if token.is_empty() => {
                quote = Some(character);
                started = true;
            }

            character if character.is_whitespace() => {
                if started {
                    tokens.push(std::mem::take(&mut token));
                    started = false;
                }
            }

            _ => {
                token.push(character);
                started = true;
            }
        }
    }

    if escaped {
        token.push('\\');
    }

    if quote.is_some() {
        return Err("Schedule arguments have an unclosed quote.".into());
    }

    if started {
        tokens.push(token);
    }

    Ok(tokens)
}

fn schedule_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

fn configured_tui_tools(home: &str) -> bool {
    has_capability(home, "tool")
        && std::fs::read_to_string(located(home, "config.toml"))
            .ok()
            .and_then(|text| toml::from_str::<Value>(&text).ok())
            .and_then(|config| config["clients"]["tui"]["tools"].as_bool())
            .unwrap_or(false)
}

pub(super) fn configured_tui_shell(home: &str) -> bool {
    std::fs::read_to_string(located(home, "config.toml"))
        .ok()
        .and_then(|text| toml::from_str::<Value>(&text).ok())
        .and_then(|config| {
            config["clients"]["tui"]["shell"].as_bool().or_else(|| config["shell"].as_bool())
        })
        .unwrap_or(false)
}

pub(super) fn format_schedules(value: &Value) -> String {
    let Some(items) = value["items"].as_array() else {
        return NO_SCHEDULES.into();
    };

    if items.is_empty() {
        return NO_SCHEDULES.into();
    }

    let total = value["total"].as_u64().unwrap_or(items.len() as u64);
    let page = value["page"].as_u64().unwrap_or(1);
    let pages = value["pages"].as_u64().unwrap_or(1);
    let from = value["from"].as_u64().unwrap_or(1);
    let to = value["to"].as_u64().unwrap_or(items.len() as u64);
    let items = items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            let id = item["id"].as_u64()?;
            let status = item["status"].as_str().unwrap_or("pending");
            let mut details = Vec::new();

            if let Some(due) = item["due"].as_u64() {
                details.push(format!(
                    "Next run: {}",
                    krabb_date::format_datetime_in_timezone(
                        due,
                        item["zone"].as_str().unwrap_or("UTC"),
                    )
                ));
            } else {
                details.push("No upcoming run".into());
            }

            if let Some(cron) = item["cron"].as_str() {
                details.push(format!(
                    "Repeats on cron {cron} in {}",
                    item["zone"].as_str().unwrap_or("UTC")
                ));
            } else if let Some(repeat) = item["repeat"].as_u64().filter(|repeat| *repeat > 0) {
                details.push(format!("Repeats every {}", krabb_date::format_duration(repeat)));
            }

            let retries = item["retries"].as_u64().unwrap_or_default();

            if retries > 0 {
                let used =
                    item["attempts"].as_u64().unwrap_or_default().saturating_sub(1).min(retries);
                details.push(format!("Automatic retries: {used} of {retries} used"));
            } else {
                details.push("Automatic retries are off".into());
            }

            if item["on_failure"] == "continue" {
                details.push("Continues after failed occurrences".into());
            }

            if let Some(retry_at) = item["retry_at"].as_u64() {
                details.push(format!(
                    "Next retry: {}",
                    krabb_date::format_datetime_in_timezone(
                        retry_at,
                        item["zone"].as_str().unwrap_or("UTC"),
                    )
                ));
            }

            if item["run_requested"] == true {
                details.push("A manual run is queued".into());
            }

            if let Some(outcome) = item["last_outcome"].as_str() {
                let label = match outcome {
                    "completed" => "completed successfully",
                    "retrying" => "failed, retry queued",
                    "continuing" => "failed, next occurrence remains scheduled",
                    "cancelled" => "cancelled",
                    "skipped" => "skipped",
                    _ => "failed, task paused",
                };

                details.push(format!(
                    "Last result: {label}, details in krabb schedule history {}",
                    item["name"].as_str().unwrap_or("Scheduled task")
                ));
            }

            Some(format_tree_entry(
                &format!("{id} | {} | {status}", item["name"].as_str().unwrap_or("Scheduled task")),
                &details,
                index + 1 == items.len(),
            ))
        })
        .collect::<Vec<_>>();

    format!(
        "Schedules ({from}–{to} of {total}, page {page} of {pages})\n{}\n> ",
        items.join("\n\n")
    )
}

pub(super) fn schedule_id() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos().min(u64::MAX as u128) as u64)
}

/// The empty schedule list; in the TUI the Krabb itself adds schedules.
pub(super) const NO_SCHEDULES: &str =
    "No schedules yet.\nAsk your Krabb to schedule a task, such as a daily summary.\n> ";
