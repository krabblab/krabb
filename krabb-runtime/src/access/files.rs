//! How far a role's file tools and shell reach, and what they never reach.

use std::path::{Path, PathBuf};

use krabb_file::Kind;

use super::{Elevation, Files, Grant};

/// The host-owned key that tells the tools plugin how far one call's file tools and shell
/// reach. Only the host sets it, from the role of the turn's sender.
pub(crate) const REACH: &str = "reach";

/// The paths no file tool or confined command reaches below a folder it was granted: every
/// folder of Krabb's home, apart from the workspace granted inside it, the folder a home from
/// before the OS layout leaves behind, the credentials and their key, Codex's sign-in, and the
/// user's SSH and GnuPG keys.
pub(crate) fn hidden(root: &Path) -> Vec<PathBuf> {
    let mut paths = home_folders(root);

    paths.extend([crate::credentials::path(root), crate::credentials::key_path(root)]);
    paths.extend(crate::launch::codex_home());

    if let Some(home) = user_home() {
        paths.extend([".ssh", ".gnupg"].map(|name| home.join(name)));
    }

    paths
}

/// Every distinct folder of the home whose data folder is ROOT. Config, logs, cache, and the
/// daemon's token may live apart from data, and a moved home keeps its old copy, credentials
/// included, until `krabb migrate --finish`.
fn home_folders(root: &Path) -> Vec<PathBuf> {
    let layout = krabb_file::Layout::of(root);
    let legacy = krabb_file::legacy_root(&variable);

    let mut folders = Vec::new();

    for path in Kind::ALL.iter().map(|kind| layout.path(*kind).to_path_buf()).chain([legacy]) {
        if !folders.contains(&path) {
            folders.push(path);
        }
    }

    folders
}

fn variable(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from)
}

/// The home folder of the user Krabb runs as, which the `home` files level reaches.
pub(crate) fn user_home() -> Option<PathBuf> {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from)
}

/// The reach the tools plugin applies to a call under GRANT. `folder` reaches the conversation's
/// own folder, which the host passes as the workspace, and only `system` with the `full` admin
/// level lifts every limit. Without presets the shell keeps running unconfined, as it did before
/// them, until the owner picks one.
pub(crate) fn reach(grant: &Grant) -> Option<&'static str> {
    if grant.legacy {
        return Some("host");
    }

    Some(match grant.files? {
        Files::System if grant.elevation == Elevation::Full => "host",
        Files::System => "system",
        Files::Home => "home",
        Files::Folder | Files::Workspace => "workspace",
    })
}

/// The conversation's own folder that a call under GRANT works in for SESSION when the role's
/// level is `folder`, inside the shared WORKSPACE, or the configured workspace without one. A
/// worktree already belongs to the conversation alone, so it stays as it is.
pub(crate) fn folder(
    grant: &Grant,
    session: &str,
    workspace: Option<&Path>,
) -> Result<Option<PathBuf>, crate::PluginError> {
    let shared = !workspace.is_some_and(crate::worktree::isolated);

    match grant.files {
        Some(Files::Folder) if !grant.legacy && shared => {
            let workspace =
                workspace.map(Path::to_path_buf).unwrap_or_else(crate::home::workspace_root);

            crate::worktree::folder(session, &workspace).map(Some)
        }

        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::access::{Preset, Role, Visibility};

    fn grant(files: Option<Files>, elevation: Elevation) -> Grant {
        Grant {
            role: Role::Member,
            preset: Preset::Hardened,
            visibility: Visibility::Chat,
            files,
            elevation,
            legacy: false,
        }
    }

    #[test]
    fn only_system_files_with_full_admin_rights_leave_every_limit() {
        assert_eq!(reach(&grant(Some(Files::Folder), Elevation::Full)), Some("workspace"));
        assert_eq!(reach(&grant(Some(Files::Home), Elevation::Full)), Some("home"));
        assert_eq!(reach(&grant(Some(Files::System), Elevation::Services)), Some("system"));
        assert_eq!(reach(&grant(Some(Files::System), Elevation::Full)), Some("host"));
        assert_eq!(reach(&grant(None, Elevation::None)), None);

        let legacy = Grant { legacy: true, ..grant(Some(Files::Folder), Elevation::None) };

        assert_eq!(reach(&legacy), Some("host"));
    }

    #[test]
    fn hides_krabbs_home_credentials_and_the_users_keys() {
        let root = Path::new("/srv/krabb");
        let hidden = hidden(root);

        assert!(hidden.contains(&root.to_path_buf()));
        assert!(hidden.iter().any(|path| path.ends_with("credentials.key")));
        assert!(hidden.iter().any(|path| path.ends_with(".ssh")));
    }

    #[test]
    fn hides_every_folder_of_a_home_kept_in_one_folder_once() {
        let root = Path::new("/srv/krabb");
        let folders = home_folders(root);

        for path in [root.to_path_buf(), root.join("cache"), root.join("run")] {
            assert_eq!(folders.iter().filter(|folder| **folder == path).count(), 1);
        }
    }

    #[test]
    fn hides_the_copy_a_moved_home_leaves_behind() {
        let legacy = krabb_file::legacy_root(&variable);

        assert!(hidden(Path::new("/srv/krabb")).contains(&legacy));
    }
}
