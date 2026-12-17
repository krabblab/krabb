//! Reads a Krabbfile saved under its old name, Krabfile, until the release that removes it.

use std::path::{Path, PathBuf};

krabb_bridge::bridge!("the Krabfile file name", removed_in: "0.2.0-rc.3");

const OLD_NAME: &str = "Krabfile";

/// CURRENT, or the file in DIRECTORY with the old name when only that one exists.
#[deprecated(since = "0.2.0", note = "Krabfile is now called Krabbfile.")]
pub(crate) fn resolve(directory: &Path, current: PathBuf) -> PathBuf {
    let old = directory.join(OLD_NAME);

    if current.exists() || !old.is_file() {
        return current;
    }

    eprintln!("Read {}, the old name for a Krabbfile.", old.display());
    eprintln!("Rename it to Krabbfile, because the old name stops working in 0.2.0-rc.3.");

    old
}
