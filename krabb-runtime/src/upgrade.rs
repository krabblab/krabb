//! `krabb update`: one transaction for the host, the official plugins it can no longer
//! load, and the service.
//!
//! The running host stages and verifies the update, then takes a recovery point
//! with the service stopped. After the binaries are swapped, the new host finishes
//! activation with `update --finish`; any failure restores the recovery point. The
//! hidden `--inspect` and `--finish` flags are a contract between releases.

mod finish;
mod interrupted;
mod lockfile;
mod snapshot;
mod space;
mod stage;

pub(crate) use interrupted::{Caller, Outcome, before_command, outcome, recover};
pub(super) use snapshot::uninstalled;

use std::time::Duration;

use clap::Args;

use crate::autoupdate::command::Control;
use crate::autoupdate::record::{self, Kind};

use super::*;

const BUSY_RETRIES: u32 = 40;
const BUSY_PAUSE: Duration = Duration::from_millis(25);
const READY: Duration = Duration::from_secs(60);
const STOP: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(250);
const DETACHED: &str = "updates/detached.json";
const DETACHED_LIMIT: u64 = 64 * 1024;

#[derive(Debug, Args)]
pub(super) struct Options {
    #[arg(
        value_name = "VERSION",
        help = "Release to install, by default the newest on your channel."
    )]
    version: Option<String>,
    #[arg(long, conflicts_with = "version", help = "Restore the retained recovery point.")]
    pub(crate) rollback: bool,
    #[arg(
        long,
        conflicts_with_all = ["version", "rollback", "unstable"],
        help = "Follow stable releases from now on, moving when one is newer."
    )]
    stable: bool,
    #[arg(
        long,
        conflicts_with_all = ["version", "rollback"],
        help = "Follow the newest release, release candidate or stable, from now on."
    )]
    unstable: bool,
    /// Records the channel an installer installed; a contract between installers and releases.
    #[arg(
        long,
        hide = true,
        value_name = "CHANNEL",
        conflicts_with_all = ["version", "rollback", "stable", "unstable", "finish", "inspect"]
    )]
    adopt: Option<String>,
    /// The branch an installer of the retired edge channel names, read to map its channel.
    #[arg(long, hide = true, requires = "adopt")]
    branch: Option<String>,
    /// The clone a main or next installer built from, which Krabb keeps.
    #[arg(long, hide = true, value_name = "DIRECTORY", requires = "adopt")]
    source: Option<PathBuf>,
    #[arg(
        long,
        value_name = "FILE",
        conflicts_with_all = [
            "version", "rollback", "stable", "check", "pause", "resume", "snooze", "scheduled",
            "requested",
        ],
        help = "Install exactly the Krabb and official plugin versions a lockfile names."
    )]
    lockfile: Option<PathBuf>,
    #[arg(
        long,
        value_name = "FILE",
        conflicts_with_all = [
            "version", "rollback", "stable", "unstable", "check", "pause", "resume", "snooze",
            "scheduled", "requested", "lockfile", "yes",
        ],
        help = "Write the installed Krabb and official plugin versions to a lockfile."
    )]
    write_lockfile: Option<PathBuf>,
    #[arg(short, long, help = "Apply without a confirmation prompt.")]
    yes: bool,
    #[arg(long, hide = true, value_name = "DIRECTORY", conflicts_with_all = ["version", "rollback"])]
    finish: Option<PathBuf>,
    #[arg(long, hide = true, requires = "finish")]
    start: bool,
    #[arg(long, hide = true, conflicts_with_all = ["version", "rollback", "finish"])]
    inspect: bool,
    #[arg(
        long,
        conflicts_with_all = ["version", "rollback", "stable", "unstable", "yes"],
        help = "Look for a newer release without installing it."
    )]
    check: bool,
    #[arg(
        long,
        conflicts_with_all = ["version", "rollback", "stable", "unstable", "check", "resume"],
        help = "Pause scheduled updates until --resume."
    )]
    pause: bool,
    #[arg(
        long,
        conflicts_with_all = ["version", "rollback", "stable", "unstable", "check", "snooze"],
        help = "Resume scheduled updates, also after a failed or held one."
    )]
    resume: bool,
    #[arg(
        long,
        value_name = "DURATION",
        conflicts_with_all = ["version", "rollback", "stable", "unstable", "check", "pause"],
        help = "Skip scheduled updates for a while, such as 3d."
    )]
    snooze: Option<String>,
    /// Marks the update the daemon starts in its window, which never accepts new authority.
    #[arg(long, hide = true, requires = "yes", conflicts_with_all = ["version", "rollback"])]
    scheduled: bool,
    /// The conversation whose `/update` the daemon starts this update for, which hears how it
    /// ended.
    #[arg(
        long,
        hide = true,
        value_name = "SESSION",
        requires_all = ["yes", "version", "accept"],
        conflicts_with_all = ["rollback", "scheduled", "stable", "unstable"]
    )]
    requested: Option<String>,
    /// The digest of the new access the person approved in `/update`'s preview.
    #[arg(long, hide = true, value_name = "DIGEST", requires = "requested")]
    accept: Option<String>,
}

/// Why `krabb update` refuses to run from an agent's shell command.
const AGENT_REFUSAL: &str = "Krabb cannot update from its own shell commands, since the \
     update stops the service running them.\nIn a chat, send /update. On this machine, run \
     `krabb update` in a terminal.";

/// Where update staging, recovery points, and the intent root acts on live: root's own folder on
/// a system install, or the home's `updates` folder. Records only the daemon or `krabb status`
/// read, such as the detached plugins and the last recovery, stay in the home.
pub(crate) fn state(root: &Path) -> PathBuf {
    crate::system::updates().unwrap_or_else(|| root.join("updates"))
}

/// Whether this process may settle an interrupted update. The service account cannot read root's
/// update folder or restore binaries, so on a system install only root's own commands do.
pub(crate) fn settles_updates() -> bool {
    !krabb_file::system() || crate::access::superuser()
}

pub(super) async fn run(mut options: Options, root: &Path, json: bool) -> Result<(), PluginError> {
    if options.inspect {
        return inspect(root);
    }

    if let Some(dir) = options.finish.take() {
        return finish::run(root, &dir, options.start, json).await;
    }

    if let Some(name) = options.adopt.take() {
        let channel = crate::channel::Channel::named(&name, options.branch.as_deref())
            .ok_or_else(|| format!("{name} is not a channel Krabb can follow."))?;

        return crate::branch::adopt(root, channel, options.source.as_deref());
    }

    if let Some(path) = options.write_lockfile.take() {
        return lockfile::write(root, &path, json);
    }

    if options.check {
        return crate::autoupdate::command::check(root, json);
    }

    let control = if options.pause {
        Some(Control::Pause)
    } else if options.resume {
        Some(Control::Resume)
    } else {
        options.snooze.take().map(Control::Snooze)
    };

    if let Some(control) = control {
        return crate::autoupdate::command::control(root, control, json);
    }

    // The agent's shell would stop with the service it stops, and its sandbox hides the service,
    // so the daemon starts updates outside it through `/update` instead.
    // Unit tests may run inside an agent's shell, and the CLI test pins this refusal instead.
    if std::env::var_os(krabb_process::AGENT).is_some() && !cfg!(test) {
        return Err(AGENT_REFUSAL.into());
    }

    let Some(session) = options.requested.clone() else {
        return apply(options, root, json).await;
    };

    // The session travels through systemd-run, which would expand a `$` in it.
    if !crate::state::valid(&session) {
        return Err("The conversation that asked for this update has an invalid ID.".into());
    }

    let started = crate::now();
    let result = apply(options, root, json).await;

    // Any failure, even before the update began, such as another update holding the lock,
    // reaches the conversation that was told it would hear back.
    if let Err(error) = &result
        && !recorded(root, started, Some(&session))
    {
        let text = format!("Krabb could not update: {}", sentence(error.to_string()));

        let _ = record::answer(root, &session, Kind::Failed, "", &text);
    }

    result
}

/// Whether this update saved its outcome since STARTED: SESSION's answer, or the schedule's.
fn recorded(root: &Path, started: u64, session: Option<&str>) -> bool {
    let record = record::load(root);

    let outcome = match session {
        Some(session) => record.answers.get(session),
        None => record.outcome.as_ref(),
    };

    outcome.is_some_and(|outcome| outcome.at >= started)
}

/// Whether an interrupted update waits to be settled, which may stop or start the service.
pub(crate) fn unsettled(root: &Path) -> bool {
    interrupted::pending(root)
}

/// Applies an update or rollback, once `run` has handled the commands that change nothing.
async fn apply(options: Options, root: &Path, json: bool) -> Result<(), PluginError> {
    if let Some(manager) = crate::managed::current() {
        return Err(manager.refusal().into());
    }

    ensure_real_directory(root)?;

    // Moving the home back leaves the service naming the folder it moves from, until the
    // rollback restores the saved definition, so the service is matched to this home first.
    let service = home_service(root);

    // A version from before the home moved knows only the old folder, so the home goes back
    // first, before this process holds any lock inside the folder that moves.
    let back = match snapshot::load(root)?.filter(|_| options.rollback) {
        Some(point) => {
            idle(root)?;
            crate::migrate::before_rollback(root, point.created, options.yes, json)?
        }

        None => None,
    };

    let moved = back.is_some();
    let root = back.as_deref().unwrap_or(root);

    let _lock = lock_at(root, ".update.lock").map_err(|error| -> PluginError {
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            "An update or an import is running.".into()
        } else {
            error.into()
        }
    })?;

    if options.rollback {
        // An activation whose update died still runs; restoring underneath it mixes versions.
        let Some(_finish) = interrupted::held(root, interrupted::FINISH_LOCK)? else {
            return Err(interrupted::BUSY.into());
        };

        // Undoing an update that moved only the plugins leaves no release behind.
        let from =
            snapshot::load(root)?.filter(|point| point.from != point.to).map(|point| point.to);

        snapshot::rollback(root, &service, options.yes || moved, json).await?;

        // A cancelled rollback keeps its recovery point, and with it what status reports.
        if snapshot::load(root)?.is_none() {
            // The schedule leaves the release a person just left, until a newer one is out.
            if from.is_some()
                && let Err(error) = record::change(root, |record| record.skipped = from)
            {
                warn!(%error, "Scheduled updates could not note the release rolled back from.");
            }

            interrupted::clear_intent(root)?;
            interrupted::clear_outcome(root)?;
        }

        return Ok(());
    }

    let switch = if options.stable {
        Some(crate::channel::Channel::Stable)
    } else if options.unstable {
        Some(crate::channel::Channel::Unstable)
    } else {
        None
    };

    let request = options.requested.as_deref().map(|session| Request {
        session,
        accepted: options.accept.as_deref().unwrap_or_default(),
    });

    if !options.scheduled && request.is_none() {
        let locked = options
            .lockfile
            .as_deref()
            .map(|path| -> Result<_, PluginError> { Ok((lockfile::read(path)?, path)) })
            .transpose()?;

        let locked =
            locked.as_ref().map(|(file, path)| Locked { file, path, unstable: options.unstable });

        let version = locked.map(|locked| locked.file.krabb.version.clone()).or(options.version);
        let run = Run { yes: options.yes, scheduled: false, request: None, locked };

        return update(root, version, switch, run, json).await;
    }

    let run = Run { yes: true, scheduled: options.scheduled, request, locked: None };
    let started = crate::now();
    let result = update(root, options.version, None, run, json).await;

    if !recorded(root, started, request.map(|request| request.session)) {
        let _ = unrecorded(root, run, &result);
    }

    result
}

/// Tells the schedule or the conversation that asked how an update ended when it recorded nothing
/// itself: a scheduled one that failed early, such as on a download error, or a conversation's
/// that found Krabb current. `run` reports a conversation's failures.
fn unrecorded(root: &Path, run: Run<'_>, result: &Result<(), PluginError>) -> std::io::Result<()> {
    match (result, run.request) {
        (Ok(()), Some(_)) => {
            let text = format!("Krabb {VERSION} is already up to date.");

            record_outcome(root, run, Kind::Updated, VERSION, &text)
        }

        (Ok(()), None) | (Err(_), Some(_)) => Ok(()),

        (Err(error), None) => {
            let text = format!(
                "The scheduled update did not run: {}\nIt tries again in the next window.",
                sentence(error.to_string())
            );

            record_outcome(root, run, Kind::Deferred, "", &text)
        }
    }
}

/// How an update was asked for: confirmed ahead with YES, started by the schedule, asked for by
/// a conversation's `/update`, or from a lockfile.
#[derive(Clone, Copy)]
struct Run<'a> {
    yes: bool,
    scheduled: bool,
    request: Option<Request<'a>>,
    locked: Option<Locked<'a>>,
}

/// The lockfile an update installs, and where it was read from.
#[derive(Clone, Copy)]
struct Locked<'a> {
    file: &'a lockfile::Lockfile,
    path: &'a Path,
    /// Whether it also moves the installation to the unstable channel, once it is installed.
    unstable: bool,
}

impl Locked<'_> {
    /// The arguments that repeat this update, ready to paste.
    fn arguments(&self) -> String {
        let channel = if self.unstable { "--unstable " } else { "" };

        format!("{channel}--lockfile {}", lockfile::pasted(&self.path.to_string_lossy()))
    }
}

/// The conversation whose `/update` started an update, and the new access it approved.
#[derive(Clone, Copy)]
struct Request<'a> {
    session: &'a str,
    accepted: &'a str,
}

/// Records what an update the daemon started did, for the schedule or for the conversation that
/// asked for it.
fn record_outcome(
    root: &Path,
    run: Run<'_>,
    kind: Kind,
    version: &str,
    text: &str,
) -> std::io::Result<()> {
    match run.request {
        Some(request) => record::answer(root, request.session, kind, version, text),
        None => record::report(root, kind, version, text),
    }
}

/// The digest of the new access an update asks for, which `/update` shows and its confirmation
/// approves, so a release that changed in between asks again.
pub(crate) fn access_digest(widened: &[String]) -> String {
    crate::digest::sha256(serde_json::to_vec(widened).unwrap_or_default())
}

/// When the retained recovery point was taken, if there is one.
pub(crate) fn recovery_created(root: &Path) -> Result<Option<u64>, PluginError> {
    Ok(snapshot::load(root)?.map(|point| point.created))
}

/// Marks the retained recovery point accepted, as the update that took it does once the new
/// version works.
pub(crate) fn accept_recovery(root: &Path) -> Result<(), PluginError> {
    match snapshot::load(root)? {
        Some(mut point) => snapshot::accept(root, &mut point),
        None => Ok(()),
    }
}

/// Deletes the retained recovery point, which then can no longer be rolled back to.
pub(crate) fn forget_recovery(root: &Path) -> Result<(), PluginError> {
    krabb_migrations::recovery::remove(&snapshot::store(root))?;

    Ok(())
}

/// Retained recovery point for `krabb status`.
pub(super) fn recovery(root: &Path) -> Option<serde_json::Value> {
    snapshot::summary(root)
}

/// Fails while another update or an activation still works in ROOT; the locks are released
/// again, so the folder they sit in can move.
fn idle(root: &Path) -> Result<(), PluginError> {
    let _update = lock_at(root, ".update.lock").map_err(|error| -> PluginError {
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            "An update or an import is running.".into()
        } else {
            error.into()
        }
    })?;

    interrupted::held(root, interrupted::FINISH_LOCK)?.ok_or(interrupted::BUSY)?;

    Ok(())
}

fn inspect(root: &Path) -> Result<(), PluginError> {
    let plan = schema::plan(root)?;

    println!(
        "{}",
        serde_json::json!({
            "version": VERSION,
            "schema": {"from": plan.from, "to": plan.to, "steps": plan.steps},
            "protocol": Protocol::CURRENT,
            "definition": definition::stale(&home_service(root)).is_some(),
        })
    );

    Ok(())
}

async fn update(
    root: &Path,
    requested: Option<String>,
    switch: Option<crate::channel::Channel>,
    run: Run<'_>,
    json: bool,
) -> Result<(), PluginError> {
    use crate::channel::Channel;

    let yes = run.yes;

    // An interrupted update is settled first, so this one starts from a working installation.
    interrupted::before_update(root, &home_service(root), json).await?;

    let record = crate::channel::current()?;

    if let Some(branch) = record.channel.branch() {
        if run.scheduled {
            let text = "Scheduled updates follow releases, and this Krabb builds from a branch.\n\
                        Update it with `krabb update`.";

            return record::report(root, Kind::Refused, branch, text).map_err(Into::into);
        }

        if switch.is_some() || requested.is_some() {
            return Err(crate::branch::leaving(&record).into());
        }

        return update_from_source(root, record.channel, branch, yes, json).await;
    }

    // The switch holds even when nothing newer is out yet, so the next update follows it. A
    // lockfile changes everything or nothing, so its switch waits until the set is installed.
    let switched = switch.filter(|channel| *channel != record.channel);

    if let Some(channel) = switched.filter(|_| run.locked.is_none()) {
        follow(channel, json)?;
    }

    let channel = switch.unwrap_or(record.channel);

    let asked = requested.is_some();

    let version = match requested {
        Some(version) if !releases::valid_version(&version) => {
            return Err(format!(
                "Version {version} is not a valid release.\nUpdate to the latest release with \
                 `krabb update`."
            )
            .into());
        }

        Some(version) if channel == Channel::Stable && !releases::stable(&version) => {
            // Without the lockfile, the command would install the newest candidate instead.
            let lockfile =
                run.locked.map(|locked| format!(" {}", locked.arguments())).unwrap_or_default();

            return Err(format!(
                "Krabb follows the stable channel, and {version} is a release candidate.\nFollow \
                 release candidates with `krabb update --unstable{lockfile}`."
            )
            .into());
        }

        Some(version) => version,

        None => {
            // The schedule stays on the pinned release line; a person may leave it.
            let pin = run.scheduled.then(|| load_config_at(root)).transpose()?;
            let pin = pin.and_then(|config| config.updates.pin);

            let latest = match &pin {
                Some(line) => releases::latest_on(channel.prereleases(), line),
                None => releases::latest(channel.prereleases()),
            };

            match latest.map_err(|error| unchanged(error, None))? {
                Some(version) => version,
                None if pin.is_some() => return Ok(()),
                None => return wait_for_stable(json),
            }
        }
    };

    // The plugins can still differ from a lockfile that names the installed Krabb.
    let differs = match run.locked {
        Some(locked) => !locked.file.matches(&load_lock_at(root)?),
        None => false,
    };

    match releases::compare(&version, VERSION) {
        // A terminal update between `/update`'s preview and its code already moved Krabb past it.
        std::cmp::Ordering::Less if run.request.is_some() => {
            report_current(json)?;
            return Ok(());
        }

        // The newest release on a channel just switched to can be older; Krabb waits for it.
        std::cmp::Ordering::Less if !asked => {
            if !json {
                eprintln!(
                    "The newest {} release is {version}, older than Krabb {VERSION}, which stays \
                     until a newer one.",
                    channel.as_str()
                );
            }

            report_current(json)?;
            return Ok(());
        }

        std::cmp::Ordering::Less => {
            let pinned = [("KRABB_VERSION", version.as_str())];

            return Err(format!(
                "Krabb {VERSION} is newer than {version}, and updates only move forward.\nReturn \
                 to the retained recovery point with `krabb update --rollback`, or run {version} by \
                 reinstalling it.\n{}",
                crate::channel::reinstall(&pinned)
            )
            .into());
        }

        std::cmp::Ordering::Equal if differs => {}

        std::cmp::Ordering::Equal => {
            if let Some(channel) = switched.filter(|_| run.locked.is_some()) {
                follow(channel, json)?;
            }

            report_current(json)?;
            return Ok(());
        }

        std::cmp::Ordering::Greater => {}
    }

    install(root, version, None, run, json).await
}

/// Records that this installation follows CHANNEL from now on.
fn follow(channel: crate::channel::Channel, json: bool) -> Result<(), PluginError> {
    crate::channel::save(&crate::channel::Record { channel, repository: None })?;

    if !json {
        eprintln!("Krabb now follows the {} channel.", channel.as_str());
    }

    Ok(())
}

/// Moves a main or next installation to the newest commit of its branch that builds on the
/// installed one, building Krabb and its plugins from it.
async fn update_from_source(
    root: &Path,
    channel: crate::channel::Channel,
    branch: &str,
    yes: bool,
    json: bool,
) -> Result<(), PluginError> {
    let Some(installed) = crate::commit() else {
        return Err(crate::branch::diverged(channel, branch).into());
    };

    crate::branch::tools()?;

    let spinner = terminal::progress(format!("Fetching {branch}..."), json);
    let target = crate::branch::fetch(root, branch).map_err(|error| unchanged(error, None))?;

    drop(spinner);

    if target.starts_with(installed) {
        report_current(json)?;
        return Ok(());
    }

    if !crate::branch::forward(root, installed, &target).map_err(|error| unchanged(error, None))? {
        return Err(crate::branch::diverged(channel, branch).into());
    }

    let ids = load_lock_at(root)?
        .plugins
        .iter()
        .filter(|(_, entry)| {
            crate::branch::plugin(&entry.source).is_some() || index::official(entry).is_some()
        })
        .map(|(id, _)| id.clone())
        .collect::<Vec<_>>();

    if !json {
        eprintln!("Building Krabb from {branch} at {}...", &target[..7]);
    }

    let build =
        crate::branch::build(root, &target, &ids).map_err(|error| unchanged(error, None))?;

    if !build.missing.is_empty() && !json {
        eprintln!(
            "{branch} at {} has no {}, so they stay as installed.",
            &target[..7],
            build.missing.join(", ")
        );
    }

    let version = build.version.clone();

    let run = Run { yes, scheduled: false, request: None, locked: None };

    install(root, version, Some(build), run, json).await
}

/// Stages VERSION, downloaded or built from a branch, previews it, and applies it in one
/// transaction with a recovery point.
async fn install(
    root: &Path,
    version: String,
    build: Option<crate::branch::Build>,
    run: Run<'_>,
    json: bool,
) -> Result<(), PluginError> {
    let yes = run.yes;
    // A branch update repeats as plain `krabb update`, which follows the branch.
    let lockfile = run.locked.map(|locked| locked.arguments());
    let retried = lockfile.as_deref().or(build.is_none().then_some(version.as_str()));

    // Branch builds can share a version, so people read them by their commits.
    let (from, to) = match &build {
        Some(build) => (
            krabb_text::commit::labeled(VERSION, crate::commit()),
            krabb_text::commit::labeled(&version, Some(&build.commit)),
        ),

        None => (VERSION.to_owned(), version.clone()),
    };

    let service = home_service(root);
    let running = service.is_file() && running()?;

    if !running && control_at("plugin.active", serde_json::json!({}), root).await?.is_some() {
        return Err(format!(
            "A Krabb daemon is running outside the service.\nStop it, then try again with `{}`.",
            retry(retried)
        )
        .into());
    }

    let binaries = [std::env::current_exe()?, daemon_executable()?];

    if service.as_os_str().is_empty() && shares(&service_path(), &binaries[1]) {
        return Err(concat!(
            "The Krabb service runs another home with this same krabb-daemon, so updating ",
            "here would replace it under that service.\nUpdate the installation the service ",
            "runs, or give this home its own installation with KRABB_PREFIX."
        )
        .into());
    }

    for binary in &binaries {
        match stage::writable(binary) {
            // Files another account or a package manager owns are theirs to update.
            Err(error) if run.scheduled => {
                let text = format!(
                    "Scheduled updates cannot update this installation: {}\nUpdate Krabb the \
                     way it was installed.",
                    sentence(error.to_string())
                );

                return record::report(root, Kind::Refused, &version, &text).map_err(Into::into);
            }

            written => written?,
        }

        stage::sweep(binary);
    }

    let lock = load_lock_at(root)?;

    // Only an update that really installs moves a system install's update state into root's own
    // folder, after any update an older release started has settled where it left its state, so
    // the last recovery point stays where rollback finds it until a new one replaces it.
    let mut folder = crate::system::secure_updates().map_err(|error| unchanged(error, retried))?;

    let spinner = build
        .is_none()
        .then(|| terminal::progress(format!("Downloading Krabb {version}..."), json))
        .flatten();

    let mut staged = match &build {
        Some(build) => stage::built(root, build),
        None => stage::prepare(root, &version, releases::base().as_deref()),
    }
    .map_err(|error| unchanged(error, retried))?;

    if let Some(locked) = run.locked {
        locked
            .file
            .krabb
            .verify("Krabb", &staged.digest)
            .map_err(|error| unchanged(error, retried))?;

        // The same version is replaced only by itself, never a local build that shares it.
        if version == VERSION && !same(&binaries, [&staged.krabb, &staged.daemon])? {
            return Err(format!(
                "This Krabb {VERSION} is not the published build, so a lockfile does not \
                 replace it.\nThe installation was not changed.\nInstall the published release \
                 first, or update this build the way it was made."
            )
            .into());
        }
    }

    let inspection =
        stage::inspect(&staged.krabb, root).map_err(|error| unchanged(error, retried))?;

    if inspection.version != version {
        return Err(format!(
            "The new Krabb reports version {}, not {version}.\nThe installation was not \
             changed.\nReport it at {ISSUES}.",
            inspection.version
        )
        .into());
    }

    let prereleases = crate::channel::prereleases();
    let load = || index::load(root);

    // A branch build staged its plugins itself; releases take theirs from the index.
    if let Some(locked) = run.locked {
        let prereleases = prereleases || locked.unstable;

        stage::locked(&mut staged, &lock, &inspection, locked.file, prereleases, &load)
            .map_err(|error| unchanged(error, retried))?;
    } else if build.is_none() {
        stage::plugins(&mut staged, &lock, &inspection, prereleases, &load)
            .map_err(|error| unchanged(error, retried))?;
    } else {
        stage::loadable(&staged, &lock, &inspection)?;
    }

    drop(spinner);

    stage::compatible(&staged, &inspection)?;
    stage::readable(root, &mut staged, &lock)?;
    space::check(root, &binaries, &staged).map_err(|error| unchanged(error, retried))?;

    let preview = preview(
        (&from, &to),
        &lock,
        &staged,
        &inspection.schema,
        &service,
        running,
        inspection.definition,
    );

    if json && !yes {
        println!("{}", serde_json::to_string_pretty(&preview.value)?);
        return Ok(());
    }

    if !json {
        println!("{}\n", preview.text);
    }

    // A person approves new authority by running the update themselves; the schedule never does.
    if run.scheduled && !preview.widened.is_empty() {
        let text = format!(
            "Krabb {to} asks for new access, so it waits for you:\n{}\nReview and approve it \
             with `krabb update`.",
            preview.widened.join("\n")
        );

        return record::report(root, Kind::Approval, &version, &text).map_err(Into::into);
    }

    // `/update` approves only the access its preview showed, never what a release adds later.
    let unseen = run.request.filter(|request| request.accepted != access_digest(&preview.widened));

    if unseen.is_some() {
        let text = format!(
            "Krabb {to} now asks for access its preview did not show, so nothing changed:\n{}\n\
             Send /update to review it again.",
            preview.widened.join("\n")
        );

        return record_outcome(root, run, Kind::Approval, &version, &text).map_err(Into::into);
    }

    if !confirm_action(yes, json, "Apply this update?")? {
        print_cancelled("Update", json);
        return Ok(());
    }

    if running && !drain(root, json).await? {
        if run.scheduled {
            let text = format!(
                "Krabb {to} waits for the next window, since work was still running when this \
                 one ended."
            );

            return record::report(root, Kind::Deferred, &version, &text).map_err(Into::into);
        }

        if !json {
            eprintln!("Work still running pauses now, and resumes after the update.");
        }
    }

    interrupted::clear_outcome(root)?;

    // Marked first, so the intent saved next is found there even if this command is cut off.
    folder.hold()?;

    // Saved before the service stops, so a cut-off update can start it again.
    interrupted::intend(
        root,
        &interrupted::Intent { from: VERSION.into(), to: version.clone(), service: running },
    )?;

    if running {
        let stopped = match record(root, &mut staged).await {
            Ok(()) => {
                service_action_with(&service, ServiceAction::Stop, ServiceReport::nested(json))
            }

            Err(error) => Err(error),
        };

        // A clean failure is not an interruption, so the service comes back and the intent goes.
        // If the service cannot start, the intent stays so the next command starts it.
        if let Err(error) = stopped {
            let restarted = match self::running() {
                Ok(true) => Ok(()),

                _ => {
                    service_action_with(&service, ServiceAction::Start, ServiceReport::nested(json))
                }
            };

            // The intent that stays must be found where this update saved it.
            if restarted.is_ok() {
                interrupted::clear_intent(root)?;
            } else {
                folder.commit();
            }

            return Err(error);
        }
    }

    let installed = service.is_file().then_some(service.as_path());

    let point = match released(root).await {
        Ok(()) => snapshot::create(root, VERSION, &version, &binaries, installed, running).map_err(
            |error| -> PluginError {
                let failure = format!("Could not create the recovery point: {error}");

                ending(&failure, &format!("Krabb {from} is still installed."), retried).into()
            },
        ),

        Err(error) => Err(error),
    };

    // Nothing was changed yet, so bring the service back before reporting the failure.
    let mut point = match point {
        Ok(point) => point,

        Err(error) => {
            let restarted = if running {
                service_action_with(&service, ServiceAction::Start, ServiceReport::nested(json))
            } else {
                Ok(())
            };

            // A service that did not start keeps the intent, so the next command starts it.
            match restarted {
                Ok(()) => interrupted::clear_intent(root)?,

                Err(restart) => {
                    warn!(error = %diagnostic(sentence(restart.to_string())), "The service did not start again.");
                    folder.commit();
                }
            }

            return Err(error);
        }
    };

    // The folder now holds this update's recovery point, so rollback looks for it there.
    folder.commit();

    interrupted::clear_intent(root)?;

    staged.keep();

    if !json {
        eprintln!("Activating Krabb {to}...");
    }

    let result = activate(root, &staged, &binaries, running, json).await;

    if let Err(error) = result {
        let failure = sentence(error.to_string());

        staged.discard();

        // The schedule stops after a failed activation, so it never retries in a loop.
        if run.scheduled {
            let text = format!(
                "The scheduled update to {to} failed, and Krabb {from} was restored: {failure}\n\
                 Scheduled updates wait until you run `krabb update` or `krabb update --resume`."
            );

            let _ = record::report(root, Kind::Failed, &version, &text);
        }

        return Err(match snapshot::restore(root, &point, &service, json).await {
            Ok(()) => ending(
                &format!("The update to {to} failed, so Krabb {from} was restored.\n{failure}"),
                &format!(
                    "The log at {} has more detail.",
                    logging::application_log_path().display()
                ),
                retried,
            ),

            Err(restore) => format!(
                "The update to {to} failed: {failure}\nRecovery also failed: {}\nRetry the \
                 rollback with `{}`.",
                sentence(restore.to_string()),
                rollback_command(root)
            ),
        }
        .into());
    }

    let report = finish::report(&staged.dir);

    snapshot::accept(root, &mut point)?;
    staged.discard();
    settle(root, &version, run);

    if run.locked.is_some_and(|locked| locked.unstable) && !prereleases {
        follow(crate::channel::Channel::Unstable, json)?;
    }

    if !json {
        // Only a lockfile moves the plugins of the Krabb version already installed.
        let (done, back) = if from == to {
            (format!("Updated the plugins of Krabb {to}."), "the previous versions")
        } else {
            (format!("Updated Krabb {from} to {to}."), from.as_str())
        };

        println!(
            "{done}\nRun `krabb update --rollback` to return to {back}.\nThe recovery point is \
             kept until the next update."
        );
    }

    // A refresh also moves official plugins, which would leave the set the lockfile names.
    let unofficial =
        run.locked.is_none() && lock.plugins.values().any(|entry| unofficial(entry).is_some());

    let refreshed = if !unofficial {
        Refresh::None
    } else if json || !interactive() {
        Refresh::Pending
    } else {
        refresh(root, &binaries[0]).await
    };

    if json {
        let refresh = match &refreshed {
            Refresh::None | Refresh::Done => serde_json::Value::Null,

            Refresh::Pending => {
                serde_json::json!({"status": "pending", "command": "krabb plugin update"})
            }

            Refresh::Failed(error) => serde_json::json!({"status": "failed", "error": error}),
        };

        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "action": "update",
                "status": "updated",
                "from": VERSION,
                "version": version,
                "refresh": refresh,
                "unloaded": report.as_ref().map(|report| &report.unloaded),
                "kept": report.as_ref().map(|report| &report.kept),
                "closed": report.as_ref().map(|report| &report.closed),
                "groups_only": report.as_ref().map(|report| &report.grouped),
                "open": report.as_ref().map(|report| &report.open),
                "service_definition": report.as_ref().map(definition_outcome),
            }))?
        );
    } else if let Refresh::Pending = refreshed {
        eprintln!(
            "Linked and custom-source plugins were not refreshed without a terminal to review \
             them.\nRun `krabb plugin update` to review and apply their changes."
        );
    } else if let Refresh::Failed(error) = refreshed {
        eprintln!(
            "Linked and custom-source plugins were not refreshed: {error}\nRun `krabb plugin \
             update` to try again; Krabb {version} stays installed."
        );
    }

    Ok(())
}

/// Whether the INSTALLED files hold the same bytes as the STAGED ones.
fn same(installed: &[PathBuf; 2], staged: [&PathBuf; 2]) -> std::io::Result<bool> {
    for (installed, staged) in installed.iter().zip(staged) {
        if std::fs::read(installed)? != std::fs::read(staged)? {
            return Ok(false);
        }
    }

    Ok(true)
}

/// Records a finished update: a scheduled one or one a conversation asked for is reported, and
/// any update clears what held the schedule, since the version that held it is installed.
fn settle(root: &Path, version: &str, run: Run<'_>) {
    // A lockfile that moved only the plugins says nothing about the release that was held.
    if run.locked.is_some() && version == VERSION {
        return;
    }

    let saved = if run.scheduled {
        let text = format!("Krabb updated itself to {version} in its window.");

        record::report(root, Kind::Updated, version, &text)
    } else if let Some(request) = run.request {
        let text = format!("Krabb is updated to {version} and running again.");
        let answered = record::answer(root, request.session, Kind::Updated, version, &text);

        answered.and(record::change(root, |record| record.skipped = None).map(drop))
    } else {
        record::change(root, |record| {
            record.held = None;
            record.skipped = None;
        })
        .map(drop)
    };

    let cleared = record::change(root, |record| record.available = None);

    if let Err(error) = saved.and(cleared.map(drop)) {
        warn!(%error, "The update was not recorded for scheduled updates.");
    }
}

/// Waits up to the configured minutes for replies and task steps in flight, and says whether
/// they finished. A daemon from before this check reports nothing, so nothing waits for it.
async fn drain(root: &Path, json: bool) -> Result<bool, PluginError> {
    let minutes = load_config_at(root)?.updates.wait;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(minutes * 60);
    let mut told = false;

    loop {
        let Ok(Some(busy)) = control_at("update.busy", serde_json::json!({}), root).await else {
            return Ok(true);
        };

        let turns = busy["turns"].as_u64().unwrap_or_default();
        let steps = busy["steps"].as_u64().unwrap_or_default();

        if turns + steps == 0 {
            return Ok(true);
        }

        if tokio::time::Instant::now() >= deadline {
            return Ok(false);
        }

        if !told && !json {
            eprintln!(
                "Waiting up to {minutes} minutes for {turns} replies and {steps} task steps to \
                 finish..."
            );

            told = true;
        }

        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

/// What happened to plugins that refresh from their own sources after the host update.
enum Refresh {
    None,
    Pending,
    Done,
    Failed(String),
}

/// Starts a program that this update wrote. A process forked while the file was being written can
/// hold it open a moment longer, and until then the system refuses to run it.
fn started<T>(mut start: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let mut retries = 0;

    loop {
        match start() {
            Err(error) if krabb_process::busy(&error) && retries < BUSY_RETRIES => {
                retries += 1;
                std::thread::sleep(BUSY_PAUSE);
            }

            result => return result,
        }
    }
}

/// Lets the new host review and apply refreshes from linked and custom sources in the terminal.
///
/// The update preview cannot show their permission changes, so the user confirms them here.
async fn refresh(root: &Path, krabb: &Path) -> Refresh {
    eprintln!("Checking linked and custom-source plugins for changes...");

    let mut command = tokio::process::Command::new(krabb);

    command
        .args(["plugin", "update"])
        .envs(crate::home::child_variables(root))
        .stdin(std::process::Stdio::inherit())
        .stdout(std::process::Stdio::inherit())
        .stderr(std::process::Stdio::inherit());

    let status = match started(|| command.spawn()) {
        Ok(mut child) => child.wait().await,
        Err(error) => Err(error),
    };

    match status {
        Ok(status) if status.success() => Refresh::Done,
        Ok(status) => Refresh::Failed(format!("`krabb plugin update` exited with {status}.")),
        Err(error) => Refresh::Failed(sentence(error.to_string())),
    }
}

/// Records which plugins the running daemon has loaded or detached, for activation to restore.
async fn record(root: &Path, staged: &mut stage::Staged) -> Result<(), PluginError> {
    let Ok(Some(active)) = control_at("plugin.active", serde_json::json!({}), root).await else {
        return Ok(());
    };

    let detached = serde_json::json!({"items": active["detached"].clone()});

    staged.plan.attached = active_ids(active).unwrap_or_default();
    staged.plan.detached = active_ids(detached).unwrap_or_default();

    stage::save(staged)
}

/// Reads and removes the plugins activation asked the next daemon start to keep detached.
pub(crate) fn carried(root: &Path) -> BTreeSet<String> {
    let path = root.join(DETACHED);
    let bytes = krabb_file::load(&path, DETACHED_LIMIT).ok().flatten();

    let _ = std::fs::remove_file(&path);

    bytes
        .and_then(|bytes| serde_json::from_slice::<Vec<String>>(&bytes).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|id| valid(id))
        .collect()
}

async fn activate(
    root: &Path,
    staged: &stage::Staged,
    binaries: &[PathBuf; 2],
    start: bool,
    json: bool,
) -> Result<(), PluginError> {
    stage::swap(&binaries[0], &staged.krabb)?;
    stage::swap(&binaries[1], &staged.daemon)?;

    hand_over(root, &binaries[0], &staged.dir, start, json).await
}

/// Starts the new host, which finishes the update from its staging directory.
async fn hand_over(
    root: &Path,
    krabb: &Path,
    dir: &Path,
    start: bool,
    json: bool,
) -> Result<(), PluginError> {
    let mut command = tokio::process::Command::new(krabb);

    command.arg("update").arg("--finish").arg(dir).envs(crate::home::child_variables(root));

    if start {
        command.arg("--start");
    }

    if json {
        command.arg("--json");
    }

    if !json {
        let status = started(|| command.spawn())?.wait().await?;

        if !status.success() {
            return Err("The new version could not finish activation.".into());
        }

        return Ok(());
    }

    // The new host reports its own failure as a JSON document; fold it into this command's
    // single error instead of printing two. Whatever a later host prints would end up in front of
    // this command's own document.
    command.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped());

    let output = started(|| command.spawn())?.wait_with_output().await?;

    let stderr = String::from_utf8_lossy(&output.stderr);
    let (warnings, error) = reported(&stderr);

    eprint!("{warnings}");

    if output.status.success() {
        return Ok(());
    }

    Err(error.unwrap_or_else(|| "The new version could not finish activation.".into()).into())
}

/// The service definition's outcome for the JSON result, or null when nothing changed.
fn definition_outcome(report: &finish::Report) -> serde_json::Value {
    match (&report.unrefreshed, report.refreshed) {
        (Some(error), _) => serde_json::json!({"status": "failed", "error": error}),
        (None, true) => serde_json::json!({"status": "refreshed"}),
        (None, false) => serde_json::Value::Null,
    }
}

/// Splits a `--json` host's standard error into its warnings and the message of the error
/// document it ends with, if any.
fn reported(stderr: &str) -> (&str, Option<String>) {
    let start =
        if stderr.starts_with('{') { Some(0) } else { stderr.rfind("\n{").map(|at| at + 1) };

    let Some(start) = start else {
        return (stderr, None);
    };

    let error = serde_json::from_str::<serde_json::Value>(&stderr[start..])
        .ok()
        .and_then(|value| value["error"].as_str().map(str::to_owned));

    match error {
        Some(error) => (&stderr[..start], Some(error)),
        None => (stderr, None),
    }
}

/// Where to report a release that is broken for everyone.
pub(super) const ISSUES: &str = "https://github.com/krabblab/krabb/issues";

/// A failure before anything changed.
fn unchanged(error: PluginError, version: Option<&str>) -> PluginError {
    ending(&error.to_string(), "The installation was not changed.", version).into()
}

/// A failure, what state it left behind, and one next action: its own when it names one,
/// otherwise the update command that tries again.
fn ending(failure: &str, state: &str, version: Option<&str>) -> String {
    let failure = sentence(failure);
    let failure = failure.lines().filter(|line| *line != state).collect::<Vec<_>>().join("\n");

    let Some((cause, action)) = failure.rsplit_once('\n').filter(|(_, last)| crate::acts(last))
    else {
        return format!("{failure}\n{state}\nTry again with `{}`.", retry(version));
    };

    format!("{cause}\n{state}\n{action}")
}

/// The command that repeats an update, keeping the version or lockfile the user asked for.
fn retry(version: Option<&str>) -> String {
    version.map_or_else(|| "krabb update".into(), |version| format!("krabb update {version}"))
}

/// Reports that the stable channel has no release yet, so Krabb stays where it is.
fn wait_for_stable(json: bool) -> Result<(), PluginError> {
    if !json {
        eprintln!(
            "No stable Krabb release is published yet, so Krabb {VERSION} stays until the first \
             one."
        );
    }

    report_current(json)
}

fn report_current(json: bool) -> Result<(), PluginError> {
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "action": "update",
                "status": "current",
                "version": VERSION,
            }))?
        );
    } else {
        println!("Krabb {VERSION} is up to date.");
    }

    Ok(())
}

/// Whether the service definition at ACCOUNT runs DAEMON, the executable this update replaces.
fn shares(account: &Path, daemon: &Path) -> bool {
    let same = |path: &Path| std::fs::canonicalize(path).ok();

    definition::executable(account)
        .and_then(|theirs| same(&theirs))
        .is_some_and(|theirs| Some(theirs) == same(daemon))
}

pub(crate) fn running() -> Result<bool, PluginError> {
    Ok(matches!(service_manager_state()?, ServiceState::Active | ServiceState::Starting))
}

/// Waits until no process holds the daemon lock.
async fn released(root: &Path) -> Result<(), PluginError> {
    let deadline = tokio::time::Instant::now() + STOP;

    loop {
        match owner_lock(root) {
            Ok(lock) => {
                drop(lock);
                return Ok(());
            }

            Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => {
                return Err(error.into());
            }

            Err(_) if tokio::time::Instant::now() >= deadline => {
                return Err(format!(
                    "The Krabb daemon did not stop within {} seconds.\nStop it with `krabb \
                     service stop`, then try again.",
                    STOP.as_secs()
                )
                .into());
            }

            Err(_) => tokio::time::sleep(POLL).await,
        }
    }
}

fn rollback_command(root: &Path) -> String {
    let name = format!("krabb{}", std::env::consts::EXE_SUFFIX);

    format!("{} update --rollback", snapshot::store(root).join("bin/0").join(name).display())
}

struct Preview {
    text: String,
    value: serde_json::Value,
    /// Each new permission, capability, or secret a plugin asks for, for a person to approve.
    widened: Vec<String>,
}

fn preview(
    (from, to): (&str, &str),
    lock: &Lock,
    staged: &stage::Staged,
    schema: &stage::Schema,
    service: &Path,
    running: bool,
    definition: bool,
) -> Preview {
    let host = if from == to { format!("stay at {to}") } else { format!("{from} → {to}") };

    let mut rows = vec![format!("krabb and krabb-daemon: {host}")];
    let mut plugins = Vec::new();
    let mut widened = Vec::new();

    for (id, manifest) in &staged.manifests {
        let Some(entry) = lock.plugins.get(id) else {
            continue;
        };

        let staged_pin = staged
            .plan
            .plugins
            .iter()
            .find(|artifact| &artifact.id == id)
            .and_then(|artifact| artifact.pin.as_deref());

        let pin = match (index::parse(&entry.source).and_then(|(_, pinned)| pinned), staged_pin) {
            (_, Some(pin)) if releases::stable(pin) => format!(" (pinned to {pin})"),
            (_, Some(pin)) => format!(" (pinned to pre-release {pin})"),

            (Some(pinned), None) if !releases::stable(pinned) => {
                format!(" (pre-release pin to {pinned} replaced by the stable release)")
            }

            (Some(pinned), None) => {
                format!(" (pin to {pinned} removed because it cannot run on {to})")
            }

            (None, None) => String::new(),
        };

        rows.push(format!("{id}: {} → {}{pin}", entry.version, manifest.version));

        if let Some(reason) = staged.withdrawn.get(id) {
            rows.push(format!(
                "{id} {} was withdrawn: {}",
                manifest.version,
                sentence(reason.as_str())
            ));
        }

        let authority = [
            ("permissions", &entry.permissions, &manifest.permissions),
            ("capabilities", &entry.capabilities, &manifest.capabilities),
            ("secrets", &entry.variables, &manifest.variables),
        ];

        let changes = authority
            .iter()
            .filter_map(|(label, before, after)| change(label, before, after))
            .collect::<Vec<_>>();

        for change in &changes {
            rows.push(format!("{id} {change}"));
        }

        for (label, before, after) in authority {
            let added = after.iter().filter(|value| !before.contains(value)).cloned();
            let added = added.collect::<Vec<_>>();

            if !added.is_empty() {
                widened.push(format!("{id} {label}: adds {}", added.join(", ")));
            }
        }

        let migration = staged.migrations.get(id);

        if let Some(migration) = migration {
            rows.push(format!("{id} {}", migration.describe()));
        }

        plugins.push(serde_json::json!({
            "id": id,
            "from": entry.version,
            "to": manifest.version,
            "changes": changes,
            "state": migration.map(|migration| serde_json::json!({
                "from": migration.from,
                "to": migration.to,
                "text": migration.describe(),
            })),
        }));
    }

    let mut kept = Vec::new();
    let mut supported = Vec::new();
    let mut refreshed = Vec::new();

    for (id, entry) in lock.plugins.iter().filter(|(id, _)| !staged.manifests.contains_key(*id)) {
        if let Some(source) = unofficial(entry) {
            if staged.unlocked.is_some() {
                kept.push(id);
                rows.push(format!("{id}: stays as it is ({source})"));
                continue;
            }

            refreshed.push(id);
            rows.push(format!("{id}: refreshes from its {source} after the update"));
            continue;
        }

        let pinned = index::official(entry).and_then(|(_, version)| version);

        let reason = if staged.unlocked.as_ref().is_some_and(|unlocked| unlocked.contains(id)) {
            Some("not in the lockfile".to_owned())
        } else if let Some(version) = pinned {
            Some(format!("pinned to {version}"))
        } else if entry.pinned {
            Some("pinned to a revision".to_owned())
        } else if staged.unlisted.contains(id) {
            Some("no longer in the plugin index".to_owned())
        } else if staged.unchecked.contains(id) {
            Some("plugin index unavailable".to_owned())
        } else {
            None
        };

        match &reason {
            Some(_) => kept.push(id),
            None => supported.push(id),
        }

        let reason = reason.as_deref().unwrap_or("current");

        rows.push(format!("{id}: stays at {} ({reason})", entry.version));
    }

    if schema.to > schema.from {
        let count = schema.steps.len();
        let noun = if count == 1 { "migration" } else { "migrations" };

        rows.push(format!("home schema: {} → {} ({count} {noun})", schema.from, schema.to));
    }

    let interruption = if running {
        "service: restarts, and replies pause until it is ready"
    } else if service.is_file() {
        "service: stays stopped"
    } else {
        "service: not installed"
    };

    rows.push(interruption.into());

    if definition {
        rows.push("service definition: refreshes to the current format".into());
    }

    let (title, back) = if from == to {
        (format!("Update the plugins of Krabb {to}"), "the previous versions")
    } else {
        (format!("Update Krabb {from} to {to}"), from)
    };

    let text = format!(
        "{title}\n{}\n\nA recovery point is kept.\n`krabb update --rollback` restores {back}.",
        format_tree_list(&rows)
    );

    let value = serde_json::json!({
        "action": "update",
        "status": "preview",
        "from": VERSION,
        "to": staged.plan.version,
        "plugins": plugins,
        "kept": kept,
        "supported": supported,
        "refresh": refreshed,
        "schema": schema,
        "restart": running,
        "definition": definition,
        "widened": widened,
    });

    Preview { text, value, widened }
}

/// The source an unpinned plugin refreshes from after an update, when it is not an official
/// release.
fn unofficial(entry: &Entry) -> Option<&'static str> {
    if entry.pinned {
        None
    } else if entry.linked {
        Some("linked development build")
    } else if index::official(entry).is_none() && crate::branch::plugin(&entry.source).is_none() {
        Some("custom source")
    } else {
        None
    }
}

fn change(label: &str, before: &[String], after: &[String]) -> Option<String> {
    let added = after.iter().filter(|value| !before.contains(value)).cloned().collect::<Vec<_>>();
    let removed = before.iter().filter(|value| !after.contains(value)).cloned().collect::<Vec<_>>();

    let parts = [("adds", added), ("removes", removed)]
        .into_iter()
        .filter(|(_, values)| !values.is_empty())
        .map(|(verb, values)| format!("{verb} {}", values.join(", ")))
        .collect::<Vec<_>>();

    (!parts.is_empty()).then(|| format!("{label}: {}", parts.join(", ")))
}

#[cfg(test)]
mod tests;
