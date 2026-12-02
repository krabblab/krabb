//! Moves the Windows Service that releases before 0.1.0-rc.9 installed for a person's own Krabb
//! to the logon task, so the daemon runs as its person rather than as LocalService.
//!
//! The update from such a release runs that release's updater, so the move happens when the new
//! release finishes activating. Deleting a service needs an administrator, which stopping it
//! during the update already did; otherwise the service keeps working until the person moves it.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::*;

/// How long the service manager may take to forget a deleted service.
const FORGET_WAIT: Duration = Duration::from_secs(10);

/// What moves a kept service later.
const LATER: &str = "To run it as you, run `krabb service install --force` in a terminal opened \
                     as administrator.";

/// What a person reads once the move holds.
pub(crate) const MOVED: &str = "Krabb now runs as you, from a task that starts when you sign \
                                in, instead of the Windows Service.";

/// A Windows Service moved to the logon task, with what puts it back.
pub(crate) struct Moved {
    path: PathBuf,
    daemon: PathBuf,
    environment: Vec<(String, String)>,
    definition: String,
    running: bool,
}

impl Moved {
    /// Removes the logon task and installs the Windows Service again as it was, stopped.
    pub(crate) fn revert(self) -> Result<(), PluginError> {
        super::remove(&self.path)?;

        let installed = windows_service_install(
            &self.daemon,
            &self.environment,
            false,
            &self.path,
            &self.definition,
        );

        // The record names the service either way, so the restored release finds what it left.
        if installed.is_err() {
            let _ = secure(&self.path, &self.definition);
        }

        installed
    }
}

/// Whether the Windows Service still runs the person's own install with its record at PATH.
pub(crate) fn pending(path: &Path) -> bool {
    !krabb_file::system()
        && path.is_file()
        && !super::installed(path)
        && super::windows_service_present()
}

/// Moves the Windows Service with its record at PATH to a logon task that runs DAEMON with
/// ENVIRONMENT, and runs the task if the service ran. A failed move leaves the service as it was.
pub(crate) fn transfer(
    daemon: &Path,
    environment: &[(String, String)],
    path: &Path,
) -> Result<(), PluginError> {
    let moved = shift(daemon, environment, path).map_err(kept)?;

    if moved.running {
        super::act(path, ServiceAction::Start).map_err(|error| {
            format!(
                "Krabb now runs from a task that starts when you sign in, but it did not start: \
                 {}.\nStart it with `krabb service start`.",
                sentence(error.to_string())
            )
        })?;
    }

    Ok(())
}

/// Moves the stopped service at PATH while an update activates, with the variables its record
/// holds. The update goes on when the service stays, saying why.
pub(crate) fn during_update(path: &Path) -> Option<Moved> {
    if !pending(path) {
        return None;
    }

    let Some(environment) = crate::definition::environment(path) else {
        eprintln!("Krabb still runs as a Windows Service, whose record it cannot read.\n{LATER}");
        return None;
    };

    let moved = daemon_executable()
        .map_err(PluginError::from)
        .and_then(|daemon| shift(&daemon, &environment, path).map_err(kept));

    moved.map_err(|error| eprintln!("{error}")).ok()
}

fn kept(error: PluginError) -> PluginError {
    format!("Krabb still runs as a Windows Service: {}.\n{LATER}", sentence(error.to_string()))
        .into()
}

/// Stops the service, registers the logon task, and deletes the service, leaving the task stopped.
fn shift(
    daemon: &Path,
    environment: &[(String, String)],
    path: &Path,
) -> Result<Moved, PluginError> {
    if !krabb_process::elevation::elevated() {
        return Err("only an administrator can remove it".into());
    }

    let definition = std::fs::read_to_string(path)?;
    let running = matches!(service_manager_state()?, ServiceState::Active | ServiceState::Starting);

    if running {
        windows_service_stop()?;
    }

    if let Err(error) = replace(daemon, environment, path, &definition) {
        if running {
            let _ = service_action_with(path, ServiceAction::Start, ServiceReport::Silent);
        }

        return Err(error);
    }

    forget();

    Ok(Moved {
        path: path.to_path_buf(),
        daemon: daemon.to_path_buf(),
        environment: environment.to_vec(),
        definition,
        running,
    })
}

/// Registers the logon task, then deletes the service, putting the record back when the service
/// stays.
fn replace(
    daemon: &Path,
    environment: &[(String, String)],
    path: &Path,
    definition: &str,
) -> Result<(), PluginError> {
    super::install(daemon, environment, path)?;

    if let Err(error) = windows_service_remove() {
        let _ = super::remove(path);
        let _ = secure(path, definition);

        return Err(error);
    }

    Ok(())
}

/// Waits until the service manager no longer reports the deleted service, since a service
/// marked for deletion cannot be created again, as a revert or an older release's rollback does.
fn forget() {
    let deadline = Instant::now() + FORGET_WAIT;

    while super::windows_service_present() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(250));
    }
}
