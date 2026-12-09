//! The release channel an installation follows: stable and unstable take published releases,
//! while mainline and next build the `main` and `next` branches on this machine.
//!
//! The installer records the channel beside the binaries, so it belongs to the installation and
//! survives updates, which replace only the binaries. An installation from before the record
//! follows the channel its version implies. Channels never mix: stable and unstable switch
//! between each other with `krabb update`, while mainline and next, which build from a clone, are
//! left only by reinstalling. The retired edge channel reads as mainline or next by its branch.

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Channel {
    /// Stable releases only.
    Stable,
    /// The newest release, release candidate or stable.
    Unstable,
    /// Builds of `main`, the current release line, made on this machine.
    Mainline,
    /// Builds of `next`, the coming release, made on this machine.
    Next,
}

impl Channel {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Unstable => "unstable",
            Self::Mainline => "mainline",
            Self::Next => "next",
        }
    }

    /// The channel NAME means. The retired edge channel built any branch, so it reads by
    /// BRANCH: `main` as mainline and `next` as next; any other branch has no channel now.
    pub(crate) fn named(name: &str, branch: Option<&str>) -> Option<Self> {
        match (name, branch) {
            ("stable", None) => Some(Self::Stable),
            ("unstable", None) => Some(Self::Unstable),
            ("mainline", None) | ("edge", Some("main")) => Some(Self::Mainline),
            ("next", None) | ("edge", Some("next")) => Some(Self::Next),
            _ => None,
        }
    }

    /// The branch a channel builds on this machine; published channels build none.
    pub(crate) fn branch(self) -> Option<&'static str> {
        match self {
            Self::Mainline => Some("main"),
            Self::Next => Some("next"),
            Self::Stable | Self::Unstable => None,
        }
    }

    /// Whether Krabb builds this channel from a clone instead of downloading releases.
    pub(crate) fn local(self) -> bool {
        self.branch().is_some()
    }

    /// Whether the channel takes pre-releases of Krabb and of its official plugins.
    pub(crate) fn prereleases(self) -> bool {
        self != Self::Stable
    }
}

impl Serialize for Channel {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

/// What the installation follows. Records from the edge channel also hold its branch, which
/// only reading needs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Record {
    pub channel: Channel,
}

/// A record as saved, before its channel is read.
#[derive(Deserialize)]
struct Saved {
    channel: String,
    #[serde(default)]
    branch: Option<String>,
}

impl Record {
    /// The channel a version implies, for an installation from before channels were recorded.
    pub(crate) fn implied(version: &str) -> Self {
        let channel = if releases::stable(version) { Channel::Stable } else { Channel::Unstable };

        Self { channel }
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

    let invalid = || {
        format!(
            "The channel record at {} is invalid, so Krabb cannot tell which releases to follow.\n{}",
            path.display(),
            reinstall(&[])
        )
    };

    let saved: Saved = serde_json::from_slice(&bytes).map_err(|_| invalid())?;

    if let Some(channel) = Channel::named(&saved.channel, saved.branch.as_deref()) {
        return Ok(Record { channel });
    }

    // Edge built any branch; only main and next have a channel now.
    match (saved.channel.as_str(), saved.branch) {
        ("edge", Some(branch)) => Err(format!(
            "Krabb follows the retired edge channel on {branch}. Builds from source now follow \
             main, as mainline, or next.\n{}",
            reinstall(&[("KRABB_CHANNEL", "mainline")])
        )
        .into()),
        _ => Err(invalid().into()),
    }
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

        std::fs::write(&path, r#"{"channel":"next"}"#).unwrap();

        assert_eq!(read_at(&path, "0.1.0").unwrap().channel, Channel::Next);

        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn an_edge_record_on_main_or_next_reads_as_mainline_or_next() {
        let folder = crate::archive::temp("krabb-channel").unwrap();
        let path = path_in(&folder);

        std::fs::write(&path, r#"{"channel":"edge","branch":"main"}"#).unwrap();

        assert_eq!(read_at(&path, "0.1.0").unwrap().channel, Channel::Mainline);

        std::fs::write(&path, r#"{"channel":"edge","branch":"next"}"#).unwrap();

        assert_eq!(read_at(&path, "0.1.0").unwrap().channel, Channel::Next);

        // Any other branch has no channel now, so it is told how to reinstall.
        std::fs::write(&path, r#"{"channel":"edge","branch":"feature/approvals"}"#).unwrap();

        let error = read_at(&path, "0.1.0").unwrap_err().to_string();

        assert!(error.contains("retired edge channel on feature/approvals"), "{error}");
        assert!(
            error.contains("KRABB_CHANNEL=mainline") || error.contains("'mainline'"),
            "{error}"
        );

        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_broken_record_asks_for_a_reinstall() {
        let folder = crate::archive::temp("krabb-channel").unwrap();
        let path = path_in(&folder);

        for text in [
            "nope",
            r#"{"channel":"nightly"}"#,
            r#"{"channel":"edge"}"#,
            r#"{"channel":"next","branch":"next"}"#,
        ] {
            std::fs::write(&path, text).unwrap();

            let error = read_at(&path, "0.1.0").unwrap_err().to_string();

            assert!(error.contains("Reinstall Krabb"), "{text}: {error}");
        }

        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn source_channels_build_their_branch_and_published_ones_none() {
        assert_eq!(Channel::Mainline.branch(), Some("main"));
        assert_eq!(Channel::Next.branch(), Some("next"));
        assert_eq!(Channel::Stable.branch(), None);
        assert!(!Channel::Unstable.local());
        assert_eq!(
            serde_json::to_string(&Record { channel: Channel::Mainline }).unwrap(),
            r#"{"channel":"mainline"}"#
        );
    }

    #[test]
    fn the_edge_channel_names_only_main_and_next() {
        assert_eq!(Channel::named("edge", Some("main")), Some(Channel::Mainline));
        assert_eq!(Channel::named("edge", Some("next")), Some(Channel::Next));
        assert_eq!(Channel::named("edge", Some("feature")), None);
        assert_eq!(Channel::named("edge", None), None);
        assert_eq!(Channel::named("mainline", Some("main")), None);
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
