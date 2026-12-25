//! Backs up a home's configuration and data into a folder that can be verified and restored on
//! another machine.
//!
//! A backup holds `config/` and `data/` as the home keeps them, plus a manifest with every
//! file's size and SHA-256. Installed plugins are recorded and installed again on restore, or
//! copied with `--offline`. Credentials stay out unless `--include-secrets` seals them under a
//! passphrase, since their key lives in this machine's keyring.

pub(crate) mod catalog;
mod seal;
mod tokens;

#[cfg(test)]
mod tests;

use std::{
    collections::BTreeSet,
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use krabb_file::Layout;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{PluginError, state};

type Error = PluginError;

pub(crate) const FORMAT: &str = "krabb.backup.v1";
const MANIFEST: &str = "manifest.json";
const MANIFEST_LIMIT: u64 = 64 * 1024 * 1024;
const SECRETS: &str = "secrets.json";

/// Where backups go by default, inside the data folder, which a backup never copies.
pub(crate) const FOLDER: &str = "backups";

/// Where a system service keeps Codex's sign-in, as readable files that Codex owns. Backups made up
/// to 0.1.4 can hold it.
const CODEX: &str = "codex";

/// Files Krabb keeps in the config folder.
const CONFIG: &[&str] = &["config.toml", "plugins.lock"];

/// Top-level data entries a backup never copies: its own backups, files Krabb recreates, update
/// staging, an interrupted migration, Codex's sign-in, and credentials, which go only sealed into
/// `secrets.json`.
const SKIPPED: &[&str] = &[
    FOLDER,
    CODEX,
    "run",
    "logs",
    "cache",
    "updates",
    ".migration",
    ".migration.json",
    "credentials.json",
    "credentials.key",
    "daemon.lock",
    "ipc.token",
    "ipc.port",
];

/// What an unfinished migration leaves in the data folder. The recovery point moves before
/// the journal, since a journal without its recovery point stops migrations instead of
/// discarding anything.
const MIGRATION: &[&str] = &[".migration", ".migration.json"];

/// What a person can leave out because it is large and theirs to keep elsewhere.
const OPTIONAL: &[(&str, &str)] = &[("workspace", "workspace"), ("media", "data/media")];

/// The session store's own files, copied while the daemon holds the store still.
const STORE: &[&str] = &["data/sessions", "state"];

/// The shortest passphrase a new backup accepts.
const PASSPHRASE: usize = 8;

#[derive(clap::Subcommand, Debug)]
pub(crate) enum Command {
    #[command(about = "Back up the configuration and data into a folder.")]
    Create(CreateArgs),
    #[command(about = "Check that a backup is complete and unchanged.")]
    Verify(PathArgs),
    #[command(about = "Replace this home with a backup.")]
    Restore(RestoreArgs),
    #[command(about = "List the backups in the backups folder, newest first.")]
    List(catalog::ListArgs),
    #[command(about = "Show what a backup holds, without restoring it.")]
    Show(PathArgs),
    #[command(about = "Delete one backup from the backups folder.")]
    Remove(catalog::RemoveArgs),
    #[command(about = "Delete all but the newest backups in the backups folder.")]
    Prune(PruneArgs),
}

#[derive(clap::Args, Debug)]
pub(crate) struct PruneArgs {
    #[arg(long, value_name = "N", help = "How many of the newest backups to keep; 0 keeps all.")]
    pub keep: Option<usize>,
    #[arg(short, long, help = "Delete without asking.")]
    pub yes: bool,
}

/// How many backups Krabb keeps, as `[backups]` in the configuration.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Retention {
    /// The newest backups in the backups folder to keep after each new one; 0 keeps them all.
    pub keep: usize,
}

impl Default for Retention {
    fn default() -> Self {
        Self { keep: 7 }
    }
}

impl Retention {
    /// Whether it is the default, which configuration files leave out, so older releases that
    /// refuse an unknown `[backups]` still read them.
    pub(crate) fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(clap::Args, Debug, Default, Deserialize, Serialize)]
pub(crate) struct CreateArgs {
    #[arg(long, value_name = "FOLDER", help = "Where to write the backup folder.")]
    #[serde(default)]
    pub to: Option<PathBuf>,
    #[arg(long, help = "Copy plugin programs too, so restoring needs no download.")]
    #[serde(default)]
    pub offline: bool,
    #[arg(long, help = "Seal credentials into the backup under a passphrase you type.")]
    #[serde(skip)]
    pub include_secrets: bool,
    #[arg(
        long,
        value_delimiter = ',',
        value_name = "PART",
        help = "Leave out large parts: workspace, media."
    )]
    #[serde(default)]
    pub exclude: Vec<String>,
}

#[derive(clap::Args, Debug)]
pub(crate) struct PathArgs {
    #[arg(value_name = "BACKUP", help = "The backup's name in the backups folder, or its path.")]
    pub path: PathBuf,
}

#[derive(clap::Args, Debug)]
pub(crate) struct RestoreArgs {
    #[arg(value_name = "BACKUP", help = "The backup's name in the backups folder, or its path.")]
    pub path: PathBuf,
    #[arg(short, long, help = "Replace the home without asking.")]
    pub yes: bool,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Manifest {
    pub format: String,
    pub version: String,
    pub created: String,
    pub schema: u32,
    pub offline: bool,
    /// Whether credentials are sealed in `secrets.json`.
    pub sealed: bool,
    #[serde(default)]
    pub excluded: Vec<String>,
    /// Plugins whose state was copied while they ran, since they did not pause for it.
    #[serde(default)]
    pub live: Vec<String>,
    /// Files a backup cannot hold, such as one whose name is not valid Unicode.
    #[serde(default)]
    pub left_out: Vec<String>,
    pub plugins: Vec<Plugin>,
    pub files: Vec<Entry>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Plugin {
    pub id: String,
    pub version: String,
    pub hash: String,
    /// Whether restore can install it again from the official index.
    pub official: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Entry {
    pub path: String,
    pub size: u64,
    pub sha256: String,
    /// Whether it ran as a program, such as a workspace script, so restore keeps that.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub executable: bool,
}

pub(crate) async fn run(command: Command, json: bool) -> Result<(), Error> {
    let layout = Layout::current();

    match command {
        Command::Create(args) => {
            let manifest = create_here(&layout, args, json).await?;

            report(json, &created(&manifest.0, &manifest.1))
        }

        Command::Verify(args) => {
            let path = catalog::find(layout.data(), &args.path)?;
            let progress = crate::terminal::progress("Verifying the backup...", json);
            let manifest = verify(&path)?;

            drop(progress);
            report(json, &verified(&path, &manifest))
        }

        Command::List(args) => {
            let backups = catalog::listed(layout.data())?;

            report(json, &catalog::list(&backups, &args)?)
        }

        Command::Show(args) => {
            report(json, &catalog::show(&catalog::find(layout.data(), &args.path)?)?)
        }

        Command::Remove(args) => catalog::remove(layout.data(), &args, json),

        Command::Restore(args) => {
            let path = catalog::find(layout.data(), &args.path)?;

            restore_here(&layout, &RestoreArgs { path, ..args }, json).await
        }

        Command::Prune(args) => {
            let keep = match args.keep {
                Some(keep) => keep,
                None => crate::load_config_at(layout.data())?.backups.keep,
            };

            let doomed = old(layout.data(), keep)?;

            if doomed.is_empty() {
                return report(json, &pruned(&[], keep));
            }

            let question = match doomed.len() {
                1 => format!("Delete 1 older backup and keep the newest {keep}?"),
                count => format!("Delete {count} older backups and keep the newest {keep}?"),
            };

            if !crate::confirm_action(args.yes, json, &question)? {
                crate::print_cancelled("Prune", json);
                return Ok(());
            }

            report(json, &pruned(&prune(layout.data(), &doomed)?, keep))
        }
    }
}

fn report(json: bool, (text, value): &(String, Value)) -> Result<(), Error> {
    if json {
        println!("{}", serde_json::to_string_pretty(value)?);
    } else {
        println!("{text}");
    }

    Ok(())
}

/// Backs up LAYOUT's home, through the daemon when it runs so its writes wait for the copy.
async fn create_here(
    layout: &Layout,
    args: CreateArgs,
    json: bool,
) -> Result<(PathBuf, Manifest), Error> {
    let passphrase = if args.include_secrets { Some(passphrase(true)?) } else { None };

    // It starts after the passphrase prompt, which it would otherwise draw over.
    let progress = crate::terminal::progress("Backing up Krabb...", json);

    // The daemon runs in its own folder, so a relative path must mean the same place to both.
    let destination = match &args.to {
        Some(path) => std::path::absolute(path)?,
        None => default_destination(layout.data()),
    };

    let request = json!({"to": destination, "offline": args.offline, "exclude": args.exclude});

    let copied = crate::control_at("backup.create", request, layout.data()).await?;

    let mut manifest = match copied {
        Some(value) => serde_json::from_value(value["manifest"].clone())?,

        None => {
            let _lock = crate::offline_lock(layout.data())?;

            create(layout, &destination, &args, None)?
        }
    };

    if let Some(passphrase) = passphrase {
        add_secrets(layout.data(), &destination, &mut manifest, &passphrase)?;
    }

    drop(progress);

    // A failed prune never undoes a good backup, which is kept whatever its name says.
    match crate::load_config_at(layout.data()) {
        Ok(config) => {
            let doomed = old(layout.data(), config.backups.keep)
                .map(|doomed| doomed.into_iter().filter(|path| *path != destination).collect());

            if let Err(error) = doomed.and_then(|doomed: Vec<_>| prune(layout.data(), &doomed)) {
                eprintln!("Older backups were not deleted: {error}");
            }
        }

        Err(error) => eprintln!(
            "Older backups were not deleted, since the configuration could not be read: {error}"
        ),
    }

    Ok((destination, manifest))
}

/// The backups in DATA's backups folder older than the newest KEEP, oldest first. Only folders
/// Krabb named and that hold a manifest count, so nothing else there is ever deleted; KEEP 0
/// keeps them all.
pub(crate) fn old(data: &Path, keep: usize) -> Result<Vec<PathBuf>, Error> {
    if keep == 0 {
        return Ok(Vec::new());
    }

    let folder = data.join(FOLDER);

    let listing = match fs::read_dir(&folder) {
        Ok(listing) => listing,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };

    let mut made = Vec::new();

    for entry in listing {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let directory = entry.file_type()?.is_dir();

        if directory && stamped(&name) && entry.path().join(MANIFEST).is_file() {
            made.push(name);
        }
    }

    // The time in each name sorts them oldest first.
    made.sort();

    let excess = made.len().saturating_sub(keep);

    Ok(made.into_iter().take(excess).map(|name| folder.join(name)).collect())
}

/// Whether NAME is one `default_destination` gives, such as `krabb-20261205T221130Z`.
fn stamped(name: &str) -> bool {
    let Some(stamp) = name.strip_prefix("krabb-") else { return false };

    let bytes = stamp.as_bytes();

    bytes.len() == 16
        && bytes[8] == b'T'
        && bytes[15] == b'Z'
        && bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| matches!(index, 8 | 15) || byte.is_ascii_digit())
}

/// Deletes the backups DOOMED names in DATA's backups folder and returns those deleted; one
/// already gone counts as deleted, and one being written or restored waits for the next prune.
fn prune(data: &Path, doomed: &[PathBuf]) -> Result<Vec<PathBuf>, Error> {
    let mut removed = Vec::new();

    for path in doomed {
        let name = path.file_name().map(|name| name.to_string_lossy().into_owned());
        let Some(name) = name else { continue };

        // One being written or restored waits for the next prune.
        let held = match catalog::take(data, path) {
            Ok(held) => held,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        };

        catalog::delete(data, path, &name)?;
        drop(held);
        removed.push(path.clone());
    }

    Ok(removed)
}

fn pruned(removed: &[PathBuf], keep: usize) -> (String, Value) {
    let text = match removed.len() {
        0 if keep == 0 => "Nothing to delete; Krabb keeps all backups.".to_owned(),
        0 => format!("Nothing to delete; Krabb keeps the newest {keep} backups."),
        1 => format!("Deleted 1 older backup and kept the newest {keep}."),
        count => format!("Deleted {count} older backups and kept the newest {keep}."),
    };

    (text, json!({"deleted": removed, "keep": keep}))
}

fn default_destination(data: &Path) -> PathBuf {
    let stamp = jiff::Timestamp::now().strftime("%Y%m%dT%H%M%SZ").to_string();

    data.join(FOLDER).join(format!("krabb-{stamp}"))
}

/// Copies LAYOUT's home into DESTINATION and writes its manifest. STORE, the daemon's session
/// store, stays locked while its files are copied, so a turn's save waits instead of tearing
/// the copy; LIVE names plugins that kept running during it.
pub(crate) fn create(
    layout: &Layout,
    destination: &Path,
    args: &CreateArgs,
    running: Option<Running<'_>>,
) -> Result<Manifest, Error> {
    let (store, live, mut copied) = match running {
        Some(running) => (Some(running.store), running.live, Some(running.copied)),
        None => (None, Vec::new(), None),
    };

    for part in &args.exclude {
        if !OPTIONAL.iter().any(|(name, _)| name == part) {
            return Err(format!("Krabb can leave out workspace or media, not {part}.").into());
        }
    }

    if destination.try_exists()? && fs::read_dir(destination)?.next().is_some() {
        return Err(format!(
            "{} is not empty, so the backup did not start.",
            destination.display()
        )
        .into());
    }

    if destination.starts_with(layout.data())
        && !destination.starts_with(layout.data().join(FOLDER))
    {
        return Err("A backup inside the data folder must go in its backups folder.".into());
    }

    let _held = catalog::hold(layout.data(), destination)?;

    fs::create_dir_all(destination)?;
    crate::home::private(destination)?;

    let skipped = skipped(args);
    let mut files = Vec::new();

    for name in CONFIG {
        copy_file(&layout.config().join(name), destination, &format!("config/{name}"), &mut files)?;
    }

    let data = layout.data();
    let (held, free): (Vec<_>, Vec<_>) = entries(data)?
        .into_iter()
        .partition(|relative| STORE.iter().any(|store| relative.starts_with(store)));

    let mut left_out = Vec::new();

    // A name restore would refuse is left out and named, so the rest still restores.
    let mut name = |relative: &Path| {
        let name = relative.to_str().map(|_| format!("data/{}", slash(relative)));
        let name = name.filter(|name| !stays(name) && allowed(name, args.offline, &args.exclude));

        if name.is_none() {
            left_out.push(relative.to_string_lossy().into_owned());
        }

        name
    };

    let free = free
        .into_iter()
        .filter(|relative| !skipped.iter().any(|skip| relative.starts_with(skip)))
        .filter_map(|relative| name(&relative).map(|name| (relative, name)))
        .collect::<Vec<_>>();

    // The workspace goes last, after paused plugins resume, since it can take long. Media
    // stays with the state: conversations reference it, and a save after their copy may
    // delete a file they still name.
    let (large, free): (Vec<_>, Vec<_>) =
        free.into_iter().partition(|(relative, _)| relative.starts_with("workspace"));

    let held = held.into_iter().filter_map(|relative| name(&relative).map(|name| (relative, name)));

    let held = held.collect::<Vec<_>>();

    let mut unread = Vec::new();

    for (relative, name) in free {
        let source = data.join(&relative);

        if !tokens::holds(&relative) {
            copy_file(&source, destination, &name, &mut files)?;
        } else if !tokens::copy(&source, destination, &name, &mut files)? {
            unread.push(relative.to_string_lossy().into_owned());
        }
    }

    left_out.extend(unread);

    let held_store = store.map(|store| store.lock()).transpose().map_err(|_| state::POISONED)?;

    for (relative, name) in held {
        copy_file(&data.join(relative), destination, &name, &mut files)?;
    }

    drop(held_store);

    if let Some(copied) = copied.take() {
        copied();
    }

    for (relative, name) in large {
        copy_file(&data.join(relative), destination, &name, &mut files)?;
    }

    let manifest = Manifest {
        format: FORMAT.into(),
        version: crate::VERSION.into(),
        created: jiff::Timestamp::now().to_string(),
        schema: krabb_migrations::version(data).unwrap_or_default(),
        offline: args.offline,
        sealed: false,
        excluded: args.exclude.clone(),
        live,
        left_out,
        plugins: plugins(layout)?,
        files,
    };

    write_manifest(destination, &manifest)?;
    Ok(manifest)
}

/// What a backup made while the daemon runs shares with it.
pub(crate) struct Running<'a> {
    /// The session store, held still while its own files are copied.
    pub store: &'a Arc<Mutex<state::Store>>,
    /// Plugins whose state is copied while they run, since they did not pause.
    pub live: Vec<String>,
    /// Called once the state and media are copied, before the workspace, so paused plugins
    /// resume without waiting for it.
    pub copied: Box<dyn FnOnce() + Send + 'a>,
}

/// Home-relative paths a backup leaves out for ARGS.
fn skipped(args: &CreateArgs) -> Vec<PathBuf> {
    let mut skipped = SKIPPED.iter().map(PathBuf::from).collect::<Vec<_>>();

    if !args.offline {
        skipped.push("plugins".into());
    }

    for part in &args.exclude {
        if let Some((_, path)) = OPTIONAL.iter().find(|(name, _)| name == part) {
            skipped.push(path.into());
        }
    }

    skipped.extend(CONFIG.iter().map(PathBuf::from));
    skipped
}

/// Every regular file below ROOT, relative to it, in a stable order. Links are left out, since
/// restoring one could point outside the home.
fn entries(root: &Path) -> Result<Vec<PathBuf>, Error> {
    walk(root).map(|(files, _)| files)
}

/// Every regular file and every link below ROOT, relative to it, without following links.
fn walk(root: &Path) -> Result<(Vec<PathBuf>, Vec<PathBuf>), Error> {
    let mut found = Vec::new();
    let mut links = Vec::new();
    let mut pending = vec![PathBuf::new()];

    while let Some(relative) = pending.pop() {
        let folder = root.join(&relative);

        let listing = match fs::read_dir(&folder) {
            Ok(listing) => listing,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };

        for entry in listing {
            let entry = entry?;
            let kind = entry.file_type()?;
            let path = relative.join(entry.file_name());

            let name = entry.file_name();
            let name = name.to_string_lossy();

            // Locks belong to a running process and are made again when needed.
            let lock = name.starts_with('.') && name.ends_with(".lock");

            if kind.is_symlink() {
                links.push(path);
            } else if kind.is_dir() {
                pending.push(path);
            } else if kind.is_file() && !lock {
                found.push(path);
            }
        }
    }

    found.sort();
    Ok((found, links))
}

/// Copies SOURCE, when it exists, to RELATIVE inside DESTINATION and records it in FILES.
fn copy_file(
    source: &Path,
    destination: &Path,
    relative: &str,
    files: &mut Vec<Entry>,
) -> Result<(), Error> {
    let target = destination.join(relative);

    let (size, sha256) = match stream(source, &target, None) {
        Ok(copied) => copied,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("Could not copy {}: {error}", source.display()).into()),
    };

    let executable = executable(source);

    files.push(Entry { path: relative.into(), size, sha256, executable });
    Ok(())
}

#[cfg(unix)]
fn executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;

    fs::metadata(path).is_ok_and(|metadata| metadata.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn executable(_: &Path) -> bool {
    false
}

/// Copies SOURCE to a private TARGET through a temporary file, and returns its size and SHA-256,
/// without holding a large workspace or media file in memory. A copy that differs from EXPECTED
/// never replaces TARGET.
fn stream(source: &Path, target: &Path, expected: Option<&Entry>) -> io::Result<(u64, String)> {
    // A link in a backup or a home could make the copy read a file outside it.
    if fs::symlink_metadata(source)?.file_type().is_symlink() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "it is a link"));
    }

    let mut input = fs::File::open(source)?;

    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }

    let name = target.file_name().map_or_else(Default::default, |name| name.to_string_lossy());
    let partial = target.with_file_name(format!(".{name}.partial"));
    let _ = fs::remove_file(&partial);
    let mut output = fs::OpenOptions::new().write(true).create_new(true).open(&partial)?;

    krabb_file::private(&partial)?;

    let copied = pipe(&mut input, Some(&mut output));

    let matches = |(size, sha256): &(u64, String)| {
        expected.is_none_or(|entry| *size == entry.size && *sha256 == entry.sha256)
    };

    match copied.and_then(|copied| output.sync_all().map(|()| copied)) {
        Ok(copied) if matches(&copied) => {
            fs::rename(&partial, target)?;
            Ok(copied)
        }

        Ok(_) => {
            let _ = fs::remove_file(&partial);
            Err(io::Error::new(io::ErrorKind::InvalidData, "changed"))
        }

        Err(error) => {
            let _ = fs::remove_file(&partial);
            Err(error)
        }
    }
}

/// Reads INPUT to its end, writing it to OUTPUT when given, and returns its size and SHA-256.
fn pipe(input: &mut fs::File, mut output: Option<&mut fs::File>) -> io::Result<(u64, String)> {
    let mut hasher = Sha256::new();
    let mut chunk = vec![0; 64 * 1024];
    let mut size = 0_u64;

    loop {
        let read = match input.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };

        hasher.update(&chunk[..read]);

        if let Some(output) = output.as_mut() {
            output.write_all(&chunk[..read])?;
        }

        size += read as u64;
    }

    Ok((size, crate::digest::hex(&hasher.finalize())))
}

fn slash(path: &Path) -> String {
    path.components().map(|part| part.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/")
}

/// The installed plugins, from the lock the backup copies.
fn plugins(layout: &Layout) -> Result<Vec<Plugin>, Error> {
    let lock = crate::load_lock_at(layout.data())?;

    Ok(lock
        .plugins
        .iter()
        .map(|(id, entry)| Plugin {
            id: id.clone(),
            version: entry.version.clone(),
            hash: entry.hash.clone(),
            official: crate::index::official(entry).is_some(),
        })
        .collect())
}

fn write_manifest(destination: &Path, manifest: &Manifest) -> Result<(), Error> {
    let path = destination.join(MANIFEST);

    krabb_file::save(&path, serde_json::to_vec_pretty(manifest)?)?;
    krabb_file::private(&path)?;

    Ok(())
}

/// Seals ROOT's credentials into the backup at DESTINATION under PASSPHRASE.
fn add_secrets(
    root: &Path,
    destination: &Path,
    manifest: &mut Manifest,
    passphrase: &str,
) -> Result<(), Error> {
    let values = crate::credentials::read(
        &crate::credentials::path(root),
        &crate::credentials::key_path(root),
    )?;

    let sealed = serde_json::to_vec_pretty(&seal::seal(&values, passphrase)?)?;
    let path = destination.join(SECRETS);

    krabb_file::save(&path, &sealed)?;
    krabb_file::private(&path)?;

    manifest.sealed = true;
    manifest.files.push(Entry {
        path: SECRETS.into(),
        size: sealed.len() as u64,
        sha256: crate::digest::hex(&Sha256::digest(&sealed)),
        executable: false,
    });

    write_manifest(destination, manifest)
}

/// Asks for the backup passphrase, or reads `KRABB_BACKUP_PASSPHRASE`. A new one is typed twice
/// and must be long enough; an existing one is only asked once.
fn passphrase(new: bool) -> Result<String, Error> {
    let given = std::env::var("KRABB_BACKUP_PASSPHRASE").ok().filter(|value| !value.is_empty());
    let typing = given.is_none();

    let typed = match given {
        Some(value) => value,
        None => crate::setup::secret("Backup passphrase\n")?,
    };

    if new && typed.chars().count() < PASSPHRASE {
        return Err(format!("Use a passphrase of at least {PASSPHRASE} characters.").into());
    }

    if new && typing && crate::setup::secret("Type it again\n")? != typed {
        return Err("The passphrases did not match, so nothing was saved.".into());
    }

    Ok(typed)
}

/// Reads the manifest at PATH and checks every file against it.
pub(crate) fn verify(path: &Path) -> Result<Manifest, Error> {
    let bytes = krabb_file::load(path.join(MANIFEST), MANIFEST_LIMIT)?.ok_or_else(|| {
        format!("{} has no {MANIFEST}, so it is not a Krabb backup.", path.display())
    })?;

    let manifest: Manifest = serde_json::from_slice(&bytes)
        .map_err(|_| format!("The backup's {MANIFEST} is damaged."))?;

    if manifest.format != FORMAT {
        return Err(
            format!("This backup uses {}, which this Krabb cannot read.", manifest.format).into()
        );
    }

    let mut seen = BTreeSet::new();

    for entry in &manifest.files {
        let fit = allowed(&entry.path, manifest.offline, &manifest.excluded);

        if !fit || !seen.insert(&entry.path) {
            return Err(format!("The backup lists {}, which it may not hold.", entry.path).into());
        }

        let source = path.join(&entry.path);
        let link = fs::symlink_metadata(&source).is_ok_and(|meta| meta.file_type().is_symlink());

        if link {
            return Err(
                format!("{} in the backup is a link, which it may not hold.", entry.path).into()
            );
        }

        let (size, sha256) = fs::File::open(&source)
            .and_then(|mut file| pipe(&mut file, None))
            .map_err(|_| format!("The backup is missing {}.", entry.path))?;

        if size != entry.size || sha256 != entry.sha256 {
            return Err(format!("{} changed since the backup was made.", entry.path).into());
        }
    }

    Ok(manifest)
}

/// Whether a backup may list PATH: only what `create` writes, so a crafted backup cannot plant
/// a file outside the home, a credential, a daemon token, update staging, or a part it says it
/// left out. An older backup may list Codex's sign-in, which restore leaves in the backup.
fn allowed(path: &str, offline: bool, excluded: &[String]) -> bool {
    if path == SECRETS {
        return true;
    }

    match path.split_once('/') {
        Some(("config", name)) => CONFIG.contains(&name),

        Some(("data", relative)) if plain(relative) => {
            let args = CreateArgs { offline, exclude: excluded.to_vec(), ..CreateArgs::default() };

            holds_codex(path) || !skipped(&args).iter().any(|skip| under(Path::new(relative), skip))
        }

        _ => false,
    }
}

/// Whether PATH holds a sign-in or tokens that a new backup leaves out. An older backup can list it,
/// and restore leaves it there, so nothing old replaces what this machine uses.
fn stays(path: &str) -> bool {
    holds_codex(path) || path.strip_prefix("data/").map(Path::new).is_some_and(tokens::copies)
}

/// Whether PATH in a backup belongs to Codex's folder.
fn holds_codex(path: &str) -> bool {
    path.strip_prefix("data/").is_some_and(|relative| under(Path::new(relative), Path::new(CODEX)))
}

/// Whether RELATIVE holds only plain names. Windows also reads `\\` and `:` as separators and
/// drives, ignores a trailing dot or space, and answers to a short `~1` name, so there those
/// cannot name a file either.
fn plain(relative: &str) -> bool {
    let normal = Path::new(relative)
        .components()
        .all(|part| matches!(part, std::path::Component::Normal(_)));

    let windows = relative.contains(['\\', ':'])
        || relative.split('/').any(|part| part.ends_with(['.', ' ']) || short(part));

    normal && !(cfg!(windows) && windows)
}

/// Whether NAME has the shape of a Windows 8.3 short name, such as `CREDEN~1.JSO`.
fn short(name: &str) -> bool {
    let (base, extension) = name.rsplit_once('.').unwrap_or((name, ""));

    let Some((stem, number)) = base.rsplit_once('~') else { return false };

    base.len() <= 8
        && extension.len() <= 3
        && !stem.is_empty()
        && !number.is_empty()
        && number.chars().all(|character| character.is_ascii_digit())
}

/// Whether RELATIVE lies under PREFIX, ignoring case, trailing dots, and spaces, since macOS and
/// Windows name one file both ways.
fn under(relative: &Path, prefix: &Path) -> bool {
    let fold = |part: std::path::Component<'_>| {
        part.as_os_str().to_string_lossy().trim_end_matches(['.', ' ']).to_lowercase()
    };

    let mut parts = relative.components().map(fold);

    prefix.components().map(fold).all(|expected| parts.next().as_deref() == Some(&expected))
}

fn created(path: &Path, manifest: &Manifest) -> (String, Value) {
    let size = manifest.files.iter().map(|entry| entry.size).sum::<u64>();
    let mut lines = vec![format!(
        "Backed up {} ({}) to {}.",
        catalog::files(manifest.files.len()),
        bytes(size),
        path.display()
    )];

    if !manifest.sealed {
        lines.push("Credentials are not included; add them with --include-secrets.".into());
    }

    if !manifest.left_out.is_empty() {
        lines.push(format!(
            "Left out, since a backup cannot hold them: {}.",
            manifest.left_out.join(", ")
        ));
    }

    if !manifest.live.is_empty() {
        lines.push(format!("Copied while running: {}.", manifest.live.join(", ")));
    }

    let value = json!({"path": path, "files": manifest.files.len(), "bytes": size,
        "sealed": manifest.sealed, "offline": manifest.offline, "live": manifest.live});

    (lines.join("\n"), value)
}

fn verified(path: &Path, manifest: &Manifest) -> (String, Value) {
    let text = format!(
        "The backup at {} is complete: {} from Krabb {}, made {}.",
        path.display(),
        catalog::files(manifest.files.len()),
        manifest.version,
        catalog::moment(&manifest.created)
    );

    (
        text,
        json!({"path": path, "valid": true, "files": manifest.files.len(),
        "version": manifest.version, "created": manifest.created, "sealed": manifest.sealed}),
    )
}

fn bytes(size: u64) -> String {
    match size {
        size if size >= 1 << 30 => format!("{:.1} GB", size as f64 / f64::from(1 << 30)),
        size if size >= 1 << 20 => format!("{:.1} MB", size as f64 / f64::from(1 << 20)),
        size if size >= 1 << 10 => format!("{:.1} KB", size as f64 / f64::from(1 << 10)),
        size => format!("{size} bytes"),
    }
}

/// Refuses a backup of a newer home: restored, it would leave a home this Krabb refuses to
/// open, the safety backup included.
fn readable(manifest: &Manifest) -> Result<(), Error> {
    if manifest.schema > crate::schema::latest() {
        return Err(format!(
            "This backup was made by a newer Krabb ({}). Update Krabb, then restore it.",
            manifest.version
        )
        .into());
    }

    Ok(())
}

/// Restores the backup ARGS name into LAYOUT's home after a preview, keeping a safety backup of
/// a home already in use.
async fn restore_here(layout: &Layout, args: &RestoreArgs, json: bool) -> Result<(), Error> {
    let manifest = verify(&args.path)?;

    readable(&manifest)?;

    // Ownership without the home's migrations, which may be what keeps the home from opening.
    let _lock = crate::owner_lock(layout.data()).map_err(|error| -> Error {
        if error.kind() == io::ErrorKind::AlreadyExists {
            "Stop the daemon with `krabb service stop` before restoring a backup.".into()
        } else {
            format!("The home could not be locked for the restore: {error}").into()
        }
    })?;

    let _held = catalog::hold(layout.data(), &args.path)?;

    let source = fs::canonicalize(&args.path)?;
    let inside =
        |folder: &Path| fs::canonicalize(folder).is_ok_and(|folder| source.starts_with(folder));

    // The wipe would delete a backup kept elsewhere in the home before it is copied back.
    if (inside(layout.config()) || inside(layout.data())) && !inside(&layout.data().join(FOLDER)) {
        return Err("Move the backup out of the home, or into its backups folder, first.".into());
    }

    let leftovers = MIGRATION
        .iter()
        .filter(|name| fs::symlink_metadata(layout.data().join(name)).is_ok())
        .collect::<Vec<_>>();

    let used = layout.config().join("config.toml").exists()
        || holds_data(layout.data())?
        || !leftovers.is_empty();

    let reinstall =
        manifest.plugins.iter().filter(|plugin| !manifest.offline && plugin.official).count();

    let question = format!(
        "Replace this home with the backup from {} ({}{}{})?{}",
        catalog::moment(&manifest.created),
        catalog::files(manifest.files.len()),
        if manifest.sealed { ", credentials" } else { "" },
        match reinstall {
            0 => String::new(),
            1 => ", 1 plugin to download".into(),
            _ => format!(", {reinstall} plugins to download"),
        },
        if used { " A safety backup of the current home is made first." } else { "" },
    );

    if !crate::confirm_action(args.yes, json, &question)? {
        crate::print_cancelled("Restore", json);
        return Ok(());
    }

    let secrets = if manifest.sealed {
        let bytes = krabb_file::load(args.path.join(SECRETS), 1024 * 1024)?
            .ok_or("The backup is missing secrets.json.")?;

        Some(seal::open(&serde_json::from_slice(&bytes)?, &passphrase(false)?)?)
    } else {
        None
    };

    // It starts after the confirmation and passphrase prompts, which it would draw over.
    let progress = crate::terminal::progress("Restoring the backup...", json);

    let safety = if used {
        let destination = default_destination(layout.data());
        let args = CreateArgs { offline: true, ..CreateArgs::default() };

        create(layout, &destination, &args, None).map_err(|error| {
            format!("The home could not be backed up first, so nothing was restored: {error}")
        })?;

        // The restored home must open, yet an unfinished migration may hold the only copy of
        // what it changed, so it moves beside the safety backup instead of being deleted.
        for name in &leftovers {
            let kept = destination.join("migration").join(name);

            fs::create_dir_all(destination.join("migration"))?;
            fs::rename(layout.data().join(name), kept)?;
        }

        Some(destination)
    } else {
        None
    };

    let aside = restore(layout, &args.path, &manifest, secrets).map_err(|error| -> Error {
        match &safety {
            Some(safety) => format!(
                "{error}\nThe home as it was is kept in {}; restore it with \
                 `krabb backup restore {}`.",
                safety.display(),
                safety.display()
            )
            .into(),

            None => error,
        }
    })?;

    // A backup from an older Krabb opens once its home is brought up to this schema.
    crate::schema::migrate(layout.data()).map_err(|error| {
        let kept = aside.as_deref().map(|aside| format!("\n{}", set_aside(aside)));

        format!(
            "The backup was restored, but its home could not be updated: {error}{}",
            kept.unwrap_or_default()
        )
    })?;

    // Each reinstalled plugin draws its own progress line, which this one would garble.
    drop(progress);

    let missing = reinstall_plugins(layout, &manifest).await;

    let tokens = tokens::missing(layout.data());

    report(json, &restored(&manifest, safety.as_deref(), &missing, (&tokens, aside.as_deref())))
}

/// Whether DATA holds anything a backup would copy, which makes it a home in use.
fn holds_data(data: &Path) -> Result<bool, Error> {
    // Plugin programs count, since an offline restore replaces them.
    let skipped = skipped(&CreateArgs { offline: true, ..CreateArgs::default() });

    let listing = match fs::read_dir(data) {
        Ok(listing) => listing,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };

    for entry in listing {
        let name = PathBuf::from(entry?.file_name());

        if !skipped.iter().any(|skip| under(&name, skip)) {
            return Ok(true);
        }
    }

    Ok(false)
}

/// Replaces LAYOUT's config and data with the verified backup at SOURCE, then adds SECRETS to
/// this machine's credentials, keeping any others it already has. Returns where MCP servers were set
/// aside, when the backup could not bring all of what they hold.
pub(crate) fn restore(
    layout: &Layout,
    source: &Path,
    manifest: &Manifest,
    secrets: Option<crate::credentials::Secrets>,
) -> Result<Option<PathBuf>, Error> {
    let skipped = skipped(&CreateArgs { offline: manifest.offline, ..CreateArgs::default() });
    let data = layout.data();
    let (files, links) = walk(data)?;

    // A link left in place could carry a restored file outside the home.
    for relative in links.iter().chain(&files) {
        // What a backup could not hold stays, since no backup has a copy of it.
        let unheld = relative
            .to_str()
            .is_none_or(|_| !allowed(&format!("data/{}", slash(relative)), true, &[]));

        let kept = unheld
            || tokens::holds(relative)
            || tokens::copies(relative)
            || skipped.iter().any(|skip| under(relative, skip))
            || manifest.excluded.iter().any(|part| {
                OPTIONAL.iter().any(|(name, path)| name == part && under(relative, Path::new(path)))
            });

        if !kept {
            remove(&data.join(relative))?;
        }
    }

    // A config file the backup does not hold would otherwise outlive the home it belonged to.
    for name in CONFIG {
        if !manifest.files.iter().any(|entry| entry.path == format!("config/{name}")) {
            match fs::remove_file(layout.config().join(name)) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),

                _ => {}
            }
        }
    }

    let restored = manifest.files.iter().filter(|entry| {
        let servers = entry.path.strip_prefix("data/").map(Path::new).is_some_and(tokens::holds);

        entry.path != SECRETS && !stays(&entry.path) && !servers
    });

    for entry in restored {
        let (root, relative) = match entry.path.split_once('/') {
            Some(("config", relative)) => (layout.config(), relative),
            Some(("data", relative)) => (data, relative),
            _ => continue,
        };

        let target = unlinked(root, relative)?;

        // The backup could change while restore waited for its confirmation.
        match stream(&source.join(&entry.path), &target, Some(entry)) {
            Ok(_) => {}

            Err(error) if error.kind() == io::ErrorKind::InvalidData => {
                return Err(format!("{} changed since the backup was verified.", entry.path).into());
            }

            Err(error) => return Err(error.into()),
        }

        if entry.executable {
            mark_executable(&target)?;
        }
    }

    // The key goes where this machine keeps it, as setup does, so `KRABB_KEYRING=0` keeps it
    // in a file even where a keyring exists but is locked.
    if let Some(values) = secrets {
        crate::credentials::update(
            &crate::credentials::path(data),
            &crate::credentials::key_path(data),
            values,
            &[],
            crate::credentials::preference()?,
        )?;
    }

    // A backup holds files, not folders, so these come back empty only from here, and doctor
    // counts a home without them as broken.
    for folder in ["workspace", "plugins"].map(|name| data.join(name)) {
        // A link stays as it is, also one that leads nowhere right now.
        if folder.symlink_metadata().is_err() {
            fs::create_dir_all(&folder)?;
            krabb_file::private_folder(&folder)?;
        }
    }

    // Last, so no later failure hides where servers were set aside.
    tokens::restore(data, source, manifest)
}

/// Removes the file or link at PATH; Windows removes a link to a folder as a folder.
fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(_) if cfg!(windows) => fs::remove_dir(path),
        removed => removed,
    }
}

/// RELATIVE below ROOT, refused when a folder on the way is a link that could lead elsewhere.
fn unlinked(root: &Path, relative: &str) -> Result<PathBuf, Error> {
    let mut current = root.to_path_buf();
    let target = root.join(relative);

    for part in Path::new(relative).parent().into_iter().flat_map(Path::components) {
        current.push(part);

        let link = fs::symlink_metadata(&current).is_ok_and(|meta| meta.file_type().is_symlink());

        if link {
            return Err(format!(
                "{} is a link, so restore does not write through it.",
                current.display()
            )
            .into());
        }
    }

    Ok(target)
}

#[cfg(unix)]
fn mark_executable(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
fn mark_executable(_: &Path) -> io::Result<()> {
    Ok(())
}

/// Installs again the official plugins a backup without their programs recorded, checks each
/// against the version backed up, then puts the backed-up lock back, which keeps their settings
/// and grants, and removes plugin folders the lock no longer lists. Returns the plugins that
/// could not be installed as they were.
async fn reinstall_plugins(layout: &Layout, manifest: &Manifest) -> Vec<String> {
    let lock = fs::read(layout.config().join("plugins.lock"));
    let mut missing = Vec::new();

    let reinstalled = manifest.plugins.iter().filter(|_| !manifest.offline);

    for plugin in reinstalled {
        if !plugin.official {
            missing.push(plugin.id.clone());
            continue;
        }

        let install = crate::cli::PluginInstall {
            ids: vec![format!("{}@{}", plugin.id, plugin.version)],
            source: None,
            revision: None,
            link: false,
            unstable: false,
            yes: true,
            quiet: true,
        };

        let installed =
            crate::plugins::plugin(crate::cli::PluginCommand::Install(install), false).await;

        let same = installed.is_ok()
            && crate::load_lock_at(layout.data()).is_ok_and(|lock| {
                lock.plugins.get(&plugin.id).is_some_and(|entry| entry.hash == plugin.hash)
            });

        if !same {
            missing.push(plugin.id.clone());
        }
    }

    if let Ok(lock) = lock
        && !manifest.offline
    {
        let _ = krabb_file::save(layout.config().join("plugins.lock"), lock);
    }

    let listed = manifest.plugins.iter().map(|plugin| plugin.id.as_str()).collect::<BTreeSet<_>>();
    let folders = fs::read_dir(layout.data().join("plugins")).into_iter().flatten().flatten();

    for folder in folders {
        let name = folder.file_name();
        let id = name.to_string_lossy();
        let directory = folder.file_type().is_ok_and(|kind| kind.is_dir());

        if directory && !listed.contains(id.as_ref()) {
            let _ = fs::remove_dir_all(folder.path());
        }
    }

    missing
}

fn set_aside(servers: &Path) -> String {
    format!(
        "The backup lacks something of this home's MCP servers, so they are kept in {}.",
        servers.display()
    )
}

fn restored(
    manifest: &Manifest,
    safety: Option<&Path>,
    missing: &[String],
    (tokens, aside): (&[String], Option<&Path>),
) -> (String, Value) {
    let count = manifest.files.iter().filter(|entry| !stays(&entry.path)).count();
    let mut lines = vec![format!(
        "Restored {} from {}.",
        catalog::files(count),
        catalog::moment(&manifest.created)
    )];

    if let Some(safety) = safety {
        lines.push(format!("The home as it was is kept in {}.", safety.display()));
    }

    if !manifest.sealed {
        lines.push("The backup held no credentials, so the ones here stay.".into());
    }

    if !tokens.is_empty() {
        lines.push(format!(
            "A backup never holds the tokens of MCP servers, so these need theirs again: {}.\n\
             Remove each with `krabb mcp remove`, then add it with `krabb mcp add`.",
            tokens.join(", ")
        ));
    }

    if let Some(aside) = aside {
        lines.push(set_aside(aside));
    }

    // One next step: what still keeps the restored home from running, else starting it.
    lines.push(if missing.is_empty() {
        "Start Krabb with `krabb service start`.".into()
    } else {
        format!("Install {} again with `krabb plugin install`.", missing.join(", "))
    });

    let value = json!({"restored": count, "safety": safety,
        "sealed": manifest.sealed, "missing": missing, "tokens": tokens, "servers": aside});

    (lines.join("\n"), value)
}
