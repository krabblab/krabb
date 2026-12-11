//! The SHA-256 of each program an admin grant lets ask for admin rights, which the macOS helper
//! and the Windows task compare with what the asking processes run.
//!
//! The pins stop a request from a confined plugin and from a replaced or changed program. They
//! do not stop unconfined code already running as the owner's account, which is as trusted as
//! that account, as with the sudo rule on Linux.

use std::io::Read;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::PluginError;

/// The largest program hashed, far above any Krabb build, so a huge file cannot hold the check.
const LIMIT: u64 = 512 * 1024 * 1024;

/// The pins of this install: its `krabb` and `krabb-daemon`, and the tools plugin of the home
/// at ROOT, when it is installed.
pub(crate) fn granted(root: &Path) -> Result<Vec<String>, PluginError> {
    let executable = std::fs::canonicalize(std::env::current_exe()?)?;
    let folder = executable.parent().ok_or("Krabb's own folder could not be found.")?;
    let daemon = folder.join(format!("krabb-daemon{}", std::env::consts::EXE_SUFFIX));

    let mut pins = Vec::new();

    for program in [executable.clone(), daemon] {
        pins.push(digest(&program).ok_or_else(|| {
            format!("{} could not be read to record it for admin access.", program.display())
        })?);
    }

    // Without the tools plugin nothing asks for admin rights, and installing it later asks the
    // owner to grant access again.
    if let Some(tools) = tools(root).and_then(|tools| digest(&tools)) {
        pins.push(tools);
    }

    pins.dedup();

    Ok(pins)
}

/// The tools plugin binary the home at ROOT runs, which Krabb copies into each plugin image.
fn tools(root: &Path) -> Option<PathBuf> {
    let binary = root.join("plugins/tools/bin").join(crate::launch::plugin_name("tools"));

    binary.is_file().then_some(binary)
}

/// The SHA-256 of the program at PATH, in lowercase hex, or none when it cannot be read whole.
///
/// The path comes from the running process, and the hash covers what was at that path when it
/// was read, which need not be the program the process started from.
pub(crate) fn digest(path: &Path) -> Option<String> {
    let file = open(path).ok()?;

    if file.metadata().ok()?.len() > LIMIT {
        return None;
    }

    let mut hasher = Sha256::new();
    let mut chunk = vec![0; 64 * 1024];
    let mut read = 0_u64;
    let mut file = file.take(LIMIT + 1);

    loop {
        let size = match file.read(&mut chunk) {
            Ok(0) => break,
            Ok(size) => size,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        };

        read += size as u64;
        hasher.update(&chunk[..size]);
    }

    (read <= LIMIT).then(|| crate::digest::hex(&hasher.finalize()))
}

#[cfg(windows)]
fn open(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;

    // FILE_SHARE_READ alone, so no one writes, renames, or deletes it while it is hashed.
    std::fs::OpenOptions::new().read(true).share_mode(1).open(path)
}

#[cfg(not(windows))]
fn open(path: &Path) -> std::io::Result<std::fs::File> {
    std::fs::File::open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_is_hashed_whole_and_a_missing_one_not_at_all() {
        let root = crate::tests::test_root("admin-pins");
        let program = root.join("program");

        std::fs::create_dir_all(&root).unwrap();

        std::fs::write(&program, "abc").unwrap();

        assert_eq!(
            digest(&program).as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );

        assert_eq!(digest(&root.join("missing")), None);
        assert_eq!(tools(&root), None);

        let binary = root.join("plugins/tools/bin").join(crate::launch::plugin_name("tools"));

        std::fs::create_dir_all(binary.parent().unwrap()).unwrap();
        std::fs::write(&binary, "tools").unwrap();

        assert_eq!(tools(&root), Some(binary));

        let _ = std::fs::remove_dir_all(&root);
    }
}
