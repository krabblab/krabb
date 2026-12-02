//! The release channel an installation follows: stable, unstable, or edge.
//!
//! The installer records the channel beside the binaries, so it belongs to the installation and
//! survives updates, which replace only the binaries. An installation from before the record
//! follows the channel its version implies. Channels never mix: stable and unstable switch
//! between each other with `krabb update`, while edge, which builds from a clone, is left only by
//! reinstalling.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::*;

/// The record's file name beside the binaries.
const FILE: &str = ".krabb-channel.json";

const LIMIT: u64 = 64 * 1024;

const INSTALL_SH: &str = "https://raw.githubusercontent.com/krabblab/krabb/main/install.sh";
const INSTALL_PS1: &str = "https://raw.githubusercontent.com/krabblab/krabb/main/install.ps1";
const UNINSTALL_SH: &str = "https://raw.githubusercontent.com/krabblab/krabb/main/uninstall.sh";
const UNINSTALL_PS1: &str = "https://raw.githubusercontent.com/krabblab/krabb/main/uninstall.ps1";

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Channel {
    /// Stable releases only.
    Stable,
    /// The newest release, release candidate or stable.
    Unstable,
    /// Local builds of a branch of the repository, never published.
    Edge,
}

impl Channel {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Unstable => "unstable",
            Self::Edge => "edge",
        }
    }

    /// Whether the channel takes pre-releases of Krabb and of its official plugins.
    pub(crate) fn prereleases(self) -> bool {
        self != Self::Stable
    }
}

/// What the installation follows: its channel and, on edge, the branch it builds.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub(crate) struct Record {
    pub channel: Channel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

impl Record {
    /// The channel a version implies, for an installation from before channels were recorded.
    pub(crate) fn implied(version: &str) -> Self {
        let channel = if releases::stable(version) { Channel::Stable } else { Channel::Unstable };

        Self { channel, branch: None }
    }
}

/// How Krabb names the channel after its version, with the branch an edge installation follows.
pub(crate) fn described(channel: &str, branch: Option<&str>) -> String {
    match branch {
        Some(branch) => format!("on {channel} ({branch})"),
        None => format!("on {channel}"),
    }
}

/// Where the installation whose binaries are in FOLDER records its channel.
pub(crate) fn path_in(folder: &Path) -> PathBuf {
    folder.join(FILE)
}

/// Where this installation records its channel.
pub(crate) fn path() -> std::io::Result<PathBuf> {
    let executable = std::env::current_exe()?;
    let folder = executable.parent().unwrap_or(Path::new("."));

    Ok(path_in(folder))
}

/// The channel recorded at PATH, or the one VERSION implies when there is none.
pub(crate) fn read_at(path: &Path, version: &str) -> Result<Record, PluginError> {
    let bytes = match read_bounded(path, LIMIT) {
        Ok(bytes) => bytes,

        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Record::implied(version));
        }

        Err(error) => return Err(error.into()),
    };

    let record: Record = serde_json::from_slice(&bytes).map_err(|_| {
        format!(
            "The channel record at {} is invalid, so Krabb cannot tell which releases to follow.\n\
             Reinstall Krabb to record it again.",
            path.display()
        )
    })?;

    let branch = record.branch.as_deref();

    if (record.channel == Channel::Edge) != branch.is_some_and(valid_branch) {
        return Err(format!(
            "The channel record at {} names no valid branch for edge.\nReinstall Krabb to record \
             it again.",
            path.display()
        )
        .into());
    }

    Ok(record)
}

/// This installation's channel.
pub(crate) fn current() -> Result<Record, PluginError> {
    read_at(&path()?, VERSION)
}

/// Whether this installation takes pre-releases of Krabb and its official plugins. A broken
/// record falls back to what the version implies, since `krabb update` reports it.
pub(crate) fn prereleases() -> bool {
    current().map_or_else(|_| !releases::stable(VERSION), |record| record.channel.prereleases())
}

/// Records RECORD for this installation, readable like the binaries beside it, since a system
/// service reads it too.
pub(crate) fn save(record: &Record) -> Result<(), PluginError> {
    let path = path()?;

    krabb_file::save(&path, serde_json::to_vec_pretty(record)?)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))?;
    }

    Ok(())
}

/// Whether NAME can be a Git branch Krabb fetches: plain path segments without option or range
/// syntax.
pub(crate) fn valid_branch(name: &str) -> bool {
    let allowed = |byte: u8| byte.is_ascii_alphanumeric() || b"-_./".contains(&byte);

    !name.is_empty()
        && name.len() <= 200
        && !name.starts_with(['-', '/', '.'])
        && !name.ends_with(['/', '.'])
        && !name.contains("..")
        && !name.contains("//")
        && !name.ends_with(".lock")
        && name.bytes().all(allowed)
}

/// The commands that uninstall Krabb and install it again with ENVIRONMENT, the variables the
/// installer reads, keeping the home.
pub(crate) fn reinstall(environment: &[(&str, &str)]) -> String {
    let (uninstall, install) = if cfg!(windows) {
        let variables = environment
            .iter()
            .map(|(name, value)| format!("$env:{name}='{value}'; "))
            .collect::<String>();

        (format!("irm {UNINSTALL_PS1} | iex"), format!("{variables}irm {INSTALL_PS1} | iex"))
    } else {
        let variables =
            environment.iter().map(|(name, value)| format!("{name}={value} ")).collect::<String>();

        (
            format!("curl -fsSL {UNINSTALL_SH} | sh"),
            format!("curl -fsSL {INSTALL_SH} | {variables}sh"),
        )
    };

    format!(
        "Reinstall Krabb, which keeps your home: uninstall it with `{uninstall}`, then install \
         it with `{install}`."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_installation_without_a_record_follows_the_channel_its_version_implies() {
        let folder = crate::archive::temp("krabb-channel").unwrap();
        let path = path_in(&folder);

        assert_eq!(read_at(&path, "0.1.0").unwrap().channel, Channel::Stable);
        assert_eq!(read_at(&path, "0.1.0-rc.9").unwrap().channel, Channel::Unstable);

        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_recorded_channel_wins_over_the_version() {
        let folder = crate::archive::temp("krabb-channel").unwrap();
        let path = path_in(&folder);

        std::fs::write(&path, r#"{"channel":"stable"}"#).unwrap();

        assert_eq!(read_at(&path, "0.1.1-rc.2").unwrap().channel, Channel::Stable);

        std::fs::write(&path, r#"{"channel":"edge","branch":"feature/approvals"}"#).unwrap();

        let record = read_at(&path, "0.1.0").unwrap();

        assert_eq!(record.channel, Channel::Edge);
        assert_eq!(record.branch.as_deref(), Some("feature/approvals"));

        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_broken_record_asks_for_a_reinstall() {
        let folder = crate::archive::temp("krabb-channel").unwrap();
        let path = path_in(&folder);

        for text in ["nope", r#"{"channel":"nightly"}"#, r#"{"channel":"edge"}"#] {
            std::fs::write(&path, text).unwrap();

            let error = read_at(&path, "0.1.0").unwrap_err().to_string();

            assert!(error.contains("Reinstall Krabb"), "{text}: {error}");
        }

        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn only_plain_branch_names_are_fetched() {
        for name in ["main", "feature/approvals", "fix-481", "release_0.1"] {
            assert!(valid_branch(name), "{name}");
        }

        for name in
            ["", "-x", "--upload-pack=x", "a..b", "a b", "a/", "/a", "a.lock", "a//b", "HEAD~1"]
        {
            assert!(!valid_branch(name), "{name}");
        }
    }

    #[test]
    fn the_channel_follows_the_version_with_an_edge_branch() {
        assert_eq!(described("unstable", None), "on unstable");
        assert_eq!(described("edge", Some("main")), "on edge (main)");
    }

    #[test]
    fn the_reinstall_commands_carry_the_installer_variables() {
        let text = reinstall(&[("KRABB_CHANNEL", "unstable")]);

        assert!(text.contains("keeps your home"));
        assert!(text.contains("KRABB_CHANNEL"));
        assert!(text.contains("unstable"));
        assert!(text.contains("uninstall"));
    }
}
