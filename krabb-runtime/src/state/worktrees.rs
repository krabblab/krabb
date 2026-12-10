//! Removes and renames session worktrees.

use super::*;

pub fn remove_worktree(root: &Path, id: &str) -> std::io::Result<()> {
    if !valid(id) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Session ID is invalid.",
        ));
    }

    if !root.exists() {
        return Ok(());
    }

    let root = std::fs::canonicalize(root)?;
    let path = root.join("worktrees").join(id);

    let metadata = match std::fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };

    if metadata.file_type().is_symlink() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "The worktree path cannot be a symbolic link.",
        ));
    }

    let path = std::fs::canonicalize(path)?;

    if !path.starts_with(&root) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "The worktree path leaves the configured root.",
        ));
    }

    let mut command = crate::git_command();

    command
        .args([
            "-C",
            &root.join("data/workspaces/repository").display().to_string(),
            "worktree",
            "remove",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    let mut child = command.spawn()?;
    let deadline = std::time::Instant::now() + Duration::from_secs(120);

    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }

        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "Git worktree removal exceeded the execution time limit.",
            ));
        }

        thread::sleep(Duration::from_millis(25));
    };

    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other("Git could not remove the session worktree."))
    }
}

pub fn rename_worktree(root: &Path, source: &str, target: &str) -> std::io::Result<()> {
    if !valid(source) || !valid(target) || source == target {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Session ID is invalid.",
        ));
    }

    if !root.exists() {
        return Ok(());
    }

    let root = std::fs::canonicalize(root)?;
    let worktrees = root.join("worktrees");
    let old_path = worktrees.join(source);
    let new_path = worktrees.join(target);

    let metadata = match std::fs::symlink_metadata(&old_path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };

    if metadata.file_type().is_symlink() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "The worktree path cannot be a symbolic link.",
        ));
    }

    match std::fs::symlink_metadata(&new_path) {
        Ok(_) => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "The target worktree already exists.",
            ));
        }

        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }

    let worktrees = std::fs::canonicalize(worktrees)?;
    let old_path = std::fs::canonicalize(old_path)?;

    if !worktrees.starts_with(&root) || !old_path.starts_with(&worktrees) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "The worktree path leaves the configured root.",
        ));
    }

    let mut command = crate::git_command();

    command
        .args([
            "-C",
            &root.join("data/workspaces/repository").display().to_string(),
            "worktree",
            "move",
        ])
        .arg(&old_path)
        .arg(&new_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    let mut child = command.spawn()?;
    let deadline = std::time::Instant::now() + Duration::from_secs(120);

    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }

        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();

            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "Git worktree rename exceeded the execution time limit.",
            ));
        }

        thread::sleep(Duration::from_millis(25));
    };

    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other("Git could not rename the session worktree."))
    }
}
