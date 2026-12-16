//! The release channel an installation follows: stable and unstable take published releases,
//! while main and next build the `main` and `next` branches on this machine.
//!
//! The installer records the channel beside the binaries, so it belongs to the installation and
//! survives updates, which replace only the binaries. An installation from before the record
//! follows the channel its version implies. Channels never mix: stable and unstable switch
//! between each other with `krabb update`, while main and next, which build from a clone, are
//! left only by reinstalling. The retired edge channel reads as main or next by its branch, and
//! main's old name, mainline, still reads as main.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::*;

/// The record's file name beside the binaries.
const FILE: &str = ".krabb-channel.json";

const LIMIT: u64 = 64 * 1024;

const INSTALL_SH: &str = "https://krabb.sh/install.sh";
const INSTALL_PS1: &str = "https://krabb.sh/install.ps1";
const UNINSTALL_SH: &str = "https://krabb.sh/uninstall.sh";
const UNINSTALL_PS1: &str = "https://krabb.sh/uninstall.ps1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Channel {
    /// Stable releases only.
    Stable,
    /// The newest release, release candidate or stable.
    Unstable,
    /// Builds of `main`, the current release line, made on this machine.
    Main,
    /// Builds of `next`, the coming release, made on this machine.
    Next,
}

impl Channel {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Unstable => "unstable",
            Self::Main => "main",
            Self::Next => "next",
        }
    }

    /// The channel NAME means. The retired edge channel built any branch, so it reads by
    /// BRANCH: `main` as main and `next` as next; any other branch has no channel now.
    pub(crate) fn named(name: &str, branch: Option<&str>) -> Option<Self> {
        #[allow(deprecated)]
        let name = renamed(name);

        match (name, branch) {
            ("stable", None) => Some(Self::Stable),
            ("unstable", None) => Some(Self::Unstable),
            ("main", None) | ("edge", Some("main")) => Some(Self::Main),
            ("next", None) | ("edge", Some("next")) => Some(Self::Next),
            _ => None,
        }
    }

    /// The branch a channel builds on this machine; published channels build none.
    pub(crate) fn branch(self) -> Option<&'static str> {
        match self {
            Self::Main => Some("main"),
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

/// The current name of a channel NAME names. Main was called mainline until 0.2.
#[deprecated(since = "0.2.0", note = "the mainline channel is called main")]
fn renamed(name: &str) -> &str {
    if name == "mainline" { "main" } else { name }
}

krabb_bridge::bridge!("The `mainline` channel name", removed_in: "0.3.0");

impl Serialize for Channel {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

/// What the installation follows. Records from the edge channel also hold its branch, which
/// only reading needs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Record {
    #[serde(serialize_with = "recorded")]
    pub channel: Channel,
    /// The repository main and next build from, when it is not the official one, such as a
    /// fork or a private mirror.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
}

/// Main under the name Krabb 0.1 reads, so a rollback to a 0.1 build still reads the record
/// this version saved. Reading takes both names; 0.3 saves `main` with the mainline bridge gone.
fn recorded<S: serde::Serializer>(channel: &Channel, serializer: S) -> Result<S::Ok, S::Error> {
    match channel {
        Channel::Main => serializer.serialize_str("mainline"),
        channel => channel.serialize(serializer),
    }
}

/// A record as saved, before its channel is read.
#[derive(Deserialize)]
struct Saved {
    channel: String,
    #[serde(default)]
    branch: Option<String>,
    #[serde(default)]
    repository: Option<String>,
}

impl Record {
    /// The channel a version implies, for an installation from before channels were recorded.
    pub(crate) fn implied(version: &str) -> Self {
        let channel = if releases::stable(version) { Channel::Stable } else { Channel::Unstable };

        Self { channel, repository: None }
    }

    /// The repository this installation builds from.
    pub(crate) fn repository(&self) -> &str {
        self.repository.as_deref().unwrap_or(crate::branch::REPOSITORY)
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

    if saved.repository.as_deref().is_some_and(|repository| !valid_repository(repository)) {
        return Err(invalid().into());
    }

    if let Some(channel) = Channel::named(&saved.channel, saved.branch.as_deref()) {
        return Ok(Record { channel, repository: saved.repository });
    }

    // Edge built any branch; only main and next have a channel now.
    match (saved.channel.as_str(), saved.branch) {
        ("edge", Some(branch)) => Err(format!(
            "Krabb follows the retired edge channel on {branch}. Builds from source now follow \
             main or next.\n{}",
            reinstall(&[("KRABB_CHANNEL", "main")])
        )
        .into()),
        _ => Err(invalid().into()),
    }
}

/// Whether REPOSITORY is an address Git can clone that cannot be read as an option: an
/// https://, ssh://, or file:// URL, an scp-style `user@host:path`, or an absolute path.
pub(crate) fn valid_repository(repository: &str) -> bool {
    let schemes = ["https://", "ssh://", "file://"];
    let scp = repository
        .split_once(':')
        .is_some_and(|(host, path)| host.contains('@') && !host.contains('/') && !path.is_empty());

    // A credential would be saved in the record and printed by `krabb version` and status. Git
    // hosts take a bare token as an https user, and a credential helper supplies both, so https
    // takes no user at all; ssh names one without a password.
    let credential = |scheme: &str, refused: fn(&str) -> bool| {
        repository.strip_prefix(scheme).is_some_and(|rest| {
            let authority = rest.split('/').next().unwrap_or_default();

            authority.rsplit_once('@').is_some_and(|(user, _)| refused(user))
        })
    };

    !credential("https://", |_| true)
        && !credential("ssh://", |user| user.contains(':'))
        && !repository.starts_with('-')
        && !repository.chars().any(char::is_control)
        && (schemes.iter().any(|scheme| repository.starts_with(scheme))
            || scp
            || Path::new(repository).is_absolute())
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
    fn an_edge_record_on_main_or_next_reads_as_main_or_next() {
        let folder = crate::archive::temp("krabb-channel").unwrap();
        let path = path_in(&folder);

        std::fs::write(&path, r#"{"channel":"edge","branch":"main"}"#).unwrap();

        assert_eq!(read_at(&path, "0.1.0").unwrap().channel, Channel::Main);

        std::fs::write(&path, r#"{"channel":"edge","branch":"next"}"#).unwrap();

        assert_eq!(read_at(&path, "0.1.0").unwrap().channel, Channel::Next);

        // Any other branch has no channel now, so it is told how to reinstall.
        std::fs::write(&path, r#"{"channel":"edge","branch":"feature/approvals"}"#).unwrap();

        let error = read_at(&path, "0.1.0").unwrap_err().to_string();

        assert!(error.contains("retired edge channel on feature/approvals"), "{error}");
        assert!(error.contains("KRABB_CHANNEL=main") || error.contains("'main'"), "{error}");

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
        assert_eq!(Channel::Main.branch(), Some("main"));
        assert_eq!(Channel::Next.branch(), Some("next"));
        assert_eq!(Channel::Stable.branch(), None);
        assert!(!Channel::Unstable.local());
        assert_eq!(
            serde_json::to_string(&Record { channel: Channel::Next, repository: None }).unwrap(),
            r#"{"channel":"next"}"#
        );
    }

    #[test]
    fn the_edge_channel_names_only_main_and_next() {
        assert_eq!(Channel::named("edge", Some("main")), Some(Channel::Main));
        assert_eq!(Channel::named("edge", Some("next")), Some(Channel::Next));
        assert_eq!(Channel::named("edge", Some("feature")), None);
        assert_eq!(Channel::named("edge", None), None);
        assert_eq!(Channel::named("mainline", Some("main")), None);
    }

    #[test]
    fn main_is_saved_under_the_name_krabb_0_1_reads() {
        let folder = crate::archive::temp("krabb-channel").unwrap();
        let path = path_in(&folder);

        std::fs::write(&path, r#"{"channel":"mainline"}"#).unwrap();

        assert_eq!(read_at(&path, "0.1.0").unwrap().channel, Channel::Main);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), r#"{"channel":"mainline"}"#);
        assert_eq!(Channel::named("mainline", None), Some(Channel::Main));

        let record = Record { channel: Channel::Main, repository: None };

        assert_eq!(serde_json::to_string(&record).unwrap(), r#"{"channel":"mainline"}"#);
        assert_eq!(serde_json::to_string(&Channel::Main).unwrap(), r#""main""#);

        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_custom_repository_is_recorded_and_checked() {
        let folder = crate::archive::temp("krabb-channel-repository").unwrap();
        let path = path_in(&folder);
        let fork = "https://example.com/someone/krabb";

        std::fs::write(&path, format!(r#"{{"channel":"next","repository":"{fork}"}}"#)).unwrap();

        let record = read_at(&path, "0.2.0").unwrap();

        assert_eq!(record.repository(), fork);

        assert_eq!(
            serde_json::to_value(&record).unwrap(),
            serde_json::json!({ "channel": "next", "repository": fork })
        );

        std::fs::write(&path, r#"{"channel":"next","repository":"--upload-pack=x"}"#).unwrap();

        assert!(read_at(&path, "0.2.0").unwrap_err().to_string().contains("is invalid"));
        assert_eq!(Record::implied("0.2.0").repository(), crate::branch::REPOSITORY);

        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn repositories_are_addresses_git_cannot_read_as_options() {
        for valid in [
            "https://github.com/someone/krabb",
            "ssh://git@example.com/krabb.git",
            "ssh://git@example.com:2222/krabb.git",
            "git@github.com:someone/krabb.git",
            "file:///srv/krabb",
        ] {
            assert!(valid_repository(valid), "{valid}");
        }

        for invalid in [
            "-u",
            "ext::sh -c x",
            "http://example.com/krabb",
            "relative/path",
            "",
            "https://someone:token@github.com/someone/krabb",
            "https://ghp_token@github.com/someone/krabb",
            "ssh://git:secret@example.com/krabb.git",
            "ssh://a@b:c@example.com/krabb.git",
        ] {
            assert!(!valid_repository(invalid), "{invalid}");
        }

        assert!(valid_repository(&std::env::temp_dir().join("krabb").to_string_lossy()));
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
