//! Reads a Krabbfile saved under its old name, Krabfile, until the release that removes it.

use std::path::{Path, PathBuf};

krabb_bridge::bridge!("the Krabfile file name", removed_in: "0.2.0-rc.3");

/// The Krabbfile in DIRECTORY, or the file with the old name when only that one exists.
#[deprecated(since = "0.2.0-rc.1", note = "Krabfile is now called Krabbfile.")]
pub(crate) fn resolve(directory: &Path) -> PathBuf {
    let current = directory.join("Krabbfile");
    let old = directory.join("Krabfile");

    // A dangling link still means the owner chose the new name, so it must not fall back.
    if current.symlink_metadata().is_ok() || !old.is_file() {
        return current;
    }

    eprintln!("Using {}, the old name for a Krabbfile.", old.display());
    eprintln!("The old name stops working in 0.2.0-rc.3.");
    eprintln!("Rename it to Krabbfile.");

    old
}
