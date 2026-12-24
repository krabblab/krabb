//! Activation steps that run inside the newly installed host.

use super::*;

/// Installs the staged plugins, migrates the home, and proves readiness.
pub(super) async fn run(
    root: &Path,
    dir: &Path,
    start: bool,
    json: bool,
) -> Result<(), PluginError> {
    // Held until activation ends, so recovery never undoes it even when the update that
    // started it has died.
    let _finishing = lock_at(root, interrupted::FINISH_LOCK)?;

    let plan = stage::plan(dir)?;

    if plan.version != VERSION {
        return Err(format!(
            "The staged update is for {}, but this Krabb is {VERSION}.",
            plan.version
        )
        .into());
    }

    let kept = plugins(root, dir, &plan)?;

    for (id, entry) in load_lock_at(root)?.plugins {
        if !Protocol::CURRENT.compatible(entry.protocol) {
            return Err(format!(
                "Plugin {id} uses a protocol Krabb {VERSION} does not support.\nUninstall it \
                 with `krabb plugin uninstall {id}` before updating."
            )
            .into());
        }
    }

    let service = home_service(root);

    let saved = snapshot::load(root)?
        .and_then(|point| point.definition)
        .is_some_and(|saved| saved.path == service);

    let mut report = Report { kept, ..Report::default() };

    if saved {
        match definition::refresh(&service) {
            Ok(refreshed) => {
                report.refreshed = refreshed;

                if refreshed && !json {
                    eprintln!("Refreshed the service definition to the current format.");
                }
            }

            Err(error) => {
                let error = sentence(error.to_string());

                eprintln!("The service definition could not be refreshed: {error}");
                report.unrefreshed = Some(error);
            }
        }
    }

    // The outgoing release swapped in only krabb and krabb-daemon. A task left on `conhost`
    // keeps working, so a failure here is reported and the update goes on.
    #[cfg(target_os = "windows")]
    match stage::launcher(dir).and_then(|staged| crate::logon::upgrade(&service, &staged)) {
        Ok(registered) => {
            report.refreshed |= registered;

            if registered && !json {
                eprintln!("Krabb now starts at sign-in without a console window.");
            }
        }

        Err(error) => {
            let error = sentence(error.to_string());

            eprintln!("The windowless launcher could not be installed: {error}");
            report.unrefreshed.get_or_insert(error);
        }
    }

    drop(offline_lock(root)?);

    // Before the home moves, so a moved home rewrites the task and every later failure puts the
    // Windows Service back for the release the update restores, which knows only the service.
    #[cfg(target_os = "windows")]
    let transferred = crate::logon::during_update(&service);

    let started = activate(root, dir, &plan, start, &service, report, json).await;

    #[cfg(target_os = "windows")]
    return settle(started, transferred, json);

    #[cfg(not(target_os = "windows"))]
    started
}

/// Moves a home from before 0.1.0-rc.7, then completes activation on it, putting the home back
/// when activation fails.
async fn activate(
    root: &Path,
    dir: &Path,
    plan: &stage::Plan,
    start: bool,
    service: &Path,
    report: Report,
    json: bool,
) -> Result<(), PluginError> {
    // A home from before 0.1.0-rc.7 moves as part of this update, so a failed move fails it.
    let moved = crate::migrate::during_update(root)?;
    let home = moved.as_ref().map_or(root, |moved| moved.data());

    // The daemon that starts on the moved home finds its copy of the recovery point not yet
    // accepted; holding the lock there too tells it this activation still runs, not that an
    // update died, which it would otherwise roll back.
    let moved_finishing = match &moved {
        Some(moved) => Some(lock_at(moved.data(), interrupted::FINISH_LOCK)?),
        None => None,
    };

    let started = complete(home, dir, plan, start, service, report, json).await;

    // The moved home's copy of the recovery point counts as accepted only once activation is
    // proven, so an update interrupted before that is still rolled back.
    let started = match (started, &moved) {
        (Ok(()), Some(moved)) => crate::upgrade::accept_recovery(moved.data()),
        (started, _) => started,
    };

    // Released before any revert, since Windows cannot delete a folder with a file open in it.
    drop(moved_finishing);

    // The update that called this restores the previous release and its old folder when
    // activation fails, so the moved copy goes too, or a `KRABB_HOME` would follow its marker.
    if let (Err(error), Some(moved)) = (&started, moved) {
        let _ = service_action_with(service, ServiceAction::Stop, ServiceReport::Silent);

        if let Err(revert) = moved.revert() {
            return Err(format!("{error}\n{revert}").into());
        }
    }

    started
}

/// STARTED, with the Windows Service put back when activation failed after TRANSFERRED moved it.
#[cfg(target_os = "windows")]
fn settle(
    started: Result<(), PluginError>,
    transferred: Option<crate::logon::Moved>,
    json: bool,
) -> Result<(), PluginError> {
    let Some(transferred) = transferred else {
        return started;
    };

    let Err(error) = started else {
        if !json {
            eprintln!("{}", crate::logon::MOVED);
        }

        return Ok(());
    };

    transferred.revert().map_err(|revert| -> PluginError {
        format!(
            "{error}\nThe Windows Service could not be put back: {}",
            sentence(revert.to_string())
        )
        .into()
    })?;

    Err(error)
}

/// Starts the service on HOME when START asks, and writes the report that proves activation.
async fn complete(
    home: &Path,
    dir: &Path,
    plan: &stage::Plan,
    start: bool,
    service: &Path,
    mut report: Report,
    json: bool,
) -> Result<(), PluginError> {
    if start {
        carry(home, &plan.detached)?;
        service_action_with(service, ServiceAction::Start, ServiceReport::nested(json))?;

        let missing = missing(&plan.attached, &ready(home).await?);

        if !missing.is_empty() {
            eprintln!(
                "Plugins not loaded after the update: {}.\nRun `krabb status` for their errors, \
                 reinstall them with `krabb plugin install`, or return with `krabb update \
                 --rollback`.",
                missing.join(", ")
            );
        }

        report.unloaded = missing;
    }

    // Before 0.2.0 both took direct messages from anybody, so whoever relied on that must hear it
    // from the update.
    if let (Ok(config), Ok(lock)) = (load_config_at(home), load_lock_at(home)) {
        report.closed = admission::closed(&config, &lock);
        report.grouped = admission::grouped(&config, &lock);
        report.open = admission::open(&config, &lock);
    }

    if !json
        && let Some(summary) = admission::summary(&report.closed, &report.grouped, &report.open)
    {
        eprintln!("{summary}");
    }

    // Recovery reads the report as proof that activation finished, so it is written last and
    // failing to save it fails activation. Later releases must keep both rules.
    krabb_file::save(dir.join(REPORT), serde_json::to_vec(&report)?)?;

    Ok(())
}

/// What activation noticed without failing, which the host that started the update reports.
/// It is a file in the staged update, so a host from an earlier release simply ignores it.
#[derive(Debug, Default, Deserialize, PartialEq, Serialize)]
pub(super) struct Report {
    /// Plugins loaded before the update that the restarted daemon did not load.
    #[serde(default)]
    pub unloaded: Vec<String>,
    /// Whether the service definition was rewritten to the current format.
    #[serde(default)]
    pub refreshed: bool,
    /// Why an outdated service definition could not be rewritten.
    #[serde(default)]
    pub unrefreshed: Option<String>,
    /// Plugins whose new version failed, so their installed version stays.
    #[serde(default)]
    pub kept: Vec<Kept>,
    /// Installed channels that accept no messages, since the configuration names nobody there.
    #[serde(default)]
    pub closed: Vec<String>,
    /// Installed channels that answer in groups only, since the configuration names nobody there.
    #[serde(default)]
    pub grouped: Vec<String>,
    /// Installed channels that take direct messages from everybody.
    #[serde(default)]
    pub open: Vec<String>,
}

/// A plugin that stayed at its installed version because its update failed.
#[derive(Debug, Deserialize, PartialEq, Serialize)]
pub(super) struct Kept {
    pub id: String,
    pub version: String,
    pub reason: String,
}

/// Installs the staged plugins, keeping the installed version of each one whose update fails
/// while that version still loads.
pub(super) fn plugins(
    root: &Path,
    dir: &Path,
    plan: &stage::Plan,
) -> Result<Vec<Kept>, PluginError> {
    let installed = load_lock_at(root)?;
    let mut kept = Vec::new();

    for artifact in &plan.plugins {
        let Err(error) = install(root, dir, artifact) else {
            continue;
        };

        let id = &artifact.id;
        let reason = sentence(error.to_string());

        // Refused before the service starts, so the outgoing host restores an idle home.
        if plan.exact {
            return Err(format!(
                "Plugin {id} could not move to the version the lockfile names: {reason}"
            )
            .into());
        }

        // The version already installed stays when it still loads, so one plugin's broken
        // release costs only its own update.
        let Some(previous) = installed.plugins.get(id).filter(|entry| loads(root, id, entry))
        else {
            return Err(format!("Plugin {id} failed: {reason}").into());
        };

        eprintln!(
            "Plugin {id} stays at version {}, because its update failed: {reason}",
            previous.version
        );

        kept.push(Kept { id: id.clone(), version: previous.version.clone(), reason });
    }

    Ok(kept)
}

/// Whether ID's installed version is intact and speaks a protocol this Krabb supports. The
/// integrity check also refuses a folder that a failed install could only partly restore.
fn loads(root: &Path, id: &str, entry: &Entry) -> bool {
    Protocol::CURRENT.compatible(entry.protocol)
        && binary_at(id, root)
            .is_some_and(|binary| verify_plugin_integrity(root, id, &binary).is_ok())
}

const REPORT: &str = "finish.json";

const REPORT_LIMIT: u64 = 64 * 1024;

/// Whether the new host finished activating. Existence alone decides, so a report a later
/// release writes in another format still counts.
pub(super) fn reported(dir: &Path) -> bool {
    std::fs::symlink_metadata(dir.join(REPORT)).is_ok_and(|metadata| metadata.is_file())
}

/// The report the new host left in DIR, or none from a release that writes no report.
pub(super) fn report(dir: &Path) -> Option<Report> {
    krabb_file::load(dir.join(REPORT), REPORT_LIMIT)
        .ok()
        .flatten()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
}

/// Asks the next daemon start to keep these plugins detached, replacing any stale request.
pub(super) fn carry(root: &Path, detached: &[String]) -> Result<(), PluginError> {
    krabb_file::save(root.join(DETACHED), serde_json::to_vec(detached)?)?;

    Ok(())
}

/// Plugins loaded before the update that the restarted daemon does not report as loaded.
pub(super) fn missing(attached: &[String], active: &[String]) -> Vec<String> {
    attached.iter().filter(|id| !active.contains(id)).cloned().collect()
}

fn install(root: &Path, dir: &Path, artifact: &stage::Artifact) -> Result<(), PluginError> {
    let staged = dir.join(&artifact.file);

    let (source, recorded) = if artifact.built {
        (staged.display().to_string(), crate::branch::source(&artifact.id))
    } else {
        (
            format!("{}#sha256={}", staged.display(), artifact.sha256),
            index::source(&artifact.id, artifact.pin.as_deref()),
        )
    };

    link_recorded(
        Source {
            id: artifact.id.clone(),
            source: Some(source),
            revision: None,
            version: None,
            yes: true,
        },
        false,
        root,
        Some(&recorded),
    )?;

    Ok(())
}

/// Waits for the restarted daemon and returns the plugins it loaded, which is final once it answers.
async fn ready(root: &Path) -> Result<Vec<String>, PluginError> {
    let deadline = tokio::time::Instant::now() + READY;

    loop {
        if let Ok(Some(active)) = active_at(root).await {
            return Ok(active);
        }

        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "The updated daemon did not become ready within {} seconds.",
                READY.as_secs()
            )
            .into());
        }

        tokio::time::sleep(POLL).await;
    }
}
