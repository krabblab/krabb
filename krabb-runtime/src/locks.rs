//! Cross-process locks that guard the daemon, offline commands, and metadata.

use crate::*;

pub(crate) fn owner_lock(root: &Path) -> std::io::Result<DaemonLock> {
    ensure_real_directory(root)?;

    let legacy = if std::fs::symlink_metadata(root.join("daemon.lock")).is_ok() {
        Some(Box::new(lock_at(root, "daemon.lock")?))
    } else {
        None
    };

    let directory = crate::home::folder(root, "run")?;
    let mut lock = lock_at(&directory, "daemon.lock")?;

    lock._legacy = legacy;

    Ok(lock)
}

pub(crate) fn daemon_lock(root: &Path) -> std::io::Result<DaemonLock> {
    let lock = owner_lock(root)?;

    schema::migrate(root)?;

    Ok(lock)
}

/// Whether a daemon runs ROOT. One that cannot be told counts as running.
pub(crate) fn daemon_runs(root: &Path) -> bool {
    let run = crate::home::at(root, "run");

    [root, &run].into_iter().any(|folder| held(folder, "daemon.lock").unwrap_or(true))
}

pub(crate) fn offline_lock(root: &Path) -> std::io::Result<DaemonLock> {
    daemon_lock(root).map_err(|error| {
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "The daemon owns the state, so use the IPC client instead of opening state directly.",
            )
        } else {
            error
        }
    })
}

pub(crate) fn metadata_lock(root: &Path) -> std::io::Result<DaemonLock> {
    // Config may live apart from data, and this lock guards it, so it sits beside config.
    let config = krabb_file::Layout::of(root).config().to_path_buf();

    lock_at_timeout(&config, ".metadata.lock", std::time::Duration::from_secs(5))
}

pub(crate) fn lock_at(root: &Path, name: &str) -> std::io::Result<DaemonLock> {
    lock_at_timeout(root, name, std::time::Duration::ZERO)
}

/// How long a lock is retried even when the caller would not wait for it.
///
/// Plugins and tools start with `pre_exec` hooks, so each child is forked before it runs its
/// program and shares the parent's open lock files until then. A lock this process just dropped
/// can look held for that moment, so a short retry tells it apart from one really held.
const GRACE: std::time::Duration = std::time::Duration::from_millis(100);

/// Whether another process holds the lock NAME, without taking it over or writing to it, so two
/// commands that ask at once do not see each other as its holder.
pub(crate) fn held(root: &Path, name: &str) -> std::io::Result<bool> {
    let file = match std::fs::OpenOptions::new().read(true).write(true).open(root.join(name)) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };

    let deadline = std::time::Instant::now() + GRACE;

    loop {
        match file.try_lock() {
            Ok(()) => return Ok(false),

            Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() >= deadline => {
                return Ok(true);
            }

            Err(std::fs::TryLockError::WouldBlock) => {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }

            Err(std::fs::TryLockError::Error(error)) => return Err(error),
        }
    }
}

pub(crate) fn lock_at_timeout(
    root: &Path,
    name: &str,
    timeout: std::time::Duration,
) -> std::io::Result<DaemonLock> {
    std::fs::create_dir_all(root)?;

    let path = root.join(name);

    match std::fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "Lock path cannot be a symbolic link.",
            ));
        }

        Ok(_) => {}

        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }

    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)?;

    let deadline = std::time::Instant::now() + timeout.max(GRACE);

    loop {
        match file.try_lock() {
            Ok(()) => break,

            Err(std::fs::TryLockError::WouldBlock) => {
                let remaining = deadline.saturating_duration_since(std::time::Instant::now());

                if remaining.is_zero() {
                    return Err(std::io::Error::new(
                        if timeout.is_zero() {
                            std::io::ErrorKind::AlreadyExists
                        } else {
                            std::io::ErrorKind::TimedOut
                        },
                        format!("Lock {name} is already held."),
                    ));
                }

                std::thread::sleep(remaining.min(std::time::Duration::from_millis(5)));
            }

            Err(std::fs::TryLockError::Error(error)) => return Err(error),
        }
    }

    file.set_len(0)?;
    use std::io::Write as _;
    writeln!(file, "{}", std::process::id())?;
    file.sync_all()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = std::fs::metadata(&path)?.permissions();
        permissions.set_mode(0o600);
        std::fs::set_permissions(&path, permissions)?;
    }

    Ok(DaemonLock { _file: file, _legacy: None })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asking_who_holds_a_lock_neither_creates_nor_changes_it() {
        let root = std::env::temp_dir().join(format!("krabb-locks-held-{}", std::process::id()));

        let _ = std::fs::remove_dir_all(&root);

        assert!(!held(&root, ".fixture.lock").unwrap());
        assert!(!root.exists());

        let lock = lock_at(&root, ".fixture.lock").unwrap();

        assert!(held(&root, ".fixture.lock").unwrap());

        let busy = lock_at_timeout(&root, ".fixture.lock", std::time::Duration::from_millis(1));

        // The Windows launcher tells a second one apart from a real failure by this kind.

        assert_eq!(busy.err().unwrap().kind(), std::io::ErrorKind::TimedOut);

        drop(lock);

        let owner = std::fs::read_to_string(root.join(".fixture.lock")).unwrap();

        assert!(!held(&root, ".fixture.lock").unwrap());
        assert_eq!(owner, format!("{}\n", std::process::id()));
        assert_eq!(std::fs::read_to_string(root.join(".fixture.lock")).unwrap(), owner);

        std::fs::remove_dir_all(root).unwrap();
    }
}
