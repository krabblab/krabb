//! Starts the scheduled `krabb update` outside the daemon's service, since the update stops
//! that service and a process the service still owns would stop with it.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub(super) fn start(home: &Path) -> std::io::Result<()> {
    // Tests exercise the schedule, never a real update.
    if cfg!(test) {
        return Ok(());
    }

    let krabb = executable()?;
    let spawned = prepared(unbound(&krabb), home).spawn();

    // A job that forbids breaking away refuses the unbound start; a detached one still runs.
    #[cfg(windows)]
    let spawned = spawned.or_else(|_| {
        let mut command = Command::new(&krabb);

        std::os::windows::process::CommandExt::creation_flags(
            &mut command,
            krabb_process::DETACHED,
        );

        prepared(command, home).spawn()
    });

    spawned.map(drop)
}

fn prepared(mut command: Command, home: &Path) -> Command {
    command
        .args(["update", "--yes", "--scheduled"])
        .envs(crate::home::child_variables(home))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    command
}

/// The krabb command beside this daemon.
fn executable() -> std::io::Result<PathBuf> {
    let current = std::env::current_exe()?;
    let name = if cfg!(windows) { "krabb.exe" } else { "krabb" };

    let sibling = current.parent().unwrap_or(Path::new(".")).join(name);

    if sibling.is_file() {
        return Ok(sibling);
    }

    Err(std::io::Error::new(
        std::io::ErrorKind::NotFound,
        "The krabb executable was not found next to krabb-daemon.",
    ))
}

/// A command for PROGRAM that outlives the service: a transient systemd unit when systemd runs
/// the daemon, which stops the whole service group otherwise, and a new process group or job
/// elsewhere, which launchd and Windows leave running.
fn unbound(program: &Path) -> Command {
    #[cfg(target_os = "linux")]
    if std::env::var_os("INVOCATION_ID").is_some() && !krabb_file::system() {
        let mut command = Command::new("systemd-run");

        command.args(["--user", "--collect", "--quiet", "--"]).arg(program);
        return command;
    }

    #[cfg_attr(not(any(unix, windows)), allow(unused_mut))]
    let mut command = Command::new(program);

    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);

    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, krabb_process::UNBOUND);

    command
}
