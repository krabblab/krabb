//! Restarts the daemon through the service that runs this home, when one does.

use super::*;

/// Whether the active installed service runs the daemon of ROOT rather than another home.
pub(crate) fn service_managed(root: &Path) -> Result<bool, PluginError> {
    let service = service_path();

    Ok(service.is_file()
        && serves(&service, root)
        && service_manager_state()? == ServiceState::Active)
}

/// The service definition for ROOT's daemon. A service that runs another home, such as a
/// second install beside this one, belongs to that home, so ROOT sees no service and its
/// updates and recovery never stop or start it.
pub(crate) fn home_service(root: &Path) -> PathBuf {
    service_for(service_path(), root)
}

pub(crate) fn service_for(service: PathBuf, root: &Path) -> PathBuf {
    if service.is_file() && !serves(&service, root) { PathBuf::new() } else { service }
}

/// Whether the service definition at SERVICE sets `KRABB_HOME` to ROOT.
pub(crate) fn serves(service: &Path, root: &Path) -> bool {
    let same = |home: &str| std::fs::canonicalize(home).ok() == std::fs::canonicalize(root).ok();

    definition::environment(service).is_some_and(|environment| {
        environment.iter().any(|(name, value)| name == "KRABB_HOME" && same(value))
    })
}

/// Restarts the daemon through its service manager, which starts the new process even when
/// the caller is the daemon itself. Returns false when no active service manages it.
pub(crate) fn restart_service(root: &Path) -> Result<bool, PluginError> {
    // A system daemon runs as its own account, which may not control the system manager.
    if !service_managed(root)? || krabb_file::system() {
        return Ok(false);
    }

    #[cfg(target_os = "linux")]
    let result = std::process::Command::new("systemctl")
        .args(["--user", "restart", "krabb.service"])
        .status()?;

    #[cfg(target_os = "macos")]
    let result = {
        let uid = std::process::Command::new("id").arg("-u").output()?;
        let uid = String::from_utf8_lossy(&uid.stdout).trim().to_owned();
        std::process::Command::new("launchctl")
            .args(["kickstart", "-k", &format!("gui/{uid}/{MACOS_SERVICE_LABEL}")])
            .status()?
    };

    #[cfg(target_os = "windows")]
    {
        service_action_with(&service_path(), ServiceAction::Restart, ServiceReport::Silent)?;
    }

    #[cfg(not(target_os = "windows"))]
    if !result.success() {
        return Err("Could not restart the Krabb service.".into());
    }

    Ok(true)
}

pub(super) async fn restart_daemon(root: &Path) -> Result<bool, PluginError> {
    if restart_service(root)? {
        return Ok(true);
    }

    if control_at("shutdown", serde_json::json!({}), root).await?.is_none() {
        return Ok(false);
    }

    let mut stopped = false;

    for _ in 0..100 {
        if control_at("status", serde_json::json!({}), root).await?.is_none() {
            stopped = true;
            break;
        }

        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    if !stopped {
        return Err("The daemon did not stop, refusing to start a second instance.".into());
    }

    launch(root).await
}

/// Brings the daemon of ROOT back after a restart that failed, when none may be left to ask.
pub(super) async fn revive_daemon(root: &Path) -> Result<bool, PluginError> {
    if restart_daemon(root).await? {
        return Ok(true);
    }

    launch(root).await
}

/// Starts a daemon for ROOT, where none runs, and waits until it answers.
async fn launch(root: &Path) -> Result<bool, PluginError> {
    // The system manager starts a system daemon again by itself, a few seconds later.
    let attempts = if krabb_file::system() {
        300
    } else {
        let executable = daemon_executable()?;
        let mut daemon = std::process::Command::new(executable);

        daemon
            .envs(crate::home::child_variables(root))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut daemon, krabb_process::DETACHED);

        daemon.spawn()?;

        100
    };

    for _ in 0..attempts {
        if control_at("status", serde_json::json!({}), root).await?.is_some() {
            return Ok(true);
        }

        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    Err("Daemon did not become ready after restart.".into())
}
