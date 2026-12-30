//! Runs Git and patch application without hooks, confined to the workspace.

use super::*;

#[cfg(windows)]
pub(super) const DISABLED_HOOKS: &str = "NUL";

#[cfg(not(windows))]
pub(super) const DISABLED_HOOKS: &str = "/dev/null";

pub(super) fn git_command(
    args: &[String],
    bound: Option<&Bound<'_>>,
) -> std::io::Result<(Command, Option<krabb_process::Confinement>)> {
    let (mut process, confinement) = Bound::command(bound, "git")?;

    process.args(["--no-pager", "--no-optional-locks", "-c"]);
    process.arg(format!("core.hooksPath={DISABLED_HOOKS}"));
    process.args(["-c", "core.fsmonitor=false", "-c", "diff.external="]);

    // Git writes a name outside ASCII as octal escapes, which no other tool finds a file by.
    process.args(["-c", "core.quotePath=false"]);

    if args.first().is_some_and(|argument| argument == "diff") {
        process.arg("diff").args(["--no-ext-diff", "--no-textconv"]).args(&args[1..]);
    } else {
        process.args(args);
    }

    process.env("GIT_CONFIG_NOSYSTEM", "1");
    process.env("GIT_CONFIG_COUNT", "0");
    process.env_remove("GIT_DIR");
    process.env_remove("GIT_WORK_TREE");
    process.env_remove("GIT_INDEX_FILE");
    process.env_remove("GIT_COMMON_DIR");
    process.env_remove("GIT_OBJECT_DIRECTORY");
    process.env_remove("GIT_ALTERNATE_OBJECT_DIRECTORIES");
    process.env_remove("GIT_EXTERNAL_DIFF");
    process.env_remove("GIT_DIFF_OPTS");
    process.env_remove("GIT_PAGER");
    process.env_remove("GIT_SSH");
    process.env_remove("GIT_SSH_COMMAND");
    process.env_remove("GIT_EDITOR");
    process.env_remove("GIT_SEQUENCE_EDITOR");
    process.env_remove("GIT_ASKPASS");
    Ok((process, confinement))
}

#[cfg(test)]
pub(super) async fn git(args: &[String], root: &Path) -> std::io::Result<std::process::Output> {
    git_at(args, root, None).await
}

pub(super) async fn git_at(
    args: &[String],
    root: &Path,
    bound: Option<&Bound<'_>>,
) -> std::io::Result<std::process::Output> {
    let (mut process, _confinement) = git_command(args, bound)?;

    process.current_dir(root);
    contained(process, None, COMMAND_LIMIT).await
}

#[cfg(test)]
pub(super) async fn apply(
    root: &Path,
    text: &str,
    check: bool,
) -> std::io::Result<std::process::Output> {
    apply_at(root, text, check, None).await
}

pub(super) async fn apply_at(
    root: &Path,
    text: &str,
    check: bool,
    bound: Option<&Bound<'_>>,
) -> std::io::Result<std::process::Output> {
    let (mut command, _confinement) = git_command(&["apply".into()], bound)?;

    // Named, so Git never guesses another depth than the one the path check assumes.
    command.args(["--whitespace=error", "-p1"]);

    if check {
        command.arg("--check");
    }

    // In a sub-folder of a repository Git reads patch paths from the repository's top and
    // skips any outside the folder, so the paths checked against the workspace would not be
    // the ones written. Stopping discovery above the workspace makes Git read them from it.
    if let Some(parent) = root.parent() {
        command.env("GIT_CEILING_DIRECTORIES", parent);
    }

    command
        .arg("-")
        .current_dir(root)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());

    contained(command, Some(text.as_bytes()), COMMAND_LIMIT).await
}

pub(super) async fn contained(
    command: Command,
    input: Option<&[u8]>,
    limit: Duration,
) -> std::io::Result<std::process::Output> {
    #[cfg(target_os = "linux")]
    let command = {
        let mut command = command;
        krabb_process::restrict_process_group(command.as_std_mut());
        command
    };

    #[cfg(any(unix, windows))]
    {
        capture(command, input, Group::Own, limit).await
    }

    #[cfg(not(any(unix, windows)))]
    {
        let _ = (command, input);

        Err(std::io::Error::new(
            ErrorKind::Unsupported,
            "Host command containment is unavailable on this platform.",
        ))
    }
}
