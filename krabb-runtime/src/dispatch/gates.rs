//! Gate helpers: replayed approvals, host-owned arguments, approval prompts, and refusals.

use super::*;

/// Whether a background task is replaying exactly the call its person approved, which then
/// needs no second approval; the gate still refuses it when the role no longer allows it.
pub(super) fn approved_in_task(
    registry: &ToolRegistry,
    sessions: &Arc<Mutex<state::Store>>,
    name: &str,
    args: &serde_json::Value,
) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
    let Some(run) = &registry.run else {
        return Ok(false);
    };

    let approval = sessions.lock().map_err(|_| state::POISONED)?.decided_approval(run);

    Ok(approval.is_some_and(|approval| {
        approval.started
            && approval.decision == Some(true)
            && approval.tool == name
            && approval.args == *args
    }))
}

/// Replaces the host-owned `approve` and `workspace` keys, whatever the model supplied.
pub(super) fn host_arguments(
    values: &mut serde_json::Map<String, serde_json::Value>,
    approve: bool,
    workspace: Option<&Path>,
    reach: Option<&str>,
) {
    values.insert("approve".into(), serde_json::Value::Bool(approve));
    values.remove("workspace");
    values.remove(access::files::REACH);

    if let Some(reach) = reach {
        values.insert(access::files::REACH.into(), reach.into());
    }

    if let Some(workspace) = workspace {
        values
            .insert("workspace".into(), serde_json::Value::String(workspace.display().to_string()));
    }
}

/// Whether CHANNEL can ask a person to approve a mutating tool call. A channel plugin must
/// declare `approvals`, except `telegram` and `discord`, which showed approvals before the key
/// existed. A turn from a client prompts through the host, but a channel without its plugin
/// cannot.
pub(crate) async fn prompts(
    plugins: &Plugins,
    channel: &str,
    source: Option<&sharing::Principal>,
) -> bool {
    match plugins.get(channel).await {
        Some(plugin) => {
            !plugin.supports(Capability::Channel)
                || plugin.approvals
                || matches!(channel, "telegram" | "discord")
        }

        None => {
            matches!(source, Some(sharing::Principal::Client(_)))
                || client::known(channel)
                || plugins.config.clients.contains_key(channel)
        }
    }
}

/// Ends a refusal with the one setting that lifts it, in the turn's own section.
pub(super) fn refusal(
    text: &str,
    source: Option<&sharing::Principal>,
    channel: &str,
    setting: &str,
) -> String {
    let key = match source.cloned().unwrap_or_else(|| sharing::principal(channel)) {
        sharing::Principal::Channel(id) => format!("channels.{id}"),
        sharing::Principal::Client(id) => format!("clients.{id}"),

        sharing::Principal::Agent(_) => {
            return format!("{text} Ask the owner to allow it for this conversation.");
        }
    };

    format!("{text} Fix: `krabb config set {key}.{setting} --force`.")
}
