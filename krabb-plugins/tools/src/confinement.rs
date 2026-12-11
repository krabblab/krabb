//! Resolves workspace paths and reads, writes, and lists files without leaving the root.

use super::*;

#[cfg(test)]
pub(super) fn file(policy: &Policy, path: &str) -> krabb_core::Result<PathBuf> {
    file_at(policy, path, None)
}

pub(super) fn workspace(path: Option<&str>) -> krabb_core::Result<Option<PathBuf>> {
    let Some(path) = path.filter(|path| !path.trim().is_empty()) else {
        return Ok(None);
    };

    let workspace = std::fs::canonicalize(path)
        .map_err(|error| denied(format!("Workspace is unavailable: {error}")))?;

    if !workspace.is_dir() {
        return Err(denied("Workspace is not a directory"));
    }

    Ok(Some(workspace))
}

pub(super) fn file_at(
    policy: &Policy,
    path: &str,
    workspace: Option<&Path>,
) -> krabb_core::Result<PathBuf> {
    let root =
        workspace.or(policy.root.as_deref()).ok_or_else(|| denied("Workspace root is unset"))?;

    let root = std::fs::canonicalize(root)
        .map_err(|error| denied(format!("Workspace is unavailable: {error}")))?;

    if !root.is_dir() {
        return Err(denied("Workspace is not a directory"));
    }

    let candidate =
        if Path::new(path).is_absolute() { PathBuf::from(path) } else { root.join(path) };

    protect(&candidate, &root)?;

    if Path::new(path).components().any(|component| component == Component::ParentDir) {
        return Err(denied("Path traversal is not allowed"));
    }

    match std::fs::symlink_metadata(&candidate) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(denied("Path cannot be a symbolic link"));
        }

        Ok(_) => {}

        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(denied(format!("Path is unavailable: {error}"))),
    }

    let clean = if candidate.exists() {
        std::fs::canonicalize(candidate)
            .map_err(|error| denied(format!("Path is unavailable: {error}")))?
    } else {
        let mut parent = candidate.parent().ok_or_else(|| denied("Path has no parent"))?;
        let mut missing = Vec::new();

        while !parent.exists() {
            missing.push(parent.file_name().ok_or_else(|| denied("Path has no name"))?.to_owned());
            parent = parent.parent().ok_or_else(|| denied("Path has no parent"))?;
        }

        let mut clean = std::fs::canonicalize(parent)
            .map_err(|error| denied(format!("Path parent is unavailable: {error}")))?;

        for part in missing.into_iter().rev() {
            clean.push(part);
        }

        clean.push(candidate.file_name().ok_or_else(|| denied("Path has no name"))?);
        clean
    };

    protect(&clean, &root)?;

    if state(&clean, &root, state_homes()) {
        return Err(denied("Krabb state is not a workspace file"));
    }

    if clean.starts_with(&root) { Ok(clean) } else { Err(denied("Path leaves the workspace")) }
}

/// Every folder of the host's home: config and logs may live apart from data, and none of
/// them is a workspace file even when the workspace contains them.
pub(super) fn state_homes() -> &'static [PathBuf] {
    static HOMES: OnceLock<Vec<PathBuf>> = OnceLock::new();

    HOMES.get_or_init(|| {
        if std::env::var_os("KRABB_HOME").is_none() {
            return Vec::new();
        }

        let layout = krabb_file::Layout::current();

        krabb_file::Kind::ALL
            .iter()
            .map(|kind| {
                let path = layout.path(*kind);

                // A folder made later, such as the cache, is hidden as well.
                std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
            })
            .collect()
    })
}

pub(super) fn state(path: &Path, root: &Path, homes: &[PathBuf]) -> bool {
    homes.iter().any(|home| path.starts_with(home) && !root.starts_with(home))
}

pub(super) fn reserved(name: &str) -> bool {
    matches!(folded(name).as_str(), ".git" | ".krabb")
}

/// NAME as a case-insensitive file system may match it, so a name that differs only in a way
/// it ignores reaches the same folder: Unicode lowercase, which turns the Kelvin sign into `k`,
/// the long s as `s`, and without the invisible characters HFS+ skips when it compares names.
fn folded(name: &str) -> String {
    name.chars()
        .filter(|character| !ignorable(*character))
        .flat_map(char::to_lowercase)
        .map(|character| if character == '\u{17f}' { 's' } else { character })
        .collect()
}

/// Whether NAME is the media folder that `.krabb` shares. Any character a file system might
/// skip makes it another name, since it could then be a folder of its own.
fn media(name: &str) -> bool {
    folded(name) == "media" && !name.chars().any(ignorable)
}

fn ignorable(character: char) -> bool {
    matches!(
        character,
        '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{206a}'..='\u{206f}' | '\u{feff}'
    )
}

pub(super) fn protect(path: &Path, root: &Path) -> krabb_core::Result<()> {
    let Ok(relative) = path.strip_prefix(root) else {
        return Ok(());
    };

    let parts = relative.components().collect::<Vec<_>>();

    for (index, part) in parts.iter().enumerate() {
        let Component::Normal(name) = part else {
            continue;
        };

        let name = name.to_string_lossy();
        let name = name.split(':').next().unwrap_or_default().trim_end_matches(['.', ' ']);

        let media = parts.get(index + 1).is_some_and(
            |part| matches!(part, Component::Normal(name) if media(&name.to_string_lossy())),
        );

        if reserved(name) && !(folded(name) == ".krabb" && media) {
            return Err(denied(
                "Runtime state and other conversation storage are not workspace files",
            ));
        }
    }

    Ok(())
}

pub(super) struct Confined {
    #[cfg(windows)]
    _guards: Vec<std::fs::File>,
    pub(super) display: PathBuf,
    #[cfg(unix)]
    directory: OwnedFd,
    #[cfg(unix)]
    name: Option<OsString>,
    #[cfg(not(unix))]
    pub(super) path: PathBuf,
}

#[cfg(unix)]
pub(super) fn io_error(error: rustix::io::Errno) -> std::io::Error {
    std::io::Error::from_raw_os_error(error.raw_os_error())
}

#[cfg(unix)]
pub(super) fn components(path: &Path) -> krabb_core::Result<Vec<OsString>> {
    path.components()
        .map(|component| match component {
            Component::Normal(value) => Ok(value.to_owned()),
            Component::CurDir => Ok(OsString::new()),
            _ => Err(denied("Path is not relative to the workspace")),
        })
        .filter(|component| component.as_ref().map_or(true, |value| !value.is_empty()))
        .collect()
}

#[cfg(unix)]
pub(super) fn open_directory(path: &Path) -> std::io::Result<OwnedFd> {
    openat(
        rustix::fs::CWD,
        path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(io_error)
}

#[cfg(unix)]
pub(super) fn descend(
    mut directory: OwnedFd,
    parts: &[OsString],
    create: bool,
) -> std::io::Result<OwnedFd> {
    for part in parts {
        if create {
            match rustix::fs::mkdirat(&directory, part, Mode::from_raw_mode(0o700)) {
                Ok(()) => {}

                Err(error) if io_error(error).kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(io_error(error)),
            }
        }

        directory = openat(
            &directory,
            part,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(io_error)?;
    }

    Ok(directory)
}

pub(super) fn confined(
    policy: &Policy,
    path: &str,
    workspace: Option<&Path>,
    create: bool,
) -> krabb_core::Result<Confined> {
    let display = file_at(policy, path, workspace)?;

    #[cfg(unix)]
    {
        let configured = workspace
            .or(policy.root.as_deref())
            .ok_or_else(|| denied("Workspace root is unset"))?;

        let root = std::fs::canonicalize(configured)
            .map_err(|error| denied(format!("Workspace is unavailable: {error}")))?;
        let target =
            display.strip_prefix(&root).map_err(|_| denied("Path leaves the workspace"))?;

        let mut target_parts = components(target)?;
        let name = target_parts.pop();
        let root_fd = open_directory(&root)
            .map_err(|error| denied(format!("Workspace is unavailable: {error}")))?;
        let directory = descend(root_fd, &target_parts, create)
            .map_err(|error| denied(format!("Path is unavailable: {error}")))?;

        Ok(Confined { display, directory, name })
    }

    #[cfg(windows)]
    {
        let guards = lock_parents(&display, create)
            .map_err(|error| denied(format!("Path is unavailable: {error}")))?;
        Ok(Confined { path: display.clone(), display, _guards: guards })
    }

    #[cfg(all(not(unix), not(windows)))]
    {
        let _ = (display, create);
        Err(denied("Confined filesystem access is unsupported on this platform"))
    }
}

#[cfg(unix)]
impl Confined {
    pub(super) fn open(&self, flags: OFlags) -> std::io::Result<OwnedFd> {
        match &self.name {
            Some(name) => openat(
                &self.directory,
                name,
                flags | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(io_error),
            None => self.directory.try_clone(),
        }
    }

    pub(super) fn child(&self, name: OsString) -> std::io::Result<Self> {
        let directory = self.open(OFlags::RDONLY | OFlags::DIRECTORY)?;
        Ok(Self { display: self.display.join(&name), directory, name: Some(name) })
    }
}

#[cfg(not(unix))]
impl Confined {
    pub(super) fn child(&self, name: OsString) -> std::io::Result<Self> {
        #[cfg(windows)]
        {
            let path = self.path.join(&name);
            let guards = lock_parents(&path, false)?;
            Ok(Self { display: path.clone(), path, _guards: guards })
        }

        #[cfg(not(windows))]
        {
            let _ = name;
            Err(std::io::Error::other("Confined filesystem access is unsupported"))
        }
    }
}

pub(super) fn read_confined(path: &Confined) -> std::io::Result<String> {
    #[cfg(unix)]
    let file = std::fs::File::from(path.open(OFlags::RDONLY | OFlags::NONBLOCK)?);

    #[cfg(not(unix))]
    let file = open_confined(&path.path, false)?;

    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(ErrorKind::InvalidInput, "Path is not a regular file."));
    }

    read_text(file)
}

pub(super) fn write_confined(path: &Confined, value: &str) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let Some(name) = path.name.as_ref() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Cannot write a workspace directory.",
            ));
        };

        use std::os::unix::fs::PermissionsExt;

        let permissions = match statat(&path.directory, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(metadata) => {
                if FileType::from_raw_mode(metadata.st_mode) != FileType::RegularFile {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "Write destination must be a regular file.",
                    ));
                }

                Some(std::fs::Permissions::from_mode(unix_mode_bits(metadata.st_mode & 0o777)))
            }

            Err(error) if io_error(error).kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(io_error(error)),
        };

        for _ in 0..100 {
            let number = TEMP_FILES.fetch_add(1, Ordering::Relaxed);
            let temporary = format!(".krabb-write-{}-{number}", std::process::id());
            let fd = match openat(
                &path.directory,
                &temporary,
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::from_raw_mode(0o600),
            ) {
                Ok(fd) => fd,

                Err(error) if io_error(error).kind() == std::io::ErrorKind::AlreadyExists => {
                    continue;
                }

                Err(error) => return Err(io_error(error)),
            };

            let mut file = std::fs::File::from(fd);
            let result = (|| {
                file.write_all(value.as_bytes())?;

                if let Some(permissions) = &permissions {
                    file.set_permissions(permissions.clone())?;
                }

                file.sync_all()
            })();

            if let Err(error) = result {
                let _ = unlinkat(&path.directory, &temporary, AtFlags::empty());
                return Err(error);
            }

            if let Err(error) = renameat(&path.directory, &temporary, &path.directory, name) {
                let _ = unlinkat(&path.directory, &temporary, AtFlags::empty());
                return Err(io_error(error));
            }

            return Ok(());
        }

        Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "Could not allocate a confined temporary file.",
        ))
    }

    #[cfg(not(unix))]
    {
        let mut file = open_confined(&path.path, true)?;
        file.write_all(value.as_bytes())?;
        file.sync_all()
    }
}

#[cfg(unix)]
pub(super) fn unix_mode_bits(mode: impl Into<u32>) -> u32 {
    mode.into()
}

#[cfg(windows)]
pub(super) fn lock_parents(path: &Path, create: bool) -> std::io::Result<Vec<std::fs::File>> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};

    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_SHARE_READ,
    };

    let mut guards = Vec::new();
    let parents = path.parent().ok_or_else(|| std::io::Error::other("Path has no parent"))?;

    for parent in parents.ancestors().collect::<Vec<_>>().into_iter().rev() {
        if create && !parent.exists() {
            std::fs::create_dir(parent)?;
        }

        let file = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(parent)?;

        let metadata = file.metadata()?;

        if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(std::io::Error::other("Reparse points are not allowed"));
        }

        guards.push(file);
    }

    Ok(guards)
}

#[cfg(windows)]
pub(super) fn open_confined(path: &Path, write: bool) -> std::io::Result<std::fs::File> {
    use std::fs::OpenOptions;

    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;

    let mut options = OpenOptions::new();

    options.read(!write).write(write).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);

    if write {
        options.create(true);
    }

    let file = options.open(path)?;

    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

    if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(std::io::Error::other("Reparse points are not allowed"));
    }

    if write {
        file.set_len(0)?;
    }

    Ok(file)
}

#[cfg(all(not(unix), not(windows)))]
pub(super) fn open_confined(path: &Path, write: bool) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();

    options.read(!write).write(write);

    if write {
        options.create(true).truncate(true);
    }

    options.open(path)
}

pub(super) fn list_confined(path: &Confined) -> std::io::Result<Vec<String>> {
    #[cfg(unix)]
    {
        let mut directory =
            Dir::new(path.open(OFlags::RDONLY | OFlags::DIRECTORY)?).map_err(io_error)?;

        let mut names = Vec::new();

        for entry in &mut directory {
            let entry = entry.map_err(io_error)?;
            let name = entry.file_name().to_string_lossy();

            if name != "." && name != ".." {
                if names.len() >= ENTRY_LIMIT {
                    return Err(std::io::Error::other("List exceeds the entry limit"));
                }

                names.push(name.into_owned());
            }
        }

        Ok(names)
    }

    #[cfg(not(unix))]
    {
        let mut names = Vec::new();

        #[cfg(windows)]
        let _guards = lock_parents(&path.path.join(".krabb-directory-lock"), false)?;

        for entry in std::fs::read_dir(&path.path)? {
            let entry = entry?;

            if names.len() >= ENTRY_LIMIT {
                return Err(std::io::Error::other("List exceeds the entry limit"));
            }

            names.push(entry.file_name().to_string_lossy().into_owned());
        }

        Ok(names)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protected_names_match_as_case_insensitive_file_systems_do() {
        for name in [".git", ".GIT", ".Krabb", ".\u{212a}rabb", ".kr\u{200b}abb", "\u{feff}.git"] {
            assert!(reserved(name), "{name:?}");
        }

        for name in [".gits", ".krabbs", "krabb", ".k rabb"] {
            assert!(!reserved(name), "{name:?}");
        }

        assert_eq!(folded("\u{17f}"), "s");
    }

    #[test]
    fn protection_covers_every_spelling_of_the_state_folders() {
        let root = Path::new("/workspace");

        for path in [".\u{212a}rabb/sessions", ".GIT/config", "src/.\u{212a}RABB/x"] {
            assert!(protect(&root.join(path), root).is_err(), "{path:?}");
        }

        assert!(protect(&root.join(".\u{212a}rabb/MEDIA/a.png"), root).is_ok());
        assert!(protect(&root.join(".krabb/me\u{200b}dia/a.png"), root).is_err());
        assert!(protect(&root.join("src/main.rs"), root).is_ok());
    }
}
