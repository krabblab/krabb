//! Calls a plugin tool for a turn and decodes its result.

use super::*;

#[allow(clippy::too_many_arguments)]
pub(crate) async fn tool_with_registry(
    plugins: &Plugins,
    registry: &ToolRegistry,
    id: u64,
    name: &str,
    mut args: serde_json::Value,
    approve: bool,
    workspace: Option<&Path>,
    memory_scope: &str,
    host_session: &str,
    turn_id: &str,
    failed_tool: &mut Option<String>,
) -> Result<ToolResult, Box<dyn std::error::Error + Send + Sync>> {
    let isolated = workspace.filter(|path| worktree::isolated(path));

    let source = registry.source.clone().unwrap_or_else(|| origin::principal(memory_scope));

    if name == "data_query" {
        let (store, plugin) =
            plugins.find(Capability::Store).await.ok_or("The data capability is not installed.")?;

        let serde_json::Value::Object(values) = &mut args else {
            return Err("Data tool arguments must be an object.".into());
        };

        let scope = memory_scope.to_owned();

        let visibility = sharing::params(
            &plugins.config,
            &source,
            &scope,
            isolated.is_some(),
            sharing::Data::Records,
            registry.reach(&plugins.config),
        );

        values.insert("scope".into(), serde_json::Value::String(scope));
        values.insert("visibility".into(), visibility["visibility"].clone());
        values.insert("excluded".into(), visibility["excluded"].clone());

        let response = match registry
            .cleanup
            .call(Arc::clone(&plugin.process), scoped_request(id, "data", args, isolated))
            .await
        {
            Ok(response) => response,

            Err(error) => {
                *failed_tool = Some(store);
                return Err(error.into());
            }
        };

        if let Some(error) = response.error {
            return Err(error.message.into());
        }

        let value =
            response.result.ok_or(Unanswered::new("The SQLite plugin returned no data result."))?;

        return Ok(ToolResult::text(clip(value.to_string(), TEXT_LIMIT)));
    }

    if let Some(action) = name.strip_prefix("schedule_")
        && action != "propose"
    {
        // A schedule with an ID stays with the scheduler holding it, while a new one always goes
        // to the primary, even in a run an additional scheduler started.
        let holder = match (args["scheduler"].as_str(), args["id"].as_u64()) {
            (Some(scheduler), _) => Some(
                plugins
                    .members(&Capability::Scheduler)
                    .await
                    .all()
                    .find(|(member, _)| member == scheduler)
                    .cloned()
                    .ok_or("The scheduler holding this schedule is no longer installed.")?,
            ),

            (None, Some(schedule)) => schedules::owners::owner(plugins, schedule).await,
            (None, None) => plugins.members(&Capability::Scheduler).await.primary,
        };

        let (plugin_id, plugin) = holder.ok_or("The scheduler plugin is not installed.")?;
        let (method, params) = match action {
            "list" => ("list", args.clone()),
            "cancel" => ("remove", serde_json::json!({"id": args["id"]})),
            "update" => (
                "update",
                serde_json::json!({
                    "id": args["id"], "destinations": args["destinations"], "approved": approve
                }),
            ),
            "pause" | "resume" | "run" | "retry" => (action, serde_json::json!({"id": args["id"]})),
            _ => return Err("Unknown schedule action.".into()),
        };

        let (request_method, params) = if let Some(caller) = args.get("caller") {
            let mut params = params;
            params["caller"] = caller.clone();
            params["action"] = serde_json::json!(method);
            ("control", params)
        } else {
            (method, params)
        };

        let value =
            if method == "list" && !plugins.members(&Capability::Scheduler).await.also.is_empty() {
                schedules::owners::list(plugins, id, request_method, params).await?
            } else {
                let response = match registry
                    .cleanup
                    .call(Arc::clone(&plugin.process), Request::call(id, request_method, params))
                    .await
                {
                    Ok(response) => response,

                    Err(error) => {
                        *failed_tool = Some(plugin_id);
                        return Err(error.into());
                    }
                };

                if let Some(error) = response.error {
                    return Err(error.message.into());
                }

                response.result.ok_or(Unanswered::new("Scheduler returned no result."))?
            };

        return Ok(ToolResult::text(match method {
            "list" => format_schedule_list(&value),
            "remove" if value["cancel_requested"] == true => format!(
                "Cancellation requested for schedule {}. Its current action will be interrupted; a side effect may already have happened.",
                args["id"]
            ),
            "remove" if value["deleted"] == true => format!("Schedule {} cancelled.", args["id"]),
            "remove" => format!("Schedule {} was not found.", args["id"]),
            "pause" if value["pause_requested"] == true => format!(
                "Pause requested for schedule {}.\nThe current run will finish, then the \
                schedule will stay paused.",
                args["id"]
            ),
            _ => format!(
                "Schedule {} is now {}.",
                args["id"],
                value["status"].as_str().unwrap_or(method)
            ),
        }));
    }

    if name == "schedule_propose" {
        let (plugin_id, plugin) = plugins
            .find(Capability::Scheduler)
            .await
            .ok_or("The scheduler plugin is not installed.")?;
        let mut params = args;
        let schedule_id = schedule_id()?;
        let serde_json::Value::Object(values) = &mut params else {
            return Err("Schedule proposal arguments must be an object.".into());
        };

        let instruction = values
            .get("instruction")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty() && value.len() <= TEXT_LIMIT)
            .ok_or("A schedule instruction is required and must be smaller than 256 KiB.")?
            .to_owned();

        if let Some(name) = values
            .get("name")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
        {
            if name.chars().count() > 80 || !valid_schedule_name(name) {
                return Err("Schedule names must start with a letter or number and contain only letters, numbers, hyphens, underscores, or dots (up to 80 characters).".into());
            }

            values.insert("name".into(), serde_json::json!(name));
        }

        let delay = values.get("delay_seconds").and_then(serde_json::Value::as_u64);
        let repeat = values.get("repeat_seconds").and_then(serde_json::Value::as_u64);
        let run_at = values
            .get("run_at")
            .and_then(serde_json::Value::as_str)
            .map(str::parse::<jiff::Timestamp>)
            .transpose()?;
        let has_cron = values.get("cron").and_then(serde_json::Value::as_str).is_some();
        let has_delay = delay.is_some() || (repeat.is_some() && run_at.is_none());

        let selected_times = [has_delay, run_at.is_some(), has_cron]
            .into_iter()
            .filter(|selected| *selected)
            .count();

        if selected_times != 1 {
            return Err("Choose exactly one schedule time: delay_seconds, run_at, or cron.".into());
        }

        if has_cron && repeat.is_some() {
            return Err("Choose either a cron schedule or a fixed repeat interval.".into());
        }

        if repeat.is_some_and(|value| !(5..=31_536_000).contains(&value)) {
            return Err(
                "Schedule repeat interval must be between five seconds and one year.".into()
            );
        }

        let delay = delay.or_else(|| repeat.filter(|_| run_at.is_none()));

        if delay.is_some_and(|value| !(5..=31_536_000).contains(&value)) {
            return Err("Schedule delay must be between five seconds and one year.".into());
        }

        let at = run_at.map(|timestamp| timestamp.as_second());
        let at = at.map(u64::try_from).transpose()?;

        if at.is_some_and(|value| value < unix_seconds().saturating_add(5)) {
            return Err("Exact scheduled times must be at least five seconds in the future.".into());
        }

        let retries = values.get("retries").and_then(serde_json::Value::as_u64).unwrap_or(0);

        if retries > 5 {
            return Err("Scheduled tasks can be configured for at most five retries.".into());
        }

        let on_failure = values
            .get("on_failure")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("pause")
            .to_owned();

        if !matches!(on_failure.as_str(), "pause" | "continue") {
            return Err("Failure policy must be pause or continue.".into());
        }

        if on_failure == "continue" && repeat.is_none() && !has_cron {
            return Err("Failure policy continue requires a recurring schedule.".into());
        }

        values.insert("id".into(), serde_json::json!(schedule_id));
        values.insert("text".into(), serde_json::json!(instruction));
        values.insert("delay".into(), serde_json::json!(delay.unwrap_or_default()));
        values.insert("activate".into(), serde_json::json!(true));

        if let Some(repeat) = repeat {
            values.insert("repeat".into(), serde_json::json!(repeat));
        }

        if let Some(at) = at {
            values.insert("at".into(), serde_json::json!(at));
        }

        if let Some(retries) = values.get("retries").cloned() {
            values.insert("retries".into(), retries);
        }

        if let Some(zone) =
            values.get("timezone").and_then(serde_json::Value::as_str).map(str::to_owned)
        {
            values.insert("zone".into(), serde_json::json!(zone));
        }

        let workspace_tools_enabled = params["context"]["tools"] == true;
        let shell_enabled = workspace_tools_enabled && params["context"]["shell"] == true;

        let response = match registry
            .cleanup
            .call(Arc::clone(&plugin.process), Request::call(schedule_id, "add", params))
            .await
        {
            Ok(response) => response,

            Err(error) => {
                *failed_tool = Some(plugin_id);
                return Err(error.into());
            }
        };

        if let Some(error) = response.error {
            return Err(error.message.into());
        }

        let schedule = response.result.ok_or(Unanswered::new("Scheduler returned no result."))?;
        let due = schedule["due"]
            .as_u64()
            .map(|due| {
                krabb_date::format_datetime_in_timezone(
                    due,
                    schedule["zone"].as_str().unwrap_or("UTC"),
                )
            })
            .unwrap_or_else(|| "unknown time".into());
        let frequency = if let Some(cron) = schedule["cron"].as_str() {
            format!("\nFrequency: {cron} ({})", schedule["zone"].as_str().unwrap_or("UTC"))
        } else if let Some(repeat) = schedule["repeat"].as_u64().filter(|repeat| *repeat > 0) {
            format!("\nFrequency: every {}", krabb_date::format_duration(repeat))
        } else {
            String::new()
        };

        let tools_note = if workspace_tools_enabled { "enabled" } else { "disabled" };

        let shell_note = if shell_enabled { "enabled" } else { "disabled" };

        let retry_note = if retries == 0 {
            "Automatic retries are off."
        } else {
            "Automatic retries use bounded exponential backoff."
        };

        let failure_note = if on_failure == "continue" {
            "Failed recurring occurrences are skipped after retries, and the next run stays active."
        } else {
            "The schedule pauses if retries are exhausted."
        };

        info!(schedule = schedule_id, "Scheduled task activated.");

        return Ok(ToolResult::text(format!(
            "Schedule {} ({schedule_id}) is active.\n\nNext run: {due}\nTools: \
            {tools_note}\nShell: {shell_note}{frequency}\nAutomatic retries: \
            {retries}\n{retry_note}\n{failure_note}\n\nCheck it with /schedule list\nPause it \
            with /schedule pause {schedule_id}",
            schedule["name"].as_str().unwrap_or("Scheduled task")
        )));
    }

    if let Some(method) = name.strip_prefix("memory_") {
        let members = plugins.members(&Capability::Memory).await;
        let mut params = args;

        let serde_json::Value::Object(values) = &mut params else {
            return Err("Memory tool arguments must be an object.".into());
        };

        values.insert("scope".into(), memory_scope.into());
        let policy = sharing::params(
            &plugins.config,
            &source,
            memory_scope,
            isolated.is_some(),
            sharing::Data::Memory,
            registry.reach(&plugins.config),
        );

        values.insert("visibility".into(), policy["visibility"].clone());
        values.insert("excluded".into(), policy["excluded"].clone());

        if method == "remember" {
            values.insert("approved".into(), serde_json::Value::Bool(approve));
        }

        let (id_plugin, plugin) =
            members.primary.clone().ok_or("The memory plugin is not installed.")?;

        let response = match registry
            .cleanup
            .call(Arc::clone(&plugin.process), scoped_request(id, method, params.clone(), isolated))
            .await
        {
            Ok(response) => response,

            Err(error) => {
                *failed_tool = Some(id_plugin);
                return Err(error.into());
            }
        };

        if let Some(error) = response.error {
            return Err(error.message.into());
        }

        let mut value =
            response.result.ok_or(Unanswered::new("The memory plugin returned no result."))?;

        if let Some(items) = value.get_mut("items").and_then(serde_json::Value::as_array_mut) {
            for entry in items.iter_mut() {
                *entry = sourced(std::mem::take(entry), None);
            }
        }

        // Searches read every memory plugin; writes stay with the primary.
        if method == "search" {
            for (source, plugin) in &members.also {
                let request = scoped_request(id, method, params.clone(), isolated);

                // One slow plugin must not stall every turn, so each answers within a limit.
                let answer = plugin.call_within(request, ADDITIONAL_LIMIT).await;

                let Some(Ok(Some(result))) =
                    answer.map(|response| response.map(|response| response.result))
                else {
                    warn!(plugin = %source, "An additional memory plugin did not answer a search.");
                    continue;
                };

                let items = result["items"].as_array().into_iter().flatten();
                let found =
                    items.map(|entry| sourced(entry.clone(), Some(source.as_str()))).collect();

                merge_items(&mut value, found);
            }
        }

        if let Some(items) = value["items"].as_array_mut() {
            items.retain(|entry| {
                entry["scope"].as_str().is_some_and(|scope| sharing::visible(&policy, scope))
            });
        }

        return Ok(ToolResult::text(clip(value.to_string(), TEXT_LIMIT)));
    }

    let id_plugin =
        registry.owners.get(name).ok_or_else(|| format!("Tool `{name}` is not registered."))?;

    let plugin = plugins
        .get(id_plugin)
        .await
        .filter(|plugin| plugin.supports(Capability::Tool))
        .ok_or_else(|| format!("Tool provider {id_plugin} is unavailable."))?;

    if id_plugin == "tools"
        && let serde_json::Value::Object(values) = &mut args
    {
        host_arguments(values, approve, workspace, registry.files(&plugins.config));
    } else if !args.is_object() {
        return Err("Tool arguments must be an object.".into());
    }

    let params = if id_plugin == "tools" {
        args
    } else {
        serde_json::json!({
            "arguments": args,
            "host": {"session": host_session, "turn": turn_id}
        })
    };

    let request = if id_plugin == "tools" && isolated.is_none() && worktree::tool(name) {
        Request::call(
            id,
            "visible",
            serde_json::json!({
                "method": name, "params": params,
                "access": sharing::access(
                    &plugins.config,
                    &source,
                    host_session,
                    sharing::Data::Files,
                    registry.reach(&plugins.config),
                )?
            }),
        )
    } else {
        Request::call(id, name, params)
    };

    let response = registry.cleanup.call(Arc::clone(&plugin.process), request).await;

    let response = match response {
        Ok(response) => response,

        Err(error) => {
            *failed_tool = Some(id_plugin.clone());
            return Err(error.into());
        }
    };

    if let Some(error) = response.error {
        return Err(error.message.into());
    }

    let value = response.result.ok_or(Unanswered::new("The tool returned no result."))?;

    decode_tool_result(value).map_err(|error| Unanswered::new(error.to_string()).into())
}

/// A call that reached its plugin and came back without a usable answer, so whatever it was
/// asked to do may have happened. Every other failure is the tool's or the host's answer.
#[derive(Debug)]
pub(crate) struct Unanswered(String);

impl Unanswered {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl std::fmt::Display for Unanswered {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for Unanswered {}

/// Whether a failed call may have done what it was asked without the model learning of it.
pub(crate) fn unanswered(error: &(dyn std::error::Error + 'static)) -> bool {
    error.is::<Unanswered>()
}

#[allow(clippy::too_many_arguments)]
#[cfg(all(test, unix))]
pub(crate) async fn tool(
    plugins: &Plugins,
    id: u64,
    name: &str,
    args: serde_json::Value,
    approve: bool,
    workspace: Option<&Path>,
    memory_scope: &str,
    failed_tool: &mut Option<String>,
) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
    let registry = legacy_tool_registry(Some(name));

    let result = tool_with_registry(
        plugins,
        &registry,
        id,
        name,
        args,
        approve,
        workspace,
        memory_scope,
        "test",
        "test-turn",
        failed_tool,
    )
    .await?;

    Ok(tool_result_text(&result))
}

#[cfg(test)]
pub(crate) fn legacy_tool_registry(name: Option<&str>) -> ToolRegistry {
    let mut registry = ToolRegistry {
        specs: tools(true),
        owners: tools(true).into_iter().map(|spec| (spec.name, "tools".into())).collect(),
        ..ToolRegistry::default()
    };

    if let Some(name) = name {
        registry.owners.insert(name.into(), "tools".into());
    }

    registry
}

pub(crate) fn tool_result_text(result: &ToolResult) -> String {
    result
        .content
        .iter()
        .filter_map(|item| match item {
            ToolContent::Text { text } => Some(text.as_str()),
            ToolContent::Image { alt, .. } => alt.as_deref(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn decode_tool_result(
    value: serde_json::Value,
) -> Result<ToolResult, Box<dyn std::error::Error + Send + Sync>> {
    if let Some(content) = value.get("content") {
        let content = serde_json::from_value::<Vec<ToolContent>>(content.clone())?;

        if content.len() > 8 {
            return Err("Tool result contains too many content items.".into());
        }

        for item in &content {
            match item {
                ToolContent::Text { text } if text.len() > TEXT_LIMIT => {
                    return Err("Tool result text exceeds the size limit.".into());
                }

                ToolContent::Image { uri, .. }
                    if !uri.starts_with("data:image/")
                        || image_data_size(uri).is_none_or(|size| size > IMAGE_LIMIT) =>
                {
                    return Err("Tool result image is invalid or exceeds the image limit.".into());
                }

                ToolContent::Text { .. } | ToolContent::Image { .. } => {}
            }
        }

        let metadata = value.get("metadata").cloned();

        if metadata.as_ref().is_some_and(|metadata| {
            serde_json::to_vec(metadata).is_ok_and(|data| data.len() > 16 * 1024)
        }) {
            return Err("Tool result metadata exceeds the size limit.".into());
        }

        return Ok(ToolResult { content, metadata });
    }

    let text = value["text"].as_str().map(str::to_owned).unwrap_or_else(|| value.to_string());

    Ok(ToolResult::text(clip(text, TEXT_LIMIT)))
}
