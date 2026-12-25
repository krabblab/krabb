//! Starts `krabb update` outside the daemon's service, for the schedule or a conversation's
//! `/update`, since the update stops that service and a process the service still owns would
//! stop with it.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub(super) fn start(home: &Path) -> std::io::Result<()> {
    spawn(home, &["update", "--yes", "--scheduled"])
}

/// Starts the update to VERSION that SESSION asked for with `/update`, approving only the new
/// access whose digest is ACCEPTED, which the person saw in its preview.
pub(crate) fn requested(
    home: &Path,
    version: &str,
    session: &str,
    accepted: &str,
) -> std::io::Result<()> {
    let session = format!("--requested={session}");
    let accepted = format!("--accept={accepted}");

    spawn(home, &["update", version, "--yes", &session, &accepted])
}

fn spawn(home: &Path, arguments: &[&str]) -> std::io::Result<()> {
    // Tests exercise the schedule and the command, never a real update.
    if cfg!(test) {
        return Ok(());
    }

    let krabb = executable()?;
    let spawned = prepared(unbound(&krabb, home), home, arguments).spawn();

    // A job that forbids breaking away refuses the unbound start; a detached one still runs.
    #[cfg(windows)]
    let spawned = spawned.or_else(|_| {
        let mut command = Command::new(&krabb);

        std::os::windows::process::CommandExt::creation_flags(
            &mut command,
            krabb_process::DETACHED,
        );

        prepared(command, home, arguments).spawn()
    });

    spawned.map(drop)
}

fn prepared(mut command: Command, home: &Path, arguments: &[&str]) -> Command {
    command
        .args(arguments)
        .env_remove(krabb_process::AGENT)
        .envs(crate::home::child_variables(home))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    command
}

/// What the download needs from the service's environment: proxies, certificates, and a
/// release source the owner chose.
#[cfg(target_os = "linux")]
const CARRIED: &[&str] = &[
    "HTTPS_PROXY",
    "https_proxy",
    "HTTP_PROXY",
    "http_proxy",
    "NO_PROXY",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "KRABB_RELEASE_BASE",
    "KRABB_RELEASE_LIST",
    "KRABB_UNVERIFIED",
];

/// systemd-run, when systemd runs this daemon as the account's service, by its usual paths
/// rather than PATH.
#[cfg(target_os = "linux")]
fn transient() -> Option<&'static Path> {
    if std::env::var_os("INVOCATION_ID").is_none() || krabb_file::system() {
        return None;
    }

    ["/usr/bin/systemd-run", "/bin/systemd-run"]
        .into_iter()
        .map(Path::new)
        .find(|path| path.is_file())
}

/// The krabb command beside this daemon.
pub(crate) fn executable() -> std::io::Result<PathBuf> {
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
fn unbound(program: &Path, home: &Path) -> Command {
    #[cfg(target_os = "linux")]
    if let Some(systemd) = transient() {
        let mut command = Command::new(systemd);

        command.args(["--user", "--collect", "--quiet"]);

        // A transient unit starts from systemd's environment, not this one, so it is told
        // which home to update.
        for (name, value) in crate::home::child_variables(home) {
            let mut setting = std::ffi::OsString::from(format!("--setenv={name}="));

            setting.push(value);
            command.arg(setting);
        }

        // A bare name copies the value systemd-run inherited, for the download to work as here.
        for name in CARRIED.iter().filter(|name| std::env::var_os(name).is_some()) {
            command.arg(format!("--setenv={name}"));
        }

        command.arg("--").arg(program);
        return command;
    }

    #[cfg(not(target_os = "linux"))]
    let _ = home;

    #[cfg_attr(not(any(unix, windows)), allow(unused_mut))]
    let mut command = Command::new(program);

    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);

    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, krabb_process::UNBOUND);

    command
}
