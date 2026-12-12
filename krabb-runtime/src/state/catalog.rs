//! Loads, migrates, stages, and saves the session catalog and its records.

use super::*;

pub(super) fn migrate_delivery_routes(
    deliveries: &mut [Delivery],
    raw: Option<&serde_json::Value>,
    sessions: &BTreeMap<String, Session>,
    require_match: bool,
) -> std::io::Result<bool> {
    let Some(raw) = raw.and_then(serde_json::Value::as_array) else {
        return Ok(false);
    };

    let mut changed = false;

    for (index, delivery) in deliveries.iter_mut().enumerate() {
        let missing = raw
            .get(index)
            .and_then(serde_json::Value::as_object)
            .is_some_and(|value| !value.contains_key("private"));

        if !missing {
            continue;
        }

        let matching = sessions.values().filter(|session| {
            session.channel.as_deref() == Some(delivery.channel.as_str())
                && session.chat.as_deref() == Some(delivery.chat.as_str())
                && session.thread.as_deref() == delivery.thread.as_deref()
        });

        let mut matching = matching.peekable();

        match matching.next() {
            Some(session) if matching.peek().is_none() => {
                delivery.private = session.private;
                changed = true;
            }

            Some(_) if require_match => {
                delivery.status = DeliveryStatus::Uncertain;

                delivery.last_error = Some(
                    "The legacy delivery route could not be matched to exactly one session, so verify the channel before retrying.".into(),
                );

                changed = true;
            }

            Some(_) => {}

            None if require_match => {
                delivery.status = DeliveryStatus::Uncertain;

                delivery.last_error = Some(
                    "The legacy delivery route could not be matched to exactly one session, so verify the channel before retrying.".into(),
                );

                changed = true;
            }

            None => {}
        }
    }

    Ok(changed)
}

pub(super) fn session_catalog(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name == "index.json")
        && path.parent().and_then(Path::file_name).is_some_and(|name| name == "sessions")
}

/// The home a session catalog at PATH belongs to; a store kept elsewhere, as in tests, has
/// none.
pub(super) fn home_of(path: &Path) -> Option<PathBuf> {
    session_catalog(path).then(|| path.parent()?.parent()?.parent().map(Path::to_path_buf))?
}

pub(super) fn load_catalog(path: &Path) -> std::io::Result<Store> {
    let Some(bytes) = load_file(path, BYTE_LIMIT)? else {
        let home =
            path.parent().and_then(Path::parent).and_then(Path::parent).ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "Invalid session catalog path.",
                )
            })?;

        let legacy = home.join("sessions.json");
        let mut store = if legacy.exists() { Store::load(legacy)? } else { Store::default() };

        store.path = Some(path.to_path_buf());

        let offline = home.join("data/plugins/tui/sessions.json");

        if offline.exists() {
            let bytes = load_file(&offline, 8 * 1024 * 1024)?.ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "TUI session source disappeared.",
                )
            })?;
            let value: serde_json::Value =
                serde_json::from_slice(&bytes).map_err(std::io::Error::other)?;

            if let Some(sessions) = value.get("sessions").and_then(serde_json::Value::as_object) {
                for (id, value) in sessions {
                    let imported_id = format!("tui-{id}");

                    if store.sessions.contains_key(&imported_id) {
                        continue;
                    }

                    if let Ok(mut session) = serde_json::from_value::<Session>(value.clone())
                        && session.id == *id
                        && valid(id)
                    {
                        session.id = imported_id.clone();

                        for message in &mut session.messages {
                            message.session = imported_id.clone();
                        }

                        for message in &mut session.queued {
                            message.session = imported_id.clone();
                        }

                        if let Some(message) = &mut session.inflight {
                            message.session = imported_id.clone();
                        }

                        store.sessions.insert(imported_id, session);
                    }
                }
            }
        }

        store.save()?;
        return Ok(store);
    };

    let index: SessionIndex = serde_json::from_slice(&bytes).map_err(std::io::Error::other)?;

    if !matches!(index.version, 1..=CATALOG_VERSION) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Unsupported session catalog version.",
        ));
    }

    if index.journals.iter().any(|id| !index.sessions.contains_key(id) || !is_task_session(id)) {
        return Err(std::io::Error::other("Invalid task journal catalog."));
    }

    let root = path.parent().expect("catalog has parent");

    let mut store = Store {
        path: Some(path.to_path_buf()),
        runs: index.runs,
        tasks: index.tasks,
        retired: index.retired,
        ..Store::default()
    };

    store.validate_runs()?;

    let mut changed = store.migrate_tasks(Some(index.version));

    store.validate_tasks()?;
    store.validate_retired()?;

    // Records are immutable and keyed by their bytes, so a moved home's paths are fixed here,
    // and the changed records are saved under new keys.
    let moved = path
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .map(crate::migrate::relocation)
        .transpose()?
        .flatten();

    let relocate = |stored: &PathBuf| {
        moved.as_ref().and_then(|moved| moved.locate(stored)).unwrap_or_else(|| stored.clone())
    };

    let canonical = |path: PathBuf| std::fs::canonicalize(&path).unwrap_or(path);

    let isolated = index
        .isolated
        .iter()
        .map(|(id, stored)| (id.clone(), canonical(relocate(stored))))
        .collect::<BTreeMap<_, _>>();

    for (id, key) in index.sessions {
        if !valid(&id) || key.len() != 64 || key.bytes().any(|byte| !byte.is_ascii_hexdigit()) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Session catalog contains an invalid record key.",
            ));
        }

        let record_path =
            record_directory(path, &id, isolated.get(&id), index.journals.contains(&id))?
                .join(format!("{key}.json"));

        let record = load_file(&record_path, BYTE_LIMIT)?.ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "Session record is missing.")
        })?;

        let value: serde_json::Value =
            serde_json::from_slice(&record).map_err(std::io::Error::other)?;

        let mut session: Session =
            serde_json::from_value(value.clone()).map_err(std::io::Error::other)?;

        let stored = (session.isolated.clone(), session.directory.clone());

        // A worktree path is kept canonical, as the catalog checks it.
        session.isolated = session.isolated.as_ref().map(relocate).map(canonical);
        session.directory = session.directory.as_ref().map(relocate);

        if (&session.isolated, &session.directory) != (&stored.0, &stored.1) {
            changed = true;
        }

        if session.id != id
            || session_record_key(&record) != key
            || session.isolated.as_ref() != isolated.get(&id)
            || index.journals.contains(&id)
                && !matches!(session.kind, SessionKind::Task | SessionKind::Foreground)
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Session record ID does not match its catalog entry.",
            ));
        }

        if value.get("scheduled").is_none()
            && value.get("kind").is_none()
            && is_schedule_session(&id)
        {
            session.scheduled = true;
            changed = true;
        }

        store.sessions.insert(id, session);
    }

    let (client, deliveries) = if index.version == 1 {
        let client =
            load_file(root.join("state").join("clients").join("runtime.json"), BYTE_LIMIT)?
                .map(|bytes| serde_json::from_slice(&bytes).map_err(std::io::Error::other))
                .transpose()?
                .unwrap_or_default();

        let deliveries =
            load_file(root.join("state").join("deliveries").join("index.json"), BYTE_LIMIT)?
                .map(|bytes| serde_json::from_slice(&bytes).map_err(std::io::Error::other))
                .transpose()?
                .unwrap_or_default();
        (client, deliveries)
    } else {
        let missing = || {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "Session snapshot is incomplete.")
        };

        (index.clients.ok_or_else(missing)?, index.deliveries.ok_or_else(missing)?)
    };

    store.deferred = client.deferred;
    store.deferred_acknowledged = client.deferred_acknowledged;
    store.offsets = client.offsets;
    store.seen = client.seen;

    for (key, dead) in deliveries
        .outbox
        .into_iter()
        .map(|key| (key, false))
        .chain(deliveries.dead.into_iter().map(|key| (key, true)))
    {
        let record = load_file(
            root.join("state").join("deliveries").join("records").join(format!("{key}.json")),
            BYTE_LIMIT,
        )?
        .ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "Delivery record is missing.")
        })?;

        let delivery: Delivery = serde_json::from_slice(&record).map_err(std::io::Error::other)?;

        if session_record_key(&record) != key {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Delivery record key is invalid.",
            ));
        }

        if dead {
            store.dead.push(delivery);
        } else {
            store.outbox.push(delivery);
        }
    }

    if index.version < 15 {
        changed |= store.reference_journals();
    }

    if changed {
        save_catalog(path, &store)?;
    }

    Ok(store)
}

pub(super) fn migrate_schedule_sessions(
    store: &mut Store,
    persisted_sessions: Option<&serde_json::Value>,
) -> bool {
    let Some(persisted_sessions) = persisted_sessions.and_then(serde_json::Value::as_object) else {
        return false;
    };

    let mut changed = false;

    for (id, session) in &mut store.sessions {
        let legacy = persisted_sessions
            .get(id)
            .is_some_and(|value| value.get("scheduled").is_none() && value.get("kind").is_none());

        if legacy && is_schedule_session(id) {
            session.scheduled = true;
            changed = true;
        }
    }

    changed
}

pub(super) fn save_catalog(path: &Path, store: &Store) -> std::io::Result<()> {
    let index = stage_catalog(path, store)?;

    save_json(path, &index)?;

    let root = path.parent().expect("catalog has parent");
    let deliveries = index.deliveries.expect("staged snapshot includes deliveries");

    let shared = index
        .sessions
        .iter()
        .map(|(id, key)| {
            (
                id.clone(),
                if index.isolated.contains_key(id) || index.journals.contains(id) {
                    String::new()
                } else {
                    key.clone()
                },
            )
        })
        .collect();

    let _ = cleanup_session_records(&root.join("records"), &shared);

    for (id, workspace) in &index.isolated {
        if let Ok(directory) = record_directory(path, id, Some(workspace), false) {
            let retained = BTreeMap::from([(id.clone(), index.sessions[id].clone())]);
            let _ = cleanup_session_records(&directory, &retained);
        }
    }

    let journals: BTreeMap<_, _> =
        index.journals.iter().map(|id| (id.clone(), index.sessions[id].clone())).collect();

    let mut swept = store.swept.borrow_mut();

    let result = match swept.as_ref() {
        Some(previous) if previous.keys().eq(journals.keys()) => journals
            .iter()
            .filter(|(id, key)| previous.get(*id) != Some(*key))
            .try_for_each(|(id, key)| journals::retain(path, id, key)),

        _ => journals::cleanup(path, &journals),
    };

    *swept = result.is_ok().then_some(journals);

    let _ = cleanup_records(
        &root.join("state").join("deliveries").join("records"),
        deliveries.outbox.into_iter().chain(deliveries.dead).collect(),
    );

    Ok(())
}

pub(super) fn record_directory(
    index: &Path,
    id: &str,
    isolated: Option<&PathBuf>,
    journal: bool,
) -> std::io::Result<PathBuf> {
    if journal {
        return journals::directory(index, id);
    }

    let Some(workspace) = isolated else {
        return Ok(index.parent().unwrap().join("records"));
    };

    let home = index
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .ok_or_else(|| std::io::Error::other("Invalid session index."))?;

    let expected = home.join("worktrees").join(id);

    if std::fs::canonicalize(&expected)? != *workspace || !workspace.join(".git").is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "Invalid isolated session storage.",
        ));
    }

    let private = krabb_file::workspace_state(home, workspace)?;

    krabb_file::directory(&private, Path::new("sessions/records"))
}

pub(super) fn save_record(path: PathBuf, bytes: Vec<u8>) -> std::io::Result<()> {
    if let Some(existing) = load_file(&path, BYTE_LIMIT)? {
        if existing != bytes {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Immutable state record has changed.",
            ));
        }

        return Ok(());
    }

    save_file(path, bytes)
}

pub(super) fn stage_catalog(path: &Path, store: &Store) -> std::io::Result<SessionIndex> {
    let record_limit = BYTE_LIMIT;

    #[cfg(test)]
    let record_limit = store.record_limit.unwrap_or(record_limit);

    let root = path.parent().expect("catalog has parent");
    let mut sessions = BTreeMap::new();

    for (id, session) in &store.sessions {
        if !valid(id) || session.id != *id {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Session ID is invalid.",
            ));
        }

        let bytes = serde_json::to_vec(session).map_err(std::io::Error::other)?;

        if bytes.len() as u64 > record_limit {
            return Err(std::io::Error::new(
                std::io::ErrorKind::FileTooLarge,
                "Session record exceeds the size limit.",
            ));
        }

        let key = session_record_key(&bytes);

        save_record(
            record_directory(
                path,
                id,
                session.isolated.as_ref(),
                matches!(session.kind, SessionKind::Task | SessionKind::Foreground),
            )?
            .join(format!("{key}.json")),
            bytes,
        )?;

        sessions.insert(id.clone(), key);
    }

    let state = ClientState {
        deferred: store.deferred.clone(),
        deferred_acknowledged: store.deferred_acknowledged.clone(),
        offsets: store.offsets.clone(),
        seen: store.seen.clone(),
    };

    let mut delivery_index = DeliveryIndex::default();

    for (delivery, dead) in store
        .outbox
        .iter()
        .map(|item| (item, false))
        .chain(store.dead.iter().map(|item| (item, true)))
    {
        let bytes = serde_json::to_vec(delivery).map_err(std::io::Error::other)?;

        let key = session_record_key(&bytes);

        save_record(
            root.join("state").join("deliveries").join("records").join(format!("{key}.json")),
            bytes,
        )?;

        if dead {
            delivery_index.dead.push(key);
        } else {
            delivery_index.outbox.push(key);
        }
    }

    Ok(SessionIndex {
        version: CATALOG_VERSION,
        journals: store
            .sessions
            .iter()
            .filter(|(_, session)| {
                matches!(session.kind, SessionKind::Task | SessionKind::Foreground)
            })
            .map(|(id, _)| id.clone())
            .collect(),
        tasks: store.tasks.clone(),
        retired: store.retired.clone(),
        runs: store.runs.clone(),
        isolated: store
            .sessions
            .iter()
            .filter_map(|(id, session)| session.isolated.clone().map(|path| (id.clone(), path)))
            .collect(),
        sessions,
        clients: Some(state),
        deliveries: Some(delivery_index),
    })
}

pub(super) fn cleanup_session_records(
    directory: &Path,
    sessions: &BTreeMap<String, String>,
) -> std::io::Result<()> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };

    for entry in entries {
        let entry = entry?;

        if !entry.file_type()?.is_file() {
            continue;
        }

        let name = entry.file_name().to_string_lossy().into_owned();

        let Some(key) = name.strip_suffix(".json") else {
            continue;
        };

        if key.len() != 64 || !key.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            continue;
        }

        if sessions.values().any(|referenced| referenced == key) {
            continue;
        }

        if entry.metadata()?.len() > BYTE_LIMIT {
            continue;
        }

        let bytes = std::fs::read(entry.path())?;
        let session = serde_json::from_slice::<Session>(&bytes).ok();

        if session.is_some_and(|session| !sessions.contains_key(&session.id)) {
            continue;
        }

        remove_record(entry.path())?;
    }

    Ok(())
}

pub(super) fn remove_session_records(directory: &Path, id: &str) -> std::io::Result<()> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };

    for entry in entries {
        let entry = entry?;

        if !entry.file_type()?.is_file() {
            continue;
        }

        let name = entry.file_name().to_string_lossy().into_owned();

        let Some(key) = name.strip_suffix(".json") else {
            continue;
        };

        if key.len() != 64 || !key.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            continue;
        }

        if entry.metadata()?.len() > BYTE_LIMIT {
            continue;
        }

        let bytes = std::fs::read(entry.path())?;

        let Ok(session) = serde_json::from_slice::<Session>(&bytes) else {
            continue;
        };

        if session.id == id {
            remove_record(entry.path())?;
        }
    }

    Ok(())
}

fn cleanup_records(directory: &Path, referenced: BTreeSet<String>) -> std::io::Result<()> {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };

    for entry in entries {
        let entry = entry?;
        let path = entry.path();

        if !entry.file_type()?.is_file() {
            continue;
        }

        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };

        let Some(key) = name.strip_suffix(".json") else {
            continue;
        };

        if key.len() == 64
            && key.bytes().all(|byte| byte.is_ascii_hexdigit())
            && !referenced.contains(key)
        {
            remove_record(path)?;
        }
    }

    Ok(())
}

fn remove_record(path: PathBuf) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

pub(super) fn save_json(path: &Path, value: &impl Serialize) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(value).map_err(std::io::Error::other)?;

    if bytes.len() as u64 > BYTE_LIMIT {
        return Err(std::io::Error::new(
            std::io::ErrorKind::FileTooLarge,
            "State record exceeds the size limit.",
        ));
    }

    save_file(path, bytes)
}

pub(super) fn session_record_key(bytes: &[u8]) -> String {
    crate::hex_digest(Sha256::digest(bytes))
}
