//! Backs up a home's configuration and data into a folder that can be verified and restored on
//! another machine.
//!
//! A backup holds `config/` and `data/` as the home keeps them, plus a manifest with every
//! file's size and SHA-256. Installed plugins are recorded and installed again on restore, or
//! copied with `--offline`. Credentials stay out unless `--include-secrets` seals them under a
//! passphrase, since their key lives in this machine's keyring.

mod seal;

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
const SECRETS: &str = "secrets.json";

/// Where backups go by default, inside the data folder, which a backup never copies.
pub(crate) const FOLDER: &str = "backups";

/// Files Krabb keeps in the config folder.
const CONFIG: &[&str] = &["config.toml", "plugins.lock"];

/// Top-level data entries a backup never copies: its own backups, files Krabb recreates, update
/// staging, an interrupted migration, and credentials, which go only sealed into `secrets.json`.
const SKIPPED: &[&str] = &[
    FOLDER,
    "run",
    "logs",
    "cache",
    "updates",
    ".migration",
    ".migration.json",
    "credentials.json",
    "credentials.key",
];

/// What a person can leave out because it is large and theirs to keep elsewhere.
const OPTIONAL: &[(&str, &str)] = &[("workspace", "workspace"), ("media", "data/media")];

/// The session store's own files, copied while the daemon holds the store still.
const STORE: &str = "data/sessions";

#[derive(clap::Subcommand, Debug)]
pub(crate) enum Command {
    #[command(about = "Back up the configuration and data into a folder.")]
    Create(CreateArgs),
    #[command(about = "Check that a backup is complete and unchanged.")]
    Verify(PathArgs),
    #[command(about = "Replace this home with a backup.")]
    Restore(RestoreArgs),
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
    #[arg(value_name = "FOLDER", help = "The backup folder.")]
    pub path: PathBuf,
}

#[derive(clap::Args, Debug)]
pub(crate) struct RestoreArgs {
    #[arg(value_name = "FOLDER", help = "The backup folder.")]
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
    pub secrets: bool,
    #[serde(default)]
    pub excluded: Vec<String>,
    /// Plugins whose state was copied while they ran, since they did not pause for it.
    #[serde(default)]
    pub live: Vec<String>,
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
}

pub(crate) async fn run(command: Command, json: bool) -> Result<(), Error> {
    let layout = Layout::current();

    match command {
        Command::Create(args) => {
            let manifest = create_here(&layout, args).await?;

            report(json, &created(&manifest.0, &manifest.1))
        }

        Command::Verify(args) => {
            let manifest = verify(&args.path)?;

            report(json, &verified(&args.path, &manifest))
        }

        Command::Restore(args) => restore_here(&layout, &args, json).await,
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
async fn create_here(layout: &Layout, args: CreateArgs) -> Result<(PathBuf, Manifest), Error> {
    let passphrase = if args.include_secrets { Some(passphrase(true)?) } else { None };

    let destination = args.to.clone().unwrap_or_else(|| default_destination(layout.data()));
    let request = json!({"to": destination, "offline": args.offline, "exclude": args.exclude});

    let copied = crate::control_at("backup.create", request, layout.data()).await?;

    let mut manifest = match copied {
        Some(value) => serde_json::from_value(value["manifest"].clone())?,

        None => {
            let _lock = crate::offline_lock(layout.data())?;

            create(layout, &destination, &args, None, Vec::new())?
        }
    };

    if let Some(passphrase) = passphrase {
        add_secrets(layout.data(), &destination, &mut manifest, &passphrase)?;
    }

    Ok((destination, manifest))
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
    store: Option<&Arc<Mutex<state::Store>>>,
    live: Vec<String>,
) -> Result<Manifest, Error> {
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

    fs::create_dir_all(destination)?;
    crate::home::private(destination)?;

    let skipped = skipped(args);
    let mut files = Vec::new();

    for name in CONFIG {
        copy_file(&layout.config().join(name), destination, &format!("config/{name}"), &mut files)?;
    }

    let data = layout.data();
    let (held, free): (Vec<_>, Vec<_>) =
        entries(data)?.into_iter().partition(|relative| relative.starts_with(STORE));

    for relative in
        free.iter().filter(|relative| !skipped.iter().any(|skip| relative.starts_with(skip)))
    {
        copy_file(
            &data.join(relative),
            destination,
            &format!("data/{}", slash(relative)),
            &mut files,
        )?;
    }

    let held_store = store.map(|store| store.lock()).transpose().map_err(|_| state::POISONED)?;

    for relative in held {
        copy_file(
            &data.join(&relative),
            destination,
            &format!("data/{}", slash(&relative)),
            &mut files,
        )?;
    }

    drop(held_store);

    let manifest = Manifest {
        format: FORMAT.into(),
        version: crate::VERSION.into(),
        created: jiff::Timestamp::now().to_string(),
        schema: krabb_migrations::version(data).unwrap_or_default(),
        offline: args.offline,
        secrets: false,
        excluded: args.exclude.clone(),
        live,
        plugins: plugins(layout)?,
        files,
    };

    write_manifest(destination, &manifest)?;
    Ok(manifest)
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
    let mut found = Vec::new();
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

            if kind.is_dir() {
                pending.push(path);
            } else if kind.is_file() && !lock {
                found.push(path);
            }
        }
    }

    found.sort();
    Ok(found)
}

/// Copies SOURCE, when it exists, to RELATIVE inside DESTINATION and records it in FILES.
fn copy_file(
    source: &Path,
    destination: &Path,
    relative: &str,
    files: &mut Vec<Entry>,
) -> Result<(), Error> {
    let target = destination.join(relative);

    let (size, sha256) = match stream(source, &target) {
        Ok(copied) => copied,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("Could not copy {}: {error}", source.display()).into()),
    };

    files.push(Entry { path: relative.into(), size, sha256 });
    Ok(())
}

/// Copies SOURCE to a private TARGET through a temporary file, and returns its size and SHA-256,
/// without holding a large workspace or media file in memory.
fn stream(source: &Path, target: &Path) -> io::Result<(u64, String)> {
    let mut input = fs::File::open(source)?;

    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }

    let name = target.file_name().map_or_else(Default::default, |name| name.to_string_lossy());
    let partial = target.with_file_name(format!(".{name}.partial"));
    let mut output = fs::File::create(&partial)?;

    krabb_file::private(&partial)?;

    let copied = pipe(&mut input, Some(&mut output));

    match copied.and_then(|copied| output.sync_all().map(|()| copied)) {
        Ok(copied) => {
            fs::rename(&partial, target)?;
            Ok(copied)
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

    manifest.secrets = true;
    manifest.files.push(Entry {
        path: SECRETS.into(),
        size: sealed.len() as u64,
        sha256: crate::digest::hex(&Sha256::digest(&sealed)),
    });

    write_manifest(destination, manifest)
}

/// Asks for the backup passphrase, twice when CONFIRM, or reads `KRABB_BACKUP_PASSPHRASE`.
fn passphrase(confirm: bool) -> Result<String, Error> {
    if let Ok(value) = std::env::var("KRABB_BACKUP_PASSPHRASE")
        && !value.is_empty()
    {
        return Ok(value);
    }

    let first = crate::setup::secret("Backup passphrase\n")?;

    if first.chars().count() < 8 {
        return Err("Use a passphrase of at least 8 characters.".into());
    }

    if confirm && crate::setup::secret("Type it again\n")? != first {
        return Err("The passphrases did not match, so nothing was saved.".into());
    }

    Ok(first)
}

/// Reads the manifest at PATH and checks every file against it.
pub(crate) fn verify(path: &Path) -> Result<Manifest, Error> {
    let bytes = krabb_file::load(path.join(MANIFEST), 64 * 1024 * 1024)?.ok_or_else(|| {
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
        let inside =
            entry.path.split('/').all(|part| !part.is_empty() && part != "." && part != "..");
        let known = entry.path == SECRETS
            || entry.path.starts_with("config/")
            || entry.path.starts_with("data/");

        if !inside || !known || !seen.insert(&entry.path) {
            return Err(format!("The backup lists {}, which it may not hold.", entry.path).into());
        }

        let (size, sha256) = fs::File::open(path.join(&entry.path))
            .and_then(|mut file| pipe(&mut file, None))
            .map_err(|_| format!("The backup is missing {}.", entry.path))?;

        if size != entry.size || sha256 != entry.sha256 {
            return Err(format!("{} changed since the backup was made.", entry.path).into());
        }
    }

    Ok(manifest)
}

fn created(path: &Path, manifest: &Manifest) -> (String, Value) {
    let size = manifest.files.iter().map(|entry| entry.size).sum::<u64>();
    let mut lines = vec![format!(
        "Backed up {} files ({}) to {}.",
        manifest.files.len(),
        bytes(size),
        path.display()
    )];

    if !manifest.secrets {
        lines.push("Credentials are not included; add them with --include-secrets.".into());
    }

    if !manifest.live.is_empty() {
        lines.push(format!("Copied while running: {}.", manifest.live.join(", ")));
    }

    let value = json!({"path": path, "files": manifest.files.len(), "bytes": size,
        "secrets": manifest.secrets, "offline": manifest.offline, "live": manifest.live});

    (lines.join("\n"), value)
}

fn verified(path: &Path, manifest: &Manifest) -> (String, Value) {
    let text = format!(
        "The backup at {} is complete: {} files from Krabb {}, made {}.",
        path.display(),
        manifest.files.len(),
        manifest.version,
        manifest.created
    );

    (
        text,
        json!({"path": path, "valid": true, "files": manifest.files.len(),
        "version": manifest.version, "created": manifest.created, "secrets": manifest.secrets}),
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

/// Restores the backup ARGS name into LAYOUT's home after a preview, keeping a safety backup of
/// a home already in use.
async fn restore_here(layout: &Layout, args: &RestoreArgs, json: bool) -> Result<(), Error> {
    let manifest = verify(&args.path)?;
    let _lock = crate::offline_lock(layout.data())
        .map_err(|_| "Stop the daemon with `krabb service stop` before restoring a backup.")?;

    let used = layout.config().join("config.toml").exists() || layout.data().join(STORE).exists();
    let reinstall =
        manifest.plugins.iter().filter(|plugin| !manifest.offline && plugin.official).count();

    let question = format!(
        "Replace this home with the backup from {} ({} files{}{})?{}",
        manifest.created,
        manifest.files.len(),
        if manifest.secrets { ", credentials" } else { "" },
        if reinstall > 0 { format!(", {reinstall} plugins to download") } else { String::new() },
        if used { " A safety backup of the current home is made first." } else { "" },
    );

    if !crate::confirm_action(args.yes, json, &question)? {
        crate::print_cancelled("Restore", json);
        return Ok(());
    }

    let secrets = if manifest.secrets {
        let bytes = fs::read(args.path.join(SECRETS))?;

        Some(seal::open(&serde_json::from_slice(&bytes)?, &passphrase(false)?)?)
    } else {
        None
    };

    let safety = if used {
        let destination = default_destination(layout.data());
        let args = CreateArgs { offline: true, ..CreateArgs::default() };

        create(layout, &destination, &args, None, Vec::new())?;
        Some(destination)
    } else {
        None
    };

    restore(layout, &args.path, &manifest, secrets)?;

    let missing = reinstall_plugins(layout, &manifest).await;
    let (text, value) = restored(&manifest, safety.as_deref(), &missing);

    report(json, &(text, value))
}

/// Replaces LAYOUT's config and data with the verified backup at SOURCE, then saves SECRETS as
/// this machine's credentials. Current credentials stay when the backup holds none.
pub(crate) fn restore(
    layout: &Layout,
    source: &Path,
    manifest: &Manifest,
    secrets: Option<crate::credentials::Secrets>,
) -> Result<(), Error> {
    let skipped = skipped(&CreateArgs { offline: manifest.offline, ..CreateArgs::default() });
    let data = layout.data();

    for relative in entries(data)? {
        let kept = skipped.iter().any(|skip| relative.starts_with(skip))
            || manifest.excluded.iter().any(|part| {
                OPTIONAL.iter().any(|(name, path)| name == part && relative.starts_with(path))
            });

        if !kept {
            fs::remove_file(data.join(&relative))?;
        }
    }

    for entry in manifest.files.iter().filter(|entry| entry.path != SECRETS) {
        let target = match entry.path.split_once('/') {
            Some(("config", relative)) => layout.config().join(relative),
            Some(("data", relative)) => data.join(relative),
            _ => continue,
        };

        stream(&source.join(&entry.path), &target)?;
    }

    if let Some(values) = secrets {
        crate::credentials::save(
            &crate::credentials::path(data),
            &crate::credentials::key_path(data),
            values,
            None,
        )?;
    }

    Ok(())
}

/// Installs again the official plugins a backup without their programs recorded, then puts the
/// backed-up lock back, which keeps their settings and grants. Returns the plugins that could
/// not be installed as they were.
async fn reinstall_plugins(layout: &Layout, manifest: &Manifest) -> Vec<String> {
    if manifest.offline {
        return Vec::new();
    }

    let lock = fs::read(layout.config().join("plugins.lock"));
    let mut missing = Vec::new();

    for plugin in &manifest.plugins {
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

        if installed.is_err() {
            missing.push(plugin.id.clone());
        }
    }

    if let Ok(lock) = lock {
        let _ = krabb_file::save(layout.config().join("plugins.lock"), lock);
    }

    if let Ok(installed) = crate::load_lock_at(layout.data()) {
        for plugin in &manifest.plugins {
            let same =
                installed.plugins.get(&plugin.id).is_some_and(|entry| entry.hash == plugin.hash);

            if !same && !missing.contains(&plugin.id) {
                missing.push(plugin.id.clone());
            }
        }
    }

    missing
}

fn restored(manifest: &Manifest, safety: Option<&Path>, missing: &[String]) -> (String, Value) {
    let mut lines =
        vec![format!("Restored {} files from {}.", manifest.files.len(), manifest.created)];

    if let Some(safety) = safety {
        lines.push(format!("The home as it was is kept in {}.", safety.display()));
    }

    if !manifest.secrets {
        lines.push(
            "The backup held no credentials; set them up with `krabb <plugin> setup`.".into(),
        );
    }

    if !missing.is_empty() {
        lines.push(format!("Install these plugins again by hand: {}.", missing.join(", ")));
    }

    lines.push("Start Krabb with `krabb service start`.".into());

    let value = json!({"restored": manifest.files.len(), "safety": safety,
        "secrets": manifest.secrets, "missing": missing});

    (lines.join("\n"), value)
}
