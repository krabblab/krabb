//! Installations a package manager owns. Homebrew, Scoop, winget, the AUR, Nix, deb and rpm
//! packages, and the container image place `krabb.managed` beside the binaries or in
//! `<prefix>/share/krabb/`, naming the manager and its update command; `cargo install` is
//! recognized by the record Cargo keeps in its install root. Krabb never replaces binaries a manager owns, since the manager would undo
//! it or refuse its next update, so updates point at the manager instead.

use std::path::Path;

use serde::Deserialize;

use crate::*;

/// The marker's file name beside the binaries.
const FILE: &str = "krabb.managed";

const LIMIT: u64 = 4 * 1024;

/// The package manager that owns this installation, and how to update through it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct Manager {
    pub by: String,
    pub update: String,
}

impl Manager {
    /// What to tell someone who asked Krabb to update itself.
    pub(crate) fn refusal(&self) -> String {
        match self.update.as_str() {
            "" => format!("{} manages this Krabb.\nUpdate it the way you installed it.", self.by),
            update => format!("{} manages this Krabb.\nUpdate it with `{update}`.", self.by),
        }
    }
}

/// The manager of the installation whose binaries are in FOLDER, if one owns it. An unreadable
/// marker still means a manager owns it, so Krabb never replaces its binaries.
pub(crate) fn in_folder(folder: &Path) -> Option<Manager> {
    let unknown = || Manager { by: "A package manager".to_owned(), update: String::new() };

    match marker(folder) {
        Some(Ok(bytes)) => Some(serde_json::from_slice(&bytes).unwrap_or_else(|_| unknown())),
        Some(Err(_)) => Some(unknown()),

        None if cargo_installed(folder) => {
            Some(Manager { by: "Cargo".to_owned(), update: "cargo install krabb".to_owned() })
        }

        // winget unpacks portable packages into its own folder and cannot add a marker.
        None if winget_installed(folder) => Some(Manager {
            by: "winget".to_owned(),
            update: "winget upgrade Krabblab.Krabb".to_owned(),
        }),

        None => None,
    }
}

/// The marker beside the binaries in FOLDER, or in the prefix's share folder; None when
/// neither exists.
fn marker(folder: &Path) -> Option<std::io::Result<Vec<u8>>> {
    let shared = folder.parent().map(|prefix| prefix.join("share").join("krabb").join(FILE));

    for path in [Some(folder.join(FILE)), shared].into_iter().flatten() {
        match read_bounded(&path, LIMIT) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            read => return Some(read),
        }
    }

    None
}

/// The manager of this installation, if one owns it. Managers link their binaries onto PATH,
/// so the marker is looked for where the link leads.
pub(crate) fn current() -> Option<Manager> {
    let executable = std::env::current_exe().ok()?;
    let executable = std::fs::canonicalize(&executable).unwrap_or(executable);

    in_folder(executable.parent()?)
}

/// Cargo installs into `<root>/bin` and records what it installed in `<root>/.crates2.json`.
fn cargo_installed(folder: &Path) -> bool {
    let Some(root) = folder.parent().filter(|_| folder.ends_with("bin")) else {
        return false;
    };

    read_bounded(&root.join(".crates2.json"), 16 * 1024 * 1024)
        .is_ok_and(|bytes| String::from_utf8_lossy(&bytes).contains("\"krabb "))
}

/// winget unpacks a portable package under `WinGet\Packages\<identifier>_<source>`.
fn winget_installed(folder: &Path) -> bool {
    let names = folder.iter().map(|name| name.to_string_lossy()).collect::<Vec<_>>();

    names.windows(3).any(|names| {
        names[0].eq_ignore_ascii_case("winget")
            && names[1].eq_ignore_ascii_case("packages")
            && names[2].starts_with("Krabblab.Krabb_")
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn markers_and_cargo_installs_name_their_manager() {
        let root = super::super::temp("krabb-managed").unwrap();
        let bin = root.join("bin");

        fs::create_dir_all(&bin).unwrap();

        assert_eq!(in_folder(&bin), None);

        fs::write(root.join(".crates2.json"), r#"{"installs":{"other 1.0.0":{}}}"#).unwrap();

        assert_eq!(in_folder(&bin), None);

        fs::write(root.join(".crates2.json"), r#"{"installs":{"krabb 0.2.0 (registry+x)":{}}}"#)
            .unwrap();

        assert_eq!(in_folder(&bin).unwrap().update, "cargo install krabb");

        fs::write(bin.join(FILE), r#"{"by":"Homebrew","update":"brew upgrade krabb"}"#).unwrap();

        assert_eq!(
            in_folder(&bin).unwrap().refusal(),
            "Homebrew manages this Krabb.\nUpdate it with `brew upgrade krabb`."
        );

        fs::remove_file(root.join(".crates2.json")).unwrap();
        fs::write(bin.join(FILE), "not json").unwrap();

        assert_eq!(
            in_folder(&bin).unwrap().refusal(),
            "A package manager manages this Krabb.\nUpdate it the way you installed it."
        );

        fs::remove_file(bin.join(FILE)).unwrap();
        fs::create_dir_all(root.join("share/krabb")).unwrap();
        fs::write(
            root.join("share/krabb").join(FILE),
            r#"{"by":"Nix","update":"nix profile upgrade krabb"}"#,
        )
        .unwrap();

        assert_eq!(in_folder(&bin).unwrap().by, "Nix");

        let winget = Path::new("Users/me/AppData/Local/Microsoft/WinGet/Packages")
            .join("Krabblab.Krabb_Microsoft.Winget.Source_8wekyb3d8bbwe/krabb-v0.2.0/bin");

        assert!(winget_installed(&winget));
        assert!(!winget_installed(&bin));

        let _ = fs::remove_dir_all(root);
    }
}
