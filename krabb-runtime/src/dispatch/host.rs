//! Answers the `host/tool` requests plugins send to run a tool through the host.

use super::*;

#[allow(clippy::too_many_arguments)]
#[cfg(all(test, unix))]
pub(crate) async fn host_tool(
    request: Request,
    plugins: &Plugins,
    sessions: &Arc<Mutex<state::Store>>,
    session: &str,
    provider: &str,
    model: &str,
    workspace: Option<&Path>,
    tools_enabled: bool,
    schedule_enabled: bool,
    shell_enabled: bool,
    approval_mode: ApprovalMode,
    approvals: Arc<AsyncMutex<approval::Gate>>,
    channel: &str,
    chat: &str,
    thread: Option<&str>,
    notices: tokio::sync::mpsc::Sender<StreamNotice>,
    calls: Arc<std::sync::atomic::AtomicUsize>,
    deadline: tokio::time::Instant,
    scheduled_destination: Option<AuthorizedDestination>,
    schedule_run_id: Option<u64>,
) -> krabb_core::Result<Response> {
    let mut registry = legacy_tool_registry(None);

    if channel == "scheduler" {
        registry.execution = state::SessionKind::Schedule;
    }

    host_tool_with_registry(
        request,
        plugins,
        sessions,
        session,
        provider,
        model,
        workspace,
        tools_enabled,
        schedule_enabled,
        shell_enabled,
        approval_mode,
        approvals,
        channel,
        chat,
        thread,
        notices,
        calls,
        registry,
        "test-turn".into(),
        deadline,
        scheduled_destination,
        schedule_run_id,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn host_tool_with_registry(
    request: Request,
    plugins: &Plugins,
    sessions: &Arc<Mutex<state::Store>>,
    session: &str,
    provider: &str,
    model: &str,
    workspace: Option<&Path>,
    tools_enabled: bool,
    schedule_enabled: bool,
    shell_enabled: bool,
    approval_mode: ApprovalMode,
    approvals: Arc<AsyncMutex<approval::Gate>>,
    channel: &str,
    chat: &str,
    thread: Option<&str>,
    notices: tokio::sync::mpsc::Sender<StreamNotice>,
    calls: Arc<std::sync::atomic::AtomicUsize>,
    registry: ToolRegistry,
    turn_id: String,
    deadline: tokio::time::Instant,
    scheduled_destination: Option<AuthorizedDestination>,
    schedule_run_id: Option<u64>,
) -> krabb_core::Result<Response> {
    let Request::Call { id, method, params, .. } = request else {
        return Err(krabb_core::Error::Protocol("Host tool requests require an ID.".into()));
    };

    if method != "host/tool" {
        return Ok(Response::fail(id, -32601, "method not found"));
    }

    let Some(name) = params["name"].as_str() else {
        return Ok(Response::fail(id, -32602, "A tool name is required."));
    };

    let args = params.get("args").cloned().unwrap_or(serde_json::Value::Null);

    if name.starts_with("schedule_") && !registry.execution.interactive() {
        return Ok(Response::fail(
            id,
            -32000,
            "Scheduled tasks cannot create or change schedules.",
        ));
    }

    if name.starts_with("schedule_") && !schedule_enabled {
        return Ok(Response::fail(id, -32000, "Scheduling is not authorized for this sender."));
    }

    if name == "schedule_list" && !schedule_listing_allowed(registry.execution) {
        return Ok(Response::fail(
            id,
            -32000,
            "Schedule listing is only available in the local CLI and TUI.",
        ));
    }

    let scheduler_tool = name.starts_with("schedule_") && registry.execution.interactive();

    let scheduled_message_tool =
        name == "message_send" && registry.execution == state::SessionKind::Schedule;

    if !tools_enabled && !scheduler_tool && !scheduled_message_tool && !HOST_TOOLS.contains(&name) {
        return Ok(Response::fail(id, -32000, "Tool access is disabled for this channel."));
    }

    let tool_call = calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);

    if tool_call >= TOOL_CALLS {
        return Ok(Response::fail(id, -32000, "The turn exceeded its tool-call limit."));
    }

    if cancelled(sessions, session).unwrap_or(true) {
        return Ok(Response::fail(id, -32000, "The turn was cancelled."));
    }

    if let Err(message) = validate_tool_args(&args) {
        return Ok(Response::fail(id, -32602, message));
    }

    if let Err(message) = validate_registered_args(&registry, name, &args) {
        return Ok(Response::fail(id, -32602, format!("Tool arguments are invalid: {message}")));
    }

    let mut failed_tool = None;
    let changes = mutating(name, &args);

    let output = match tokio::time::timeout_at(
        deadline,
        execute_tool_with_registry(
            plugins,
            &registry,
            &turn_id,
            id,
            name,
            args,
            provider,
            model,
            approval_mode,
            approvals,
            channel,
            chat,
            thread,
            session,
            sessions,
            workspace,
            tools_enabled,
            schedule_enabled,
            shell_enabled,
            notices,
            deadline,
            &mut failed_tool,
            scheduled_destination.as_ref(),
            schedule_run_id,
            tool_call,
        ),
    )
    .await
    {
        Ok(Ok(output)) => {
            progress::Pace::record(&registry.route.pace, name);
            output
        }

        Ok(Err(error)) => {
            if let Some(run) = &registry.run
                && outcome_unknown(changes, error.as_ref(), failed_tool.is_some())
            {
                sessions
                    .lock()
                    .map_err(|_| krabb_core::Error::Protocol(state::POISONED.into()))?
                    .uncertain_task_step(&run.id, run.generation)
                    .map_err(krabb_core::Error::Io)?;
            }

            if let Some(failed) = failed_tool {
                restart_tool(plugins, &failed).await;
            }

            return Ok(Response::fail(id, -32000, sentence(error.to_string())));
        }

        Err(_) => {
            if let Some(run) = &registry.run
                && changes
            {
                sessions
                    .lock()
                    .map_err(|_| krabb_core::Error::Protocol(state::POISONED.into()))?
                    .uncertain_task_step(&run.id, run.generation)
                    .map_err(krabb_core::Error::Io)?;
            }

            if let Some(failed) = registry.owners.get(name) {
                restart_tool(plugins, failed).await;
            }

            return Ok(Response::fail(id, -32000, "The turn exceeded its time limit."));
        }
    };

    Ok(Response::ok(id, tool_result_value(output)?))
}

/// Whether a failed call may have changed something the model was not told about: a changing
/// call whose plugin failed mid-call or whose result the host could not record. A failure the
/// tool reported reaches the model as its answer, so nothing about it is in doubt.
fn outcome_unknown(
    changes: bool,
    error: &(dyn std::error::Error + 'static),
    plugin_failed: bool,
) -> bool {
    changes && (plugin_failed || host_failed(error))
}

/// Whether the host itself failed around a call, so its result may not have been recorded.
pub(crate) fn host_failed(error: &(dyn std::error::Error + 'static)) -> bool {
    error.is::<std::io::Error>() || error.to_string() == state::POISONED
}
