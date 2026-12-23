//! Lockfiles, which name one release of Krabb and its official plugins by version and digest.
//!
//! `krabb update --write-lockfile` records the installed set, and `krabb update --lockfile`
//! moves another installation to exactly that set. Digests cover every published target, so one
//! file serves machines of different systems.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::*;

const FORMAT: u32 = 1;
const LIMIT: u64 = 256 * 1024;

/// PATH as one argument of a command to paste.
pub(super) fn pasted(path: &str) -> String {
    let plain = |value: char| value.is_alphanumeric() || "._-/\\:~".contains(value);

    if path.chars().all(plain) {
        path.to_owned()
    } else if cfg!(windows) {
        format!("\"{path}\"")
    } else {
        format!("'{}'", path.replace('\'', r"'\''"))
    }
}

/// ERROR on lines a terminal can show, since it may quote a lockfile someone else wrote.
fn plain(error: &str) -> String {
    error
        .chars()
        .map(|value| if value.is_control() && value != '\n' { '\u{fffd}' } else { value })
        .collect()
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Lockfile {
    version: u32,
    pub krabb: Release,
    #[serde(default)]
    pub plugins: BTreeMap<String, Release>,
}

/// One release and the SHA-256 digest of its archive on each published target.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Release {
    pub version: String,
    digests: BTreeMap<String, String>,
}

/// Read before the rest, so a later format is named instead of failing on its new keys.
#[derive(Deserialize)]
struct Format {
    version: u32,
}

impl Release {
    /// Refuses an archive with DIGEST for NAME when the lockfile expects another one.
    pub fn verify(&self, name: &str, digest: &str) -> Result<(), PluginError> {
        let (target, _) = releases::target(std::env::consts::OS, std::env::consts::ARCH)
            .ok_or("Official releases are not published for this system.")?;

        let Some(expected) = self.digests.get(target) else {
            return Err(format!(
                "The lockfile has no {target} archive for {name} {}.\nWrite it again with `krabb \
                 update --write-lockfile <file>` on a machine that runs this set.",
                self.version
            )
            .into());
        };

        if expected != digest {
            return Err(format!(
                "The published archive of {name} {} is not the one the lockfile names.\nCheck \
                 where the lockfile came from, and report it at {ISSUES} if you trust it.",
                self.version
            )
            .into());
        }

        Ok(())
    }

    fn valid(&self) -> bool {
        releases::valid_version(&self.version)
            && self.digests.values().all(|it| index::hex_digest(it))
    }
}

impl Lockfile {
    /// Whether every official plugin in LOCK that this lockfile names already has its version.
    pub fn matches(&self, lock: &Lock) -> bool {
        lock.plugins.iter().filter(|(_, entry)| index::official(entry).is_some()).all(
            |(id, entry)| {
                self.plugins.get(id).is_none_or(|locked| {
                    locked.version == entry.version
                        && crate::branch::plugin(&entry.source).is_none()
                })
            },
        )
    }
}

pub(super) fn read(path: &Path) -> Result<Lockfile, PluginError> {
    let shown = path.display();

    let bytes = read_bounded(path, LIMIT).map_err(|error| {
        format!("The lockfile {shown} is unreadable: {}", sentence(error.to_string()))
    })?;

    parse(&bytes)
        .map_err(|error| format!("The lockfile {shown} is invalid: {}", plain(&error)).into())
}

fn parse(bytes: &[u8]) -> Result<Lockfile, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "It is not UTF-8 text.")?;

    let invalid = |error: toml::de::Error| sentence(error.message());
    let format = toml::from_str::<Format>(text).map_err(invalid)?;

    if format.version != FORMAT {
        return Err(format!(
            "It uses format {}, which Krabb {VERSION} does not read.\nUpdate Krabb with `krabb \
             update`.",
            format.version
        ));
    }

    let lockfile = toml::from_str::<Lockfile>(text).map_err(invalid)?;

    if !lockfile.krabb.valid() {
        return Err("The krabb entry has an invalid version or digest.".into());
    }

    if let Some((id, _)) =
        lockfile.plugins.iter().find(|(id, release)| !valid(id) || !release.valid())
    {
        return Err(format!("The {id} entry has an invalid ID, version, or digest."));
    }

    Ok(lockfile)
}

/// Writes the installed set to PATH, replacing only an earlier lockfile.
pub(super) fn write(root: &Path, path: &Path, json: bool) -> Result<(), PluginError> {
    let record = crate::channel::current()?;

    if let Some(branch) = record.channel.branch() {
        return Err(format!(
            "This Krabb is built from {branch}, so no published release matches it.\nWrite the \
             lockfile on an installation that follows releases."
        )
        .into());
    }

    // A link counts as existing even when its target is missing, and is never followed.
    let existing = std::fs::symlink_metadata(path).ok();

    if existing.is_some_and(|file| !file.is_file()) || (path.exists() && read(path).is_err()) {
        return Err(format!(
            "The file {} exists and is not a lockfile this Krabb can read, so it was left \
             alone.\nChoose another file.",
            path.display()
        )
        .into());
    }

    let lock = load_lock_at(root)?;
    let base = releases::base();

    let (lockfile, skipped) = resolve(&lock, VERSION, base.as_deref(), &|| index::load(root))?;

    let text = format!(
        "# Written by `krabb update --write-lockfile`.\n# Install this set with `krabb update \
         --lockfile <file>`.\n\n{}",
        toml::to_string_pretty(&lockfile)?
    );

    // Renamed into place, so a write cut short never leaves half a lockfile.
    let mut temporary = path.as_os_str().to_owned();

    temporary.push(format!(".tmp-{}", std::process::id()));

    let written = std::fs::write(&temporary, text).and_then(|()| std::fs::rename(&temporary, path));

    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }

    written.map_err(|error| {
        format!("{} could not be written: {}", path.display(), sentence(error.to_string()))
    })?;

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "action": "lock",
                "status": "written",
                "path": path,
                "version": lockfile.krabb.version,
                "plugins": lockfile.plugins.keys().collect::<Vec<_>>(),
                "skipped": skipped,
            }))?
        );

        return Ok(());
    }

    let count = lockfile.plugins.len();
    let noun = if count == 1 { "plugin" } else { "plugins" };

    println!("Locked Krabb {VERSION} and {count} official {noun} in {}.", path.display());

    if !skipped.is_empty() {
        println!(
            "Left out, since they do not come from official releases: {}.",
            skipped.join(", ")
        );
    }

    Ok(())
}

/// The lockfile for VERSION and the official plugins in LOCK, with the plugins it leaves out
/// because no official release has them.
pub(super) fn resolve(
    lock: &Lock,
    version: &str,
    base: Option<&str>,
    load: &dyn Fn() -> Result<std::sync::Arc<index::Index>, PluginError>,
) -> Result<(Lockfile, Vec<String>), PluginError> {
    let krabb = Release { version: version.into(), digests: releases::digests(version, base)? };
    let mut plugins = BTreeMap::new();
    let mut skipped = Vec::new();
    let mut published = None;

    for (id, entry) in &lock.plugins {
        if index::official(entry).is_none() {
            skipped.push(id.clone());
            continue;
        }

        let index = match &published {
            Some(index) => index,
            None => published.insert(load()?),
        };

        let release = index
            .plugins
            .get(id)
            .and_then(|releases| releases.iter().find(|it| it.version == entry.version))
            .ok_or_else(|| {
                format!(
                    "Plugin {id} {} is not in the official plugin index, so it cannot be \
                     locked.\nMove it to a published version with `krabb plugin update`.",
                    entry.version
                )
            })?;

        if let Some(reason) = &release.yanked {
            eprintln!(
                "{id} {} was withdrawn, and the lockfile still names it: {}",
                entry.version,
                sentence(reason.as_str())
            );
        }

        let digests = release
            .artifacts
            .iter()
            .map(|(target, artifact)| (target.clone(), artifact.sha256.clone()))
            .collect();

        plugins.insert(id.clone(), Release { version: entry.version.clone(), digests });
    }

    Ok((Lockfile { version: FORMAT, krabb, plugins }, skipped))
}
