//! Lists, resolves, saves, and forgets approvals over IPC.

use super::*;

pub(super) async fn approval_list(request: &IpcRequest, state: &State) -> IpcResponse {
    let items = match state.pending.lock().await.list() {
        Ok(items) => items,
        Err(error) => return IpcResponse::fail(request.id, -32000, error.to_string()),
    };

    let result = json!({"items": items});

    if serde_json::to_vec(&result).map_or(true, |value| value.len() >= FRAME) {
        return IpcResponse::fail(request.id, -32000, "Approval list exceeds the IPC frame limit.");
    }

    IpcResponse::ok(request.id, result)
}

pub(super) async fn approval_resolve(request: &IpcRequest, state: &State) -> IpcResponse {
    let Some(id) = request.params["id"].as_str() else {
        return IpcResponse::fail(request.id, -32602, "approval.resolve.id is required.");
    };

    let Some(approved) = request.params["approved"].as_bool() else {
        return IpcResponse::fail(request.id, -32602, "approval.resolve.approved is required.");
    };

    let always = approved && request.params["always"] == true;

    let resolved = match always {
        true => state.pending.lock().await.resolve_local_lasting(id),
        false => state.pending.lock().await.resolve_local(id, approved),
    };

    let owner = crate::access::Role::Owner;
    let lasting = always && resolved == Some(true);
    let saved = lasting && crate::save_lasting(&state.pending, owner, &state.home, id).await;
    let source = answer_source(&request.params);

    if let Some(approved) = resolved {
        info!(approval = id, approved, always, saved, source, "Answered an approval locally.");
    }

    match resolved {
        Some(approved) => IpcResponse::ok(
            request.id,
            json!({"resolved": true, "approved": approved, "saved": saved}),
        ),

        None => IpcResponse::fail(
            request.id,
            -32004,
            "Approval is no longer pending or its ID is invalid.",
        ),
    }
}

/// Who answered through the local API, for the log: the CLI names itself, and the TUI sends
/// nothing.
fn answer_source(params: &Value) -> &'static str {
    match params["source"].as_str() {
        Some("cli") => "cli",
        _ => "tui",
    }
}

/// Saves a rule ahead of time as the owner, with the same admin-level check as Always allow,
/// and puts it in force at once.
pub(super) async fn approval_allow(request: &IpcRequest, state: &State) -> IpcResponse {
    use crate::access::{Role, rules};

    let params = &request.params;

    let (Some(scope), Some(tool)) = (params["scope"].as_str(), params["tool"].as_str()) else {
        return IpcResponse::fail(
            request.id,
            -32602,
            "approval.allow.scope and tool are required.",
        );
    };

    let config = match crate::load_config_at(&state.home) {
        Ok(config) => config,
        Err(error) => return IpcResponse::fail(request.id, -32000, error.to_string()),
    };

    let args = &params["args"];

    let Some(rule) = rules::Rule::new(scope, tool, args, Role::Owner)
        .filter(|_| rules::may_save(&config, scope, Role::Owner, tool, args))
    else {
        return IpcResponse::fail(
            request.id,
            -32602,
            "A rule needs shell_run with a command, or file_write with a path.",
        );
    };

    let mut gate = state.pending.lock().await;

    if let Err(error) = rules::save(&state.home, &rule) {
        return IpcResponse::fail(request.id, -32000, error.to_string());
    }

    gate.rules.retain(|known| known.id != rule.id);
    gate.rules.push(rule.clone());

    let source = answer_source(params);

    info!(rule = %rule.id, scope, source, "Saved an always-allow rule ahead of time.");

    IpcResponse::ok(request.id, json!({"rule": rule}))
}

/// Removes a rule from `config.toml` and from the rules in force, so Krabb asks again at once.
pub(super) async fn approval_forget(request: &IpcRequest, state: &State) -> IpcResponse {
    let Some(id) = request.params["id"].as_str() else {
        return IpcResponse::fail(request.id, -32602, "approval.forget.id is required.");
    };

    let mut gate = state.pending.lock().await;

    let removed = match crate::access::rules::forget(&state.home, id) {
        Ok(removed) => removed,
        Err(error) => return IpcResponse::fail(request.id, -32000, error.to_string()),
    };

    let before = gate.rules.len();

    gate.rules.retain(|rule| rule.id != id);

    let removed = removed || gate.rules.len() < before;
    let source = answer_source(&request.params);

    if removed {
        info!(rule = id, source, "Forgot an always-allow rule.");
    }

    IpcResponse::ok(request.id, json!({"id": id, "removed": removed}))
}
