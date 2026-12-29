//! Isolates a session in its own Git worktree and reports when that fails.

use super::*;

pub(crate) fn isolate(
    session: &str,
) -> Result<Option<PathBuf>, Box<dyn std::error::Error + Send + Sync>> {
    isolate_at(session, &home())
}

pub(crate) fn worktree_command(root: &Path) -> std::process::Command {
    let mut command = git_command();

    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };

    command
        .env_remove("GIT_CONFIG")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env_remove("GIT_CONFIG_COUNT")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", null)
        .env("GIT_NO_LAZY_FETCH", "1")
        .args(["-c", &format!("core.hooksPath={null}")])
        .args(["-c", "core.fsmonitor=false", "-c", "submodule.recurse=false"])
        .args(["-c", "protocol.allow=never", "-c", "gc.auto=0", "-c", "maintenance.auto=false"])
        .arg("-C")
        .arg(worktree::plain_path(root));

    command
}

pub(crate) fn check_checkout(root: &Path) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let config = command_output(worktree_command(root).args([
        "config",
        "--get-regexp",
        r"^(filter\..*\.(clean|smudge|process)|remote\..*\.promisor|extensions\.partialclone)$",
    ]))?;

    match config.status.code() {
        Some(1) => Ok(()),

        Some(0) => {
            Err("Automatic worktrees cannot use checkout filters or partial clones. Prepare the worktree through an explicitly approved shell operation.".into())
        }

        _ => Err("The workspace Git configuration could not be checked.".into()),
    }
}

pub(crate) fn isolate_at(
    session: &str,
    home: &Path,
) -> Result<Option<PathBuf>, Box<dyn std::error::Error + Send + Sync>> {
    if !valid(session) {
        return Ok(None);
    }

    let home = std::fs::canonicalize(home)?;

    let root = match std::fs::canonicalize(home.join("data/workspaces/repository")) {
        Ok(root) => root,

        Err(_) => {
            return Err("Worktrees are not initialized. Run krabb worktree setup first.".into());
        }
    };

    let check =
        command_output(worktree_command(&root).args(["rev-parse", "--is-inside-work-tree"]));

    if !check.is_ok_and(|output| output.status.success()) {
        return Err("The configured workspace is not a Git worktree.".into());
    }

    let path = krabb_file::directory(&home, Path::new("worktrees"))?.join(session);

    if std::fs::symlink_metadata(&path).is_ok() {
        if std::fs::symlink_metadata(&path)?.file_type().is_symlink() {
            return Err("The isolated worktree path cannot be a symbolic link.".into());
        }

        let path = std::fs::canonicalize(path)?;

        if !path.starts_with(home.join("worktrees")) {
            return Err("The isolated room worktree leaves the configured root.".into());
        }

        let check =
            command_output(worktree_command(&path).args(["rev-parse", "--is-inside-work-tree"]))?;

        if !check.status.success() {
            return Err("The isolated room worktree is not a Git worktree.".into());
        }

        return Ok(Some(path));
    }

    check_checkout(&root)?;
    worktree::baseline(&root)?;

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;

        let parent = std::fs::canonicalize(parent)?;

        if !parent.starts_with(home.join("worktrees")) {
            return Err("The isolated worktree path leaves the configured root.".into());
        }
    }

    let output = command_output(
        worktree_command(&root)
            .args(["worktree", "add", "--detach", "--no-checkout"])
            .arg(worktree::plain_path(&path))
            .arg("HEAD"),
    )?;

    if !output.status.success() {
        return Err("The isolated room worktree could not be created.".into());
    }

    let checkout = check_checkout(&path).and_then(|()| {
        let output = command_output(worktree_command(&path).args(["reset", "--hard", "HEAD"]))?;

        if output.status.success() {
            Ok(())
        } else {
            Err("The isolated room worktree could not be checked out.".into())
        }
    });

    if let Err(error) = checkout {
        let removed = command_output(
            worktree_command(&root)
                .args(["worktree", "remove", "--force"])
                .arg(worktree::plain_path(&path)),
        )?;

        if !removed.status.success() {
            return Err("The incomplete room worktree could not be removed.".into());
        }

        return Err(error);
    }

    let path = std::fs::canonicalize(path)?;

    if !path.starts_with(home.join("worktrees")) {
        return Err("The isolated worktree leaves the configured root.".into());
    }

    Ok(Some(path))
}

pub(crate) fn workspace_failure(
    store: &mut state::Store,
    channel: &str,
    event: &str,
    chat: &str,
    thread: Option<String>,
) -> std::io::Result<()> {
    store.queue_delivery(
        format!("workspace-{channel}-{event}"),
        channel,
        chat,
        false,
        thread,
        format!(
            "I could not create an isolated workspace for this conversation. Ask the operator \
             to check the daemon log and run krabb worktree setup {channel}, \
             or explicitly set channels.{channel}.worktree=false to use the shared workspace."
        ),
    )
}
