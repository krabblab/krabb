//! Loads, migrates, and saves the schedule file in a private state directory.

use super::*;

pub(super) fn load() -> krabb_core::Result<Arc<Mutex<Tasks>>> {
    load_with_legacy_at(path().as_deref(), legacy_path().as_deref())
}

pub(super) fn load_with_legacy_at(
    schedule_path: Option<&std::path::Path>,
    legacy_path: Option<&std::path::Path>,
) -> krabb_core::Result<Arc<Mutex<Tasks>>> {
    let Some(schedule_path) = schedule_path else {
        return load_at(None);
    };

    let schedule = load_file(schedule_path, BYTE_LIMIT as u64).map_err(|error| {
        krabb_core::Error::Denied(format!(
            "Could not load scheduler state {}: {error}",
            schedule_path.display()
        ))
    })?;

    let Some(legacy_path) = legacy_path.filter(|legacy_path| *legacy_path != schedule_path) else {
        return schedule.map_or_else(
            || load_at(Some(schedule_path)),
            |bytes| load_bytes(schedule_path, bytes),
        );
    };

    let legacy = load_file(legacy_path, BYTE_LIMIT as u64).map_err(|error| {
        krabb_core::Error::Denied(format!(
            "Could not load legacy timer state {}: {error}",
            legacy_path.display()
        ))
    })?;

    let Some(bytes) = legacy else {
        return schedule.map_or_else(
            || load_at(Some(schedule_path)),
            |bytes| load_bytes(schedule_path, bytes),
        );
    };

    let migration_marker = schedule_path.with_file_name("timer-migration-complete");

    let marker = load_file(&migration_marker, 1).map_err(|error| {
        krabb_core::Error::Denied(format!(
            "Could not load timer migration marker {}: {error}",
            migration_marker.display()
        ))
    })?;

    if let Some(marker) = marker {
        if marker != b"1" {
            return Err(krabb_core::Error::Denied(format!(
                "Timer migration marker {} is corrupt, so repair it before restarting the scheduler.",
                migration_marker.display()
            )));
        }

        return schedule.map_or_else(
            || load_at(Some(schedule_path)),
            |bytes| load_bytes(schedule_path, bytes),
        );
    }

    let mut tasks: Tasks = match schedule {
        Some(bytes) => serde_json::from_slice(&bytes).map_err(|_| {
            krabb_core::Error::Denied(format!(
                "Scheduler state {} is corrupt, so repair it before restarting the scheduler.",
                schedule_path.display()
            ))
        })?,
        None => BTreeMap::new(),
    };

    let text = String::from_utf8(bytes).map_err(|_| {
        krabb_core::Error::Denied(format!(
            "Legacy timer state {} is not valid UTF-8, so repair it before restarting the scheduler.",
            legacy_path.display()
        ))
    })?;

    let legacy_tasks: Tasks = serde_json::from_str(&text).map_err(|_| {
        krabb_core::Error::Denied(format!(
            "Legacy timer state {} is corrupt, so repair it before restarting the scheduler.",
            legacy_path.display()
        ))
    })?;

    if legacy_tasks.len() > LIMIT {
        return Err(krabb_core::Error::Denied(format!(
            "Legacy timer state {} exceeds the scheduler task limit, so remove excess timers before restarting.",
            legacy_path.display()
        )));
    }

    let mut imported = 0;

    for (legacy_id, shared_task) in legacy_tasks {
        let mut task = (*shared_task).clone();

        if tasks.values().any(|current| current.imported_timer_id == Some(legacy_id)) {
            continue;
        }

        if tasks.len() >= LIMIT {
            return Err(krabb_core::Error::Denied(format!(
                "Legacy timer state {} cannot be fully imported because the scheduler is at its task limit.",
                legacy_path.display()
            )));
        }

        let id = if tasks.contains_key(&legacy_id) {
            (1..=u64::MAX).find(|id| !tasks.contains_key(id)).ok_or_else(|| {
                krabb_core::Error::Denied(
                    "No scheduler task IDs remain for timer migration.".into(),
                )
            })?
        } else {
            legacy_id
        };

        task.status = "active".into();
        task.missed = "coalesce".into();
        task.imported_timer_id = Some(legacy_id);
        tasks.insert(id, Arc::new(task));
        imported += 1;
    }

    normalize_schedule_names(&mut tasks);
    persist_locked_at(Some(schedule_path), &tasks)?;

    save_file(&migration_marker, b"1").map_err(|error| {
        krabb_core::Error::Denied(format!(
            "Could not save timer migration marker {}: {error}",
            migration_marker.display()
        ))
    })?;

    if imported > 0 {
        eprintln!(
            "Migrated {imported} existing timer task(s) from {} into scheduler state.",
            legacy_path.display()
        );
    }

    Ok(Arc::new(Mutex::new(tasks)))
}

pub(super) fn load_bytes(
    path: &std::path::Path,
    bytes: Vec<u8>,
) -> krabb_core::Result<Arc<Mutex<Tasks>>> {
    let text = String::from_utf8(bytes).map_err(|_| {
        krabb_core::Error::Denied(format!(
            "Scheduler state {} is not valid UTF-8, so repair it before restarting the scheduler.",
            path.display()
        ))
    })?;

    let mut tasks = serde_json::from_str(&text).map_err(|_| {
        krabb_core::Error::Denied(format!(
            "Scheduler state {} is corrupt, so repair it before restarting the scheduler.",
            path.display()
        ))
    })?;

    if normalize_schedule_names(&mut tasks) {
        persist_locked_at(Some(path), &tasks)?;
    }

    Ok(Arc::new(Mutex::new(tasks)))
}

pub(super) fn load_at(path: Option<&std::path::Path>) -> krabb_core::Result<Arc<Mutex<Tasks>>> {
    let Some(path) = path else {
        return Ok(Arc::new(Mutex::new(BTreeMap::new())));
    };

    let bytes = match load_file(path, BYTE_LIMIT as u64) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Ok(Arc::new(Mutex::new(BTreeMap::new()))),

        Err(error) => {
            return Err(krabb_core::Error::Denied(format!(
                "Could not load scheduler state {}: {error}",
                path.display()
            )));
        }
    };

    let text = String::from_utf8(bytes).map_err(|_| {
        krabb_core::Error::Denied(format!(
            "Scheduler state {} is not valid UTF-8, so repair it before restarting the scheduler.",
            path.display()
        ))
    })?;

    let mut tasks = serde_json::from_str(&text).map_err(|_| {
        krabb_core::Error::Denied(format!(
            "Scheduler state {} is corrupt, so repair it before restarting the scheduler.",
            path.display()
        ))
    })?;

    if normalize_schedule_names(&mut tasks) {
        persist_locked_at(Some(path), &tasks)?;
    }

    Ok(Arc::new(Mutex::new(tasks)))
}

pub(super) fn path() -> Option<PathBuf> {
    std::env::var_os("KRABB_HOME")
        .map(PathBuf::from)
        .map(|home| home.join("data/schedules/schedules.json"))
}

pub(super) fn prepare_state_directory(schedule_path: Option<&Path>) -> krabb_core::Result<()> {
    let Some(schedule_path) = schedule_path else {
        return Ok(());
    };

    let data = schedule_path
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| krabb_core::Error::Denied("Scheduler state path is invalid.".into()))?;

    let schedules = schedule_path
        .parent()
        .ok_or_else(|| krabb_core::Error::Denied("Scheduler state path is invalid.".into()))?;

    for directory in [data, schedules] {
        match std::fs::symlink_metadata(directory) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
                return Err(krabb_core::Error::Denied(format!(
                    "Scheduler state path must be a real directory: {}.",
                    directory.display()
                )));
            }

            Ok(_) => {}

            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                std::fs::create_dir(directory).map_err(|error| {
                    krabb_core::Error::Denied(format!(
                        "Could not create scheduler state directory {}: {error}",
                        directory.display()
                    ))
                })?;
            }

            Err(error) => {
                return Err(krabb_core::Error::Denied(format!(
                    "Could not inspect scheduler state directory {}: {error}",
                    directory.display()
                )));
            }
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            let mut permissions = std::fs::metadata(directory)
                .map_err(|error| {
                    krabb_core::Error::Denied(format!(
                        "Could not inspect scheduler state directory {}: {error}",
                        directory.display()
                    ))
                })?
                .permissions();
            permissions.set_mode(0o700);
            std::fs::set_permissions(directory, permissions).map_err(|error| {
                krabb_core::Error::Denied(format!(
                    "Could not secure scheduler state directory {}: {error}",
                    directory.display()
                ))
            })?;
        }
    }

    Ok(())
}

pub(super) fn legacy_path() -> Option<PathBuf> {
    std::env::var_os("KRABB_TIMER").map(PathBuf::from)
}

pub(super) fn persist_at(
    path: Option<&std::path::Path>,
    tasks: &Arc<Mutex<Tasks>>,
) -> krabb_core::Result<()> {
    let Some(path) = path else {
        return Ok(());
    };

    if path.parent().is_some_and(|parent| !parent.is_dir()) {
        return Err(krabb_core::Error::Denied("Scheduler state directory is unavailable.".into()));
    }

    let tasks = tasks
        .lock()
        .map_err(|_| krabb_core::Error::Denied("Scheduler lock is poisoned.".into()))?;

    persist_locked_at(Some(path), &tasks)
}

pub(super) fn persist_locked_at(
    path: Option<&std::path::Path>,
    tasks: &Tasks,
) -> krabb_core::Result<()> {
    let Some(path) = path else {
        return Ok(());
    };

    let text = serde_json::to_vec_pretty(tasks)?;

    if text.len() > BYTE_LIMIT {
        return Err(krabb_core::Error::Denied("Scheduler state exceeds the size limit.".into()));
    }

    save_file(path, text).map_err(Into::into)
}
