//! Executes plugin and host tool calls for a turn.

mod approvals;
mod calls;
mod controls;
mod gates;
mod host;

use crate::*;

use approvals::*;
use controls::*;
use gates::*;

pub(crate) use approvals::{
    approval_display, approval_message, approval_params, approval_text, approval_view,
};

#[cfg(all(test, unix))]
pub(crate) use approvals::prompt;
#[cfg(test)]
pub(crate) use calls::decode_tool_result;
#[cfg(test)]
pub(crate) use calls::legacy_tool_registry;
#[cfg(all(test, unix))]
pub(crate) use calls::tool;
pub(crate) use calls::{tool_result_text, tool_with_registry, unanswered};
pub(crate) use controls::{ScheduledMessage, scheduled_message};
pub(crate) use gates::prompts;
#[cfg(all(test, unix))]
pub(crate) use host::host_tool;
pub(crate) use host::host_tool_with_registry;

/// How long an additional plugin may take to answer a merged read before Krabb goes on
/// without it.
pub(crate) const ADDITIONAL_LIMIT: std::time::Duration = std::time::Duration::from_secs(5);

#[allow(clippy::too_many_arguments)]
#[cfg(test)]
pub(crate) async fn execute_tool(
    plugins: &Plugins,
    id: u64,
    name: &str,
    args: serde_json::Value,
    provider: &str,
    model: &str,
    approval_mode: ApprovalMode,
    approvals: Arc<AsyncMutex<approval::Gate>>,
    channel: &str,
    chat: &str,
    thread: Option<&str>,
    session: &str,
    sessions: &Arc<Mutex<state::Store>>,
    workspace: Option<&Path>,
    tools_enabled: bool,
    schedule_enabled: bool,
    shell_enabled: bool,
    notices: tokio::sync::mpsc::Sender<StreamNotice>,
    deadline: tokio::time::Instant,
    failed_tool: &mut Option<String>,
    scheduled_destination: Option<&AuthorizedDestination>,
    schedule_run_id: Option<u64>,
    tool_call: usize,
) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
    let mut registry = legacy_tool_registry(Some(name));

    if channel == "scheduler" {
        registry.execution = state::SessionKind::Schedule;
    }

    let result = execute_tool_with_registry(
        plugins,
        &registry,
        "test-turn",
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
        failed_tool,
        scheduled_destination,
        schedule_run_id,
        tool_call,
    )
    .await?;

    Ok(tool_result_text(&result))
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn execute_tool_with_registry(
    plugins: &Plugins,
    registry: &ToolRegistry,
    turn_id: &str,
    id: u64,
    name: &str,
    mut args: serde_json::Value,
    provider: &str,
    model: &str,
    approval_mode: ApprovalMode,
    approvals: Arc<AsyncMutex<approval::Gate>>,
    channel: &str,
    chat: &str,
    thread: Option<&str>,
    session: &str,
    sessions: &Arc<Mutex<state::Store>>,
    workspace: Option<&Path>,
    tools_enabled: bool,
    schedule_enabled: bool,
    shell_enabled: bool,
    notices: tokio::sync::mpsc::Sender<StreamNotice>,
    deadline: tokio::time::Instant,
    failed_tool: &mut Option<String>,
    scheduled_destination: Option<&AuthorizedDestination>,
    schedule_run_id: Option<u64>,
    tool_call: usize,
) -> Result<ToolResult, Box<dyn std::error::Error + Send + Sync>> {
    // The caller's deadline moves on by what the turn waits on a person from here.
    let waited = registry.route.pace.borrow().waited();

    if registry.route.handoff.borrow().is_some() {
        return Err("The background task is already saved; do not repeat its work.".into());
    }

    if let Some(values) = args.as_object_mut() {
        values.remove(access::ELEVATE);
        values.remove(access::files::REACH);
    }

    let purpose = approval::purpose::take(&registry.specs, name, &mut args);

    if let Some(run) = &registry.run {
        sessions.lock().map_err(|_| state::POISONED)?.check_task_step(&run.id, run.generation)?;
    }

    let grant = {
        let store = sessions.lock().map_err(|_| state::POISONED)?;
        let source = registry.source.clone().unwrap_or_else(|| sharing::principal(channel));

        access::turn(&plugins.config, source, channel, store.sessions.get(session))
    };

    // Refused before the gate, so a role below the minimum never reaches an approval prompt.
    // Without presets or roles the later check refuses as it always has.
    if name == personality::TOOL
        && !grant.legacy
        && !personality::permitted(&plugins.config, &grant)
    {
        return Ok(ToolResult::text(personality::refusal(&plugins.config, &grant)));
    }

    let folder = access::files::folder(&grant, session, workspace)?;
    let workspace = folder.as_deref().or(workspace);

    let source = registry.source.clone().unwrap_or_else(|| sharing::principal(channel));
    let scope = access::rules::scope(&source, chat);
    let saved = approvals.lock().await.rules.clone();
    let replayed = approved_in_task(registry, sessions, name, &args)?;
    let lasting = access::rules::Rule::new(&scope, name, &args, access::Role::Owner).is_some();

    let gate = access::gate(&plugins.config, &saved, &grant, &scope, name, &args, approval_mode)
        .map(|verdict| match verdict {
            access::Verdict::Ask if replayed => access::Verdict::Run,
            verdict => verdict,
        })
        .map(|verdict| (verdict, grant.preset, grant.role));

    let asks = match gate {
        Some((access::Verdict::Deny, ..)) => {
            return Ok(ToolResult::text(access::refusal(&grant, name, &args)));
        }

        Some((verdict, ..)) => verdict == access::Verdict::Ask,
        None => approval_mode == ApprovalMode::Prompt && mutating(name, &args),
    };

    if let Some((access::Verdict::Run, preset, _)) = gate
        && mutating(name, &args)
    {
        info!(tool = name, %preset, "ran a tool without asking under the preset");
    }

    if registry.execution == state::SessionKind::Foreground && asks {
        let text = approval_text(name, &args, purpose.as_deref());

        if text.len() > APPROVAL_TEXT_LIMIT {
            return Err(failure::blocked(concat!(
                "The proposed action exceeds the approval display limit. ",
                "Its goal and context are saved."
            )));
        }

        let run = registry.run.as_ref().ok_or("The task worker generation is missing.")?;

        sessions
            .lock()
            .map_err(|_| state::POISONED)?
            .request_approval(run, id, name, &args, &text)?;
        registry.route.handoff.send_replace(Some(String::new()));
        plugins.tasks.wake.notify_one();

        return Ok(ToolResult::text(
            "Approval was requested. Nothing ran; the host continues after the decision.",
        ));
    }

    if name == progress::NAME {
        if !progress::offered(&registry.route.pace.borrow(), *registry.route.kind.borrow()) {
            return Ok(ToolResult::text("Updates are unavailable here; continue the work."));
        }

        let milestone = match progress::Milestone::parse(args) {
            Ok(milestone) => milestone,

            Err(_) => {
                return Ok(ToolResult::text(
                    "An update must be one short line of at most 200 bytes, so it was not sent. \
                     Continue the work.",
                ));
            }
        };

        if !progress::milestone(&registry.route, &milestone) {
            return Ok(ToolResult::text("The update was skipped to keep pace; continue the work."));
        }

        let saved = sessions
            .lock()
            .map_err(|_| state::POISONED)?
            .append_progress(session, &milestone.message);

        if let Err(error) = saved {
            warn!(session, error = %error, "The update could not be saved.");
        }

        notices
            .send(StreamNotice::Progress(milestone.message))
            .await
            .map_err(|_| "The progress receiver is unavailable.")?;

        return Ok(ToolResult::text("The update was sent; continue the work."));
    }

    if mutating(name, &args) && name != routing::NAME {
        registry.workspace.hold().await;
    }

    let _mutation = if (mutating(name, &args) && name != routing::NAME) || name == tasks::CHECKPOINT
    {
        Some(registry.route.gate.lock().await)
    } else {
        None
    };

    if let Some(run) = &registry.run {
        sessions.lock().map_err(|_| state::POISONED)?.check_task_step(&run.id, run.generation)?;
    }

    let fast = *registry.route.kind.borrow() == routing::Kind::Fast;

    if mutating(name, &args) && fast {
        registry.route.kind.send_replace(routing::Kind::Thoughtful);
    }

    if name == tasks::input::NAME {
        let run = registry.run.as_ref().ok_or("This conversation has no saved task input.")?;
        let store = sessions.lock().map_err(|_| state::POISONED)?;

        return Ok(ToolResult::text(tasks::input::read(&store, &run.id, &args)?));
    }

    if name == tasks::CHECKPOINT {
        if registry.execution != state::SessionKind::Task {
            return Err("Checkpoints are available only inside a background task.".into());
        }

        {
            let mut store = sessions.lock().map_err(|_| state::POISONED)?;
            let run = registry.run.as_ref().ok_or("Task generation is missing.")?;
            store.check_task_step(&run.id, run.generation)?;
            tasks::apply(&mut store, session, args)?;
        }

        registry.route.handoff.send_replace(Some(String::new()));

        plugins.tasks.wake.notify_one();

        return Ok(ToolResult::text("Checkpoint saved; this execution step has ended."));
    }

    if let Some(action) = tasks::action(name) {
        if channel == "scheduler" || !registry.execution.interactive() {
            return Err("Unattended work cannot control other background tasks.".into());
        }

        if action == "list" {
            return control_task(sessions, session, action, &args, plugins);
        }
    }

    let route =
        if name == routing::NAME { Some(routing::Route::parse(args.clone())?) } else { None };

    let _route_guard = if let Some(route) = &route {
        if !registry.execution.interactive() {
            return Err("Scheduled execution cannot classify or create background tasks.".into());
        }

        match route.kind {
            routing::Kind::Fast => return Ok(ToolResult::text("Answer the request directly.")),

            routing::Kind::Thoughtful => {
                registry.route.kind.send_replace(routing::Kind::Thoughtful);

                if !registry.route.announced.swap(true, std::sync::atomic::Ordering::Relaxed)
                    && progress::open(&registry.route, route.language.as_deref())
                {
                    let saved = sessions
                        .lock()
                        .map_err(|_| state::POISONED)?
                        .append_progress(session, &route.message);

                    if let Err(error) = saved {
                        warn!(session, error = %error, "The progress message could not be saved.");
                    }

                    notices
                        .send(StreamNotice::Progress(route.message.clone()))
                        .await
                        .map_err(|_| "The progress receiver is unavailable.")?;

                    registry.route.acknowledged.store(true, std::sync::atomic::Ordering::Relaxed);
                }

                return Ok(ToolResult::text("Continue the work and return the complete answer."));
            }

            routing::Kind::Background => {
                if !registry.route.background.load(std::sync::atomic::Ordering::Relaxed) {
                    return Ok(ToolResult::text(
                        "Background tasks are unavailable here; no task was saved. Answer \
                            directly.",
                    ));
                }

                if sessions
                    .lock()
                    .map_err(|_| state::POISONED)?
                    .sessions
                    .get(session)
                    .is_some_and(|session| session.phase == "unsafe")
                {
                    return Err("Start background work before performing mutating actions.".into());
                }

                let guard = registry.route.gate.lock().await;

                if registry.route.handoff.borrow().is_some() {
                    return Err("The background task is already saved.".into());
                }

                args["context"] = if let Some(run) = &registry.run {
                    let store = sessions.lock().map_err(|_| state::POISONED)?;
                    let task = store.task(&run.id)?;
                    serde_json::json!({"provider":task.provider, "model":task.model,
                        "workspace":task.workspace, "origin":task.origin,
                        "tools":task.tools, "shell":task.shell})
                } else {
                    tasks::capture(
                        &*sessions.lock().map_err(|_| state::POISONED)?,
                        provider,
                        model,
                        workspace.ok_or("A background workspace is required.")?,
                        channel,
                        chat,
                        thread,
                        session,
                        tools_enabled
                            && registry
                                .specs
                                .iter()
                                .any(|spec| !HOST_TOOLS.contains(&spec.name.as_str())),
                        shell_enabled,
                    )?
                };

                Some(guard)
            }
        }
    } else {
        None
    };

    if workspace.is_some_and(worktree::isolated)
        && !(worktree::tool(name)
            && registry.owners.get(name).is_some_and(|owner| owner == "tools")
            || matches!(name, "memory_search" | "memory_remember" | "data_query" | routing::NAME)
            || tasks::action(name).is_some())
    {
        return Err("This tool cannot enforce the isolated workspace boundary.".into());
    }

    if matches!(name, "shell_run" | "git_run" | "file_patch") && !shell_enabled {
        return Err(refusal(
            "Shell access is not authorized for this turn.",
            registry.source.as_ref(),
            channel,
            "shell=true",
        )
        .into());
    }

    if name.starts_with("schedule_") && !schedule_enabled {
        return Err("Scheduling is not authorized for this sender.".into());
    }

    if name == "schedule_list" && !schedule_listing_allowed(registry.execution) {
        return Err("Schedule listing is available only to local administrators.".into());
    }

    let mut schedule_label = None;

    if matches!(
        name,
        "schedule_list"
            | "schedule_cancel"
            | "schedule_pause"
            | "schedule_resume"
            | "schedule_run"
            | "schedule_retry"
            | "schedule_update"
    ) {
        let destinations = if name == "schedule_update" {
            let destinations = schedules::parse(&args["destinations"])?;

            schedules::confine(&grant, &destinations, channel, chat, session)?;

            Some(destinations)
        } else {
            None
        };

        let source = registry.source.clone().unwrap_or_else(|| sharing::principal(channel));

        // The schema keeps `scheduler` out of a model's arguments, so it only returns here in a
        // replayed approval, naming the scheduler its name was resolved to.
        let resolved = args.get("scheduler").filter(|scheduler| scheduler.is_string()).cloned();

        args = serde_json::json!({
            "id": args["id"], "page": args["page"],
            "caller": {
                "channel": channel, "chat": chat, "thread": thread, "session": session,
                "source": source,
                "access": sharing::access(&plugins.config, &source, session,
                    sharing::Data::Schedules, registry.reach(&plugins.config))?
            }
        });

        if let Some(scheduler) = resolved {
            args["scheduler"] = scheduler;
        }

        if let Some(destinations) = destinations {
            args["destinations"] = serde_json::to_value(destinations)?;

            // Shared visibility lets a chat see another chat's schedules. Below admin it must
            // not also let that chat pull their deliveries to itself, so only the schedule's
            // own conversation may retarget it.
            if !grant.legacy
                && grant.role < access::Role::Admin
                && let Some(caller) = args["caller"].as_object_mut()
            {
                caller.remove("access");
            }
        }

        // Resolved with the caller the scheduler checks next, so a name reaches only a schedule
        // this conversation could already control by its ID.
        if let Some(selector) = args["id"].as_str() {
            let (scheduler, schedule, label) =
                schedules::owners::named(plugins, id, &args["caller"], selector).await?;

            schedule_label = Some(label);
            args["id"] = schedule.into();
            args["scheduler"] = scheduler.into();
        }
    }

    if name == "schedule_propose"
        && let serde_json::Value::Object(values) = &mut args
    {
        values.retain(|key, _| {
            matches!(
                key.as_str(),
                "instruction"
                    | "message_destination"
                    | "destinations"
                    | "delay_seconds"
                    | "run_at"
                    | "cron"
                    | "repeat_seconds"
                    | "timezone"
                    | "missed"
                    | "retries"
                    | "on_failure"
            )
        });

        let instruction = values
            .get("instruction")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let destinations =
            values.remove("destinations").map(|value| schedules::parse(&value)).transpose()?;

        if let Some(destinations) = &destinations {
            schedules::confine(&grant, destinations, channel, chat, session)?;
        }

        let message_destination = values
            .remove("message_destination")
            .map(|value| {
                authorized_destination(&value)
                    .ok_or("The scheduled message destination is invalid.")
            })
            .transpose()?
            .or_else(|| {
                if destinations.is_none() { requested_tui_destination(&instruction) } else { None }
            });

        if let Some(destination) = &message_destination {
            let named = std::slice::from_ref(destination);

            schedules::confine(&grant, named, channel, chat, session)?;
        }

        if destinations.is_some() && message_destination.is_some() {
            return Err("Choose destinations or the legacy message_destination, not both.".into());
        }

        if message_destination.as_ref().is_some_and(|destination| {
            destination.channel == krabb_core::client::TUI
                && destination.chat != session
                && !(destination.chat == "tui-default"
                    && requested_tui_destination(&instruction).is_some())
        }) {
            return Err("A TUI message must target the originating TUI session, or the explicitly requested default TUI chat.".into());
        }

        let schedule_tools_enabled = tools_enabled
            && registry.specs.iter().any(|spec| !HOST_TOOLS.contains(&spec.name.as_str()));

        let (private, sender, roles, source) = {
            let store = sessions.lock().map_err(|_| state::POISONED)?;
            let current = store.sessions.get(session);
            let creator = current.and_then(|session| session.origin.as_ref());

            (
                current.map(|session| session.private),
                creator.and_then(|origin| origin.sender.clone()).or_else(|| {
                    current
                        .and_then(|session| session.inflight.as_ref())
                        .and_then(|message| message.sender.clone())
                }),
                creator.map(|origin| origin.roles.clone()).unwrap_or_else(|| {
                    current.map(|session| session.inflight_roles.clone()).unwrap_or_default()
                }),
                current
                    .and_then(|session| session.source.clone())
                    .unwrap_or_else(|| sharing::principal(channel)),
            )
        };

        values.insert(
            "context".into(),
            serde_json::json!({
                "provider": provider,
                "model": model,
                "workspace": workspace.map(|value| value.display().to_string()),
                "origin": {
                    "source": source,
                    "channel": channel,
                    "chat": chat,
                    "thread": thread,
                    "session": session,
                    "private": private,
                    "sender": sender,
                    "roles": roles
                },

                "message_destination": message_destination,
                "tools": schedule_tools_enabled,
                "shell": shell_enabled
            }),
        );

        if let Some(destinations) = destinations {
            values.get_mut("context").expect("captured context")["destinations"] =
                serde_json::to_value(destinations)?;
        }
    }

    let changes = mutating(name, &args);

    let asks = match gate {
        Some((verdict, ..)) => verdict == access::Verdict::Ask,
        None => changes,
    };

    let approval_mode = match (gate, approval_mode) {
        (Some(_), _) => ApprovalMode::Prompt,
        (None, ApprovalMode::Auto) if name == settings::TOOL => ApprovalMode::Prompt,
        (None, mode) => mode,
    };

    let approve = match (asks, approval_mode) {
        (false, _) => changes && gate.is_some(),

        (true, ApprovalMode::Off) => {
            return Err(refusal(
                "Approval policy blocks mutating tools.",
                registry.source.as_ref(),
                channel,
                "approval=prompt",
            )
            .into());
        }

        (true, ApprovalMode::Auto) => true,

        (true, ApprovalMode::Prompt)
            if !prompts(plugins, channel, registry.source.as_ref()).await =>
        {
            let text = if name == settings::TOOL {
                "This channel cannot show approval prompts, so settings cannot change here. The \
                 owner can change them with `krabb config set`."
                    .into()
            } else if name == personality::TOOL {
                "This channel cannot show approval prompts, so the personality cannot change \
                 here. The owner can change it with `krabb hatch` or in the TUI."
                    .into()
            } else {
                format!(
                    "This channel cannot show approval prompts, so nothing ran. The owner can \
                     allow such actions without a prompt with `krabb config set \
                     channels.{channel}.approval=auto --force`."
                )
            };

            return Ok(ToolResult::text(text));
        }

        (true, ApprovalMode::Prompt) => {
            let arguments = approval_display(name, &args, channel)?;

            let (summary, text) = if name == settings::TOOL {
                let source =
                    registry.source.as_ref().ok_or("This conversation has no settings section.")?;

                let fact = settings::describe(source, &args)?;
                let blocks = approval::action::blocks(name, &args);
                let text = approvals::prompt(&fact, &blocks, purpose.as_deref(), true);

                (approval::facts::summary(fact, purpose.as_deref()), text)
            } else {
                let mut shown = approval_view(name, &args, channel);
                let mut described = args.clone();

                // A person knows a schedule by its name, while the approval binds to its ID.
                if let Some(label) = schedule_label {
                    shown["id"] = label.into();
                    described["id"] = shown["id"].clone();
                }

                (
                    approval_summary(name, &described, purpose.as_deref()),
                    approval_message(name, &described, &shown, purpose.as_deref()),
                )
            };

            if text.len() > APPROVAL_TEXT_LIMIT {
                return Err(concat!(
                    "The request exceeds the approval display limit. ",
                    "Shorten it so it can be reviewed in full."
                )
                .into());
            }

            let target = approval::Target {
                source: registry.source.clone().unwrap_or_else(|| sharing::principal(channel)),
                channel: channel.into(),
                chat: chat.into(),
                thread: thread.map(str::to_owned),
                session: session.into(),
                tool: name.into(),
                args: args.clone(),
                requester: gate.map(|(_, _, role)| role),
            };

            let permission_scope = sharing::approvals(
                &plugins.config,
                &target.source,
                registry.reach(&plugins.config),
            );
            let approval_workspace =
                workspace.map(Path::to_path_buf).unwrap_or_else(workspace_root);
            let approval_workspace = Some(
                std::fs::canonicalize(&approval_workspace)
                    .unwrap_or(approval_workspace)
                    .display()
                    .to_string(),
            );
            // Settings and personality changes are always decided afresh, so an approval of the
            // same words never replays a change the owner has since undone.
            let fresh = name == settings::TOOL || name == personality::TOOL;

            let cached = if workspace.is_some_and(worktree::isolated) || fresh {
                None
            } else {
                // A decision made for a lower role's request never answers a higher role's.
                approvals.lock().await.decision(&target, &approval_workspace, |previous| {
                    let source = previous.source.clone();
                    previous.requester >= target.requester
                        && permission_scope.contains(&source)
                        && sharing::configured(&plugins.config, &source)
                        && !sharing::isolated(&plugins.config, &source)
                })
            };

            if let Some(approved) = cached {
                if !approved {
                    return Ok(ToolResult::text(
                        "The matching operation was denied under the shared approval policy.",
                    ));
                }

                true
            } else {
                let challenge =
                    approvals.lock().await.issue_in(target, approval_workspace, summary)?;

                // A settings change is never saved to resume later, so no stored approval can
                // grant authority after the conversation has moved on.
                let saved_run = registry.run.as_ref().filter(|_| !fresh);

                if let Some(run) = saved_run {
                    let saved = sessions
                        .lock()
                        .map_err(|_| state::POISONED)?
                        .propose_approval(run, id, name, &args, &text);

                    if let Err(error) = saved {
                        approvals.lock().await.cancel(&challenge.approve);
                        return Err(error.into());
                    }
                }

                let _waiting = progress::Waiting::new(&registry.route.pace);

                let expires = registry
                    .until
                    .unwrap_or(deadline)
                    .min(tokio::time::Instant::now() + plugins.config.limits.approval());

                let delivered = notices
                    .send(StreamNotice::Approval {
                        chat: chat.into(),
                        thread: thread.map(str::to_owned),
                        tool: name.into(),
                        arguments,
                        command: args["command"].as_str().map(str::to_owned),
                        text,
                        approve: challenge.approve.clone(),
                        deny: challenge.deny,
                        always: (gate.is_some() && lasting).then_some(challenge.always),
                        deadline: expires,
                    })
                    .await
                    .is_ok();

                if !delivered {
                    approvals.lock().await.cancel(&challenge.approve);
                }

                let mut decided = challenge.answer;

                let answer = if delivered {
                    match tokio::time::timeout_at(expires, &mut decided).await {
                        Ok(answer) => answer.ok(),

                        Err(_) => {
                            approvals.lock().await.cancel(&challenge.approve);

                            // An answer may have arrived just before the request was withdrawn.
                            decided.try_recv().ok()
                        }
                    }
                } else {
                    None
                };

                match (answer, saved_run) {
                    (Some(approved), Some(run)) => {
                        sessions.lock().map_err(|_| state::POISONED)?.withdraw_approval(run, id)?;

                        if !approved {
                            return Ok(ToolResult::text(
                                "The request was denied. No changes were made.",
                            ));
                        }

                        true
                    }

                    (Some(true), None) => true,

                    (Some(false), None) => {
                        return Ok(ToolResult::text(
                            "The request was denied. No changes were made.",
                        ));
                    }

                    (None, Some(run)) => {
                        sessions.lock().map_err(|_| state::POISONED)?.escalate_approval(run)?;
                        registry.route.handoff.send_replace(Some(String::new()));
                        plugins.tasks.wake.notify_one();

                        return Ok(ToolResult::text(
                            "The approval is saved with the task. Nothing ran; it continues after \
                                the decision.",
                        ));
                    }

                    (None, None) if !delivered => {
                        return Err("The channel approval handler is unavailable.".into());
                    }

                    (None, None) => {
                        return Ok(ToolResult::text(
                            "The approval expired, so nothing ran. Ask again to retry.",
                        ));
                    }
                }
            }
        }
    };

    if let Some(offer) = registry.operations.get(name) {
        return operations::start(offer, &args, id, registry, plugins, sessions).await;
    }

    if changes && approve {
        let mut store = sessions.lock().map_err(|_| state::POISONED)?;

        store.phase_turn(session, registry.run.as_ref(), "unsafe")?;
    }

    if let Some(route) = route {
        let id = if let Some(run) = &registry.run {
            sessions
                .lock()
                .map_err(|_| state::POISONED)?
                .promote_foreground(run, &route.instruction)?;
            run.id.clone()
        } else {
            tasks::enqueue(
                &mut *sessions.lock().map_err(|_| state::POISONED)?,
                &route,
                &args["context"],
            )?
        };

        registry.route.handoff.send_replace(Some(route.message));
        plugins.tasks.wake.notify_one();

        return Ok(ToolResult::text(format!("Background task {id} is saved.")));
    }

    if let Some(action) = tasks::action(name) {
        return control_task(sessions, session, action, &args, plugins);
    }

    if name == settings::TOOL {
        let source =
            registry.source.as_ref().ok_or("This conversation has no settings section.")?;

        if !settings::offered(
            &plugins.config,
            source,
            approval_mode,
            registry.execution == state::SessionKind::Conversation,
            workspace.is_some_and(worktree::isolated),
        ) {
            return Err("Settings cannot be changed from this conversation.".into());
        }

        let (text, restart) = settings::apply(&home(), source, &args)?;

        if restart {
            registry.restart.store(true, std::sync::atomic::Ordering::Release);
        }

        return Ok(ToolResult::text(text));
    }

    if name == slash::TOOL || name == personality::TOOL {
        let personal = name == personality::TOOL;

        if personal {
            let conversation = registry.execution == state::SessionKind::Conversation;
            let isolated = workspace.is_some_and(worktree::isolated);

            if !personality::offered(&plugins.config, &grant, approval_mode, conversation, isolated)
            {
                return Err("Krabb's personality cannot be changed from this conversation.".into());
            }
        }

        if personal && registry.held {
            let change = args["change"].as_str().unwrap_or_default();

            return Ok(ToolResult::text(personality::defer(&registry.deferred, change, grant)?));
        }

        let caller = slash::Caller {
            integration: channel,
            chat,
            thread,
            session,
            sender: None,
            tools: tools_enabled,
            owner: false,
            private: false,
            origin: slash::Origin::Tool,
            grant,
        };

        let stop = Stop::new();
        let call = id.saturating_add(1);

        if personal {
            let change = args["change"].as_str().unwrap_or_default();

            let text = personality::change(
                plugins,
                sessions,
                &approvals,
                &stop,
                provider,
                model,
                call,
                &caller,
                change,
                &registry.personality,
            )
            .await;

            return Ok(ToolResult::text(text));
        }

        let cancels = Arc::new(Mutex::new(BTreeMap::new()));

        let host = slash::Host {
            plugins,
            sessions,
            cancels: &cancels,
            approvals: &approvals,
            stop: &stop,
            provider,
            model,
            call,
            answering: false,
            home: None,
        };

        return Ok(ToolResult::text(slash::call(&host, &caller, &args).await?));
    }

    if name == "message_send" {
        if registry.execution != state::SessionKind::Schedule {
            return Err("Message sending is available only to scheduled tasks.".into());
        }

        let message = scheduled_message(&args)?;

        let Some(destination) = scheduled_destination else {
            return Err("This schedule has no authorized message destination.".into());
        };

        if !matches_authorized_destination(&message, destination) {
            return Err("Message destination does not match the schedule's authorization.".into());
        }

        if message.channel == krabb_core::client::TUI {
            let run_id = schedule_run_id.ok_or("Scheduled run ID is missing.")?;
            let delivery_id = scheduled_delivery_id(session, run_id, tool_call);

            let message_id =
                scheduled_tui_notice_id(session, unix_timestamp_millis(), run_id, tool_call);

            let mut store = sessions.lock().map_err(|_| state::POISONED)?;

            store.ensure(&message.chat, model)?;

            if store.sessions[&message.chat]
                .messages
                .iter()
                .any(|existing| existing.id == delivery_id || existing.id.ends_with(&delivery_id))
            {
                return Ok(ToolResult::text(format!(
                    "Message was already added to TUI session {}.",
                    message.chat
                )));
            }

            store.append_notice(
                &message.chat,
                Message {
                    id: message_id,
                    session: message.chat.clone(),
                    role: Role::Assistant,
                    sender: Some("scheduler".into()),
                    content: vec![Content::Text { text: message.text }],
                },
            )?;

            info!(session = %message.chat, schedule = %session, "Scheduled message added to a TUI session.");

            return Ok(ToolResult::text(format!("Message added to TUI session {}.", message.chat)));
        }

        let plugin = plugins
            .get(&message.channel)
            .await
            .filter(|plugin| plugin.supports(Capability::Channel))
            .ok_or_else(|| format!("Channel plugin {} is not available.", message.channel))?;

        drop(plugin);

        let run_id = schedule_run_id.ok_or("Scheduled run ID is missing.")?;
        let delivery_id = scheduled_delivery_id(session, run_id, tool_call);

        sessions.lock().map_err(|_| state::POISONED)?.queue_delivery(
            delivery_id,
            &message.channel,
            &message.chat,
            message.private,
            message.thread,
            &message.text,
        )?;

        info!(channel = %message.channel, schedule = %session, "Scheduled message queued for delivery.");

        return Ok(ToolResult::text(format!(
            "Message queued for delivery through {}.",
            message.channel
        )));
    }

    let origin = if !registry.execution.interactive() {
        sessions
            .lock()
            .map_err(|_| state::POISONED)?
            .sessions
            .get(session)
            .and_then(|session| session.origin.clone())
    } else {
        None
    };

    let source = registry.source.clone().unwrap_or_else(|| sharing::principal(channel));

    let scope = origin
        .map_or_else(|| origin::scope(&source, session, chat, thread), |origin| origin.scope());

    if gate.is_some()
        && access::elevated(name, &args)
        && let Some(values) = args.as_object_mut()
    {
        info!(tool = name, role = %grant.role, "runs an approved admin command");
        values.insert(access::ELEVATE.into(), serde_json::Value::Bool(true));
    }

    // Written after the approval, over whatever the model may have put there.
    if name == "shell_run"
        && registry.owners.get(name).is_some_and(|owner| owner == "tools")
        && let Some(values) = args.as_object_mut()
    {
        let waited = registry.route.pace.borrow().waited().saturating_sub(waited);
        let end = registry.until.map_or(deadline, |until| until.min(deadline + waited));
        let left = end.saturating_duration_since(tokio::time::Instant::now());
        let task = registry.execution == state::SessionKind::Task;
        let seconds = plugins.config.limits.shell(task, left);

        if seconds == 0 {
            return Err("Too little time is left in this turn to run a command.".into());
        }

        values.insert(krabb_core::limits::SHELL_SECONDS.into(), seconds.into());
    }

    tool_with_registry(
        plugins,
        registry,
        id,
        name,
        args,
        approve,
        workspace,
        &scope,
        session,
        turn_id,
        failed_tool,
    )
    .await
}

pub(crate) fn tool_result_value(result: ToolResult) -> krabb_core::Result<serde_json::Value> {
    let mut text = tool_result_text(&result);

    if let Some(metadata) = &result.metadata {
        text.push_str("\nTool metadata: ");
        text.push_str(&metadata.to_string());
    }

    let mut value = serde_json::to_value(result)?;

    if let serde_json::Value::Object(fields) = &mut value {
        fields.insert("text".into(), serde_json::Value::String(text));
    }

    Ok(value)
}

/// How the host answers a call whose arguments do not fit, before anything runs.
pub(crate) const WRONG_ARGUMENTS: i64 = -32602;

pub(crate) fn track_scheduled_tool_response(
    response: Response,
    failures: Option<&Arc<Mutex<Vec<String>>>>,
) -> Response {
    // A call with wrong arguments ran nothing, and the model may have corrected it since.
    if let Some(error) = &response.error
        && error.code != WRONG_ARGUMENTS
    {
        record_tool_failure(failures, &error.message);
    }

    response
}

/// Notes a failed call for a background step or scheduled run, which fails it when it ends
/// even though the model saw the failure and went on.
pub(crate) fn record_tool_failure(failures: Option<&Arc<Mutex<Vec<String>>>>, message: &str) {
    if let Some(failures) = failures
        && let Ok(mut failures) = failures.lock()
        && failures.len() < 8
    {
        failures.push(clip(diagnostic(message), 500));
    }
}

pub(crate) async fn restart_tool(plugins: &Plugins, id: &str) {
    let Some(process) = plugins.get(id).await else {
        return;
    };

    match process.restart().await {
        Ok(()) => info!(plugin = id, "Plugin restarted after a tool transport failure."),
        Err(restart) => warn!(
            plugin = id,
            error = %diagnostic(sentence(restart.to_string())),
            "Plugin could not restart after a tool transport failure."
        ),
    }
}

#[cfg(test)]
mod tests;
