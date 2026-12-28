//! Krabb host release archives resolved to checksummed sources; plugins use the index.

mod origin;

use std::path::{Path, PathBuf};

type Error = Box<dyn std::error::Error + Send + Sync>;

const BASE: &str = "https://github.com/krabblab/krabb/releases/download";
const LATEST: &str = "https://github.com/krabblab/krabb/releases/latest/download";
const LIST: &str = "https://api.github.com/repos/krabblab/krabb/releases?per_page=20";
const LIST_LIMIT: u64 = 8 * 1024 * 1024;
const PAGE: &str = "https://github.com/krabblab/krabb/releases";
const SUMS: &str = "SHA256SUMS";
const SUMS_LIMIT: u64 = 1024 * 1024;

/// Resolves a release source for this host from an explicit release base.
pub(super) fn source_at(version: &str, base: Option<&str>) -> Result<String, Error> {
    source_from(version, base, std::env::consts::OS, std::env::consts::ARCH)
}

/// File name of the archive `package.sh` builds for `id` on a target: `core` is Krabb itself,
/// and any other ID is a plugin.
pub(super) fn archive(id: &str, version: &str, target: &str, extension: &str) -> String {
    match id {
        "core" => format!("krabb-v{version}-{target}.{extension}"),
        plugin => format!("krabb-plugin-{plugin}-v{version}-{target}.{extension}"),
    }
}

/// The name Krabb's archive had before 0.2, which older releases publish alone.
fn legacy_archive(version: &str, target: &str, extension: &str) -> String {
    format!("krabb-core-v{version}-{target}.{extension}")
}

/// Splits a release source into its archive URL and SHA-256 digest.
pub(super) fn parts(source: &str) -> Option<(&str, &str)> {
    source.split_once("#sha256=")
}

/// The newest release that publishes the host for this target: the newest stable release, or
/// with PRERELEASES the newest of any kind, which `releases/latest` skips. None means the
/// stable channel has no release yet. A configured release base names the one release to use.
pub(super) fn latest(prereleases: bool) -> Result<Option<String>, Error> {
    let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);

    if let Some(base) = base() {
        return latest_from(Some(&base), os, arch).map(Some);
    }

    let configured = std::env::var("KRABB_RELEASE_LIST").ok().filter(|list| !list.is_empty());

    if prereleases || configured.is_some() {
        return newest_from(configured.as_deref().unwrap_or(LIST), os, arch, prereleases);
    }

    // `releases/latest` finds a stable release however many release candidates followed it;
    // the list answers when it cannot, such as before the first stable release.
    latest_from(None, os, arch)
        .map(Some)
        .or_else(|error| newest_from(LIST, os, arch, false).map_err(|_| error))
}

/// The newest release on the release LINE, such as `0.2`, that publishes the host for this
/// target, for scheduled updates pinned to that line. None when the line has none yet.
pub(super) fn latest_on(prereleases: bool, line: &str) -> Result<Option<String>, Error> {
    let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
    let on = |version: &str| crate::autoupdate::pinned(version, line);

    if let Some(base) = base() {
        return latest_from(Some(&base), os, arch).map(|version| Some(version).filter(|v| on(v)));
    }

    let configured = std::env::var("KRABB_RELEASE_LIST").ok().filter(|list| !list.is_empty());

    newest_matching(configured.as_deref().unwrap_or(LIST), os, arch, prereleases, &on)
}

/// The newest release in the GitHub release list at LIST that publishes the host for this
/// target, pre-releases included with PRERELEASES; None when the list has no stable release.
fn newest_from(
    list: &str,
    os: &str,
    arch: &str,
    prereleases: bool,
) -> Result<Option<String>, Error> {
    newest_matching(list, os, arch, prereleases, &|_| true)
}

fn newest_matching(
    list: &str,
    os: &str,
    arch: &str,
    prereleases: bool,
    wanted: &dyn Fn(&str) -> bool,
) -> Result<Option<String>, Error> {
    let (target, extension) = target(os, arch).ok_or_else(|| unsupported(os, arch))?;

    let text = match local(list) {
        Some(path) => super::read_bounded(&path, LIST_LIMIT).map_err(Error::from),
        None => super::download_bounded(list, LIST_LIMIT),
    }
    .and_then(|bytes| Ok(serde_json::from_slice::<Vec<serde_json::Value>>(&bytes)?))
    .map_err(|error| {
        format!(
            "The release list is unavailable: {}\nName a version from {PAGE} with `krabb update \
             <version>`.",
            super::sentence(error.to_string())
        )
    })?;

    // Releases before 0.2 publish Krabb's archive only under its old name.
    let published = |release: &serde_json::Value, version: &str| {
        let names = [
            archive("core", version, target, extension),
            legacy_archive(version, target, extension),
        ];

        release["assets"].as_array().is_some_and(|assets| {
            assets.iter().any(|asset| names.iter().any(|name| asset["name"] == name.as_str()))
        })
    };

    let versions = text
        .iter()
        .filter(|release| release["draft"] != true)
        .filter_map(|release| {
            let version = release["tag_name"].as_str()?.strip_prefix('v')?;

            (valid_version(version) && published(release, version)).then_some(version)
        })
        .collect::<Vec<_>>();

    if versions.is_empty() {
        return Err(format!(
            "No recent release has a Krabb build for {target}.\nName a version from {PAGE} \
             with `krabb update <version>`."
        )
        .into());
    }

    Ok(versions
        .into_iter()
        .filter(|version| (prereleases || stable(version)) && wanted(version))
        .max_by(|left, right| compare(left, right))
        .map(str::to_owned))
}

/// Orders release versions; a pre-release sorts before its release.
pub(super) fn compare(left: &str, right: &str) -> std::cmp::Ordering {
    let key = |version: &str| {
        let mut parts = version.splitn(3, '.');
        let major = parts.next().and_then(|part| part.parse::<u64>().ok()).unwrap_or(0);
        let minor = parts.next().and_then(|part| part.parse::<u64>().ok()).unwrap_or(0);
        let rest = parts.next().unwrap_or("");
        let split = rest.find(['.', '-']).unwrap_or(rest.len());
        let (patch, pre) = rest.split_at(split);
        let patch = patch.parse::<u64>().unwrap_or(0);

        (major, minor, patch, pre.is_empty(), pre.trim_start_matches(['.', '-']).to_owned())
    };

    let (left, right) = (key(left), key(right));

    left.0
        .cmp(&right.0)
        .then(left.1.cmp(&right.1))
        .then(left.2.cmp(&right.2))
        .then(left.3.cmp(&right.3))
        .then_with(|| prerelease(&left.4, &right.4))
}

/// Compares pre-release identifiers field by field, numerically when both are numbers.
fn prerelease(left: &str, right: &str) -> std::cmp::Ordering {
    let mut left = left.split('.');
    let mut right = right.split('.');

    loop {
        let order = match (left.next(), right.next()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => std::cmp::Ordering::Less,
            (Some(_), None) => std::cmp::Ordering::Greater,

            (Some(a), Some(b)) => match (a.parse::<u64>(), b.parse::<u64>()) {
                (Ok(a), Ok(b)) => a.cmp(&b),
                (Ok(_), Err(_)) => std::cmp::Ordering::Less,
                (Err(_), Ok(_)) => std::cmp::Ordering::Greater,
                (Err(_), Err(_)) => a.cmp(b),
            },
        };

        if order != std::cmp::Ordering::Equal {
            return order;
        }
    }
}

/// The configured release location override, if any.
pub(super) fn base() -> Option<String> {
    std::env::var("KRABB_RELEASE_BASE").ok().filter(|value| !value.trim().is_empty())
}

fn latest_from(base: Option<&str>, os: &str, arch: &str) -> Result<String, Error> {
    let (target, extension) = target(os, arch).ok_or_else(|| unsupported(os, arch))?;

    let base = base.unwrap_or(LATEST).trim_end_matches('/');

    if !base.starts_with("https://") && !base.starts_with("file://") {
        return Err("KRABB_RELEASE_BASE is not an https:// or file:// address.\nSet \
                    `KRABB_RELEASE_BASE` to one, or remove it."
            .into());
    }

    let sums = checksums(base).map_err(|error| {
        format!("The latest release is unavailable: {}", super::sentence(error.to_string()))
    })?;

    let suffix = format!("-{target}.{extension}");

    sums.lines()
        .filter_map(|line| line.split_whitespace().nth(1))
        .map(|name| name.trim_start_matches('*'))
        .filter_map(|name| {
            name.strip_prefix("krabb-v").or_else(|| name.strip_prefix("krabb-core-v"))
        })
        .filter_map(|rest| rest.strip_suffix(&suffix))
        .filter(|version| valid_version(version))
        .max_by(|left, right| compare(left, right))
        .map(str::to_owned)
        .ok_or_else(|| {
            format!(
                "The latest release has no Krabb build for {target}.\nReport it at {}.",
                super::upgrade::ISSUES
            )
            .into()
        })
}

/// Whether a valid version is a release rather than a pre-release.
pub(super) fn stable(version: &str) -> bool {
    version.bytes().filter(|byte| *byte == b'.').count() == 2
        && version.bytes().all(|byte| byte.is_ascii_digit() || byte == b'.')
}

pub(super) fn valid_version(version: &str) -> bool {
    let digits = |value: &str| {
        !value.is_empty()
            && value.bytes().all(|b| b.is_ascii_digit())
            && value.parse::<u64>().is_ok()
    };

    let mut parts = version.splitn(3, '.');

    let (Some(major), Some(minor), Some(rest)) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };

    let split = rest.find(['.', '-']).unwrap_or(rest.len());
    let (patch, suffix) = rest.split_at(split);

    digits(major)
        && digits(minor)
        && digits(patch)
        && (suffix.is_empty()
            || suffix.len() > 1
                && suffix.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-'))
}

fn source_from(version: &str, base: Option<&str>, os: &str, arch: &str) -> Result<String, Error> {
    if !valid_version(version) {
        return Err(format!("Version {version} is not a valid release version.").into());
    }

    let (target, extension) = target(os, arch).ok_or_else(|| unsupported(os, arch))?;

    let base = base.map_or_else(|| format!("{BASE}/v{version}"), str::to_owned);
    let base = base.trim_end_matches('/');

    if !base.starts_with("https://") && !base.starts_with("file://") {
        return Err("KRABB_RELEASE_BASE is not an https:// or file:// address.\nSet \
                    `KRABB_RELEASE_BASE` to one, or remove it."
            .into());
    }

    let sums = checksums(base).map_err(|error| {
        format!(
            "Release v{version} is unavailable: {}\nCheck the version, then try again with \
             `krabb update {version}`.",
            super::sentence(error.to_string())
        )
    })?;

    // Releases before 0.2 publish Krabb's archive only under its old name.
    let names =
        [archive("core", version, target, extension), legacy_archive(version, target, extension)];

    let (archive, digest) = names
        .into_iter()
        .find_map(|name| checksum(&sums, &name).map(|digest| (name, digest)))
        .ok_or_else(|| {
            format!(
                "Release v{version} has no Krabb build for {target}.\nReport it at {}.",
                super::upgrade::ISSUES
            )
        })?;

    let file = (archive, digest);

    origin::check(version, base, &sums, std::slice::from_ref(&file))?;

    let (archive, digest) = file;

    Ok(format!("{base}/{archive}#sha256={digest}"))
}

/// The digest of Krabb's archive for each target VERSION publishes, for a lockfile.
pub(super) fn digests(
    version: &str,
    base: Option<&str>,
) -> Result<std::collections::BTreeMap<String, String>, Error> {
    let base = base.map_or_else(|| format!("{BASE}/v{version}"), str::to_owned);
    let base = base.trim_end_matches('/');

    let sums = checksums(base).map_err(|error| {
        format!(
            "Release v{version} is unavailable: {}\nOnly a published release can be locked.",
            super::sentence(error.to_string())
        )
    })?;

    let mut files = Vec::new();
    let mut digests = std::collections::BTreeMap::new();

    for (_, _, target, extension) in TARGETS {
        let names = [
            archive("core", version, target, extension),
            legacy_archive(version, target, extension),
        ];

        let found =
            names.into_iter().find_map(|name| checksum(&sums, &name).map(|digest| (name, digest)));

        if let Some((name, digest)) = found {
            digests.insert(target.to_owned(), digest.clone());
            files.push((name, digest));
        }
    }

    if digests.is_empty() {
        return Err(format!("Release v{version} lists no Krabb archives.").into());
    }

    origin::check(version, base, &sums, &files)?;

    Ok(digests)
}

/// Published targets: OS, architecture, target triple, and archive extension.
const TARGETS: [(&str, &str, &str, &str); 6] = [
    ("linux", "x86_64", "x86_64-unknown-linux-gnu", "tar.gz"),
    ("linux", "aarch64", "aarch64-unknown-linux-gnu", "tar.gz"),
    ("macos", "x86_64", "x86_64-apple-darwin", "tar.gz"),
    ("macos", "aarch64", "aarch64-apple-darwin", "tar.gz"),
    ("windows", "x86_64", "x86_64-pc-windows-msvc", "zip"),
    ("windows", "aarch64", "aarch64-pc-windows-msvc", "zip"),
];

/// Whether `target` is one of the published target triples.
pub(super) fn published(target: &str) -> bool {
    TARGETS.iter().any(|(_, _, triple, _)| *triple == target)
}

/// The target triple and archive extension published for an OS and architecture.
pub(super) fn target(os: &str, arch: &str) -> Option<(&'static str, &'static str)> {
    TARGETS
        .iter()
        .find(|(system, machine, _, _)| *system == os && *machine == arch)
        .map(|(_, _, triple, extension)| (*triple, *extension))
}

/// The local folder a `file://` release base names. On Windows `file:///D:/releases` names
/// `D:/releases`, so the slash before the drive letter is dropped.
pub(crate) fn local(base: &str) -> Option<PathBuf> {
    let path = base.strip_prefix("file://")?;

    let drive = path.strip_prefix('/').filter(|rest| {
        cfg!(windows)
            && rest.as_bytes().get(1) == Some(&b':')
            && rest.as_bytes()[0].is_ascii_alphabetic()
    });

    Some(PathBuf::from(drive.unwrap_or(path)))
}

fn checksums(base: &str) -> Result<String, Error> {
    if let Some(path) = local(base) {
        return read(&path.join(SUMS));
    }

    Ok(String::from_utf8(super::download_bounded(&format!("{base}/{SUMS}"), SUMS_LIMIT)?)?)
}

fn read(path: &Path) -> Result<String, Error> {
    let bytes = super::read_bounded(path, SUMS_LIMIT)
        .map_err(|_| "The release checksum list is unreadable or exceeds the size limit.")?;

    Ok(String::from_utf8(bytes)?)
}

fn checksum(sums: &str, archive: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let mut fields = line.split_whitespace();
        let digest = fields.next()?;
        let name = fields.next()?;

        (name.trim_start_matches('*') == archive
            && digest.len() == 64
            && digest.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| digest.to_ascii_lowercase())
    })
}

/// Where to build Krabb for a platform without official releases.
const SOURCE: &str =
    "https://github.com/krabblab/krabb/blob/main/krabb-docs/workflows.md#local-development";

fn unsupported(os: &str, arch: &str) -> String {
    format!(
        "Official releases are not published for {os} ({arch}).\nBuild Krabb from source as {SOURCE} \
         describes."
    )
}

#[cfg(test)]
mod tests;
