//! Download, verify, and unpack a host release and the plugins it needs before the
//! installation changes.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::*;

pub(super) const PLAN: &str = "plan.json";

const PLAN_LIMIT: u64 = 1024 * 1024;

/// Staged update handed to the new binary; later releases must keep reading it.
#[derive(Debug, Deserialize, Serialize)]
pub(super) struct Plan {
    pub version: String,
    pub plugins: Vec<Artifact>,
    /// Plugins the running daemon had loaded, which must load again after activation.
    #[serde(default)]
    pub attached: Vec<String>,
    /// Plugins the operator had detached, which must stay detached after activation.
    #[serde(default)]
    pub detached: Vec<String>,
    /// Whether every plugin must move, as a lockfile promises; other updates go on without one
    /// whose new version fails.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exact: bool,
}

#[derive(Debug, Deserialize, Serialize)]
pub(super) struct Artifact {
    pub id: String,
    /// Verified archive file name inside the staging directory.
    pub file: String,
    pub sha256: String,
    /// Pre-release version that stays pinned; stable versions follow updates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<String>,
    /// Whether a branch build made the plugin, so `file` is its unpacked folder and the plugin
    /// records that a branch build makes it. The plan passes between releases, and those from
    /// the edge channel's time name this `edge`.
    #[serde(default, alias = "edge", skip_serializing_if = "std::ops::Not::not")]
    pub built: bool,
}

/// What the downloaded host reports about itself and this home.
#[derive(Debug, Deserialize)]
pub(super) struct Inspection {
    pub version: String,
    pub schema: Schema,
    /// Plugin protocol the downloaded host speaks; absent from releases that predate it.
    #[serde(default)]
    pub protocol: Option<Protocol>,
    /// Whether the downloaded host would rewrite the installed service definition.
    #[serde(default)]
    pub definition: bool,
}

#[derive(Debug, Deserialize, Serialize)]
pub(super) struct Schema {
    pub from: u32,
    pub to: u32,
    pub steps: Vec<String>,
}

/// A prepared update; its directory is removed unless it is kept.
pub(super) struct Staged {
    pub dir: PathBuf,
    pub krabb: PathBuf,
    pub daemon: PathBuf,
    /// Digest of the host archive, which a lockfile checks before the new host runs.
    pub digest: String,
    pub plan: Plan,
    pub manifests: BTreeMap<String, Manifest>,
    /// State migrations the staged plugins run when they start, keyed by plugin.
    pub migrations: BTreeMap<String, crate::updates::state::Migration>,
    /// Official plugins left as they are because the index no longer lists them.
    pub unlisted: Vec<String>,
    /// Official plugins left as they are because the index could not be read.
    pub unchecked: Vec<String>,
    /// Official plugins an update from a lockfile leaves as they are, since it does not name
    /// them; none for any other update.
    pub unlocked: Option<Vec<String>>,
    /// Why the project withdrew a version a lockfile still names, keyed by plugin.
    pub withdrawn: BTreeMap<String, String>,
    keep: bool,
}

impl Staged {
    pub fn keep(&mut self) {
        self.keep = true;
    }

    pub fn discard(mut self) {
        self.keep = false;
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if !self.keep {
            let _ = krabb_migrations::recovery::remove(&self.dir);
        }
    }
}

pub(super) fn prepare(
    root: &Path,
    version: &str,
    base: Option<&str>,
) -> Result<Staged, PluginError> {
    let dir = state(root).join(format!("v{version}"));

    krabb_migrations::recovery::remove(&dir)?;
    std::fs::create_dir_all(&dir)?;

    let mut staged = Staged {
        dir: dir.clone(),
        krabb: PathBuf::new(),
        daemon: PathBuf::new(),
        digest: String::new(),
        plan: Plan {
            version: version.to_owned(),
            plugins: Vec::new(),
            attached: Vec::new(),
            detached: Vec::new(),
            exact: false,
        },
        manifests: BTreeMap::new(),
        migrations: BTreeMap::new(),
        unlisted: Vec::new(),
        unchecked: Vec::new(),
        unlocked: None,
        withdrawn: BTreeMap::new(),
        keep: false,
    };

    let source = releases::source_at(version, base)?;
    let core = fetch(&dir, &source)?;
    let unpacked = dir.join("core");

    std::fs::create_dir(&unpacked)?;
    unpack(&core, &unpacked)?;

    staged.digest =
        releases::parts(&source).map(|(_, digest)| digest.to_owned()).unwrap_or_default();
    staged.krabb = binary(&unpacked, "krabb")?;
    staged.daemon = binary(&unpacked, "krabb-daemon")?;

    Ok(staged)
}

/// Stages what a branch build made: Krabb laid out as a release archive unpacks, and each
/// plugin's folder.
pub(super) fn built(root: &Path, build: &crate::branch::Build) -> Result<Staged, PluginError> {
    let dir = state(root).join(format!("v{}", build.version));

    krabb_migrations::recovery::remove(&dir)?;

    let bin = dir.join("core").join("krabb").join("bin");

    std::fs::create_dir_all(&bin)?;

    for binary in [&build.krabb, &build.daemon].into_iter().chain(&build.launcher) {
        let name = binary.file_name().ok_or("A built binary has no name.")?;

        std::fs::copy(binary, bin.join(name))?;
    }

    let mut staged = Staged {
        dir: dir.clone(),
        krabb: binary(&dir.join("core"), "krabb")?,
        daemon: binary(&dir.join("core"), "krabb-daemon")?,
        digest: String::new(),
        plan: Plan {
            version: build.version.clone(),
            plugins: Vec::new(),
            attached: Vec::new(),
            detached: Vec::new(),
            exact: false,
        },
        manifests: BTreeMap::new(),
        migrations: BTreeMap::new(),
        unlisted: Vec::new(),
        unchecked: Vec::new(),
        unlocked: None,
        withdrawn: BTreeMap::new(),
        keep: false,
    };

    for (id, folder) in &build.plugins {
        let file = format!("plugins/{id}");

        copy_folder(folder, &dir.join(&file))?;

        let bytes = read_bounded(&dir.join(&file).join("krabb-plugin.toml"), MANIFEST_LIMIT)?;

        let manifest: Manifest = toml::from_slice(&bytes)
            .map_err(|error| format!("The {id} plugin manifest is invalid: {error}"))?;

        staged.manifests.insert(id.clone(), manifest);
        staged.plan.plugins.push(Artifact {
            id: id.clone(),
            file,
            sha256: String::new(),
            pin: None,
            built: true,
        });
    }

    save(&staged)?;

    Ok(staged)
}

/// Copies the files of FROM, a plugin folder one level deep at most, into TO.
fn copy_folder(from: &Path, to: &Path) -> Result<(), PluginError> {
    std::fs::create_dir_all(to)?;

    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let path = entry.path();

        if path.is_dir() {
            copy_folder(&path, &to.join(entry.file_name()))?;
        } else {
            std::fs::copy(&path, to.join(entry.file_name()))?;
        }
    }

    Ok(())
}

/// Stages the newest version of each unpinned official plugin, and of each pinned one the
/// downloaded host cannot load, rejects other plugins it cannot load, then saves the plan for the
/// new host.
pub(super) fn plugins(
    staged: &mut Staged,
    lock: &Lock,
    inspection: &Inspection,
    prereleases: bool,
    load: &dyn Fn() -> Result<std::sync::Arc<index::Index>, PluginError>,
) -> Result<(), PluginError> {
    let protocol = inspection.protocol.unwrap_or(Protocol::CURRENT);
    let mut published = None;
    let mut unavailable = None;

    for (id, entry) in &lock.plugins {
        let compatible = protocol.compatible(entry.protocol);

        let Some((_, pin)) = index::official(entry) else {
            if compatible {
                continue;
            }

            return Err(format!(
                "Plugin {id} uses protocol {}.{}, which Krabb {} does not support.\nThe \
                 installation was not changed.\nUninstall it with `krabb plugin uninstall {id}` \
                 before updating.",
                entry.protocol.major, entry.protocol.minor, inspection.version
            )
            .into());
        };

        // A plugin a branch build made is replaced by the published one, whatever its version.
        let rebuilt = crate::branch::plugin(&entry.source).is_some();

        // Pinned plugins stay unless the new host cannot load them.
        if compatible && !rebuilt && (entry.pinned || pin.is_some()) {
            continue;
        }

        if published.is_none() {
            match unavailable.take().map_or_else(load, Err) {
                Ok(index) => published = Some(index),

                // Plugins that still load can wait for the index; the host update goes ahead.
                Err(error) if compatible => {
                    staged.unchecked.push(id.clone());
                    unavailable = Some(error);
                    continue;
                }

                Err(error) => return Err(error),
            }
        }

        let Some(published) = &published else {
            continue;
        };

        if compatible && !published.plugins.contains_key(id) {
            staged.unlisted.push(id.clone());
            continue;
        }

        let pinned_prerelease = pin.is_some_and(|version| !releases::stable(version));
        let unstable = pinned_prerelease || prereleases;

        let host = index::Host { protocol, version: &inspection.version };

        let choice = match index::newest(published, id, unstable, host) {
            Ok(choice) => choice,
            Err(_) if compatible => continue,

            Err(error) => {
                return Err(format!(
                    "Krabb {} cannot load the installed {id} plugin.\n{}\nThe installation was \
                     not changed.\nUninstall it with `krabb plugin uninstall {id}` before \
                     updating.",
                    inspection.version,
                    sentence(error.to_string())
                )
                .into());
            }
        };

        if compatible && !rebuilt && !index::newer(&choice.release.version, entry) {
            continue;
        }

        let version = &choice.release.version;
        let pin = (pinned_prerelease && !releases::stable(version)).then(|| version.clone());

        add(staged, published, id, &choice, pin)?;
    }

    save(staged)
}

/// Downloads CHOICE of plugin ID, verifies it, and adds it to the staged update.
fn add(
    staged: &mut Staged,
    published: &index::Index,
    id: &str,
    choice: &index::Choice<'_>,
    pin: Option<String>,
) -> Result<(), PluginError> {
    let archive = index::pull(published, id, choice, &staged.dir)?;
    let digest = choice.artifact.sha256.clone();
    let manifest = inspect_plugin(id, &archive, &digest)?;
    let file = archive.file_name().map(|name| name.to_string_lossy().into_owned());

    staged.manifests.insert(id.to_owned(), manifest);
    staged.plan.plugins.push(Artifact {
        id: id.to_owned(),
        file: file.unwrap_or_default(),
        sha256: digest,
        pin,
        built: false,
    });

    Ok(())
}

/// Stages exactly the plugin versions LOCKFILE names, newer or older than the installed ones,
/// and leaves every other plugin as it is while the downloaded host can load it.
pub(super) fn locked(
    staged: &mut Staged,
    lock: &Lock,
    inspection: &Inspection,
    lockfile: &lockfile::Lockfile,
    prereleases: bool,
    load: &dyn Fn() -> Result<std::sync::Arc<index::Index>, PluginError>,
) -> Result<(), PluginError> {
    let protocol = inspection.protocol.unwrap_or(Protocol::CURRENT);
    let host = index::Host { protocol, version: &inspection.version };
    let mut unlocked = Vec::new();
    let mut published = None;

    for (id, entry) in &lock.plugins {
        let official = index::official(entry);
        let named = official.and_then(|(_, pin)| Some((pin, lockfile.plugins.get(id)?)));

        let Some((pin, release)) = named else {
            if official.is_some() {
                unlocked.push(id.clone());
            }

            continue;
        };

        let rebuilt = crate::branch::plugin(&entry.source).is_some();

        if !rebuilt && release.version == entry.version && protocol.compatible(entry.protocol) {
            continue;
        }

        let published = match &published {
            Some(index) => index,
            None => published.insert(load()?),
        };

        let choice = index::select(published, id, Some(&release.version), host)?;

        release.verify(id, &choice.artifact.sha256)?;

        if let Some(reason) = &choice.release.yanked {
            staged.withdrawn.insert(id.clone(), reason.clone());
        }

        // A pin moves with the plugin, and a pre-release needs one on the stable channel.
        let pinned = pin.is_some() || (!prereleases && !releases::stable(&release.version));

        add(staged, published, id, &choice, pinned.then(|| release.version.clone()))?;
    }

    staged.unlocked = Some(unlocked);
    staged.plan.exact = true;

    save(staged)?;
    loadable(staged, lock, inspection)
}

pub(super) fn save(staged: &Staged) -> Result<(), PluginError> {
    krabb_file::save(staged.dir.join(PLAN), serde_json::to_vec_pretty(&staged.plan)?)?;

    Ok(())
}

pub(super) fn plan(dir: &Path) -> Result<Plan, PluginError> {
    let bytes = krabb_file::load(dir.join(PLAN), PLAN_LIMIT)?
        .ok_or("The staged update is missing its plan.")?;

    Ok(serde_json::from_slice(&bytes)?)
}

/// Rejects staged plugins that cannot read the state their installed versions saved, before
/// anything is replaced, and keeps the migrations the others will run for the preview.
pub(super) fn readable(root: &Path, staged: &mut Staged, lock: &Lock) -> Result<(), PluginError> {
    for (id, manifest) in &staged.manifests {
        let entry = lock.plugins.get(id);

        let migration = crate::updates::state::check(root, entry, manifest).map_err(|error| {
            if error.lines().last().is_some_and(crate::acts) {
                return error;
            }

            format!("{error}\nUninstall it with `krabb plugin uninstall {id}` before updating.")
        })?;

        if let Some(migration) = migration {
            staged.migrations.insert(id.clone(), migration);
        }
    }

    Ok(())
}

/// Rejects installed plugins that a branch build or a lockfile does not replace and the new host
/// cannot load, before anything is replaced.
pub(super) fn loadable(
    staged: &Staged,
    lock: &Lock,
    inspection: &Inspection,
) -> Result<(), PluginError> {
    let protocol = inspection.protocol.unwrap_or(Protocol::CURRENT);

    let stale = lock
        .plugins
        .iter()
        .filter(|(id, _)| !staged.manifests.contains_key(*id))
        .find(|(_, entry)| !protocol.compatible(entry.protocol));

    match stale {
        Some((id, entry)) => Err(format!(
            "Plugin {id} uses protocol {}.{}, which Krabb {} does not support.\nThe installation \
             was not changed.\nUninstall it with `krabb plugin uninstall {id}` before updating.",
            entry.protocol.major, entry.protocol.minor, inspection.version
        )
        .into()),

        None => Ok(()),
    }
}

/// Rejects staged plugins the downloaded host cannot talk to, before anything is replaced.
pub(super) fn compatible(staged: &Staged, inspection: &Inspection) -> Result<(), PluginError> {
    let Some(protocol) = inspection.protocol else {
        return Ok(());
    };

    for (id, manifest) in &staged.manifests {
        if !protocol.compatible(manifest.protocol) {
            return Err(format!(
                "Plugin {id} {} uses protocol {}.{}, which Krabb {} does not support.\nThe \
                 installation was not changed.\nUninstall it with `krabb plugin uninstall {id}` \
                 before updating.",
                manifest.version,
                manifest.protocol.major,
                manifest.protocol.minor,
                inspection.version
            )
            .into());
        }
    }

    Ok(())
}

/// Runs the downloaded host once; it must start here and accept this home.
pub(super) fn inspect(krabb: &Path, root: &Path) -> Result<Inspection, PluginError> {
    let mut command = std::process::Command::new(krabb);

    command.args(["update", "--inspect", "--json"]).envs(crate::home::child_variables(root));

    let output = super::started(|| command_output(&mut command))?;

    if !output.status.success() {
        return Err(format!(
            "The downloaded Krabb could not run on this system: {}\nReport it at \
             https://github.com/krabblab/krabb/issues.",
            sentence(redact(&output.stderr))
        )
        .into());
    }

    serde_json::from_slice(&output.stdout)
        .map_err(|_| "The downloaded Krabb returned an invalid update report.".into())
}

/// Replaces `live` with a copy of `replacement`, moving the old file aside first so a
/// running executable can be replaced on every supported OS.
pub(super) fn swap(live: &Path, replacement: &Path) -> std::io::Result<()> {
    let directory = live.parent().ok_or_else(|| std::io::Error::other("Binary has no parent."))?;
    let name = live.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let nonce = now();
    let incoming = directory.join(format!(".{name}.new-{nonce}"));
    let outgoing = directory.join(format!(".{name}.old-{nonce}"));

    copy_binary(replacement, &incoming)?;

    let present = std::fs::symlink_metadata(live).is_ok();

    if present && let Err(error) = std::fs::rename(live, &outgoing) {
        let _ = std::fs::remove_file(&incoming);

        return Err(error);
    }

    if let Err(error) = std::fs::rename(&incoming, live) {
        if present {
            let _ = std::fs::rename(&outgoing, live);
        }

        let _ = std::fs::remove_file(&incoming);

        return Err(error);
    }

    let _ = std::fs::remove_file(&outgoing);

    Ok(())
}

/// Removes executables that an earlier swap could not delete while they were running.
pub(super) fn sweep(live: &Path) {
    let (Some(directory), Some(name)) = (live.parent(), live.file_name()) else {
        return;
    };

    let prefix = format!(".{}.old-", name.to_string_lossy());

    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };

    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().starts_with(&prefix) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Confirms a binary directory accepts new files before anything is replaced.
pub(super) fn writable(binary: &Path) -> Result<(), PluginError> {
    let directory = binary.parent().ok_or("Binary has no parent directory.")?;
    let probe = directory.join(format!(".krabb-update-{}", now()));

    std::fs::write(&probe, b"").map_err(|error| {
        format!(
            "Krabb cannot replace files in {}: {}\nThe installation was not changed.\nReinstall \
             Krabb in a writable directory as \
             https://github.com/krabblab/krabb/blob/main/krabb-docs/workflows.md\
             #what-the-installer-does describes.",
            directory.display(),
            sentence(error.to_string())
        )
    })?;

    let _ = std::fs::remove_file(probe);

    Ok(())
}

fn fetch(dir: &Path, source: &str) -> Result<PathBuf, PluginError> {
    let (url, digest) = releases::parts(source).ok_or("Release source has no checksum.")?;
    let name = url.rsplit('/').next().filter(|name| !name.is_empty()).ok_or("Bad release URL.")?;
    let destination = dir.join(name);

    if let Some(path) = releases::local(url) {
        if std::fs::metadata(&path)?.len() > ARCHIVE_LIMIT {
            return Err(format!("Archive exceeds the size limit.\nReport it at {ISSUES}.").into());
        }

        std::fs::copy(path, &destination)?;
    } else {
        download(url, &destination)?;
    }

    verify_archive(&destination, Some(digest))
        .map_err(|error| format!("{name} failed verification: {}", sentence(error.to_string())))?;

    Ok(destination)
}

fn inspect_plugin(id: &str, archive: &Path, digest: &str) -> Result<Manifest, PluginError> {
    let root = resolve(&format!("{}#sha256={digest}", archive.display()), None)?;
    let bytes = read_bounded(&root.path.join("krabb-plugin.toml"), MANIFEST_LIMIT)?;

    let manifest: Manifest = toml::from_slice(&bytes)
        .map_err(|error| format!("The {id} plugin manifest is invalid: {error}"))?;

    if manifest.id != id {
        return Err(format!("The {id} plugin archive contains plugin {}.", manifest.id).into());
    }

    Ok(manifest)
}

/// The Windows logon task's launcher staged in DIR, which the outgoing release did not swap in.
#[cfg(target_os = "windows")]
pub(super) fn launcher(dir: &Path) -> Result<PathBuf, PluginError> {
    binary(&dir.join("core"), "krabb-launcher")
}

fn binary(unpacked: &Path, name: &str) -> Result<PathBuf, PluginError> {
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);

    for entry in std::fs::read_dir(unpacked)? {
        let candidate = entry?.path().join("bin").join(&file);

        if candidate.is_file() {
            return Ok(candidate);
        }
    }

    Err(format!("The release archive does not contain {file}.").into())
}
