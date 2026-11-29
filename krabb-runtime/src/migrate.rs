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
    ".metadata.lock",
];

const CONFIG: &[&str] = &["config.toml", "plugins.lock"];

/// State files that record absolute paths inside the home, such as a session's worktree.
const REBASED: &[&str] =
    &["sessions.json", "data/sessions/index.json", "data/schedules/schedules.json", "data/tasks"];

#[derive(clap::Args, Debug)]
pub(crate) struct Args {
    /// Delete the old folder once the moved home works.
    #[arg(long, conflicts_with = "undo")]
    finish: bool,
    /// Put the home back in its old folder.
    #[arg(long)]
    undo: bool,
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
    } else if args.undo {
        undo(&Layout::current())?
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
                 `krabb migrate --finish`, or move back with `krabb migrate --undo`.",
                record.from.display()
            ),
            None => "This home already uses its own folders, so there is nothing to move.".into(),
        }
        .into());
    }

    let legacy = current.data().to_path_buf();

    let target = Layout::target();

    let record = with_service(&legacy, || {
        let _daemon = stopped(&legacy)?;
        let record = copy(&legacy, &target)?;

        repair(target.data());

        Ok(record)
    })?;

    let message = format!(
        "Moved the Krabb home from {} to:\n{}\nThe old folder stays until you delete it with \
         `krabb migrate --finish`; `krabb migrate --undo` moves back.",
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

fn undo(current: &Layout) -> Result<(String, Value), PluginError> {
    let data = current.data().to_path_buf();
    let record = load(&data)?.ok_or("No move is waiting to be undone.")?;

    let kept = with_service(&data, || {
        let kept = back_stopped(&data, &record)?;

        repair(&record.from);

        Ok(kept)
    })?;

    let message = format!(
        "Moved the Krabb home back to {}.\nChanges made since the move are kept in {}.",
        record.from.display(),
        kept.display()
    );

    let value = serde_json::json!({"status": "undone", "home": record.from, "kept": kept});

    Ok((message, value))
}

/// Moves the home back before `krabb update --rollback` restores a version from before it.
///
/// It asks first, since the rollback then needs no question of its own, and runs before the
/// update locks inside data are taken. Returns the old folder, whose recovery point the
/// rollback then uses, or `None` when the home stays or the person declined.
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

    with_service(root, || back_stopped(root, &record))?;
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

/// Moves a home from before 0.1.0-rc.7 before a command opens it, so nobody keeps the old
/// layout past this release; the old layout reads only until 0.1.0-rc.8.
///
/// A failure leaves the old home in use and says how to retry, and a home moved back with
/// `--undo` stays where it is until then.
pub(crate) fn automatic(json: bool) {
    let current = Layout::current();

    if current.origin(Kind::Data) != Origin::Legacy {
        return;
    }

    let declined = sibling(Layout::target().data(), "undone").is_ok_and(|kept| kept.exists());

    if declined {
        return;
    }

    // Standard error only, so a command's JSON output stays one document.
    eprintln!("Moving the Krabb home into the folders your OS expects...");

    match migrate(&current) {
        Ok((message, _)) if !json => eprintln!("{message}"),

        Ok(_) => {}

        Err(error) => eprintln!(
            "Could not move the Krabb home: {}\nIt keeps working where it is until 0.1.0-rc.8; \
             retry with `krabb migrate`.",
            sentence(error.to_string())
        ),
    }
}

/// What `krabb doctor` says about the layout of the home whose data is ROOT: an older home
/// still to move, or a `KRABB_HOME` that names the folder a home moved out of.
pub(crate) fn hint(root: &Path) -> Option<String> {
    let current = Layout::of(root);

    if current.origin(Kind::Data) == Origin::Legacy {
        return Some(
            "kept in one folder from before 0.1.0-rc.7; move it with `krabb migrate`, which \
             0.1.0-rc.8 requires"
                .into(),
        );
    }

    let read = |name: &str| {
        let value = std::env::var_os(name).filter(|value| !value.is_empty())?;

        (name != "KRABB_HOME").then(|| PathBuf::from(value))
    };

    let old = krabb_file::legacy_root(&read);
    let named = current.origin(Kind::Data) == Origin::Home && current.data() == old;

    (named && Layout::target().data().is_dir()).then(|| {
        format!("KRABB_HOME names {}, which the home moved out of; unset it", old.display())
    })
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

    for relative in REBASED {
        rebase(&staging.join(relative), &relocation)?;
    }

    let record = Record { from: legacy.to_path_buf(), moved, created: unix_seconds() };

    krabb_file::save(staging.join(RECORD), serde_json::to_vec_pretty(&record)?)?;
    std::fs::rename(&staging, data)?;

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

    let kept = sibling(data, "undone")?;

    if std::fs::symlink_metadata(&kept).is_ok() {
        return Err(format!("Move {} away before undoing the move.", kept.display()).into());
    }

    std::fs::rename(data, &kept)?;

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

    // Only an empty folder goes, so files someone added there by hand stay.
    if !keeps_config && names(&record.from)?.is_empty() {
        std::fs::remove_dir(&record.from)?;
    }

    Ok(())
}

/// Stops the service that serves ROOT for WORK, then reinstalls and starts it as it was.
///
/// The service definition names the home's folders, so it is written again from the layout
/// this process now resolves.
fn with_service<T>(
    root: &Path,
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
        (Ok(_), true) => install_at(&path, true),
        _ => Ok(()),
    };

    // The service runs again whatever happened, on the new folders or the old ones.
    if active {
        service_action(&path, ServiceAction::Start)?;
    }

    installed?;
    result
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
