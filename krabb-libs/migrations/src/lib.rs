//! Ordered, journaled schema migrations for a Krabb home.
//!
//! The home schema is versioned separately from the application and protocol.
//! Step `n` of a [`Registry`] migrates schema `n` to `n + 1`; a home without a
//! marker is schema 0. Before a step runs, every path it declares is copied to
//! a verified recovery point and a journal is committed. An interrupted or
//! failed migration is restored from that recovery point before anything else
//! opens the home.

mod journal;
pub mod recovery;

use std::{
    fmt, fs, io,
    path::{Component, Path},
};

use serde::{Deserialize, Serialize};

pub use journal::JOURNAL;

/// File that records the schema of a Krabb home.
pub const MARKER: &str = "schema.json";
/// Directory that holds the recovery point of a running migration.
pub const BACKUP: &str = ".migration";

const LOCK: &str = ".migration.lock";
const MARKER_LIMIT: u64 = 4096;

/// One ordered transformation, owned by the component whose state it changes.
pub struct Step {
    pub name: &'static str,
    /// Home-relative files and directories the step may change.
    pub paths: &'static [&'static str],
    pub apply: fn(&Path) -> io::Result<()>,
}

/// Ordered steps; the index of each step is the schema it migrates from.
pub struct Registry {
    steps: &'static [Step],
}

impl Registry {
    pub const fn new(steps: &'static [Step]) -> Self {
        Self { steps }
    }

    pub fn latest(&self) -> u32 {
        u32::try_from(self.steps.len()).unwrap_or(u32::MAX)
    }
}

/// Pending work for a home, computed without changing it.
#[derive(Debug, PartialEq, Eq)]
pub struct Plan {
    pub from: u32,
    pub to: u32,
    pub steps: Vec<&'static str>,
    pub interrupted: bool,
}

#[derive(Debug)]
pub enum Error {
    Newer {
        found: u32,
        supported: u32,
    },
    Busy,
    Invalid(String),
    Step {
        name: &'static str,
        source: io::Error,
    },
    /// The migrated home could not be marked with its new schema, so it was rolled back.
    Unmarked(io::Error),
    /// The recovery point could not be saved, so nothing was migrated.
    Unsaved(io::Error),
    /// The home could not be put back from its recovery point, which stays for the next try.
    /// FAILED says what went wrong first, when a step or the marker did.
    Stuck {
        failed: Option<String>,
        source: Box<Error>,
    },
    Io(io::Error),
}

/// The one thing to do after SOURCE, which differs when the disk is full.
fn next_step(source: &io::Error) -> &'static str {
    if source.kind() == io::ErrorKind::StorageFull {
        "Free some disk space, then try again."
    } else {
        "Try again."
    }
}

/// SOURCE without the period its text may end in, so a sentence around it has only one.
fn cause(source: &io::Error) -> String {
    source.to_string().trim_end_matches('.').to_owned()
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Newer { found, supported } => write!(
                formatter,
                "This Krabb home uses schema {found}, but this Krabb supports up to schema \
                 {supported}; install a newer Krabb or restore a compatible backup."
            ),

            Self::Busy => formatter.write_str("Another Krabb process is migrating this home."),
            Self::Invalid(message) => formatter.write_str(message),

            Self::Step { name, source } => {
                let cause = cause(source);

                write!(formatter, "Migration \"{name}\" failed and was rolled back: {cause}")?;

                // Other causes are the step's own, so only a full disk has a known way out.
                if source.kind() == io::ErrorKind::StorageFull {
                    write!(formatter, ". {}", next_step(source))?;
                }

                Ok(())
            }

            Self::Unmarked(source) => write!(
                formatter,
                "The migration could not be finished and was rolled back: {}. {}",
                cause(source),
                next_step(source)
            ),

            Self::Unsaved(source) => write!(
                formatter,
                "The recovery point could not be saved, so nothing was migrated: {}. {}",
                cause(source),
                next_step(source)
            ),

            Self::Stuck { failed, source } => {
                if let Some(failed) = failed {
                    write!(formatter, "{failed} ")?;
                }

                let detail = source.to_string();
                let detail = detail.trim_end_matches('.');

                // A damaged journal or recovery point already says to restore from a backup.
                let next = match source.as_ref() {
                    Self::Io(error) | Self::Unsaved(error) => next_step(error),
                    _ if detail.contains("from a backup") => "",
                    _ => "Try again.",
                };

                write!(
                    formatter,
                    "The home could not be put back from its recovery point: {detail}. The \
                     recovery point stays in {BACKUP}, and the daemon does not start until it is \
                     restored.{}{next}",
                    if next.is_empty() { "" } else { " " }
                )
            }

            Self::Io(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Step { source, .. }
            | Self::Unsaved(source)
            | Self::Unmarked(source)
            | Self::Io(source) => Some(source),
            Self::Stuck { source, .. } => Some(source.as_ref()),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<Error> for io::Error {
    fn from(error: Error) -> Self {
        let kind = match &error {
            Error::Newer { .. } | Error::Invalid(_) => io::ErrorKind::InvalidData,
            Error::Busy => io::ErrorKind::WouldBlock,

            Error::Step { source, .. }
            | Error::Unsaved(source)
            | Error::Unmarked(source)
            | Error::Io(source) => source.kind(),

            Error::Stuck { .. } => io::ErrorKind::Other,
        };

        io::Error::new(kind, error.to_string())
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Marker {
    schema: u32,
}

/// Reads the home schema; a home without a marker is schema 0.
pub fn version(root: &Path) -> Result<u32, Error> {
    let Some(bytes) = krabb_file::load(root.join(MARKER), MARKER_LIMIT)? else {
        return Ok(0);
    };

    serde_json::from_slice::<Marker>(&bytes)
        .map(|marker| marker.schema)
        .map_err(|_| Error::Invalid(format!("The home schema marker {MARKER} is not valid.")))
}

/// Describes pending work and rejects unsupported schemas before any change.
pub fn plan(root: &Path, registry: &Registry) -> Result<Plan, Error> {
    let pending = journal::read(root)?;

    let interrupted = pending.is_some();

    let from = match pending {
        Some(pending) => pending.from,
        None => version(root)?,
    };

    let to = registry.latest();

    if from > to {
        return Err(Error::Newer { found: from, supported: to });
    }

    let steps = registry.steps[from as usize..].iter().map(|step| step.name).collect();

    Ok(Plan { from, to, steps, interrupted })
}

/// Restores an interrupted migration, then applies every pending step.
///
/// Callers must hold exclusive ownership of the home's state.
pub fn migrate(root: &Path, registry: &Registry) -> Result<Plan, Error> {
    let _lock = lock(root)?;
    let interrupted = restore_unlocked(root)?;
    let mut plan = plan(root, registry)?;

    plan.interrupted = interrupted;

    if plan.from == plan.to {
        return Ok(plan);
    }

    let steps = &registry.steps[plan.from as usize..];
    let mut paths = vec![MARKER.to_owned()];

    for step in steps {
        for path in step.paths {
            relative(path)?;

            if !paths.iter().any(|known| known == path) {
                paths.push((*path).to_owned());
            }
        }
    }

    // Without a journal, the next run discards a half-saved recovery point and starts over.
    let entries =
        recovery::save(root, &root.join(BACKUP), &paths).map_err(|error| unsaved(root, error))?;

    // A save can fail after the journal is already in place, which must then go first, or the
    // next run would look for the recovery point this removes.
    if let Err(error) =
        journal::write(root, &journal::Journal { from: plan.from, to: plan.to, paths: entries })
    {
        return Err(match journal::remove(root) {
            Ok(()) => unsaved(root, error),
            Err(_) => Error::Stuck { failed: None, source: Box::new(error) },
        });
    }

    for step in steps {
        if let Err(source) = (step.apply)(root) {
            let failed = Error::Step { name: step.name, source };

            return Err(roll_back(root, failed));
        }
    }

    let marker = serde_json::to_vec(&Marker { schema: plan.to }).map_err(io::Error::other)?;

    if let Err(error) = krabb_file::save(root.join(MARKER), marker) {
        return Err(roll_back(root, Error::Unmarked(error)));
    }

    journal::remove(root)?;
    recovery::remove(&root.join(BACKUP))?;

    Ok(plan)
}

/// The recovery point failure SOURCE, as the error that says nothing was migrated. The partial
/// copy goes, since it holds the space a full disk needs back.
fn unsaved(root: &Path, source: Error) -> Error {
    let _ = recovery::remove(&root.join(BACKUP));

    match source {
        Error::Io(error) => Error::Unsaved(error),
        other => other,
    }
}

/// Puts the home back after FAILED, keeping both errors when that fails too.
fn roll_back(root: &Path, failed: Error) -> Error {
    // Only a failed restore leaves the home changed; a cleanup after it repeats on the next run.
    let source = match restore_unlocked(root) {
        Err(Error::Stuck { source, .. }) => source,
        Ok(_) | Err(_) => return failed,
    };

    // A step's own message says it was rolled back, which is what just failed.
    let failed = match failed {
        Error::Step { name, source } => format!("Migration \"{name}\" failed: {}.", cause(&source)),

        Error::Unmarked(source) => {
            format!("The migration could not be finished: {}.", cause(&source))
        }

        other => format!("{other}."),
    };

    Error::Stuck { failed: Some(failed), source }
}

/// Restores the recovery point of an interrupted migration; returns whether one existed.
pub fn restore(root: &Path) -> Result<bool, Error> {
    let _lock = lock(root)?;

    restore_unlocked(root)
}

fn restore_unlocked(root: &Path) -> Result<bool, Error> {
    let backup = root.join(BACKUP);

    // Nothing is restored while the journal cannot be read, so the home stays as it is.
    let stuck = |source| Error::Stuck { failed: None, source: Box::new(source) };

    let Some(journal) = journal::read(root).map_err(stuck)? else {
        recovery::remove(&backup)?;
        return Ok(false);
    };

    recovery::restore(root, &backup, &journal.paths).map_err(stuck)?;

    journal::remove(root)?;

    recovery::remove(&backup)?;

    Ok(true)
}

/// How long the lock is retried before the home counts as busy. A child process that is
/// starting shares this process's open lock file for a moment, so a lock just released can
/// look held.
const GRACE: std::time::Duration = std::time::Duration::from_millis(100);

fn lock(root: &Path) -> Result<fs::File, Error> {
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join(LOCK))?;

    let deadline = std::time::Instant::now() + GRACE;

    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),

            Err(fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }

            Err(fs::TryLockError::WouldBlock) => return Err(Error::Busy),
            Err(fs::TryLockError::Error(error)) => return Err(error.into()),
        }
    }
}

fn relative(path: &str) -> Result<(), Error> {
    let valid = !path.is_empty()
        && Path::new(path).components().all(|component| matches!(component, Component::Normal(_)))
        && ![JOURNAL, BACKUP, LOCK].contains(&path.split(['/', '\\']).next().unwrap_or(path));

    if valid {
        Ok(())
    } else {
        Err(Error::Invalid(format!("Migration path {path} must stay inside the home.")))
    }
}

#[cfg(test)]
mod tests;
