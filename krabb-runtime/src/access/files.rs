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

/// The secret that names this machine's Windows sandboxes, kept in the data folder, which no
/// confined command reaches, so a command cannot name another folder's sandbox and use its
/// grants.
#[cfg(windows)]
pub(crate) fn sandbox_key(root: &Path) -> std::io::Result<String> {
    let path = root.join("sandbox.key");

    let valid = |key: &String| key.len() == 32 && key.bytes().all(|byte| byte.is_ascii_hexdigit());
    let stored = || -> std::io::Result<Option<String>> {
        let bytes = krabb_file::load(&path, 64)?;

        Ok(bytes.and_then(|bytes| String::from_utf8(bytes).ok()).filter(valid))
    };

    if let Some(key) = stored()? {
        return Ok(key);
    }

    let mut bytes = [0_u8; 16];

    getrandom::fill(&mut bytes)
        .map_err(|_| std::io::Error::other("Secure random generation failed."))?;

    let key = bytes.iter().map(|byte| format!("{byte:02x}")).collect::<String>();

    // Two host processes, such as the daemon and the CLI, can both start first; the first key
    // written wins, so they never name one folder's sandbox two ways.
    let created = std::fs::OpenOptions::new().write(true).create_new(true).open(&path);

    match created {
        Ok(mut file) => {
            use std::io::Write;

            file.write_all(key.as_bytes())?;
            file.sync_all()?;

            Ok(key)
        }

        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => match stored()? {
            Some(key) => Ok(key),

            // A key cut short by a crash is replaced.
            None => {
                krabb_file::save(&path, &key)?;
                Ok(key)
            }
        },

        Err(error) => Err(error),
    }
}

/// Every distinct folder of the home whose data folder is ROOT, and of the homes a move came
/// from or went to, with the copies it set aside. Config, logs, cache, and the daemon's token
/// may live apart from data, and an old home or a copy still holds credentials.
fn home_folders(root: &Path) -> Vec<PathBuf> {
    let layout = krabb_file::Layout::of(root);

    let mut candidates = layout_folders(&layout);

    // A system install never moved, and the other homes belong to whoever runs it.
    if !krabb_file::system() {
        candidates.push(legacy_home());
        candidates.extend(layout_folders(&krabb_file::Layout::target()));
    }

    let mut hidden = Vec::new();

    // Without a user home a path can be relative, and it would hide a folder wherever a
    // command starts instead.
    for path in candidates.into_iter().filter(|path| path.is_absolute()) {
        if !hidden.contains(&path) {
            hidden.push(path);
        }
    }

    hidden
}

/// The folder a home from before the OS layout keeps until `krabb migrate --finish`.
fn legacy_home() -> PathBuf {
    let read = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());

    krabb_file::legacy_root(&|name| read(name).map(PathBuf::from))
}

/// The folders of LAYOUT and the copies of its data a move set aside.
fn layout_folders(layout: &krabb_file::Layout) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> =
        Kind::ALL.iter().map(|kind| layout.path(*kind).to_path_buf()).collect();

    folders.extend(crate::migrate::asides(layout.data()));
    folders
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

    /// An absolute data folder on every OS, which need not exist.
    fn root() -> PathBuf {
        std::env::temp_dir().join("krabb-files-home")
    }

    fn grant(files: Option<Files>, elevation: Elevation) -> Grant {
        Grant {
            role: Role::Member,
            preset: Preset::Hardened,
            visibility: Visibility::Chat,
            files,
            elevation,
            search: None,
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
        let root = root();
        let hidden = hidden(&root);

        assert!(hidden.contains(&root));
        assert!(hidden.iter().any(|path| path.ends_with("credentials.key")));
        assert!(hidden.iter().any(|path| path.ends_with(".ssh")));
    }

    #[test]
    fn hides_every_folder_of_a_home_kept_in_one_folder_once() {
        let root = root();
        let folders = home_folders(&root);

        for path in [root.to_path_buf(), root.join("cache"), root.join("run")] {
            assert_eq!(folders.iter().filter(|folder| **folder == path).count(), 1);
        }
    }

    #[test]
    fn hides_the_copies_a_move_sets_aside_beside_data() {
        let parent = std::env::temp_dir().join(format!("krabb-aside-{}", std::process::id()));
        let data = parent.join("krabb");

        for name in ["krabb", "krabb.stale-1", "krabb.undone-2", "krabb.backup", "other"] {
            std::fs::create_dir_all(parent.join(name)).unwrap();
        }

        std::fs::write(parent.join("krabb.stale-3"), "not a copy").unwrap();

        #[cfg(unix)]
        std::os::unix::fs::symlink(parent.join("other"), parent.join("krabb.undone-4")).unwrap();

        let folders = home_folders(&data);

        let _ = std::fs::remove_dir_all(&parent);

        for name in ["krabb.stale-1", "krabb.undone-2"] {
            assert!(folders.contains(&parent.join(name)), "{name}");
        }

        #[cfg(unix)]

        assert!(folders.contains(&parent.join("krabb.undone-4")), "a moved link to a folder");

        for name in ["krabb.stale-3", "krabb.backup", "other"] {
            assert!(!folders.contains(&parent.join(name)), "{name}");
        }
    }

    #[test]
    fn hides_the_homes_a_move_came_from_or_went_to() {
        if krabb_file::system() {
            return;
        }

        let hidden = hidden(&root());
        let target = krabb_file::Layout::target();

        let legacy = legacy_home();

        for path in Kind::ALL.iter().map(|kind| target.path(*kind)).chain([legacy.as_path()]) {
            assert_eq!(hidden.contains(&path.to_path_buf()), path.is_absolute());
        }

        assert!(hidden.iter().all(|path| path.is_absolute()));
    }
}
