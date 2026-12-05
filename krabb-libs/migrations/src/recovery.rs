//! Verified copies of home paths that can be put back exactly as they were.

use std::{
    fs,
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::Error;

const CHUNK: usize = 64 * 1024;

/// A root-relative path and whether it existed when the recovery point was taken.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub path: String,
    pub present: bool,
}

/// Copies each path below `root` into a new private `store` and verifies every file.
pub fn save(root: &Path, store: &Path, paths: &[String]) -> Result<Vec<Entry>, Error> {
    remove(store)?;

    let mut builder = fs::DirBuilder::new();

    builder.recursive(true);

    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);

    builder.create(store)?;

    let mut entries = Vec::with_capacity(paths.len());

    for path in paths {
        let source = confined(root, path)?;

        let present = match fs::symlink_metadata(&source) {
            Ok(_) => true,
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => return Err(error.into()),
        };

        if present {
            copy(&source, &store.join(path))?;
        }

        entries.push(Entry { path: path.clone(), present });
    }

    Ok(entries)
}

/// Puts every recorded path below `root` back exactly as it was in `store`.
pub fn restore(root: &Path, store: &Path, entries: &[Entry]) -> Result<(), Error> {
    for entry in entries {
        if entry.present && fs::symlink_metadata(store.join(&entry.path)).is_err() {
            return Err(Error::Invalid(format!(
                "The recovery point is missing {}; restore the home from a backup.",
                entry.path
            )));
        }
    }

    for entry in entries {
        let live = confined(root, &entry.path)?;

        remove(&live)?;

        if entry.present {
            copy(&store.join(&entry.path), &live)?;
        }
    }

    Ok(())
}

/// PATH below ROOT, refused when it leaves ROOT or a folder on the way is a link.
///
/// A recovery point is saved and restored by whoever runs the update, root on a system install,
/// while the service account owns the home and could turn a folder into a link to make that
/// copy or removal land elsewhere.
fn confined(root: &Path, path: &str) -> Result<PathBuf, Error> {
    let relative = Path::new(path);

    let plain = relative.components().all(|component| matches!(component, Component::Normal(_)));

    if path.is_empty() {
        return Err(Error::Invalid("A recovery path is empty.".into()));
    }

    if !plain {
        return Err(Error::Invalid(format!("The recovery path {path} leaves the home.")));
    }

    let mut current = root.to_path_buf();

    for component in relative.parent().into_iter().flat_map(Path::components) {
        current.push(component);

        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(Error::Invalid(format!(
                    "{} is a link, so the recovery point does not copy through it.",
                    current.display()
                )));
            }

            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => break,
            Err(error) => return Err(error.into()),
        }
    }

    Ok(root.join(relative))
}

/// Removes a file, link, or directory tree; a missing path is not an error.
pub fn remove(path: &Path) -> Result<(), Error> {
    let result = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(error) => Err(error),
    };

    match result {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn copy(source: &Path, destination: &Path) -> Result<(), Error> {
    let metadata = fs::symlink_metadata(source)?;

    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)?;
    }

    if metadata.file_type().is_symlink() {
        return link(&fs::read_link(source)?, destination).map_err(|error| {
            Error::Invalid(format!(
                "The symbolic link {} could not be copied: {error}",
                source.display()
            ))
        });
    }

    if metadata.is_dir() {
        fs::create_dir(destination)?;

        for entry in fs::read_dir(source)? {
            let entry = entry?;

            copy(&entry.path(), &destination.join(entry.file_name()))?;
        }

        fs::set_permissions(destination, metadata.permissions())?;

        return Ok(());
    }

    let mut input = fs::File::open(source)?;
    let mut output = create(destination)?;

    // Tests copy in chunks so a full disk can stop a copy partway; builds keep the kernel's copy.
    #[cfg(not(test))]
    io::copy(&mut input, &mut output)?;

    #[cfg(test)]
    fault::transfer(&mut input, &mut output)?;

    output.sync_all()?;
    drop(output);
    fs::set_permissions(destination, metadata.permissions())?;

    if !same(source, destination)? {
        return Err(Error::Invalid(format!(
            "The recovery copy of {} did not match the original.",
            source.display()
        )));
    }

    Ok(())
}

/// A disk that fills up after a set number of bytes, for tests of partial copies.
#[cfg(test)]
pub(crate) mod fault {
    use std::{
        cell::Cell,
        fs::File,
        io::{self, Read, Write},
    };

    thread_local! {
        static ROOM: Cell<Option<usize>> = const { Cell::new(None) };
    }

    /// A disk on this thread with room for a set number of bytes, until it is dropped.
    pub(crate) struct Full;

    impl Full {
        pub(crate) fn after(bytes: usize) -> Self {
            ROOM.set(Some(bytes));
            Self
        }
    }

    impl Drop for Full {
        fn drop(&mut self) {
            ROOM.set(None);
        }
    }

    /// Copies INPUT to OUTPUT in chunks, writing what still fits and then failing as a full
    /// disk does, which leaves a partial file.
    pub(super) fn transfer(input: &mut File, output: &mut File) -> io::Result<()> {
        let mut chunk = vec![0; super::CHUNK];

        loop {
            let read = match input.read(&mut chunk) {
                Ok(0) => return Ok(()),
                Ok(read) => read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };

            let room = ROOM.get().unwrap_or(usize::MAX);

            if read <= room {
                ROOM.set(ROOM.get().map(|room| room - read));
                output.write_all(&chunk[..read])?;
                continue;
            }

            output.write_all(&chunk[..room])?;
            ROOM.set(Some(0));

            return Err(io::Error::new(io::ErrorKind::StorageFull, "No space left on device"));
        }
    }
}

/// Opens the copy for writing; Windows can only flush a file through a writable handle.
fn create(path: &Path) -> io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();

    options.write(true).create(true).truncate(true);

    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);

    options.open(path)
}

#[cfg(unix)]
fn link(target: &Path, destination: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(target, destination)
}

#[cfg(windows)]
fn link(target: &Path, destination: &Path) -> io::Result<()> {
    std::os::windows::fs::symlink_file(target, destination)
}

fn same(left: &Path, right: &Path) -> io::Result<bool> {
    let mut left = fs::File::open(left)?;
    let mut right = fs::File::open(right)?;

    if left.metadata()?.len() != right.metadata()?.len() {
        return Ok(false);
    }

    let mut first = vec![0; CHUNK];
    let mut second = vec![0; CHUNK];

    loop {
        let count = left.read(&mut first)?;

        if count == 0 {
            return Ok(true);
        }

        right.read_exact(&mut second[..count])?;

        if first[..count] != second[..count] {
            return Ok(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_never_copies_or_removes_through_a_linked_folder() {
        let base = std::env::temp_dir().join(format!("krabb-confined-{}", std::process::id()));
        let home = base.join("home");
        let outside = base.join("outside");

        let _ = fs::remove_dir_all(&base);

        fs::create_dir_all(home.join("plugins/tools")).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("secret"), "kept").unwrap();

        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, home.join("sessions")).unwrap();

        // Windows lets only administrators, or Developer Mode, make links.
        #[cfg(windows)]
        if std::os::windows::fs::symlink_dir(&outside, home.join("sessions")).is_err() {
            let _ = fs::remove_dir_all(&base);

            return;
        }

        assert!(confined(&home, "plugins/tools/manifest.json").is_ok());
        assert!(confined(&home, "sessions").is_ok());
        assert!(confined(&home, "sessions/secret").is_err());
        assert!(confined(&home, "../outside/secret").is_err());

        assert!(
            confined(&home, if cfg!(windows) { r"C:\Windows\win.ini" } else { "/etc/passwd" })
                .is_err()
        );

        assert!(confined(&home, "").is_err());

        let entries = [Entry { path: "sessions/secret".into(), present: false }];

        assert!(restore(&home, &base.join("store"), &entries).is_err());
        assert_eq!(fs::read_to_string(outside.join("secret")).unwrap(), "kept");

        let _ = fs::remove_dir_all(&base);
    }
}
