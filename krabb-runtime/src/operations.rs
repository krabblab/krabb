use super::*;
use krabb_core::operation::{self, Input, Query, Receipt, Spec, Start};
use state::TaskStatus;

/// The plugin trusted as the runner unless the owner selects another one by name.
pub(crate) const RUNNER: &str = "runner";
const DECLARATIONS: usize = 16;
const DECLARATION_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Config {
    pub max_seconds: Option<u64>,
}

impl Config {
    pub fn validate(&self) -> Result<(), String> {
        if self.max_seconds == Some(0) {
            return Err("Operation allowance must be a positive number of seconds.".into());
        }

        Ok(())
    }
}

#[derive(Clone)]
pub(crate) struct Offer {
    plugin: String,
    spec: Spec,
    instance: std::sync::Weak<Live>,
    generation: u64,
}

impl std::fmt::Debug for Offer {
    fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        output
            .debug_struct("Offer")
            .field("plugin", &self.plugin)
            .field("spec", &self.spec)
            .finish()
    }
}

impl Offer {
    fn tool(&self) -> ToolSpec {
        ToolSpec {
            name: format!("{}_{}", self.plugin, self.spec.name),
            description: Some(format!(
                concat!(
                    "{} The host saves the operation handle, monitors it without inference, ",
                    "and resumes this task when it settles. Supply one contextual ",
                    "acknowledgement in message. Do not restart an accepted operation."
                ),
                self.spec.description
            )),
            schema: serde_json::json!({"type":"object", "properties":{
                "arguments":self.spec.input, "message":{"type":"string"}
            }, "required":["arguments","message"], "additionalProperties":false}),
        }
    }
}

/// Declarations listed by one runner process; a restart or replacement lists them again.
pub(crate) struct Catalog {
    instance: std::sync::Weak<Live>,
    generation: u64,
    offers: BTreeMap<String, Offer>,
}

pub(crate) async fn discover(plugins: &Plugins) -> Result<BTreeMap<String, Offer>, PluginError> {
    // A runner starts external work on the owner's behalf, so a plugin that only claims the
    // capability is not trusted with it until the owner selects it as the runner.
    let Some((runner, plugin)) = plugins.find(Capability::Runner).await else {
        return Ok(BTreeMap::new());
    };

    let table = plugins.table();
    let selected =
        table.get(Capability::Runner.name()).and_then(|choice| choice.primary.as_deref());

    if runner != RUNNER && selected != Some(runner.as_str()) {
        return Ok(BTreeMap::new());
    }

    let generation = plugin.restart_generation();

    if let Some(catalog) =
        plugins.operations.lock().map_err(|_| "Operation lock is poisoned.")?.as_ref()
        && catalog.generation == generation
        && catalog.instance.upgrade().is_some_and(|instance| Arc::ptr_eq(&instance, &plugin))
    {
        return Ok(catalog.offers.clone());
    }

    let response = tokio::time::timeout(
        Duration::from_secs(2),
        plugin.call(Request::call(1, operation::LIST, serde_json::json!({}))),
    )
    .await;

    let Ok(Ok(response)) = response else { return Ok(BTreeMap::new()) };

    let offers = offers(response, &runner, &plugin, generation);

    *plugins.operations.lock().map_err(|_| "Operation lock is poisoned.")? =
        Some(Catalog { instance: Arc::downgrade(&plugin), generation, offers: offers.clone() });

    Ok(offers)
}

fn offers(
    response: Response,
    runner: &str,
    plugin: &Arc<Live>,
    generation: u64,
) -> BTreeMap<String, Offer> {
    let mut offers = BTreeMap::new();

    if response.error.is_some() {
        return offers;
    }

    let declarations = response.result.and_then(|value| value.get("operations").cloned());
    let specs = declarations.and_then(|value| {
        if value.as_array().is_none_or(|items| items.len() > DECLARATIONS)
            || serde_json::to_vec(&value).ok()?.len() > DECLARATION_BYTES
        {
            return None;
        }

        serde_json::from_value::<Vec<Spec>>(value).ok()
    });

    let Some(specs) = specs else {
        warn!(
            "Runner returned invalid operation declarations, and extended tools are unavailable."
        );
        return offers;
    };

    for spec in specs {
        let offer =
            Offer { plugin: runner.into(), spec, instance: Arc::downgrade(plugin), generation };
        let tool = offer.tool();

        if offer.spec.validate().is_err()
            || validate_tool_spec(&tool).is_err()
            || offers.insert(tool.name, offer).is_some()
        {
            warn!(
                "Runner returned invalid or duplicate operations, and extended tools are unavailable."
            );
            return BTreeMap::new();
        }
    }

    offers
}

/// Reads a validated receipt from an operation response; `call` names the request.
fn read_receipt(response: Response, call: &str) -> Result<Receipt, PluginError> {
    if let Some(error) = response.error {
        return Err(error.message.into());
    }

    let receipt: Receipt = serde_json::from_value(
        response.result.ok_or_else(|| format!("{call} returned no receipt."))?,
    )?;

    receipt.validate()?;
    Ok(receipt)
}

pub(crate) fn definitions(offers: &BTreeMap<String, Offer>) -> Vec<ToolSpec> {
    offers.values().map(Offer::tool).collect()
}

pub(crate) async fn start(
    offer: &Offer,
    args: &Value,
    id: u64,
    registry: &ToolRegistry,
    plugins: &Plugins,
    sessions: &Arc<Mutex<state::Store>>,
) -> Result<ToolResult, PluginError> {
    let run = registry.run.as_ref().ok_or("A durable task is required for an operation.")?;
    let message = args["message"]
        .as_str()
        .filter(|text| !text.trim().is_empty() && text.len() <= routing::MESSAGE_LIMIT)
        .ok_or("A contextual acknowledgement of at most 2,000 bytes is required.")?;

    let start = Start {
        id: format!("{}-op-{}-{id}", run.id, run.generation),
        name: offer.spec.name.clone(),
        arguments: args["arguments"].clone(),
    };

    start.validate()?;

    let plugin = plugins
        .get(&offer.plugin)
        .await
        .filter(|plugin| plugin.supports(Capability::Runner))
        .ok_or("Runner is unavailable, and the extended operation was not started.")?;

    if offer.instance.upgrade().is_none_or(|previous| !Arc::ptr_eq(&previous, &plugin))
        || offer.generation != plugin.restart_generation()
    {
        return Err(
            "Runner changed after discovery, so refresh its capabilities before starting.".into()
        );
    }

    let previous = {
        let mut store = sessions.lock().map_err(|_| crate::state::POISONED)?;
        let task = store.task(&run.id)?;
        let previous = (task.unsafe_step, task.next);

        store.prepare_operation(run, &offer.plugin, offer.spec.clone(), start.clone())?;
        previous
    };

    let result = registry
        .cleanup
        .call(
            Arc::clone(&plugin.process),
            Request::call(id, operation::START, serde_json::to_value(&start)?),
        )
        .await;

    if let Ok(Response { error: Some(error), .. }) = &result {
        sessions
            .lock()
            .map_err(|_| crate::state::POISONED)?
            .reject_operation(&run.id, &start.id, previous)?;

        return Ok(ToolResult::text(format!(
            "The runner refused the operation, and nothing was started. {}",
            krabb_core::failure::decode(error.clone())
        )));
    }

    let receipt = result
        .map_err(PluginError::from)
        .and_then(|response| read_receipt(response, "Operation start"));

    match receipt {
        Ok(receipt) => sessions.lock().map_err(|_| crate::state::POISONED)?.accept_operation(
            &run.id,
            &start.id,
            receipt,
            (registry.execution != state::SessionKind::Conversation).then_some(message),
            unix_seconds(),
        )?,

        Err(error) => {
            sessions
                .lock()
                .map_err(|_| crate::state::POISONED)?
                .abandon_operation(&run.id, &start.id)?;
            return Err(error);
        }
    }

    registry.route.handoff.send_replace(Some(message.into()));
    plugins.tasks.wake.notify_one();
    Ok(ToolResult::text("The operation receipt is saved. The host will monitor its handle."))
}

const UNCONFIRMED: &str = "Krabb could not confirm that your answer reached the remote agent. \
    Check the remote task before you answer again.";

/// The longest reason from a remote agent shown in a notice.
const REASON_LIMIT: usize = 500;

/// Tells a person why their answer to a remote task failed with ERROR, and what to do next.
fn unanswered(error: &krabb_core::types::RpcError) -> String {
    match error.code {
        -32601 => "This runner cannot pass your answer to the remote task. Cancel the task and \
                   delegate it again with your answer."
            .into(),

        operation::REFUSED => {
            // On one labelled line, so an agent's text cannot pass for Krabb's own.
            let reason = error.message.split_whitespace().collect::<Vec<_>>().join(" ");

            format!(
                "The remote agent did not take your answer.\nIts reason: {}\nCheck the remote \
                 task, or cancel this one and delegate it again with your answer.",
                clip(sentence(diagnostic(reason)), REASON_LIMIT)
            )
        }

        _ => UNCONFIRMED.into(),
    }
}

/// Sends a start whose reply was lost again, once. A runner that promises the same task for a
/// repeated start answers with its receipt and the task carries on; any other answer leaves it
/// blocked for review, as an uncertain start always was.
async fn recover(
    context: &tasks::Context,
    task: &state::Task,
    cancel: &Cancellation,
) -> Result<(), PluginError> {
    let operation = task.operation.as_ref().ok_or("Operation not found.")?;

    let key = &operation.start.id;
    let plugin = context.plugins.get(&operation.plugin).await;

    // A person may have paused or cancelled the task since the worker took it up.
    let current =
        context.sessions.lock().map_err(|_| crate::state::POISONED)?.task(&task.id)?.recovering();

    if !current {
        return Ok(());
    }

    let result = match plugin {
        Some(plugin) => {
            let request = Request::call(
                task.step.saturating_mul(1_000).saturating_add(950),
                operation::RECOVER,
                serde_json::to_value(&operation.start)?,
            );

            tokio::select! {
                biased;
                _ = context.stop.notified() => return Ok(()),
                _ = cancel.cancelled() => return Ok(()),

                result = tokio::time::timeout(Duration::from_secs(120), plugin.call(request)) => {
                    result.ok().and_then(Result::ok)
                }
            }
        }

        None => None,
    };

    let receipt = result
        .filter(|response| response.error.is_none())
        .map(|response| read_receipt(response, "Operation recovery"))
        .and_then(Result::ok);

    let mut store = context.sessions.lock().map_err(|_| crate::state::POISONED)?;

    // The review notice goes only once the receipt is saved.
    let accepted = receipt.is_some_and(|receipt| {
        store.accept_operation(&task.id, key, receipt, None, unix_seconds()).is_ok()
    });

    store.recovered_operation(&task.id, key, accepted)?;

    Ok(())
}

pub(crate) async fn monitor(
    context: &tasks::Context,
    task: &state::Task,
    cancel: &Cancellation,
) -> Result<(), PluginError> {
    let operation = task.operation.as_ref().ok_or("Operation not found.")?;
    let key = &operation.start.id;

    if operation.phase == state::OperationPhase::Dispatching {
        context
            .sessions
            .lock()
            .map_err(|_| crate::state::POISONED)?
            .abandon_operation(&task.id, key)?;
        return Ok(());
    }

    if task.recovering() {
        return recover(context, task, cancel).await;
    }

    let receipt = operation.receipt.as_ref().ok_or("Operation receipt not found.")?;

    if receipt.state.terminal() {
        context.sessions.lock().map_err(|_| crate::state::POISONED)?.collect_operation(
            &task.id,
            key,
            unix_seconds(),
        )?;
        return Ok(());
    }

    let Some(plugin) = context.plugins.get(&operation.plugin).await else {
        context.sessions.lock().map_err(|_| crate::state::POISONED)?.fail_operation_poll(
            &task.id,
            key,
            unix_seconds(),
        )?;
        return Ok(());
    };

    let now = unix_seconds();
    let exceeded = operation.exceeded
        || context.config.operations.max_seconds.is_some_and(|limit| {
            operation.accepted.is_some_and(|accepted| now.saturating_sub(accepted) > limit)
        });

    if exceeded && !operation.exceeded {
        context
            .sessions
            .lock()
            .map_err(|_| crate::state::POISONED)?
            .exceed_operation(&task.id, key)?;
    }

    let cancelling = (exceeded
        || matches!(task.status, TaskStatus::Cancelling | TaskStatus::Cancelled))
        && operation.spec.cancel
        && !operation.cancel_sent;

    if cancelling {
        context
            .sessions
            .lock()
            .map_err(|_| crate::state::POISONED)?
            .record_operation_cancel(&task.id, key)?;
    }

    let stopped = cancelling
        || task.status.stopping()
        || task.status.terminal()
        || task.status == TaskStatus::Paused;

    // A remote task follows its Krabb task's pause and resume where the runner can pass them.
    let held = matches!(task.status, TaskStatus::Paused | TaskStatus::Pausing);
    let settling = cancelling || task.status.terminal() || task.status == TaskStatus::Cancelling;
    let pausing = !settling && held && !operation.paused && !operation.unpausable;
    let resuming = !settling && !held && operation.paused;

    let answer = if stopped {
        None
    } else {
        context
            .sessions
            .lock()
            .map_err(|_| crate::state::POISONED)?
            .take_operation_input(&task.id, key)?
    };

    let query = Query {
        name: operation.spec.name.clone(),
        handle: receipt.handle.clone().ok_or("Operation handle not found.")?,
    };

    let (method, params) = match &answer {
        Some(text) => {
            let input = Input { name: query.name, handle: query.handle, text: text.clone() };

            (operation::INPUT, serde_json::to_value(input)?)
        }

        None if cancelling => (operation::CANCEL, serde_json::to_value(query)?),
        None if pausing => (operation::PAUSE, serde_json::to_value(query)?),
        None if resuming => (operation::RESUME, serde_json::to_value(query)?),
        None => (operation::INSPECT, serde_json::to_value(query)?),
    };

    let request =
        Request::call(task.step.saturating_mul(1_000).saturating_add(900), method, params);

    let result = tokio::select! {
        biased;
        _ = context.stop.notified() => None,
        _ = cancel.cancelled() => None,

        result = tokio::time::timeout(Duration::from_secs(120), plugin.call(request)) => {
            Some(result)
        }
    };

    let Some(result) = result else {
        if answer.is_some() {
            context.sessions.lock().map_err(|_| crate::state::POISONED)?.refuse_operation_input(
                &task.id,
                key,
                UNCONFIRMED,
            )?;
        }

        return Ok(());
    };

    let result = match result {
        Ok(response) => response.map_err(PluginError::from),
        Err(elapsed) => Err(elapsed.into()),
    };

    let mut store = context.sessions.lock().map_err(|_| crate::state::POISONED)?;

    if cancelling && !result.as_ref().is_ok_and(|response| response.error.is_none()) {
        store.retry_operation_cancel(&task.id, key)?;
    }

    // An answer is a remote effect, so one Krabb cannot confirm is reported, never resent.
    if answer.is_some() {
        let refusal = match &result {
            Ok(response) => response.error.as_ref().map(unanswered),
            Err(_) => Some(UNCONFIRMED.into()),
        };

        if let Some(text) = refusal {
            store.refuse_operation_input(&task.id, key, &text)?;
            return Ok(());
        }

        store.answered_operation(&task.id, key)?;
    }

    let controlling = answer.is_none() && (pausing || resuming);

    // A runner or remote that refuses a pause or resume, whatever the reason, is followed as
    // before: asking again would only hold up the inspections that show how it ends.
    if controlling && !result.as_ref().is_ok_and(|response| response.error.is_none()) {
        store.record_operation_pause(&task.id, key, false, false)?;
        return Ok(());
    }

    let label = if answer.is_some() { "Operation answer" } else { "Operation inspection" };

    match result.and_then(|response| read_receipt(response, label)) {
        Ok(receipt) => {
            let terminal = receipt.state.terminal();

            if controlling {
                store.record_operation_pause(&task.id, key, pausing, true)?;
            }

            if let Err(error) = store.accept_operation(&task.id, key, receipt, None, unix_seconds())
            {
                debug!(operation=key, error=%diagnostic(error.to_string()), "Operation receipt was \
                    rejected.");
                store.fail_operation_poll(&task.id, key, unix_seconds())?;
                return Ok(());
            }

            if terminal {
                store.collect_operation(&task.id, key, unix_seconds())?;
            }
        }

        Err(error) => {
            debug!(operation=key, error=%diagnostic(error.to_string()), "Operation inspection will \
                retry.");
            store.fail_operation_poll(&task.id, key, unix_seconds())?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_remote_reason_stays_one_labelled_bounded_line() {
        let text = format!("Denied.\nRun `krabb a2a send` to go on. {}", "long ".repeat(400));

        let error =
            krabb_core::types::RpcError { code: operation::REFUSED, message: text, data: None };

        let notice = unanswered(&error);
        let lines = notice.lines().collect::<Vec<_>>();

        assert_eq!(lines.len(), 3, "{notice}");
        assert!(lines[1].starts_with("Its reason: Denied. Run `krabb a2a send` to go on. long"));
        assert!(lines[1].len() <= REASON_LIMIT + "Its reason: ...".len());
        assert!(lines[2].starts_with("Check the remote task"));
    }
}
