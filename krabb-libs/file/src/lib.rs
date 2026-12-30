#![allow(unsafe_code)]

mod cache;
mod directory;
mod layout;
mod ownership;
mod seal;
mod space;
pub use directory::{confined, directory, workspace_state};

pub use layout::{
    Kind, Layout, MOVED, Origin, Os, SETTLED, existing, file_logs, forwards, legacy_root, location,
    skip_file_logs, system, use_system,
};

pub use ownership::Ownership;
pub use seal::{Scope, seal, unseal};
pub use space::available;

use serde::{Deserialize, Serialize};

use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

pub use cache::trim;

// Stable SID for NT SERVICE\Krabb, as reported by `sc.exe showsid Krabb`.
#[cfg(any(windows, test))]
/// The SID of `NT SERVICE\\Krabb`, the account the Windows system service runs as.
pub const SERVICE_SID: &str = "S-1-5-80-3700705418-1466718386-3227256717-750624257-2359456539";

// The accounts that own files the Krabb service creates: SYSTEM, LocalService, which the
// service runs as, and the service's own SID.
#[cfg(any(windows, test))]
const SERVICE_ACCOUNTS: [&str; 3] = ["S-1-5-18", "S-1-5-19", SERVICE_SID];

const CREDENTIAL_LIMIT: u64 = 1024 * 1024;

use std::fs::File;
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

#[derive(Debug, Deserialize, Serialize)]
struct Transaction {
    path: String,
    temporary: String,
    backup: String,
    phase: String,
}

pub fn load(path: impl AsRef<Path>, limit: u64) -> io::Result<Option<Vec<u8>>> {
    let path = path.as_ref();
    let mut attempt = 1;

    loop {
        match read(path, limit) {
            Err(error) if replacing(&error) && attempt < REPLACE_ATTEMPTS => {
                attempt += 1;

                std::thread::sleep(REPLACE_WAIT);
            }

            Ok(None) if cfg!(windows) && replaced(path) && attempt < REPLACE_ATTEMPTS => {
                attempt += 1;

                std::thread::sleep(REPLACE_WAIT);
            }

            result => return result,
        }
    }
}

/// How often a read retries while Windows replaces the file, and how long it waits between.
const REPLACE_ATTEMPTS: u32 = 50;
const REPLACE_WAIT: std::time::Duration = std::time::Duration::from_millis(10);

/// Whether an error is Windows refusing a file that another process is replacing right now.
/// Only errors from the operating system count, never the checks this crate reports itself.
fn replacing(error: &io::Error) -> bool {
    cfg!(windows)
        && error.raw_os_error().is_some()
        && matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied)
}

/// Whether a file that was not found is only being replaced. Windows can report a file as
/// missing while a save renames the new one over it, and a caller that believes this would go
/// on without the state it has.
fn replaced(path: &Path) -> bool {
    saving(path) || fs::symlink_metadata(path).is_ok()
}

/// Whether a writer holds a save of PATH open right now. What a crashed writer left behind does
/// not count, because the operating system released its lock.
fn saving(path: &Path) -> bool {
    let Some(Ok(entries)) = folder(path).map(fs::read_dir) else {
        return false;
    };

    let prefix = format!(".{}.live-", name(path));

    entries.flatten().any(|entry| {
        entry
            .file_name()
            .to_str()
            .and_then(|file| file.strip_prefix(&prefix))
            .is_some_and(|stamp| in_progress(path, stamp))
    })
}

fn read(path: &Path, limit: u64) -> io::Result<Option<Vec<u8>>> {
    match recover(path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotADirectory => return Ok(None),

        Err(error) => return Err(error),
    }

    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };

    if metadata.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "State file cannot be a symbolic link.",
        ));
    }

    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "State path must be a regular file.",
        ));
    }

    if metadata.len() > limit {
        return Err(io::Error::new(
            io::ErrorKind::FileTooLarge,
            "State file exceeds the size limit.",
        ));
    }

    check(path)?;
    fs::read(path).map(Some)
}

pub fn save(path: impl AsRef<Path>, content: impl AsRef<[u8]>) -> io::Result<()> {
    let path = path.as_ref();

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    reject_link(path)?;

    let stamp = stamp();
    let temporary = path.with_file_name(format!(".{}.tmp-{}", name(path), stamp));
    let backup = path.with_file_name(format!(".{}.backup-{}", name(path), stamp));
    let journal = path.with_file_name(format!(".{}.txn-{}", name(path), stamp));
    let live = live(path, stamp);

    // Held for the whole save, so another process's recovery leaves this transaction alone
    // while it is in progress. The operating system releases it if this process dies.
    let mut options = OpenOptions::new();

    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);

    let owner = options.open(&live)?;

    match owner.lock() {
        Ok(()) => {}

        Err(error) if error.kind() == io::ErrorKind::Unsupported => {}

        Err(error) => {
            let _ = fs::remove_file(&live);

            return Err(error);
        }
    }

    let result = (|| {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        let mut file = options.open(&temporary)?;
        file.write_all(content.as_ref())?;
        file.sync_all()?;
        private(&temporary)?;

        let mut transaction = Transaction {
            path: name(path),
            temporary: name(&temporary),
            backup: name(&backup),
            phase: "prepared".into(),
        };

        write_journal(&journal, &transaction)?;

        // The backup is a hard link, or a copy where linking fails, so the previous file stays
        // in place until the rename below replaces it in one step. Moving it aside instead
        // would let readers find it missing, and Windows can refuse a link while one reads.
        if matches!(fs::symlink_metadata(path), Ok(metadata) if metadata.is_file()) {
            if fs::hard_link(path, &backup).is_err() {
                copy_aside(path, &backup)?;
            }

            transaction.phase = "backed_up".into();
            write_journal(&journal, &transaction)?;
        }

        fs::rename(&temporary, path)?;
        private(path)?;
        transaction.phase = "installed".into();
        write_journal(&journal, &transaction)?;
        let _ = fs::remove_file(&backup);
        fs::remove_file(&journal)?;

        #[cfg(unix)]
        if let Some(folder) = folder(path) {
            File::open(folder)?.sync_all()?;
        }

        Ok::<(), io::Error>(())
    })();

    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }

    let _ = fs::remove_file(&live);

    drop(owner);

    result
}

/// The folder that holds PATH. A bare file name has an empty parent, which cannot be opened.
fn folder(path: &Path) -> Option<&Path> {
    let parent = path.parent()?;

    Some(if parent.as_os_str().is_empty() { Path::new(".") } else { parent })
}

/// Copies FROM into a new private BACKUP. Unlike `fs::copy`, it never writes through a file or
/// link already at BACKUP, and it removes a partial copy, which recovery would not clean up.
fn copy_aside(from: &Path, backup: &Path) -> io::Result<()> {
    let mut options = OpenOptions::new();

    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);

    let mut target = options.open(backup)?;

    let copied = (|| {
        io::copy(&mut File::open(from)?, &mut target)?;
        target.sync_all()?;
        private(backup)
    })();

    if copied.is_err() {
        drop(target);

        let _ = fs::remove_file(backup);
    }

    copied
}

/// The file a saving process holds locked while its transaction for PATH is in progress.
fn live(path: &Path, stamp: impl std::fmt::Display) -> std::path::PathBuf {
    path.with_file_name(format!(".{}.live-{}", name(path), stamp))
}

/// Whether another process may still hold the transaction with this NONCE open. A missing file
/// means the writer finished, crashed before it existed, or predates these files. When the
/// state cannot be told, the transaction is left alone for a later recovery.
fn in_progress(path: &Path, stamp: &str) -> bool {
    let file = match File::open(live(path, stamp)) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return false,
        Err(_) => return true,
    };

    match file.try_lock() {
        Ok(()) => false,
        Err(fs::TryLockError::Error(error)) if error.kind() == io::ErrorKind::Unsupported => false,
        Err(_) => true,
    }
}

/// Treat a file that another recovery already moved or removed as handled.
fn settled(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

pub fn append(path: impl AsRef<Path>, content: impl AsRef<[u8]>) -> io::Result<()> {
    let path = path.as_ref();

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    reject_link(path)?;

    let mut options = OpenOptions::new();

    options.append(true).create(true);
    #[cfg(unix)]
    options.mode(0o600);

    let mut file = options.open(path)?;

    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Append path must be a regular file.",
        ));
    }

    private(path)?;
    file.write_all(content.as_ref())?;
    file.sync_all()
}

pub fn append_jsonl(path: impl AsRef<Path>, record: impl AsRef<[u8]>) -> io::Result<()> {
    let record = record.as_ref();

    if record.last() != Some(&b'\n') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "JSONL record must end with a newline.",
        ));
    }

    let path = path.as_ref();

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    reject_link(path)?;

    let mut options = OpenOptions::new();

    options.read(true).write(true).create(true);
    #[cfg(unix)]
    options.mode(0o600);

    let mut file = options.open(path)?;

    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Append path must be a regular file.",
        ));
    }

    private(path)?;

    let length = file.metadata()?.len();

    if length > 0 {
        file.seek(SeekFrom::End(-1))?;

        let mut last = [0_u8; 1];

        file.read_exact(&mut last)?;

        if last[0] != b'\n' {
            let mut start = length;
            let mut chunk = [0_u8; 8192];

            while start > 0 {
                let chunk_start = start.saturating_sub(chunk.len() as u64);
                let count = (start - chunk_start) as usize;

                file.seek(SeekFrom::Start(chunk_start))?;
                file.read_exact(&mut chunk[..count])?;

                if let Some(index) = chunk[..count].iter().rposition(|byte| *byte == b'\n') {
                    start = chunk_start + index as u64 + 1;
                    break;
                }

                start = chunk_start;
            }

            file.seek(SeekFrom::Start(start))?;

            if serde_json::from_reader::<_, serde_json::Value>(
                (&mut file).take(length.saturating_sub(start)),
            )
            .is_ok()
            {
                file.seek(SeekFrom::End(0))?;

                file.write_all(b"\n")?;
            } else {
                file.set_len(start)?;
            }
        }
    }

    file.seek(SeekFrom::End(0))?;
    file.write_all(record)?;
    file.sync_all()
}

pub fn recover(path: impl AsRef<Path>) -> io::Result<()> {
    let path = path.as_ref();

    let Some(parent) = folder(path) else {
        return Ok(());
    };

    let prefix = format!(".{}.txn-", name(path));

    let entries = match fs::read_dir(parent) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };

    for entry in entries {
        let entry = entry?;
        let journal = entry.path();

        if !entry.file_name().to_string_lossy().starts_with(&prefix) {
            continue;
        }

        // A journal that vanished or is being replaced belongs to a writer that is still busy.
        let content = match fs::read(&journal) {
            Ok(content) => content,
            Err(error) if error.kind() == io::ErrorKind::NotFound || replacing(&error) => continue,
            Err(error) => return Err(error),
        };

        let transaction: Transaction = match serde_json::from_slice(&content) {
            Ok(transaction) => transaction,

            Err(_) => {
                let _ = fs::remove_file(journal);
                continue;
            }
        };

        if transaction.path != name(path) {
            continue;
        }

        let journal_name = entry.file_name();
        let suffix = journal_name.to_str().and_then(|value| value.strip_prefix(&prefix));

        if !suffix.is_some_and(|suffix| {
            !suffix.is_empty()
                && !suffix.contains(['/', '\\', ':'])
                && transaction.temporary == format!(".{}.tmp-{suffix}", name(path))
                && transaction.backup == format!(".{}.backup-{suffix}", name(path))
        }) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "State journal references do not match its transaction files.",
            ));
        }

        let stamp = suffix.unwrap_or_default();

        if in_progress(path, stamp) {
            continue;
        }

        let temporary = parent.join(&transaction.temporary);
        let backup = parent.join(&transaction.backup);

        match transaction.phase.as_str() {
            "backed_up" if !regular(path) => {
                if regular(&temporary) {
                    settled(fs::rename(&temporary, path))?;
                } else if regular(&backup) {
                    settled(fs::rename(&backup, path))?;
                }
            }

            "prepared" if regular(path) => {
                let _ = fs::remove_file(&temporary);
            }

            "prepared" | "installed" if !regular(path) && regular(&backup) => {
                settled(fs::rename(&backup, path))?;
            }

            _ => {}
        }

        if regular(path) {
            settled(private(path))?;
        }

        let _ = fs::remove_file(temporary);
        let _ = fs::remove_file(backup);
        let _ = fs::remove_file(journal);
        let _ = fs::remove_file(live(path, stamp));
    }

    Ok(())
}

pub fn private(path: impl AsRef<Path>) -> io::Result<()> {
    let path = path.as_ref();

    let metadata = metadata(path)?;

    #[cfg(windows)]
    let _ = metadata;

    #[cfg(unix)]
    {
        let mut permissions = metadata.permissions();
        permissions.set_mode(0o600);
        fs::set_permissions(path, permissions)?;
    }

    #[cfg(windows)]
    protect(path)?;

    Ok(())
}

/// Keeps a folder of Krabb's state to its owner, and on Windows the service account and SYSTEM,
/// so every file made in it later is private too, as `0700` does on Unix.
pub fn private_folder(path: impl AsRef<Path>) -> io::Result<()> {
    let path = path.as_ref();

    // A home may sit behind a link, as it always could; what it leads to must be a folder.
    if !fs::metadata(path)?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "A private folder must be a folder.",
        ));
    }

    #[cfg(unix)]
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;

    #[cfg(windows)]
    if !system() {
        protect_folder(path)?;
    }

    Ok(())
}

/// Keeps FOLDER to the account Krabb runs as, the service account, and SYSTEM, once: a folder
/// already protected keeps its grants, such as a sandbox's on the workspace, and nothing is
/// rewritten by name on every start. A system install's folders get their grants at install.
#[cfg(windows)]
fn protect_folder(path: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::{
        Foundation::{ERROR_SUCCESS, LocalFree},
        Security::{
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, GetNamedSecurityInfoW,
                SDDL_REVISION_1, SE_FILE_OBJECT, SetNamedSecurityInfoW,
            },
            DACL_SECURITY_INFORMATION, GetSecurityDescriptorControl, GetSecurityDescriptorDacl,
            PROTECTED_DACL_SECURITY_INFORMATION,
        },
    };

    const PROTECTED: u16 = 0x1000;

    let mut name = path.as_os_str().encode_wide().chain(Some(0)).collect::<Vec<_>>();
    let (mut dacl, mut current) = (std::ptr::null_mut(), std::ptr::null_mut());

    // SAFETY: NAME is terminated, and CURRENT receives a descriptor LocalFree releases.
    let read = unsafe {
        GetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut dacl,
            std::ptr::null_mut(),
            &mut current,
        )
    };

    if read != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(read as i32));
    }

    let (mut control, mut revision) = (0, 0);

    // SAFETY: CURRENT is the descriptor read above.
    let known = unsafe { GetSecurityDescriptorControl(current, &mut control, &mut revision) } != 0;

    // SAFETY: CURRENT came from the call above and is freed once.
    unsafe { LocalFree(current) };

    if known && control & PROTECTED != 0 {
        return Ok(());
    }

    // The account running Krabb, not the folder's owner: an elevated terminal makes folders
    // Administrators own, which the same person's normal terminal cannot use. A service
    // account, such as the LocalService a Windows service installed before 0.1.0-rc.9 runs
    // the daemon as, keeps the person who owns the home instead, as files do.
    let user = match user()? {
        user if SERVICE_ACCOUNTS.contains(&user.as_str()) => principal(path, owner)?,
        user => user,
    };

    let sddl = format!("D:PAI(A;OICI;FA;;;{user})(A;OICI;FA;;;{SERVICE_SID})(A;OICI;FA;;;SY)\0")
        .encode_utf16()
        .collect::<Vec<_>>();

    let mut security = std::ptr::null_mut();

    // SAFETY: SDDL is terminated, and SECURITY receives a descriptor LocalFree releases.
    let made = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut security,
            std::ptr::null_mut(),
        )
    };

    if made == 0 {
        return Err(io::Error::last_os_error());
    }

    let (mut present, mut defaulted, mut list) = (0, 0, std::ptr::null_mut());

    // SAFETY: SECURITY is valid and LIST points into it.
    let got =
        unsafe { GetSecurityDescriptorDacl(security, &mut present, &mut list, &mut defaulted) };

    let failed = io::Error::last_os_error();

    // SAFETY: NAME is terminated and LIST is the list read above.
    let written = (got != 0).then(|| unsafe {
        SetNamedSecurityInfoW(
            name.as_mut_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            list,
            std::ptr::null(),
        )
    });

    // SAFETY: SECURITY came from the conversion above and is freed once.
    unsafe { LocalFree(security.cast()) };

    match written {
        Some(ERROR_SUCCESS) => Ok(()),
        Some(error) => Err(io::Error::from_raw_os_error(error as i32)),
        None => Err(failed),
    }
}

/// The SID of the account this process runs as.
#[cfg(windows)]
fn user() -> io::Result<String> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, LocalFree},
        Security::{
            Authorization::ConvertSidToStringSidW, GetTokenInformation, TOKEN_QUERY, TOKEN_USER,
            TokenUser,
        },
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };

    let mut token = std::ptr::null_mut();

    // SAFETY: TOKEN receives this process's token, closed below.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }

    let mut buffer = [0_u64; 16];
    let mut size = 0;

    // SAFETY: TOKEN is valid and BUFFER, aligned for the structure, holds it and its SID.
    let read = unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            std::mem::size_of_val(&buffer) as u32,
            &mut size,
        )
    };

    let failed = io::Error::last_os_error();

    // SAFETY: TOKEN is owned here and closed once.
    unsafe { CloseHandle(token) };

    if read == 0 {
        return Err(failed);
    }

    // SAFETY: BUFFER now holds a TOKEN_USER.
    let sid = unsafe { (*(buffer.as_ptr() as *const TOKEN_USER)).User.Sid };

    let mut text = std::ptr::null_mut();

    // SAFETY: SID is valid, and TEXT receives a string LocalFree releases.
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return Err(io::Error::last_os_error());
    }

    // SAFETY: TEXT is a terminated string the call allocated.
    let length = (0..).take_while(|index| unsafe { *text.add(*index) } != 0).count();

    // SAFETY: TEXT holds LENGTH units before its terminator.
    let sid = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, length) });

    // SAFETY: TEXT came from the call above and is freed once.
    unsafe { LocalFree(text.cast()) };

    Ok(sid)
}

pub fn credential(path: impl AsRef<Path>) -> io::Result<()> {
    let path = path.as_ref();

    check(path)?;

    if metadata(path)?.len() > CREDENTIAL_LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::FileTooLarge,
            "Credential file exceeds the size limit.",
        ));
    }

    Ok(())
}

pub fn check(path: impl AsRef<Path>) -> io::Result<()> {
    let path = path.as_ref();
    let metadata = metadata(path)?;

    #[cfg(windows)]
    let _ = metadata;

    #[cfg(unix)]
    if metadata.permissions().mode() & 0o077 != 0 {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "State file must be private."));
    }

    #[cfg(windows)]
    protect(path)?;
    Ok(())
}

fn metadata(path: &Path) -> io::Result<std::fs::Metadata> {
    let metadata = fs::symlink_metadata(path)?;

    if metadata.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "State file cannot be a symbolic link.",
        ));
    }

    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "State path must be a regular file.",
        ));
    }

    Ok(metadata)
}

fn regular(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file())
}

fn write_journal(path: &Path, transaction: &Transaction) -> io::Result<()> {
    let bytes = serde_json::to_vec(transaction).map_err(io::Error::other)?;
    let temporary = path.with_file_name(format!(".journal-{}-{}", name(path), stamp()));
    let mut options = OpenOptions::new();

    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);

    let mut file = options.open(&temporary)?;

    let result = (|| {
        private(&temporary)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        fs::rename(&temporary, path)?;

        #[cfg(unix)]
        if let Some(folder) = folder(path) {
            File::open(folder)?.sync_all()?;
        }

        Ok(())
    })();

    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }

    result
}

fn reject_link(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "State file cannot be a symbolic link.",
        )),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn name(path: &Path) -> String {
    path.file_name().and_then(|value| value.to_str()).unwrap_or("state").into()
}

fn stamp() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |value| value.as_nanos())
}

/// Prepare existing private state for the Windows Krabb virtual service account.
#[cfg(windows)]
pub fn service(path: impl AsRef<Path>) -> io::Result<()> {
    let mut pending = vec![path.as_ref().to_path_buf()];

    while let Some(path) = pending.pop() {
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };

        if metadata.file_type().is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Service state cannot contain symbolic links.",
            ));
        }

        protect(&path)?;

        if metadata.is_dir() {
            for entry in fs::read_dir(&path)? {
                pending.push(entry?.path());
            }
        }
    }

    Ok(())
}

/// Gives the item at PATH, inside the system home WITHIN, the grants of the system folders:
/// SYSTEM, Administrators, and the service account. An update moves files in from folders only
/// administrators reach, and a moved file keeps the permissions it had there.
///
/// It works on one open handle, which a link swapped in later cannot redirect, and only on what
/// an administrator made there: an item owned by Administrators or SYSTEM, with a single name,
/// that is not a link and really lives in WITHIN. Anything else is left as it is, and the
/// answer says whether the item changed.
#[cfg(windows)]
pub fn hand_back(path: &Path, within: &Path) -> io::Result<bool> {
    use std::os::windows::{
        ffi::OsStringExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    };

    use windows_sys::Win32::{
        Foundation::{ERROR_SUCCESS, LocalFree},
        Security::{
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
                GetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT,
            },
            DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
            PROTECTED_DACL_SECURITY_INFORMATION, SetKernelObjectSecurity,
        },
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OPEN_REPARSE_POINT, GetFileInformationByHandle, GetFinalPathNameByHandleW,
        },
    };

    const READ_CONTROL: u32 = 0x0002_0000;
    const WRITE_DAC: u32 = 0x0004_0000;
    const READ_ATTRIBUTES: u32 = 0x80;
    const MODIFY: &str = "0x1301bf";

    let file = fs::OpenOptions::new()
        .access_mode(READ_CONTROL | WRITE_DAC | READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;

    let handle = file.as_raw_handle();
    let metadata = file.metadata()?;

    if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Ok(false);
    }

    // SAFETY: the structure is plain C data the call fills.
    let mut information = unsafe { std::mem::zeroed::<BY_HANDLE_FILE_INFORMATION>() };

    // SAFETY: HANDLE is open and INFORMATION is sized for the answer.
    if unsafe { GetFileInformationByHandle(handle, &mut information) } == 0 {
        return Err(io::Error::last_os_error());
    }

    if !metadata.is_dir() && information.nNumberOfLinks != 1 {
        return Ok(false);
    }

    let mut buffer = vec![0_u16; 32_768];

    // SAFETY: HANDLE is open and BUFFER holds the length given.
    let length =
        unsafe { GetFinalPathNameByHandleW(handle, buffer.as_mut_ptr(), buffer.len() as u32, 0) }
            as usize;

    if length == 0 || length >= buffer.len() {
        return Err(io::Error::last_os_error());
    }

    let lower = |path: &Path| path.to_string_lossy().to_lowercase();
    let real = lower(Path::new(&std::ffi::OsString::from_wide(&buffer[..length])));
    let home = lower(&fs::canonicalize(within)?);

    if !real.starts_with(&format!("{}\\", home.trim_end_matches('\\'))) {
        return Ok(false);
    }

    let (mut owner, mut descriptor) = (std::ptr::null_mut(), std::ptr::null_mut());

    // SAFETY: HANDLE is open for READ_CONTROL, and DESCRIPTOR receives the buffer OWNER points
    // into, which LocalFree releases.
    let read = unsafe {
        GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut descriptor,
        )
    };

    if read != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(read as i32));
    }

    let mut text = std::ptr::null_mut();

    // SAFETY: OWNER points into DESCRIPTOR, and TEXT receives a string LocalFree releases.
    let converted = unsafe { ConvertSidToStringSidW(owner, &mut text) } != 0;

    let sid = converted.then(|| {
        // SAFETY: TEXT is a terminated string the call allocated.
        let length = (0..).take_while(|index| unsafe { *text.add(*index) } != 0).count();

        // SAFETY: TEXT holds LENGTH units before its terminator.
        String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, length) })
    });

    // SAFETY: both buffers came from the calls above and are freed once.
    unsafe {
        if !text.is_null() {
            LocalFree(text.cast());
        }

        LocalFree(descriptor);
    }

    if !matches!(sid.as_deref(), Some("S-1-5-32-544" | "S-1-5-18")) {
        return Ok(false);
    }

    let inheritance = if metadata.is_dir() { "OICI" } else { "" };

    let sddl = format!(
        "D:PAI(A;{inheritance};FA;;;SY)(A;{inheritance};FA;;;BA)(A;{inheritance};{MODIFY};;;{SERVICE_SID})\0"
    )
    .encode_utf16()
    .collect::<Vec<_>>();

    let mut security = std::ptr::null_mut();

    // SAFETY: SDDL is terminated, and SECURITY receives a descriptor LocalFree releases.
    let made = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut security,
            std::ptr::null_mut(),
        )
    };

    if made == 0 {
        return Err(io::Error::last_os_error());
    }

    // On the handle alone: a write by name would pass the grants down to whatever the folder
    // already holds, links the service account placed included, which no check here has seen.
    // SAFETY: HANDLE is open for WRITE_DAC and SECURITY is the descriptor made above.
    let written = unsafe {
        SetKernelObjectSecurity(
            handle,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            security,
        )
    };

    // SAFETY: SECURITY came from the conversion above and is freed once.
    unsafe { LocalFree(security.cast()) };

    if written == 0 { Err(io::Error::last_os_error()) } else { Ok(true) }
}

#[cfg(windows)]
fn owner(path: &Path) -> io::Result<String> {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::{
        Foundation::{ERROR_SUCCESS, LocalFree},
        Security::{
            Authorization::{ConvertSidToStringSidW, GetNamedSecurityInfoW, SE_FILE_OBJECT},
            OWNER_SECURITY_INFORMATION,
        },
    };

    let wide = fs::canonicalize(path)?
        .as_os_str()
        .encode_wide()
        .map(windows_separator)
        .chain(Some(0))
        .collect::<Vec<_>>();

    let mut descriptor = std::ptr::null_mut();
    let mut sid = std::ptr::null_mut();

    let result = unsafe {
        GetNamedSecurityInfoW(
            wide.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut sid,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut descriptor,
        )
    };

    if result != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(result as i32));
    }

    let mut text = std::ptr::null_mut();
    let converted = unsafe { ConvertSidToStringSidW(sid, &mut text) };

    let error = io::Error::last_os_error();

    unsafe { LocalFree(descriptor) };

    if converted == 0 {
        return Err(error);
    }

    let mut length = 0;

    while unsafe { *text.add(length) } != 0 {
        length += 1;
    }

    let value = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, length) });

    unsafe { LocalFree(text.cast()) };

    Ok(value)
}

#[cfg(any(windows, test))]
fn principal(
    path: &Path,
    mut owner: impl FnMut(&Path) -> io::Result<String>,
) -> io::Result<String> {
    // Service-created files belong to the service account; retain the user's access
    // by finding the owning account of their enclosing data directory.
    for ancestor in path.ancestors() {
        let sid = owner(ancestor)?;

        if !SERVICE_ACCOUNTS.contains(&sid.as_str()) {
            return Ok(sid);
        }
    }

    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        "Service state needs a user-owned directory.",
    ))
}

#[cfg(windows)]
fn protect(path: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::{
        Foundation::{ERROR_SUCCESS, LocalFree},
        Security::{
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
                SE_FILE_OBJECT, SetNamedSecurityInfoW,
            },
            DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl,
            PROTECTED_DACL_SECURITY_INFORMATION,
        },
    };

    let mut wide = fs::canonicalize(path)?
        .as_os_str()
        .encode_wide()
        .map(windows_separator)
        .chain(Some(0))
        .collect::<Vec<_>>();

    let mut descriptor = std::ptr::null_mut();
    let mut length = 0;

    let principal = match user()? {
        // The service account, and a system install's administrators, keep the person who owns
        // the home; anyone else is the person running Krabb, whose own terminal must still open
        // what an elevated one of theirs saved, since Administrators is deny-only there.
        user if system() || SERVICE_ACCOUNTS.contains(&user.as_str()) => principal(path, owner)?,
        user => user,
    };

    let inheritance = if fs::symlink_metadata(path)?.is_dir() { "OICI" } else { "" };

    let security = format!(
        "D:P(A;{inheritance};FA;;;{principal})(A;{inheritance};FA;;;{SERVICE_SID})(A;{inheritance};FA;;;SY)\0"
    )
        .encode_utf16()
        .collect::<Vec<_>>();

    let converted = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            security.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            &mut length,
        )
    };

    if converted == 0 {
        return Err(io::Error::last_os_error());
    }

    let mut present = 0;
    let mut defaulted = 0;
    let mut dacl = std::ptr::null_mut();

    let result =
        unsafe { GetSecurityDescriptorDacl(descriptor, &mut present, &mut dacl, &mut defaulted) };

    if result == 0 {
        unsafe { LocalFree(descriptor.cast()) };

        return Err(io::Error::last_os_error());
    }

    let result = unsafe {
        SetNamedSecurityInfoW(
            wide.as_mut_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            dacl,
            std::ptr::null_mut(),
        )
    };

    unsafe { LocalFree(descriptor.cast()) };

    if result != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(result as i32));
    }

    Ok(())
}

#[cfg(windows)]
fn windows_separator(value: u16) -> u16 {
    if value == b'/' as u16 { b'\\' as u16 } else { value }
}

#[cfg(test)]
mod tests {
    mod recovery;

    use super::{
        Transaction, append, append_jsonl, check, credential, load, private, recover, save,
    };

    use std::fs;

    #[cfg(windows)]
    #[test]
    fn win32_paths_use_native_separators() {
        assert_eq!(super::windows_separator(b'/' as u16), b'\\' as u16);
        assert_eq!(super::windows_separator(b'\\' as u16), b'\\' as u16);
    }

    pub(super) fn root(name: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("krabb-file-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn parallel_saves_keep_independent_transaction_journals() {
        let root = root("parallel-journals");
        let barrier = std::sync::Barrier::new(8);

        std::thread::scope(|scope| {
            for index in 0..8 {
                let path = root.join(format!("state-{index}.json"));
                let barrier = &barrier;
                scope.spawn(move || {
                    barrier.wait();

                    for revision in 0..20 {
                        save(&path, revision.to_string()).unwrap();
                    }
                });
            }
        });

        for index in 0..8 {
            assert_eq!(load(root.join(format!("state-{index}.json")), 16).unwrap().unwrap(), b"19");
        }

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn recovery_leaves_a_transaction_that_another_writer_still_holds() {
        let root = root("live-transaction");
        let path = root.join("state.json");
        let temporary = root.join(".state.json.tmp-test");
        let journal = root.join(".state.json.txn-test");
        let live = super::live(&path, "test");

        fs::write(&path, b"saved").unwrap();
        fs::write(&temporary, b"next").unwrap();
        super::private(&path).unwrap();

        let transaction = Transaction {
            path: "state.json".into(),
            temporary: ".state.json.tmp-test".into(),
            backup: ".state.json.backup-test".into(),
            phase: "prepared".into(),
        };

        super::write_journal(&journal, &transaction).unwrap();

        let writer = fs::OpenOptions::new().write(true).create_new(true).open(&live).unwrap();

        writer.lock().unwrap();

        assert_eq!(load(&path, 32).unwrap().unwrap(), b"saved");
        assert!(temporary.exists() && journal.exists(), "a live transaction must be left alone");

        drop(writer);

        assert_eq!(load(&path, 32).unwrap().unwrap(), b"saved");
        assert!(!temporary.exists() && !journal.exists() && !live.exists());

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_copied_backup_never_writes_through_an_existing_file() {
        let root = root("copy-aside");
        let path = root.join("state.json");
        let backup = root.join(".state.json.backup-test");

        fs::write(&path, b"saved").unwrap();
        fs::write(&backup, b"planted").unwrap();

        let error = super::copy_aside(&path, &backup).unwrap_err();

        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&backup).unwrap(), b"planted");

        fs::remove_file(&backup).unwrap();
        super::copy_aside(&path, &backup).unwrap();

        assert_eq!(fs::read(&backup).unwrap(), b"saved");
        assert_eq!(fs::read(&path).unwrap(), b"saved");

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn readers_never_break_a_concurrent_save_of_the_same_file() {
        let root = root("save-while-loading");
        let path = root.join("state.json");
        let done = std::sync::atomic::AtomicBool::new(false);

        save(&path, b"0").unwrap();

        std::thread::scope(|scope| {
            for _ in 0..3 {
                scope.spawn(|| {
                    while !done.load(std::sync::atomic::Ordering::Relaxed) {
                        assert!(load(&path, 16).unwrap().is_some(), "the file never goes missing");
                    }
                });
            }

            for revision in 1..=300 {
                save(&path, revision.to_string()).unwrap();
            }

            done.store(true, std::sync::atomic::Ordering::Relaxed);
        });

        assert_eq!(load(&path, 16).unwrap().unwrap(), b"300");

        let leftovers = fs::read_dir(&root).unwrap().count();

        assert_eq!(leftovers, 1, "only state.json remains");

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_missing_file_is_believed_only_when_nobody_is_saving_it() {
        let root = root("missing-while-saving");
        let path = root.join("state.json");
        let live = super::live(&path, "test");

        assert!(!super::replaced(&path), "a file that never existed is missing");

        let writer = fs::OpenOptions::new().write(true).create_new(true).open(&live).unwrap();

        writer.lock().unwrap();

        assert!(super::replaced(&path), "a writer holds the save open");
        assert!(!super::replaced(&root.join("other.json")), "another file is not being saved");

        drop(writer);

        assert!(live.exists());
        assert!(!super::replaced(&path), "a crashed writer does not count");

        fs::write(&path, b"saved").unwrap();

        assert!(super::replaced(&path), "the save finished meanwhile");

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn incomplete_journal_replacement_keeps_the_previous_recovery_record() {
        let root = root("journal-replacement");
        let path = root.join("state.json");
        let backup = root.join(".state.json.backup-test");
        let journal = root.join(".state.json.txn-test");
        fs::write(&path, b"saved").unwrap();
        let mut transaction = Transaction {
            path: "state.json".into(),
            temporary: ".state.json.tmp-test".into(),
            backup: ".state.json.backup-test".into(),
            phase: "prepared".into(),
        };

        super::write_journal(&journal, &transaction).unwrap();
        fs::rename(&path, &backup).unwrap();
        fs::write(root.join(".journal-interrupted"), b"{\"path\":").unwrap();

        assert_eq!(load(&path, 32).unwrap().unwrap(), b"saved");

        super::write_journal(&journal, &transaction).unwrap();
        transaction.phase = "backed_up".into();
        super::write_journal(&journal, &transaction).unwrap();
        let published: Transaction = serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();

        assert_eq!(published.phase, "backed_up");
        check(&journal).unwrap();
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn saves_and_loads_private_content() {
        let root = root("roundtrip");
        let path = root.join("state.json");
        save(&path, b"hello").unwrap();

        assert_eq!(load(&path, 16).unwrap().as_deref(), Some(&b"hello"[..]));
        check(&path).unwrap();
        private(&path).unwrap();
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn private_transactions_support_long_paths() {
        let root = root("long-path");
        let path =
            root.join("a".repeat(80)).join("b".repeat(80)).join("c".repeat(80)).join("record.md");

        assert!(path.as_os_str().len() > 260);

        save(&path, b"original").unwrap();
        check(&path).unwrap();
        save(&path, b"updated").unwrap();
        private(&path).unwrap();

        assert_eq!(load(&path, 16).unwrap().as_deref(), Some(b"updated".as_slice()));

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn appends_to_private_files_without_replacing_existing_content() {
        let root = root("append");
        let path = root.join("logs/schedule.jsonl");

        append(&path, b"{\"run\":1}\n").unwrap();
        append(&path, b"{\"run\":2}\n").unwrap();

        assert_eq!(fs::read(&path).unwrap(), b"{\"run\":1}\n{\"run\":2}\n");
        check(&path).unwrap();

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn jsonl_append_discards_a_torn_trailing_record() {
        let root = root("append-jsonl-torn");
        let path = root.join("logs/schedule.jsonl");

        append_jsonl(&path, b"{\"run\":1}\n").unwrap();
        append(&path, b"{\"run\":").unwrap();
        append_jsonl(&path, b"{\"run\":2}\n").unwrap();

        assert_eq!(fs::read(&path).unwrap(), b"{\"run\":1}\n{\"run\":2}\n");

        fs::write(&path, b"{\"run\":3}").unwrap();
        append_jsonl(&path, b"{\"run\":4}\n").unwrap();

        assert_eq!(fs::read(&path).unwrap(), b"{\"run\":3}\n{\"run\":4}\n");

        let _ = fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn append_rejects_symbolic_links() {
        use std::os::unix::fs::symlink;

        let root = root("append-link");
        fs::create_dir_all(&root).unwrap();
        let target = root.join("target");
        let link = root.join("link");
        fs::write(&target, b"original").unwrap();
        symlink(&target, &link).unwrap();

        assert!(append(&link, b"unsafe").is_err());
        assert_eq!(fs::read(&target).unwrap(), b"original");

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_links() {
        let root = root("links");
        let target = root.join("target");
        let link = root.join("state.json");
        fs::write(&target, b"secret").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, &link).unwrap();
        #[cfg(windows)]
        std::os::windows::fs::symlink_file(&target, &link).unwrap();

        assert!(save(&link, b"changed").is_err());
        assert!(load(&link, 16).is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_oversized_credentials() {
        let root = root("credentials");
        let path = root.join("credentials.json");
        fs::write(&path, vec![b'x'; 1024 * 1024 + 1]).unwrap();

        assert!(credential(&path).is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn recovers_interrupted_transactions_and_rejects_invalid_state() {
        let root = root("recovery");
        let path = root.join("state.json");
        let temporary = root.join(".state.json.tmp-test");
        let journal = root.join(".state.json.txn-test");
        fs::write(&temporary, b"temporary").unwrap();
        fs::write(
            &journal,
            serde_json::to_vec(&Transaction {
                path: "state.json".into(),
                temporary: ".state.json.tmp-test".into(),
                backup: ".state.json.backup-test".into(),
                phase: "backed_up".into(),
            })
            .unwrap(),
        )
        .unwrap();

        recover(&path).unwrap();

        assert_eq!(fs::read(&path).unwrap(), b"temporary");

        fs::write(&path, b"current").unwrap();
        fs::write(&temporary, b"stale").unwrap();
        fs::write(&journal, b"not-json").unwrap();
        recover(&path).unwrap();

        assert!(!journal.exists());
        assert_eq!(fs::read(&path).unwrap(), b"current");

        assert!(load(root.join("missing"), 16).unwrap().is_none());
        fs::write(root.join("large"), b"0123456789").unwrap();

        assert!(load(root.join("large"), 2).is_err());
        fs::create_dir(root.join("directory")).unwrap();

        assert!(load(root.join("directory"), 16).is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn recovers_each_transaction_phase_and_validates_credentials() {
        let root = root("recovery-phases");
        let path = root.join("state.json");

        recover(std::path::Path::new("")).unwrap();

        assert!(recover(root.join("missing").join("state.json")).is_ok());

        fs::write(&path, b"current").unwrap();
        fs::write(root.join(".state.json.tmp-prepared"), b"stale").unwrap();
        write_transaction(&root, "prepared", "tmp-prepared", "backup-prepared");
        recover(&path).unwrap();

        assert_eq!(fs::read(&path).unwrap(), b"current");

        let _ = fs::remove_file(&path);
        fs::write(root.join(".state.json.backup-prepared"), b"prepared backup").unwrap();
        write_transaction(&root, "prepared", "tmp-prepared", "backup-prepared");
        recover(&path).unwrap();

        assert_eq!(fs::read(&path).unwrap(), b"prepared backup");

        let _ = fs::remove_file(&path);
        fs::write(root.join(".state.json.backup-installed"), b"installed backup").unwrap();
        write_transaction(&root, "installed", "tmp-installed", "backup-installed");
        recover(&path).unwrap();

        assert_eq!(fs::read(&path).unwrap(), b"installed backup");

        let _ = fs::remove_file(&path);
        fs::write(root.join(".state.json.backup-backed_up"), b"backed up backup").unwrap();
        write_transaction(&root, "backed_up", "tmp-backed_up", "backup-backed_up");
        recover(&path).unwrap();

        assert_eq!(fs::read(&path).unwrap(), b"backed up backup");

        fs::write(&path, b"current").unwrap();
        write_transaction_with_path(&root, "ignored", "prepared", "tmp", "backup");
        fs::write(root.join(".state.json.txn-unknown"), b"not-json").unwrap();
        recover(&path).unwrap();

        credential(&path).unwrap();
        let _ = fs::remove_dir_all(root);
    }

    fn write_transaction(root: &std::path::Path, phase: &str, temporary: &str, backup: &str) {
        write_transaction_with_path(root, "state.json", phase, temporary, backup);
    }

    fn write_transaction_with_path(
        root: &std::path::Path,
        path: &str,
        phase: &str,
        temporary: &str,
        backup: &str,
    ) {
        let journal = root.join(format!(".state.json.txn-{phase}"));
        fs::write(
            journal,
            serde_json::to_vec(&Transaction {
                path: path.into(),
                temporary: format!(".state.json.{temporary}"),
                backup: format!(".state.json.{backup}"),
                phase: phase.into(),
            })
            .unwrap(),
        )
        .unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn rejects_shared_credentials() {
        use std::os::unix::fs::PermissionsExt;

        let root = root("shared-credentials");
        let path = root.join("credentials.json");
        fs::write(&path, "secret").unwrap();
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_mode(0o644);
        fs::set_permissions(&path, permissions).unwrap();

        assert!(credential(&path).is_err());
        let _ = fs::remove_dir_all(root);
    }

    #[cfg(windows)]
    #[test]
    fn service_sid_matches_windows_account_identity() {
        let output =
            std::process::Command::new("sc.exe").args(["showsid", "Krabb"]).output().unwrap();

        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains(super::SERVICE_SID));
    }

    #[cfg(windows)]
    #[test]
    fn service_state_allows_only_the_person_service_and_system_after_replacement() {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::{
            Foundation::{ERROR_SUCCESS, LocalFree},
            Security::{
                ACCESS_ALLOWED_ACE,
                Authorization::{
                    ConvertSecurityDescriptorToStringSecurityDescriptorW, ConvertStringSidToSidW,
                    GetNamedSecurityInfoW, SDDL_REVISION_1, SE_FILE_OBJECT,
                },
                DACL_SECURITY_INFORMATION, EqualSid, GetAce, OWNER_SECURITY_INFORMATION,
            },
        };

        let root = root("service-access");
        let path = root.join("state.json");
        fs::write(&path, "old").unwrap();
        super::service(&root).unwrap();

        for content in ["first", "second"] {
            save(&path, content).unwrap();
            check(&path).unwrap();
            let wide = path.as_os_str().encode_wide().chain(Some(0)).collect::<Vec<_>>();
            let mut descriptor = std::ptr::null_mut();
            let mut owner = std::ptr::null_mut();
            let mut acl = std::ptr::null_mut();

            let result = unsafe {
                GetNamedSecurityInfoW(
                    wide.as_ptr(),
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION | OWNER_SECURITY_INFORMATION,
                    &mut owner,
                    std::ptr::null_mut(),
                    &mut acl,
                    std::ptr::null_mut(),
                    &mut descriptor,
                )
            };

            assert_eq!(result, ERROR_SUCCESS);

            let ace_count = unsafe { (*acl).AceCount };

            // The person running Krabb, whom an elevated terminal does not make the owner.
            let user = super::user().unwrap().encode_utf16().chain(Some(0)).collect::<Vec<_>>();
            let mut person = std::ptr::null_mut();

            assert_ne!(unsafe { ConvertStringSidToSidW(user.as_ptr(), &mut person) }, 0);

            let mut owner_allowed = false;

            for index in 0..u32::from(ace_count) {
                let mut ace = std::ptr::null_mut();

                assert_ne!(unsafe { GetAce(acl, index, &mut ace) }, 0);

                let ace = ace.cast::<ACCESS_ALLOWED_ACE>();
                let sid = unsafe { &raw mut (*ace).SidStart }.cast();

                owner_allowed |= unsafe { EqualSid(person, sid) } != 0;
            }

            unsafe { LocalFree(person) };

            assert!(owner_allowed);

            let mut text = std::ptr::null_mut();
            let mut length = 0;
            let result = unsafe {
                ConvertSecurityDescriptorToStringSecurityDescriptorW(
                    descriptor,
                    SDDL_REVISION_1,
                    DACL_SECURITY_INFORMATION,
                    &mut text,
                    &mut length,
                )
            };

            unsafe { LocalFree(descriptor) };

            assert_ne!(result, 0);

            let dacl = String::from_utf16_lossy(unsafe {
                std::slice::from_raw_parts(text, length as usize - 1)
            });

            unsafe { LocalFree(text.cast()) };

            assert!(dacl.starts_with("D:P"));
            assert!(dacl.contains("(A;;FA;;;SY)"));
            assert!(dacl.contains(&format!("(A;;FA;;;{})", super::SERVICE_SID)));
            assert_eq!(dacl.matches('(').count(), 3);
            assert_eq!(dacl.matches("(A;;FA;;;").count(), 3);
            assert_eq!(load(&path, 1024).unwrap().unwrap(), content.as_bytes());
        }

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn service_owned_state_retains_the_enclosing_users_access() {
        let path = std::path::Path::new("user/data/state.json");
        let user = "S-1-5-21-1-2-3-1001";

        for service in super::SERVICE_ACCOUNTS {
            let sid = super::principal(path, |path| {
                Ok(if path == std::path::Path::new("user") { user } else { service }.into())
            })
            .unwrap();

            assert_eq!(sid, user);
            assert!(super::principal(path, |_| Ok(service.into())).is_err());
        }

        assert_eq!(super::principal(path, |_| Ok(user.into())).unwrap(), user);
        assert!(super::principal(path, |_| Ok("S-1-5-18".into())).is_err());
        assert!(
            super::principal(path, |_| Err(std::io::Error::from(
                std::io::ErrorKind::PermissionDenied
            )))
            .is_err()
        );
    }
}
