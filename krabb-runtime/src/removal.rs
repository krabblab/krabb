//! Removes plugins and checks that no orphaned plugin state is left behind.

use super::*;

#[cfg(test)]
pub(crate) fn remove(name: PluginRemove) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    remove_at(name, &home())
}

#[cfg(test)]
pub(crate) fn remove_at(
    name: PluginRemove,
    home_root: &Path,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let _offline = offline_lock(home_root)?;

    let id = name.id.clone();

    remove_guarded(name, home_root, |lock| ensure_no_orphaned_plugin_state(lock, &id, home_root))
        .map(drop)
}

pub(crate) fn remove_guarded(
    name: PluginRemove,
    home_root: &Path,
    guard: impl FnOnce(&Lock) -> Result<(), Box<dyn std::error::Error + Send + Sync>>,
) -> Result<revoke::Revoked, Box<dyn std::error::Error + Send + Sync>> {
    let _lock = lock_at(home_root, ".plugins.lock")?;

    if !valid(&name.id) {
        return Err(format!("Invalid plugin ID: {}.", name.id).into());
    }

    if !name.yes {
        return Err("Uninstalling a plugin requires --yes (-y).".into());
    }

    let mut lock = load_lock_at(home_root)?;
    let previous_lock = lock.clone();
    let dest = home_root.join("plugins").join(&name.id);
    let plugins = home_root.join("plugins");
    let backup = plugins.join(format!(".{}.backup-remove-{}", name.id, now()));
    let had_destination = dest.exists();

    if !lock.plugins.contains_key(&name.id) && !had_destination {
        return Err(format!("Plugin {} is not installed.", name.id).into());
    }

    guard(&lock)?;

    // Kept first: an uninstall that fails later still has a lock entry, which takes precedence.
    let state = lock.plugins.get(&name.id).and_then(|entry| entry.state.as_ref());

    updates::state::keep(home_root, &name.id, state)?;
    upgrade::uninstalled(home_root, &name.id)?;

    let revoked = revoke::revoke(home_root, &name.id, &lock)?;

    if had_destination {
        std::fs::rename(&dest, &backup)?;
    }

    lock.plugins.remove(&name.id);

    if let Err(error) = save_lock_at(home_root, &lock) {
        let restored_lock = save_lock_at(home_root, &previous_lock);

        let restored_plugin =
            if had_destination { std::fs::rename(&backup, &dest) } else { Ok(()) };

        if let Err(restore) = restored_lock {
            return Err(format!(
                "Could not save the plugin lock: {}. Rollback failed: {}.",
                sentence(error.to_string()),
                sentence(restore.to_string())
            )
            .into());
        }

        if let Err(restore) = restored_plugin {
            return Err(format!(
                "Could not save the plugin lock: {}. Rollback failed: {}.",
                sentence(error.to_string()),
                sentence(restore.to_string())
            )
            .into());
        }

        return Err(error);
    }

    if had_destination {
        let _ = std::fs::remove_dir_all(backup);
    }

    Ok(revoked)
}

pub(crate) fn ensure_no_orphaned_plugin_state(
    lock: &Lock,
    id: &str,
    home_root: &Path,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let (model, channel) = last_plugin_state(lock, id, home_root);

    if !model && !channel {
        return Ok(());
    }

    let store = sessions_at(home_root)?;

    check_plugin_state(
        lock,
        id,
        home_root,
        &serde_json::json!({
            "sessions": !store.sessions.is_empty(),
            "deliveries": !store.outbox.is_empty(),
        }),
    )
}

pub(crate) fn last_plugin_state(lock: &Lock, id: &str, home_root: &Path) -> (bool, bool) {
    let Some(entry) = lock.plugins.get(id) else {
        return (false, false);
    };

    let removes_last_model = entry.capabilities.iter().any(|capability| capability == "model")
        && !lock.plugins.iter().any(|(other_id, entry)| {
            other_id != id && model_plugin_available(other_id, entry, home_root)
        });

    let removes_last_channel = entry.capabilities.iter().any(|capability| capability == "channel")
        && !lock.plugins.iter().any(|(other_id, entry)| {
            other_id != id
                && entry.capabilities.iter().any(|capability| capability == "channel")
                && binary_at(other_id, home_root).is_some()
        });

    (removes_last_model, removes_last_channel)
}
