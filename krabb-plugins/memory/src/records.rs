//! Loads and saves memory state and its per-record files, quarantining unreadable state.

use super::*;

#[cfg(test)]
pub(super) fn load() -> std::io::Result<Arc<Mutex<State>>> {
    let location = path()?;
    let _lock = location.as_deref().map(lock).transpose()?;

    load_at(location.as_deref())
}

pub(super) fn load_at(path: Option<&std::path::Path>) -> std::io::Result<Arc<Mutex<State>>> {
    let Some(path) = path else {
        return Ok(Arc::new(Mutex::new(State::default())));
    };

    let Some(bytes) = load_file(path, BYTE_LIMIT as u64)? else {
        return Ok(Arc::new(Mutex::new(State::default())));
    };

    let state = String::from_utf8(bytes).ok().and_then(|text| {
        serde_json::from_str::<State>(&text).ok().or_else(|| {
            serde_json::from_str::<BTreeMap<String, String>>(&text).ok().map(|items| State {
                items: items
                    .into_iter()
                    .map(|(key, value)| {
                        (
                            storage("global", &key),
                            Entry {
                                record: record_ref("global", &key),
                                key,
                                value,
                                scope: "global".into(),
                                created: 0,
                                updated: 0,
                            },
                        )
                    })
                    .collect(),
                audit: Vec::new(),
                learning: guided(),
            })
        })
    });

    if state.is_none() {
        quarantine(path);
    }

    let mut state = state.unwrap_or_default();

    for (storage, entry) in &mut state.items {
        if entry.key.is_empty() {
            entry.key = storage.split_once('\0').map_or(storage.as_str(), |(_, key)| key).into();
        }

        if entry.record.is_empty() {
            entry.record = record_ref(&entry.scope, &entry.key);
        }
    }

    if state.items.len() > LIMIT {
        let excess = state.items.len() - LIMIT;
        let mut values = state.items.into_iter().collect::<Vec<_>>();

        values.sort_by_key(|(_, entry)| entry.updated);
        state.items = values.into_iter().skip(excess).collect();
    }

    if state.audit.len() > LIMIT {
        state.audit.drain(..state.audit.len() - LIMIT);
    }

    Ok(Arc::new(Mutex::new(state)))
}

pub(super) fn path() -> std::io::Result<Option<PathBuf>> {
    if let Some(path) = std::env::var_os("KRABB_MEMORY") {
        return Ok(Some(PathBuf::from(path)));
    }

    std::env::var_os("KRABB_HOME").map(PathBuf::from).map(default_path).transpose()
}

pub(super) fn default_path(root: PathBuf) -> std::io::Result<PathBuf> {
    let current = root.join("data").join("memories").join("index.json");
    let _current = lock(&current)?;

    krabb_file::recover(&current)?;

    if current.is_file() {
        return Ok(current);
    }

    let legacy = root.join("memory").join("index.json");
    let _legacy = lock(&legacy)?;

    krabb_file::recover(&legacy)?;

    Ok(if legacy.is_file() { legacy } else { current })
}

pub(super) fn storage(scope: &str, key: &str) -> String {
    format!("{scope}\0{key}")
}

pub(super) fn record_ref(scope: &str, key: &str) -> String {
    let mut scope_hash = Sha256::new();

    scope_hash.update(scope.as_bytes());

    let mut key_hash = Sha256::new();

    key_hash.update(key.as_bytes());

    format!("records/{}/{}.md", hex_digest(scope_hash.finalize()), hex_digest(key_hash.finalize()))
}

pub(super) fn record_revision(scope: &str, key: &str, value: &str) -> String {
    let record = record_ref(scope, key);
    let revision = hex_digest(Sha256::digest(value.as_bytes()));

    // Publish new contents separately so the committed index keeps its original record on failure.
    format!("{}-{revision}.md", record.trim_end_matches(".md"))
}

pub(super) fn record_path(parent: &Path, record: &str) -> Option<PathBuf> {
    let mut path = parent.to_path_buf();

    for component in record.split('/') {
        if component.is_empty()
            || component == "."
            || component == ".."
            || component.contains('\\')
            || component.contains(':')
        {
            return None;
        }

        path.push(component);
    }

    Some(path)
}

pub(super) fn quarantine(path: &Path) {
    if !path.is_file() {
        return;
    }

    let target = path.with_file_name(format!(
        ".{}.corrupt-{}",
        path.file_name().and_then(|value| value.to_str()).unwrap_or("memory"),
        nonce()
    ));

    let _ = std::fs::rename(path, target);
}

pub(super) fn persist_at(path: Option<&std::path::Path>, state: &State) -> krabb_core::Result<()> {
    let Some(path) = path else {
        return Ok(());
    };

    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let mut index = state.clone();

    for entry in index.items.values_mut() {
        if entry.record.is_empty() {
            entry.record = record_ref(&entry.scope, &entry.key);
        }
    }

    let text = serde_json::to_vec_pretty(&index)?;

    if text.len() > BYTE_LIMIT {
        return Err(krabb_core::Error::Denied("Memory state exceeds the size limit.".into()));
    }

    if !parent.is_dir() {
        std::fs::create_dir_all(parent)?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
        }
    }

    for entry in state.items.values() {
        let record = if entry.record.is_empty() {
            record_ref(&entry.scope, &entry.key)
        } else {
            entry.record.clone()
        };

        let record_path = record_path(parent, &record)
            .ok_or_else(|| krabb_core::Error::Denied("Memory record path is invalid.".into()))?;

        let record_parent = record_path
            .parent()
            .ok_or_else(|| krabb_core::Error::Denied("Memory record path is invalid.".into()))?;

        let relative = record_parent
            .strip_prefix(parent)
            .map_err(|_| krabb_core::Error::Denied("Memory record leaves its storage.".into()))?;

        krabb_file::directory(parent, relative)?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            std::fs::set_permissions(record_parent, std::fs::Permissions::from_mode(0o700))?;
        }

        let title = entry.key.replace(['\n', '\r'], " ");

        let contents = format!("# {title}\n\n{}\n", entry.value);

        save_file(&record_path, contents.as_bytes())?;
    }

    save_file(path, text).map_err(Into::into)
}

pub(super) fn remove_orphan_records(path: Option<&Path>, before: &State, after: &State) {
    let Some(path) = path else {
        return;
    };

    let parent = path.parent().unwrap_or_else(|| Path::new("."));

    let after_records = after
        .items
        .values()
        .map(|entry| {
            if entry.record.is_empty() {
                record_ref(&entry.scope, &entry.key)
            } else {
                entry.record.clone()
            }
        })
        .collect::<BTreeSet<_>>();

    for entry in before.items.values() {
        let record = if entry.record.is_empty() {
            record_ref(&entry.scope, &entry.key)
        } else {
            entry.record.clone()
        };

        if !after_records.contains(&record)
            && let Some(path) = record_path(parent, &record)
        {
            let _ = std::fs::remove_file(path);
        }
    }
}
