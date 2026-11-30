//! Moves a one-folder home into the OS standard folders, and back until the move is finished.
//!
//! The copy goes to a staging folder beside the new data folder and is verified before one
//! rename makes it the home, so an interrupted move leaves the old home in use and is redone
//! from the start. The old folder stays until `krabb migrate --finish`.

use serde::{Deserialize, Serialize};

use krabb_file::{Kind, Layout, Origin};

use crate::*;

const RECORD: &str = "migrated.json";
const RECORD_LIMIT: u64 = 64 * 1024;
const STATE_LIMIT: u64 = 64 * 1024 * 1024;
const CHUNK: usize = 64 * 1024;

/// Locks, the daemon's address, and caches, which are made again rather than copied.
const REBUILT: &[&str] = &[
    "run",
    "cache",
    "daemon.lock",
    "ipc.token",
    "ipc.port",
    ".plugins.lock",
    ".update.lock",
    ".finish.lock",
    ".metadata.lock",
];

const CONFIG: &[&str] = &["config.toml", "plugins.lock"];

/// State files that record absolute paths inside the home, such as a session's worktree.
const REBASED: &[&str] =
    &["sessions.json", "data/sessions/index.json", "data/schedules/schedules.json", "data/tasks"];

#[derive(clap::Args, Debug)]
pub(crate) struct Args {
    /// Delete the old folder once the moved home works.
    #[arg(long)]
    finish: bool,
    /// Confirm deleting the old folder without asking.
    #[arg(long, short = 'y')]
    yes: bool,
}

/// What a move copied, kept in the new data folder until the move is finished.
#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Record {
    pub from: PathBuf,
    pub moved: Vec<String>,
    pub created: u64,
}

pub(crate) async fn run(args: Args, json: bool) -> Result<(), PluginError> {
    let (message, value) = if args.finish {
        finish(&Layout::current(), args.yes, json)?
    } else {
        migrate(&Layout::current())?
    };

    if json {
        println!("{}", serde_json::to_string_pretty(&value)?);
    } else {
        println!("{message}");
    }

    Ok(())
}

fn migrate(current: &Layout) -> Result<(String, Value), PluginError> {
    if current.origin(Kind::Data) != Origin::Legacy {
        return Err(match load(current.data())? {
            Some(record) => format!(
                "This home already moved from {}.\nDelete the old folder with \
                 `krabb migrate --finish`.",
                record.from.display()
            ),
            None => "This home already uses its own folders, so there is nothing to move.".into(),
        }
        .into());
    }

    let legacy = current.data().to_path_buf();

    let target = Layout::target();

    let record = with_service(&legacy, &target, || {
        let _daemon = stopped(&legacy)?;
        let record = copy(&legacy, &target)?;

        // No update keeps a way back to the old folder here, so it forwards for good.
        krabb_file::save(legacy.join(krabb_file::SETTLED), b"{}")?;
        repair(target.data());

        Ok(record)
    })?;

    let message = format!(
        "Moved the Krabb home from {} to:\n{}\nThe old folder stays until you delete it with \
         `krabb migrate --finish`.",
        legacy.display(),
        crate::home::folder_lines(&crate::home::folders(target.data())).join("\n"),
    );

    let value = serde_json::json!({
        "status": "moved",
        "from": record.from,
        "folders": crate::home::folders(target.data()),
    });

    Ok((message, value))
}

fn finish(current: &Layout, yes: bool, json: bool) -> Result<(String, Value), PluginError> {
    let record = load(current.data())?.ok_or("No move is waiting to be finished.")?;

    // The record decides what gets deleted, so it may name only the old home and its entries.
    let read =
        |name: &str| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);
    let plain = |name: &String| {
        let mut parts = Path::new(name).components();

        matches!((parts.next(), parts.next()), (Some(std::path::Component::Normal(_)), None))
    };

    if record.from != krabb_file::legacy_root(&read) || !record.moved.iter().all(plain) {
        return Err("The record of the home move does not match the old home, so nothing was \
                    deleted."
            .into());
    }

    // A version restored from a point taken before the move would look for the old folder.
    let stale = crate::upgrade::recovery_created(current.data())?
        .is_some_and(|created| created <= record.created);

    let question = format!(
        "Delete the old Krabb folder at {}, including its workspace and anything changed there \
         since the move{}?",
        record.from.display(),
        if stale { ", and the update rollback from before the move" } else { "" }
    );

    if !confirm_action(yes, json, &question)? {
        return Ok(("Kept the old folder.".into(), serde_json::json!({"status": "cancelled"})));
    }

    relocate_sessions(current.data())?;

    if stale {
        crate::upgrade::forget_recovery(current.data())?;
    }

    remove_old(&record, current.config())?;
    std::fs::remove_file(current.data().join(RECORD))?;

    let message = format!("Deleted the old Krabb folder at {}.", record.from.display());
    let value = serde_json::json!({"status": "finished", "removed": record.from});

    Ok((message, value))
}

/// Moves the home back before `krabb update --rollback` restores a version from before it.
///
/// It asks first, since the rollback then needs no question of its own, and runs before the
/// update locks inside data are taken. Returns the old folder, whose recovery point the
/// rollback then uses, or `None` when the home stays.
pub(crate) fn before_rollback(
    root: &Path,
    point: u64,
    yes: bool,
    json: bool,
) -> Result<Option<PathBuf>, PluginError> {
    let Some(record) = load(root)? else {
        return Ok(None);
    };

    if point > record.created {
        return Ok(None);
    }

    let question = format!(
        "That version uses only the old folder, so the rollback moves the home back to {}. \
         Roll back?",
        record.from.display()
    );

    if !confirm_action(yes, json, &question)? {
        return Err("Rollback cancelled; the home stays where it is.".into());
    }

    // The rollback puts back the service definition saved before the update and starts it, so
    // here the service only stops; reinstalling would need the daemon beside this binary.
    let service = service_path();

    if service.is_file()
        && serves(&service, root)
        && service_manager_state()? == ServiceState::Active
    {
        service_action(&service, ServiceAction::Stop)?;
    }

    back_stopped(root, &record)?;
    repair(&record.from);

    Ok(Some(record.from))
}

/// Saves each session with its paths in the moved home before the record of the move goes.
///
/// A daemon that started since the move already did this when it loaded the sessions.
fn relocate_sessions(data: &Path) -> Result<(), PluginError> {
    let _daemon = match owner_lock(data) {
        Ok(lock) => lock,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => return Ok(()),
        Err(error) => return Err(error.into()),
    };

    crate::state::Store::load(data.join("data/sessions/index.json"))?;

    Ok(())
}

/// Sets DATA aside once no daemon owns it.
///
/// The lock is released before the rename, since Windows cannot rename a folder with a file
/// open inside it.
fn back_stopped(data: &Path, record: &Record) -> Result<PathBuf, PluginError> {
    drop(stopped(data)?);

    back(data, record)
}

/// Where paths saved inside a home that moved from somewhere else now live.
pub(crate) struct Moved {
    from: PathBuf,
    layout: Layout,
}

impl Moved {
    /// STORED in its new place, when it was inside the old home.
    ///
    /// Worktree paths are saved canonical, so a home reached through a link matches by its
    /// real path too.
    pub(crate) fn locate(&self, stored: &Path) -> Option<PathBuf> {
        if !stored.is_absolute() {
            return None;
        }

        let real = std::fs::canonicalize(&self.from).ok();

        let inner = stored
            .strip_prefix(&self.from)
            .ok()
            .or_else(|| real.as_deref().and_then(|real| stored.strip_prefix(real).ok()))?;

        Some(if inner.as_os_str().is_empty() {
            self.layout.data().to_path_buf()
        } else {
            self.layout.locate(inner)
        })
    }
}

/// How DATA's paths moved, while its move is not finished.
pub(crate) fn relocation(data: &Path) -> std::io::Result<Option<Moved>> {
    let record = load(data).map_err(|error| std::io::Error::other(error.to_string()))?;

    Ok(record.map(|record| Moved { from: record.from, layout: Layout::of(data) }))
}

/// Moves a home from before 0.1.0-rc.7 before a command opens it, as when Krabb was installed
/// over it without `krabb update`, which moves it itself.
///
/// The move is required, so a failure stops the command; nothing has changed then, and the
/// next command tries again.
pub(crate) fn automatic(json: bool) -> Result<(), PluginError> {
    let current = Layout::current();

    if current.origin(Kind::Data) != Origin::Legacy {
        return Ok(());
    }

    // Standard error only, so a command's JSON output stays one document.
    eprintln!("Moving the Krabb home into the folders your OS expects...");

    let (message, _) = migrate(&current).map_err(|error| -> PluginError {
        format!(
            "Could not move the Krabb home, which this version needs: {}\nNothing was changed; \
             fix the cause and run the command again.",
            sentence(error.to_string())
        )
        .into()
    })?;

    if !json {
        eprintln!("{message}");
    }

    Ok(())
}

/// Moves ROOT during an update to this release, when it is a home from before 0.1.0-rc.7, and
/// returns its new data folder.
///
/// The update runs it while the daemon is stopped, before the service starts again, so a
/// failure fails the update, which then puts the previous release and its home back. The
/// update that called it keeps naming the old folder afterwards, which the marker forwards.
pub(crate) fn during_update(root: &Path) -> Result<Option<Update>, PluginError> {
    let read = |name: &str| {
        let value = std::env::var_os(name).filter(|value| !value.is_empty())?;

        (name != "KRABB_HOME").then(|| PathBuf::from(value))
    };

    let target = Layout::target();
    let legacy = krabb_file::legacy_root(&read);

    // A Krabb from before the move rolled back to the old folder and left the copy behind;
    // the old folder is the home again, so the copy is set aside and the move starts over.
    if root == legacy && root.join(krabb_file::MOVED).exists() && !forwarded(root) {
        let stale = aside(target.data(), STALE)?;

        std::fs::rename(target.data(), &stale)?;
        let _ = std::fs::remove_file(root.join(krabb_file::MOVED));
    }

    if !older(root, &legacy, &target) {
        return Ok(None);
    }

    let record = copy(root, &target)?;
    let data = target.data().to_path_buf();

    let switched = (|| -> Result<(), PluginError> {
        let service = service_path();

        if service.is_file() && serves(&service, root) {
            move_service(&service, root, &target)?;
        }

        Ok(())
    })();

    let moved = Update { data: data.clone(), record };

    if let Err(error) = switched {
        moved.revert()?;

        return Err(error);
    }

    let Update { data, record } = moved;

    repair(&data);

    Ok(Some(Update { data, record }))
}

/// A home an update moved, which goes back if the update fails after the move.
pub(crate) struct Update {
    data: PathBuf,
    record: Record,
}

impl Update {
    pub(crate) fn data(&self) -> &Path {
        &self.data
    }

    /// Deletes the moved copy and its marker, so the old folder, untouched since, is the home
    /// again; a copy that cannot go is an error, since it would hide the old folder.
    pub(crate) fn revert(self) -> Result<(), PluginError> {
        let _ = std::fs::remove_file(self.record.from.join(krabb_file::MOVED));

        // A daemon that started on the copy may still be stopping and holding files there.
        let mut daemon = owner_lock(&self.data);

        for _ in 0..50 {
            if daemon.is_ok() {
                break;
            }

            std::thread::sleep(std::time::Duration::from_millis(100));
            daemon = owner_lock(&self.data);
        }

        drop(daemon);

        krabb_migrations::recovery::remove(&self.data).map_err(|error| -> PluginError {
            format!(
                "Could not delete the moved copy at {}: {}\nDelete it before updating again.",
                self.data.display(),
                sentence(error.to_string())
            )
            .into()
        })?;

        repair(&self.record.from);

        Ok(())
    }
}

/// Whether ROOT is a home from before 0.1.0-rc.7 at LEGACY that has not moved to TARGET yet.
fn older(root: &Path, legacy: &Path, target: &Layout) -> bool {
    root == legacy
        && root.join("config.toml").is_file()
        && root.join("data").is_dir()
        && std::fs::symlink_metadata(target.data()).is_err()
}

pub(crate) fn load(data: &Path) -> Result<Option<Record>, PluginError> {
    let Some(bytes) = krabb_file::load(data.join(RECORD), RECORD_LIMIT)? else {
        return Ok(None);
    };

    Ok(Some(serde_json::from_slice(&bytes).map_err(|_| "The record of the home move is invalid.")?))
}

/// Copies LEGACY into TARGET's folders, verifies the copy, and switches with one rename.
pub(crate) fn copy(legacy: &Path, target: &Layout) -> Result<Record, PluginError> {
    let data = target.data();

    if std::fs::symlink_metadata(data).is_ok() {
        return Err(
            format!("{} already exists, so the home cannot move there.", data.display()).into()
        );
    }

    let staging = sibling(data, "partial")?;

    // An earlier move stopped before its rename, so its copy is incomplete; start again.
    if std::fs::symlink_metadata(&staging).is_ok() {
        krabb_migrations::recovery::remove(&staging)?;
    }

    crate::home::ensure_real_directory(&staging)?;
    crate::home::private(&staging)?;

    // A folder inside data is copied into the staging folder, so the rename moves it too.
    let place = |path: &Path| match path.strip_prefix(data) {
        Ok(inner) => staging.join(inner),
        Err(_) => path.to_path_buf(),
    };

    let mut moved = Vec::new();

    for name in names(legacy)? {
        if REBUILT.contains(&name.as_str()) {
            continue;
        }

        let destination = if CONFIG.contains(&name.as_str()) {
            if target.config() == legacy {
                continue;
            }

            place(&target.config().join(&name))
        } else if name == "logs" {
            place(&target.state().join("logs"))
        } else {
            staging.join(&name)
        };

        let source = legacy.join(&name);

        set_aside(&source, &destination)?;
        copy_tree(&source, &destination)?;

        // Running clients keep appending to logs, and a log that differs loses nothing.
        if name != "logs" {
            verify(&source, &destination)?;
        }

        moved.push(name);
    }

    let relocation = Moved { from: legacy.to_path_buf(), layout: target.clone() };

    // Releases staged for this update stay with the update that staged them in the old folder.
    if let Ok(entries) = std::fs::read_dir(staging.join("updates")) {
        for entry in entries.flatten() {
            let staged = entry.file_name().to_string_lossy().starts_with('v');

            if staged && entry.path().is_dir() {
                krabb_migrations::recovery::remove(&entry.path())?;
            }
        }
    }

    for relative in REBASED {
        rebase(&staging.join(relative), &relocation)?;
    }

    let record = Record { from: legacy.to_path_buf(), moved, created: unix_seconds() };

    krabb_file::save(staging.join(RECORD), serde_json::to_vec_pretty(&record)?)?;
    std::fs::rename(&staging, data)?;

    let marker = serde_json::to_vec_pretty(&serde_json::json!({"to": data}))?;

    if let Err(error) = krabb_file::save(legacy.join(krabb_file::MOVED), marker) {
        let _ = std::fs::rename(data, &staging);
        let _ = krabb_migrations::recovery::remove(&staging);

        return Err(error.into());
    }

    Ok(record)
}

/// Renames a different file already at DESTINATION, such as a config in `KRABB_CONFIG_DIR`,
/// so the move never overwrites it.
fn set_aside(source: &Path, destination: &Path) -> Result<(), PluginError> {
    if !destination.is_file() || same_bytes(source, destination)? {
        return Ok(());
    }

    std::fs::rename(destination, sibling(destination, "replaced")?)?;

    Ok(())
}

/// Sets DATA aside and returns where, so the old folder in RECORD is the home again.
fn back(data: &Path, record: &Record) -> Result<PathBuf, PluginError> {
    if !record.from.join("config.toml").is_file() {
        return Err(format!(
            "{} no longer has its config.toml, so the home cannot move back.",
            record.from.display()
        )
        .into());
    }

    let kept = aside(data, UNDONE)?;

    std::fs::rename(data, &kept)?;

    // Only this version reads the marker, and the home it pointed to is gone now.
    let _ = std::fs::remove_file(record.from.join(krabb_file::MOVED));
    let _ = std::fs::remove_file(record.from.join(krabb_file::SETTLED));

    Ok(kept)
}

/// Deletes what RECORD copied from the old folder, keeping the config that stays there.
fn remove_old(record: &Record, config: &Path) -> Result<(), PluginError> {
    let keeps_config = record.from == config;

    for name in record.moved.iter().map(String::as_str).chain(REBUILT.iter().copied()) {
        if keeps_config && name == ".metadata.lock" {
            continue;
        }

        let path = record.from.join(name);

        if std::fs::symlink_metadata(&path).is_ok() {
            krabb_migrations::recovery::remove(&path)?;
        }
    }

    // Where config stays in the old folder, so does the marker, for a `KRABB_HOME` naming it;
    // with the old recovery point gone, only the settled mark keeps it forwarding.
    if keeps_config {
        krabb_file::save(record.from.join(krabb_file::SETTLED), b"{}")?;
    } else {
        let _ = std::fs::remove_file(record.from.join(krabb_file::MOVED));
        let _ = std::fs::remove_file(record.from.join(krabb_file::SETTLED));
    }

    // Only an empty folder goes, so files someone added there by hand stay.
    if !keeps_config && names(&record.from)?.is_empty() {
        std::fs::remove_dir(&record.from)?;
    }

    Ok(())
}

/// Stops the service that serves ROOT for WORK, which moves the home to TARGET, then writes its
/// definition for the new folders and starts it as it was.
fn with_service<T>(
    root: &Path,
    target: &Layout,
    work: impl FnOnce() -> Result<T, PluginError>,
) -> Result<T, PluginError> {
    let path = service_path();
    let serving = path.is_file() && serves(&path, root);
    let active = serving && service_manager_state()? == ServiceState::Active;

    if active {
        service_action(&path, ServiceAction::Stop)?;
    }

    let result = work();

    let installed = match (&result, serving) {
        (Ok(_), true) => move_service(&path, root, target),
        _ => Ok(()),
    };

    // The service runs again whatever happened, on the new folders or the old ones.
    if active {
        service_action(&path, ServiceAction::Start)?;
    }

    installed?;
    result
}

/// Writes the service definition at PATH again for the home that moved from FROM to TARGET,
/// and makes the service manager read it, or it starts the daemon on the old folder.
///
/// Every variable the definition set stays, such as an Ollama host added by hand; only
/// `KRABB_HOME` and paths inside the old folder, such as `KRABB_CREDENTIALS`, move with the
/// home. A definition Krabb did not write is installed again from this process instead.
fn move_service(path: &Path, from: &Path, target: &Layout) -> Result<(), PluginError> {
    if let Some(environment) = crate::definition::environment(path) {
        let moved = Moved { from: from.to_path_buf(), layout: target.clone() };

        if crate::definition::rewrite(path, &relocated(&environment, &moved, target))? {
            return Ok(());
        }
    }

    install_at(path, true)?;
    crate::definition::reload(path)
}

/// ENVIRONMENT for the home MOVED took to TARGET: the folder variables replace any it had.
fn relocated(
    environment: &[(String, String)],
    moved: &Moved,
    target: &Layout,
) -> Vec<(String, String)> {
    let folders = target.variables();
    let folder = |name: &str| folders.iter().any(|(variable, _)| *variable == name);

    let mut values = environment
        .iter()
        .filter(|(name, _)| !folder(name))
        .map(|(name, value)| {
            let value = if name == "KRABB_HOME" {
                target.data().display().to_string()
            } else {
                moved
                    .locate(Path::new(value))
                    .map_or_else(|| value.clone(), |path| path.display().to_string())
            };

            (name.clone(), value)
        })
        .collect::<Vec<_>>();

    values.extend(
        folders.iter().map(|(name, path)| ((*name).to_owned(), path.display().to_string())),
    );
    values
}

fn stopped(root: &Path) -> Result<DaemonLock, PluginError> {
    owner_lock(root).map_err(|error| -> PluginError {
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            "Stop the Krabb daemon before moving its home.".into()
        } else {
            error.into()
        }
    })
}

/// Points Git at worktrees in their new place; a failure only leaves one to repair by hand.
fn repair(data: &Path) {
    let workspace = data.join("workspace");

    let worktrees = std::fs::read_dir(data.join("worktrees"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect::<Vec<_>>();

    let git = |directory: &Path, extra: &[PathBuf]| {
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(directory)
            .args(["worktree", "repair"])
            .args(extra)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();

        if !status.is_ok_and(|status| status.success()) {
            warn!(path = %directory.display(), "Could not repair a Git worktree after the move.");
        }
    };

    if workspace.join(".git").exists() && !worktrees.is_empty() {
        git(&workspace, &worktrees);
    }

    for worktree in &worktrees {
        if worktree.join(".git").exists() {
            git(worktree, &[]);
        }
    }
}

fn names(folder: &Path) -> std::io::Result<Vec<String>> {
    let mut names = std::fs::read_dir(folder)?
        .map(|entry| entry.map(|entry| entry.file_name().to_string_lossy().into_owned()))
        .collect::<std::io::Result<Vec<_>>>()?;

    names.sort();

    Ok(names)
}

/// Whether the old folder ROOT still sends `KRABB_HOME` on to its moved home.
fn forwarded(root: &Path) -> bool {
    krabb_file::forwards(root, &|path: &Path| path.exists())
}

/// What a rolled-back move calls the copy it sets aside before starting over.
const STALE: &str = "stale";

/// What an undone move calls the moved data it sets aside.
const UNDONE: &str = "undone";

/// The copies of DATA a move set aside beside it, which hold its credentials until removed.
pub(crate) fn asides(data: &Path) -> Vec<PathBuf> {
    let (Some(parent), Some(name)) = (data.parent(), data.file_name()) else {
        return Vec::new();
    };

    let Some(name) = name.to_str() else {
        return Vec::new();
    };

    let prefixes = [STALE, UNDONE].map(|suffix| format!("{name}.{suffix}-"));

    let Ok(entries) = std::fs::read_dir(parent) else {
        return Vec::new();
    };

    entries
        .filter_map(Result::ok)
        .filter(|entry| moved_copy(&entry.path()))
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| prefixes.iter().any(|prefix| name.starts_with(prefix.as_str())))
        })
        .map(|entry| entry.path())
        .collect()
}

/// Whether PATH can be a copy a move made: a folder, or a link to one when the data folder was a
/// link, which the move renamed. Another user's link or file beside a shared data folder, such
/// as one under `/tmp`, could otherwise hide `/` and stop every confined command.
fn moved_copy(path: &Path) -> bool {
    let Ok(metadata) = std::fs::symlink_metadata(path) else {
        return false;
    };

    if metadata.is_dir() {
        return true;
    }

    metadata.is_symlink() && owned(&metadata) && path.is_dir()
}

#[cfg(unix)]
fn owned(metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;

    metadata.uid() == rustix::process::geteuid().as_raw()
}

#[cfg(not(unix))]
fn owned(_: &std::fs::Metadata) -> bool {
    false
}

/// A free name beside PATH for setting it aside, such as `krabb.undone-1795930447`.
fn aside(path: &Path, suffix: &str) -> Result<PathBuf, PluginError> {
    let stamp = unix_seconds();

    for attempt in 0..100 {
        let candidate = sibling(path, &format!("{suffix}-{}", stamp + attempt))?;

        if std::fs::symlink_metadata(&candidate).is_err() {
            return Ok(candidate);
        }
    }

    Err(format!("No free name beside {} to set it aside.", path.display()).into())
}

fn sibling(path: &Path, suffix: &str) -> Result<PathBuf, PluginError> {
    let name = path.file_name().ok_or("The home folder has no name.")?;

    Ok(path.with_file_name(format!("{}.{suffix}", name.to_string_lossy())))
}

fn copy_tree(source: &Path, destination: &Path) -> std::io::Result<()> {
    let metadata = std::fs::symlink_metadata(source)?;

    if metadata.file_type().is_symlink() {
        return link(source, destination);
    }

    if metadata.is_dir() {
        std::fs::create_dir_all(destination)?;

        for entry in std::fs::read_dir(source)? {
            let name = entry?.file_name();

            copy_tree(&source.join(&name), &destination.join(&name))?;
        }

        // Applied last, so a read-only folder still receives its contents.
        return std::fs::set_permissions(destination, metadata.permissions());
    }

    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent)?;
    }

    std::fs::copy(source, destination).map(|_| ())
}

#[cfg(unix)]
fn link(source: &Path, destination: &Path) -> std::io::Result<()> {
    let target = std::fs::read_link(source)?;

    if std::fs::symlink_metadata(destination).is_ok() {
        std::fs::remove_file(destination)?;
    }

    std::os::unix::fs::symlink(target, destination)
}

// Windows needs a privilege to create links, so one stops the move rather than being lost.
#[cfg(not(unix))]
fn link(source: &Path, _: &Path) -> std::io::Result<()> {
    Err(std::io::Error::other(format!(
        "{} is a link, so replace it with what it points to before moving the home.",
        source.display()
    )))
}

/// Checks that DESTINATION holds everything SOURCE does, byte for byte.
fn verify(source: &Path, destination: &Path) -> Result<(), PluginError> {
    let metadata = std::fs::symlink_metadata(source)?;

    let differs = || -> PluginError {
        format!("The copy of {} differs, so nothing moved.", source.display()).into()
    };

    if metadata.file_type().is_symlink() {
        return if cfg!(unix) && std::fs::read_link(source)? != std::fs::read_link(destination)? {
            Err(differs())
        } else {
            Ok(())
        };
    }

    if metadata.is_dir() {
        for entry in std::fs::read_dir(source)? {
            let name = entry?.file_name();

            verify(&source.join(&name), &destination.join(&name))?;
        }

        return Ok(());
    }

    if !same_bytes(source, destination)? {
        return Err(differs());
    }

    Ok(())
}

fn same_bytes(left: &Path, right: &Path) -> std::io::Result<bool> {
    use std::io::Read;

    let (mut left, mut right) = (std::fs::File::open(left)?, std::fs::File::open(right)?);

    if left.metadata()?.len() != right.metadata()?.len() {
        return Ok(false);
    }

    let (mut one, mut two) = (vec![0; CHUNK], vec![0; CHUNK]);

    loop {
        let read = left.read(&mut one)?;

        if read == 0 {
            return Ok(true);
        }

        right.read_exact(&mut two[..read])?;

        if one[..read] != two[..read] {
            return Ok(false);
        }
    }
}

/// Rewrites the paths MOVED relocates in the JSON state at PATH, a file or a folder of them.
fn rebase(path: &Path, moved: &Moved) -> Result<(), PluginError> {
    let Ok(metadata) = std::fs::symlink_metadata(path) else {
        return Ok(());
    };

    if metadata.is_dir() {
        for name in names(path)? {
            if name.ends_with(".json") {
                rebase(&path.join(name), moved)?;
            }
        }

        return Ok(());
    }

    let Some(bytes) = krabb_file::load(path, STATE_LIMIT)? else {
        return Ok(());
    };

    let Ok(mut value) = serde_json::from_slice::<Value>(&bytes) else {
        return Ok(());
    };

    if rebase_value(&mut value, moved) {
        krabb_file::save(path, serde_json::to_vec_pretty(&value)?)?;
    }

    Ok(())
}

/// Whether any path changed; every item is visited, so none is left behind.
fn rebase_value(value: &mut Value, moved: &Moved) -> bool {
    match value {
        Value::String(text) => match moved.locate(Path::new(text.as_str())) {
            Some(path) => {
                *text = path.display().to_string();

                true
            }

            None => false,
        },

        Value::Array(items) => {
            items
                .iter_mut()
                .map(|item| rebase_value(item, moved))
                .filter(|changed| *changed)
                .count()
                > 0
        }

        Value::Object(fields) => {
            fields
                .values_mut()
                .map(|item| rebase_value(item, moved))
                .filter(|changed| *changed)
                .count()
                > 0
        }

        _ => false,
    }
}

#[cfg(test)]
mod tests;
