//! Main and next: Krabb built on this machine from the `main` or `next` branch, never
//! published.
//!
//! Such an installation keeps a clone of the repository in its cache folder and builds Krabb and
//! the official plugins from the same commit, so they always match. It only moves forward along
//! its branch, and it never mixes with the published channels.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::*;

/// The repository branch builds come from, unless the installation records another.
pub(crate) const REPOSITORY: &str = "https://github.com/krabblab/krabb";

/// How an installed plugin records that a branch build makes it.
const SCHEME: &str = "branch:";

/// How the retired edge channel recorded the same, still read from older locks.
const EDGE_SCHEME: &str = "edge:";

/// A commit built into Krabb and the plugins it needs, ready to stage.
pub(crate) struct Build {
    /// The full commit the build came from.
    pub commit: String,
    pub version: String,
    pub krabb: PathBuf,
    pub daemon: PathBuf,
    /// The Windows logon task's launcher; absent elsewhere and in commits from before it.
    pub launcher: Option<PathBuf>,
    /// Each official plugin's folder, laid out as a release archive unpacks.
    pub plugins: Vec<(String, PathBuf)>,
    /// Installed plugins this commit does not have, which stay as they are.
    pub missing: Vec<String>,
}

/// Where branch builds keep their clone and their build output.
struct Folders {
    clone: PathBuf,
    target: PathBuf,
}

fn folders(root: &Path) -> Folders {
    let folder = krabb_file::Layout::of(root).cache().join("branch");

    Folders { clone: folder.join("source"), target: folder.join("target") }
}

/// Takes over the folder the retired edge channel kept its clone in, which saves a fresh clone
/// and build. When it cannot move, it goes instead, since a fresh clone takes its place and its
/// build output alone can be gigabytes. Both only save time or space, so a folder still locked,
/// such as by a scan on Windows, never stops the update; a later one tries again.
fn take_over(root: &Path) {
    let cache = krabb_file::Layout::of(root).cache().to_path_buf();
    let retired = cache.join("edge");

    if !retired.is_dir() {
        return;
    }

    if !cache.join("branch").exists() && std::fs::rename(&retired, cache.join("branch")).is_ok() {
        return;
    }

    let _ = std::fs::remove_dir_all(&retired);
}

/// Whether this installation builds a branch: main or next.
pub(crate) fn current() -> bool {
    crate::channel::current().is_ok_and(|record| record.channel.local())
}

/// The source a branch installation records for the official plugin ID.
pub(crate) fn source(id: &str) -> String {
    format!("{SCHEME}{id}")
}

/// The plugin a branch source names, in its current or retired edge form.
pub(crate) fn plugin(source: &str) -> Option<&str> {
    source.strip_prefix(SCHEME).or_else(|| source.strip_prefix(EDGE_SCHEME)).filter(|id| valid(id))
}

/// Why a branch installation cannot switch, with the commands that reinstall it.
pub(crate) fn leaving(record: &crate::channel::Record) -> String {
    let channel = record.channel.as_str();

    format!(
        "Krabb follows the {channel} channel, which builds from source, and it never moves to \
         another channel by itself.\nTo leave it, reinstall Krabb with KRABB_CHANNEL set to \
         stable, unstable, main, or next.\n{}",
        crate::channel::reinstall(&[("KRABB_CHANNEL", "stable")])
    )
}

/// Why adopting CHANNEL over the RECORDED one is refused, if it is. An installer records the
/// channel of a fresh installation, so the hidden command never moves an existing one between
/// published releases and source builds, nor a source build between main and next, which are
/// different release lines.
fn refusal(
    recorded: Option<&crate::channel::Record>,
    channel: crate::channel::Channel,
    clone: bool,
) -> Option<String> {
    if !channel.local() && clone {
        return Some("Only main and next keep a clone.".to_string());
    }

    let recorded = recorded?;

    if !channel.local() {
        return recorded.channel.local().then(|| leaving(recorded));
    }

    if !recorded.channel.local() {
        return Some(format!(
            "{} installs only where Krabb is not, so uninstall Krabb first.",
            channel.as_str()
        ));
    }

    (recorded.channel != channel).then(|| leaving(recorded))
}

/// The diverged-branch refusal for CHANNEL's BRANCH, with the commands that reinstall from it.
pub(crate) fn diverged(channel: crate::channel::Channel, branch: &str) -> String {
    format!(
        "The newest commit on {branch} does not build on the installed one, as after a rebase or \
         a force push, and {} only moves forward.\nReinstall Krabb from {branch} to follow it \
         again.\n{}",
        channel.as_str(),
        crate::channel::reinstall(&[("KRABB_CHANNEL", channel.as_str())])
    )
}

/// Refuses branch builds on a system install, whose cache folder belongs to the service account:
/// root would run Git and Cargo inside a tree that account controls.
fn allowed() -> Result<(), PluginError> {
    if krabb_file::system() {
        return Err("Main and next build as the person who runs them, so they are not \
                    available for a system install; install Krabb for yourself to use them."
            .into());
    }

    Ok(())
}

/// Records the channel an installer installed. A main or next installer also hands over the
/// clone it built from, which Krabb keeps for its updates and plugins.
pub(crate) fn adopt(
    root: &Path,
    channel: crate::channel::Channel,
    clone: Option<&Path>,
) -> Result<(), PluginError> {
    use crate::channel::Record;

    let recorded = crate::channel::path()?.is_file().then(crate::channel::current).transpose()?;

    if let Some(reason) = refusal(recorded.as_ref(), channel, clone.is_some()) {
        return Err(reason.into());
    }

    if !channel.local() {
        return crate::channel::save(&Record { channel, repository: None });
    }

    allowed()?;
    take_over(root);

    let Some(clone) = clone else {
        return Err(format!("{} needs the clone it was built from.", channel.as_str()).into());
    };

    let Folders { clone: kept, target } = folders(root);

    // The same folder under another spelling must not be removed as the old clone.
    let clone = std::fs::canonicalize(clone)
        .map_err(|_| format!("{} is not a clone of the repository.", clone.display()))?;

    let same = std::fs::canonicalize(&kept).is_ok_and(|kept| kept == clone);
    let repository = cloned_from(&clone)?;

    if !same {
        keep(&clone, &kept, repository.as_deref().unwrap_or(REPOSITORY))?;
    }

    // The installer built inside its clone; Krabb builds beside it, so later builds reuse that.
    let built = kept.join("target");

    if built.is_dir() {
        krabb_migrations::recovery::remove(&target)?;

        if std::fs::rename(&built, &target).is_err() {
            krabb_migrations::recovery::remove(&built)?;
        }
    }

    crate::channel::save(&Record { channel, repository })
}

/// The repository the installer cloned CLONE from, or None for the official one. It is read
/// once, here: updates fetch from the recorded address, never from the clone's remote.
fn cloned_from(clone: &Path) -> Result<Option<String>, PluginError> {
    let origin = git(Some(clone), &["remote", "get-url", "origin"])?;

    if !crate::channel::valid_repository(&origin) {
        return Err(format!("{origin} is not a repository address Krabb can follow.").into());
    }

    let official = |address: &str| {
        address.trim_end_matches('/').trim_end_matches(".git").eq_ignore_ascii_case(REPOSITORY)
    };

    Ok((!official(&origin)).then_some(origin))
}

/// Moves the installer's clone to KEPT, replacing an older one; build output stays behind when
/// the folders sit on different drives, since a later build recreates it.
fn keep(clone: &Path, kept: &Path, repository: &str) -> Result<(), PluginError> {
    if !clone.join(".git").is_dir() {
        return Err(format!("{} is not a clone of the repository.", clone.display()).into());
    }

    if let Some(parent) = kept.parent() {
        std::fs::create_dir_all(parent)?;
    }

    krabb_migrations::recovery::remove(kept)?;

    if std::fs::rename(clone, kept).is_ok() {
        return Ok(());
    }

    // Across drives a copy of a partial clone would lose where its missing objects come from,
    // so a fresh partial clone of the repository takes its place.
    git(
        None,
        &[
            "clone",
            "--quiet",
            "--filter=blob:none",
            "--no-checkout",
            "--",
            repository,
            &path_text(kept)?,
        ],
    )?;

    Ok(())
}

/// Says what a branch build needs that this machine lacks.
pub(crate) fn tools() -> Result<(), PluginError> {
    let present = |program: &str| {
        Command::new(program)
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    };

    let missing = [("git", "Git"), ("cargo", "the Rust toolchain from https://rustup.rs")]
        .into_iter()
        .filter(|(program, _)| !present(program))
        .map(|(_, name)| name)
        .collect::<Vec<_>>();

    if missing.is_empty() {
        return Ok(());
    }

    Err(format!(
        "Main and next build Krabb on this machine, which needs {}.\nInstall it, then try \
         again.",
        missing.join(" and ")
    )
    .into())
}

/// Fetches BRANCH into the clone, making the clone first if the cache lost it, and returns the
/// branch's newest commit.
pub(crate) fn fetch(root: &Path, branch: &str) -> Result<String, PluginError> {
    allowed()?;
    take_over(root);

    let clone = folders(root).clone;
    let record = crate::channel::current()?;
    let repository = record.repository();

    if !clone.join(".git").is_dir() {
        krabb_migrations::recovery::remove(&clone)?;

        if let Some(parent) = clone.parent() {
            std::fs::create_dir_all(parent)?;
        }

        git(
            None,
            &[
                "clone",
                "--quiet",
                "--filter=blob:none",
                "--no-checkout",
                "--",
                repository,
                &path_text(&clone)?,
            ],
        )?;
    }

    let refspec = format!("+refs/heads/{branch}:refs/remotes/origin/{branch}");

    // The recorded repository by address, whatever remote the clone holds.
    git(Some(&clone), &["fetch", "--quiet", "--filter=blob:none", "--", repository, &refspec])
        .map_err(|error| format!("Could not fetch {branch}: {}", sentence(error.to_string())))?;

    resolve(&clone, &format!("refs/remotes/origin/{branch}"))
}

/// Whether TARGET builds on INSTALLED, both commits of the clone.
pub(crate) fn forward(root: &Path, installed: &str, target: &str) -> Result<bool, PluginError> {
    let clone = folders(root).clone;

    // A commit the branch no longer holds, as after a force push, is one it moved away from.
    let Ok(installed) = resolve(&clone, installed) else {
        return Ok(false);
    };

    let status = Command::new("git")
        .arg("-C")
        .arg(&clone)
        .args(["merge-base", "--is-ancestor", &installed, target])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;

    match status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err("Git could not compare the installed commit with the branch.".into()),
    }
}

/// The full commit REVISION names in CLONE.
fn resolve(clone: &Path, revision: &str) -> Result<String, PluginError> {
    let commit =
        git(Some(clone), &["rev-parse", "--verify", "--quiet", &format!("{revision}^{{commit}}")])
            .map_err(|_| format!("The clone has no commit {revision}."))?;

    Ok(commit)
}

/// Builds Krabb and the official plugins IDS at COMMIT.
pub(crate) fn build(root: &Path, commit: &str, ids: &[String]) -> Result<Build, PluginError> {
    let Folders { clone, target } = folders(root);

    git(Some(&clone), &["checkout", "--quiet", "--force", "--detach", commit])?;

    let version = workspace_version(&clone)?;
    // A plugin this commit lacks, such as one added to main after the branch began, stays as
    // it is installed rather than stopping the update.
    let mut manifests = Vec::new();
    let mut missing = Vec::new();

    for id in ids {
        match manifest(&clone, id) {
            Ok(manifest) => manifests.push((id.clone(), manifest)),
            Err(_) => missing.push(id.clone()),
        }
    }

    let mut packages = vec!["krabb".to_owned(), "krabb-daemon".to_owned()];

    packages.extend(manifests.iter().map(|(id, _)| format!("krabb-plugin-{id}")));

    compile(&clone, &target, commit, &packages)?;

    let release = target.join("release");
    let binary = |name: &str| release.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));

    let mut plugins = Vec::new();

    for (id, manifest) in manifests {
        let folder = target.join("plugins").join(&id);
        let binary = release.join(plugin_name(&id));

        lay_out(&clone, &binary, &manifest, commit, &folder)?;
        plugins.push((id, folder));
    }

    Ok(Build {
        commit: commit.to_owned(),
        version,
        krabb: binary("krabb"),
        daemon: binary("krabb-daemon"),
        launcher: Some(binary("krabb-launcher")).filter(|path| cfg!(windows) && path.is_file()),
        plugins,
        missing,
    })
}

/// Builds the official plugin ID at the commit this Krabb came from, for `krabb plugin install`.
/// Krabb itself builds again too, which Cargo finishes at once for the commit it already built.
pub(crate) fn resolve_plugin(root: &Path, id: &str) -> Result<SourceRoot, PluginError> {
    allowed()?;

    let channel = crate::channel::current()?.channel;

    let Some(branch) = channel.branch() else {
        return Err("Only a main or next installation builds plugins from its clone.".into());
    };

    let Some(commit) = crate::commit() else {
        return Err(format!(
            "This build records no commit, so reinstall Krabb from {}.",
            channel.as_str()
        )
        .into());
    };

    tools()?;

    // An update checks out and builds in the same clone, so the two never overlap.
    let _update = lock_at(root, ".update.lock").map_err(|error| -> PluginError {
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            "A Krabb update is running, so try again when it finishes.".into()
        } else {
            error.into()
        }
    })?;

    let clone = folders(root).clone;

    // A cache cleared since the installation lost the clone, which fetching makes again.
    if !clone.join(".git").is_dir() {
        fetch(root, branch)?;
    }

    let commit = resolve(&clone, commit)?;
    let mut built = build(root, &commit, &[id.to_owned()])?;
    let (_, path) =
        built.plugins.pop().ok_or_else(|| format!("This commit has no official plugin {id}."))?;

    Ok(SourceRoot { path, temp: None })
}

/// Runs Cargo in CLONE for PACKAGES with the commit recorded, its output on stderr so that
/// JSON results stay alone on stdout.
fn compile(
    clone: &Path,
    target: &Path,
    commit: &str,
    packages: &[String],
) -> Result<(), PluginError> {
    let mut command = Command::new("cargo");

    command
        .current_dir(clone)
        .args(["build", "--release", "--locked"])
        .env("CARGO_TARGET_DIR", target)
        .env("KRABB_COMMIT", commit)
        .stdout(Stdio::from(std::io::stderr()))
        .stderr(Stdio::inherit());

    for package in packages {
        command.args(["-p", package]);
    }

    let status = command.status()?;

    if !status.success() {
        return Err("Cargo could not build Krabb from this commit.".into());
    }

    Ok(())
}

/// The folder a release archive would unpack for the plugin: its binary, its manifest stamped
/// with COMMIT, and the license files.
fn lay_out(
    clone: &Path,
    binary: &Path,
    manifest: &Path,
    commit: &str,
    folder: &Path,
) -> Result<(), PluginError> {
    krabb_migrations::recovery::remove(folder)?;

    let bin = folder.join("bin");

    std::fs::create_dir_all(&bin)?;

    let name = binary.file_name().ok_or("The plugin binary has no name.")?;

    std::fs::copy(binary, bin.join(name))?;
    krabb_file::save(
        folder.join("krabb-plugin.toml"),
        stamped(&std::fs::read_to_string(manifest)?, commit)?,
    )?;

    for file in ["LICENSE", "NOTICE"] {
        if clone.join(file).is_file() {
            std::fs::copy(clone.join(file), folder.join(file))?;
        }
    }

    Ok(())
}

/// MANIFEST with the commit it was built from.
fn stamped(manifest: &str, commit: &str) -> Result<String, PluginError> {
    let mut document = manifest.parse::<toml_edit::DocumentMut>()?;

    document["commit"] = toml_edit::value(commit);

    Ok(document.to_string())
}

/// The manifest of the official plugin ID in CLONE.
fn manifest(clone: &Path, id: &str) -> Result<PathBuf, PluginError> {
    let mut folders = vec![(clone.join("krabb-plugins"), 0)];

    while let Some((folder, depth)) = folders.pop() {
        let manifest = folder.join("krabb-plugin.toml");

        if manifest.is_file() && manifest_id(&manifest).as_deref() == Some(id) {
            return Ok(manifest);
        }

        if depth == 3 {
            continue;
        }

        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let path = entry.path();

            if path.is_dir() && entry.file_name() != "target" {
                folders.push((path, depth + 1));
            }
        }
    }

    Err(format!("This commit has no official plugin {id}.").into())
}

fn manifest_id(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let value = text.parse::<toml::Table>().ok()?;

    value.get("id")?.as_str().map(str::to_owned)
}

/// The version in the workspace manifest of CLONE.
fn workspace_version(clone: &Path) -> Result<String, PluginError> {
    let text = std::fs::read_to_string(clone.join("Cargo.toml"))?;
    let value = text.parse::<toml::Table>()?;

    let version = value
        .get("workspace")
        .and_then(|workspace| workspace.get("package"))
        .and_then(|package| package.get("version"))
        .and_then(|version| version.as_str())
        .filter(|version| releases::valid_version(version))
        .ok_or("This commit names no valid Krabb version.")?;

    Ok(version.to_owned())
}

/// Runs Git, in CLONE when given, and returns its trimmed output.
fn git(clone: Option<&Path>, args: &[&str]) -> Result<String, PluginError> {
    let mut command = Command::new("git");

    if let Some(clone) = clone {
        command.arg("-C").arg(clone);
    }

    let output = command_output(command.args(args))?;

    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_owned();

        return Err(format!(
            "Git failed: {}",
            if detail.is_empty() { "no details" } else { &detail }
        )
        .into());
    }

    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn path_text(path: &Path) -> Result<String, PluginError> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("{} is not a usable path.", path.display()).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_branch_source_names_its_plugin_in_either_form() {
        assert_eq!(source("tools"), "branch:tools");
        assert_eq!(plugin(&source("tools")), Some("tools"));
        assert_eq!(plugin("edge:tools"), Some("tools"));
        assert_eq!(plugin("index:tools"), None);
        assert_eq!(plugin("edge:../tools"), None);
        assert_eq!(plugin("branch:../tools"), None);
    }

    #[test]
    fn adopting_never_moves_an_installation_between_release_lines() {
        use crate::channel::{Channel, Record};

        let main = Record { channel: Channel::Main, repository: None };
        let stable = Record { channel: Channel::Stable, repository: None };

        assert_eq!(refusal(None, Channel::Next, true), None);
        assert_eq!(refusal(Some(&main), Channel::Main, true), None);
        assert_eq!(refusal(Some(&stable), Channel::Unstable, false), None);

        assert!(refusal(None, Channel::Stable, true).unwrap().contains("keep a clone"));
        assert!(refusal(Some(&main), Channel::Next, true).is_some());
        assert!(refusal(Some(&main), Channel::Stable, false).is_some());
        assert!(refusal(Some(&stable), Channel::Main, true).unwrap().contains("uninstall"));
    }

    #[test]
    fn adopting_records_where_the_installer_cloned_from() {
        let clone = crate::archive::temp("krabb-branch-origin").unwrap();

        git(Some(&clone), &["init", "--quiet"]).unwrap();
        git(Some(&clone), &["remote", "add", "origin", "https://github.com/krabblab/krabb.git"])
            .unwrap();

        assert_eq!(cloned_from(&clone).unwrap(), None);

        let fork = "git@example.com:someone/krabb.git";

        git(Some(&clone), &["remote", "set-url", "origin", fork]).unwrap();

        assert_eq!(cloned_from(&clone).unwrap().as_deref(), Some(fork));

        git(Some(&clone), &["remote", "set-url", "origin", "relative/krabb"]).unwrap();

        assert!(cloned_from(&clone).unwrap_err().to_string().contains("not a repository address"));

        let _ = std::fs::remove_dir_all(&clone);
    }

    #[test]
    fn the_retired_edge_folder_is_taken_over_or_removed() {
        let root = crate::archive::temp("krabb-branch").unwrap();
        let cache = krabb_file::Layout::of(&root).cache().to_path_buf();

        std::fs::create_dir_all(cache.join("edge/source/.git")).unwrap();
        take_over(&root);

        assert!(cache.join("branch/source/.git").is_dir());
        assert!(!cache.join("edge").exists());

        // With the new folder already in use, the old one only takes space, so it goes.
        std::fs::create_dir_all(cache.join("edge/target")).unwrap();
        take_over(&root);

        assert!(cache.join("branch/source/.git").is_dir());
        assert!(!cache.join("edge").exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_built_plugin_records_its_commit_at_the_top_of_its_manifest() {
        let manifest = "id = \"tools\"\nversion = \"0.1.0\"\n\n[protocol]\nmajor = 0\nminor = 3\n";
        let stamped = stamped(manifest, "1a2b3c4d").unwrap();
        let value = stamped.parse::<toml::Table>().unwrap();

        assert_eq!(value["commit"].as_str(), Some("1a2b3c4d"));
        assert!(value["protocol"].get("commit").is_none());
    }

    #[test]
    fn leaving_a_branch_build_gives_the_reinstall_commands() {
        let record =
            crate::channel::Record { channel: crate::channel::Channel::Next, repository: None };

        let text = leaving(&record);

        assert!(text.contains("the next channel"));
        assert!(text.contains("KRABB_CHANNEL"));
        assert!(text.contains("keeps your home"));

        let diverged = diverged(crate::channel::Channel::Main, "main");

        assert!(diverged.contains("on main"));
        assert!(diverged.contains("KRABB_CHANNEL=main") || diverged.contains("'main'"));
    }
}
