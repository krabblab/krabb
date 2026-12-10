//! Opens the session store and purges offline session state.

use super::*;

pub(crate) fn sessions_at(
    root: &Path,
) -> Result<state::Store, Box<dyn std::error::Error + Send + Sync>> {
    let mut store = state::Store::load(root.join("data/sessions/index.json"))?;
    store.media_root = Some(media_root_at(root));
    Ok(store)
}

#[cfg(test)]
pub(crate) async fn purge_state_at(
    root: &Path,
    sessions: bool,
    deliveries: bool,
) -> Result<serde_json::Value, Box<dyn std::error::Error + Send + Sync>> {
    let request = serde_json::json!({
        "sessions": sessions,
        "deliveries": deliveries,
        "yes": true,
    });

    if let Some(result) = control_at("state.purge", request, root).await? {
        return Ok(result);
    }

    let _lock = offline_lock(root)?;
    purge_offline_state(root, sessions, deliveries)
}

pub(crate) fn purge_offline_state(
    root: &Path,
    sessions: bool,
    deliveries: bool,
) -> Result<Value, PluginError> {
    let (session_ids, delivery_count) = sessions_at(root)?.purge(sessions, deliveries)?;
    let mut pending_worktrees = Vec::new();

    for id in &session_ids {
        if let Err(error) = state::remove_worktree(root, id) {
            pending_worktrees.push(serde_json::json!({
                "id": id,
                "error": sentence(error.to_string()),
            }));
        }
    }

    Ok(serde_json::json!({
        "sessions": session_ids.len(),
        "deliveries": delivery_count,
        "pending_worktrees": pending_worktrees,
    }))
}
