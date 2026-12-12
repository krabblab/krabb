//! The system-wide install: a service run by its own account, with the OS system folders.
//!
//! An administrator's commands run as that account too, so every file they write stays
//! readable by the service.

use crate::*;

#[cfg(target_os = "macos")]
pub(crate) const ACCOUNT: &str = "_krabb";

#[cfg(not(target_os = "macos"))]
pub(crate) const ACCOUNT: &str = "krabb";

/// Where the system service definition lives.
pub(crate) fn unit_path() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        PathBuf::from("/Library/LaunchDaemons").join(format!("{MACOS_SERVICE_LABEL}.plist"))
    }

    #[cfg(target_os = "windows")]
    {
        krabb_file::Layout::current().config().join("service.xml")
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        PathBuf::from("/etc/systemd/system/krabb.service")
    }
}

/// Uses the system home when an administrator runs Krabb where a system install exists.
pub(crate) fn detect() {
    if cfg!(test) || !crate::access::superuser() || std::env::var_os("KRABB_HOME").is_some() {
        return;
    }

    #[cfg(not(windows))]
    let installed = unit_path().is_file()
        || krabb_file::Layout::system_standard(krabb_file::Os::current(), &|_| None)
            .config()
            .join("config.toml")
            .is_file();

    // Any account may create folders in ProgramData, and the definition sits in the current
    // home, which a person's own install has too, so only a folder administrators own counts;
    // its config may belong to the service, which saves it.
    #[cfg(windows)]
    let installed = {
        let config = windows_layout().config().to_path_buf();
        let owned = krabb_process::elevation::administered(&config).unwrap_or(false);

        // A folder that missed its protection lets any account add files, but none can make
        // one administrators or the service account own. The install's own definition counts
        // as on Linux, so the first commands after it, `krabb init` included, find the home.
        let trusted = |name: &str| {
            let owner = krabb_process::elevation::owner(&config.join(name)).ok().flatten();

            owner.is_some_and(|owner| {
                ["S-1-5-32-544", "S-1-5-18", krabb_file::SERVICE_SID].contains(&owner.as_str())
            })
        };

        owned && (trusted("config.toml") || trusted("service.xml"))
    };

    if installed {
        krabb_file::use_system();
    }
}

/// The system folders on Windows, in the ProgramData folder Windows names rather than any
/// variable an administrator's terminal carries.
#[cfg(windows)]
pub(crate) fn windows_layout() -> krabb_file::Layout {
    let data = krabb_process::elevation::program_data().ok();

    krabb_file::Layout::system_standard(krabb_file::Os::Windows, &|name| {
        (name == "ProgramData").then(|| data.clone()).flatten()
    })
}

/// Whether this process may run programs from the folders the service account can change. An
/// administrator's process on a system install does not, since that account could have
/// replaced them; on Windows nothing here can run them as that account instead.
pub(crate) fn executes_account_files() -> bool {
    trusts(krabb_file::system(), administrator())
}

/// Whether a process on a system install, or on a person's own install when SYSTEM is false,
/// may run what the service account can change.
pub(crate) fn trusts(system: bool, administrator: bool) -> bool {
    !(system && administrator)
}

/// Whether this process has an administrator's rights, rather than only the service account's.
fn administrator() -> bool {
    // The service's own process may run elevated, and it is the account the folders belong to.
    #[cfg(windows)]
    return crate::access::superuser()
        && krabb_process::elevation::account().is_ok_and(|sid| sid != krabb_file::SERVICE_SID);

    #[cfg(not(windows))]
    crate::access::superuser()
}

/// Why an administrator's terminal on a Windows system install starts no plugin.
#[cfg(windows)]
pub(crate) const REFUSED: &str = "An administrator's terminal does not start plugins on a system \
                                  install, since the service account can change them; the \
                                  service starts them.";

/// Runs this command again as the service account, when an administrator runs it against a
/// system home; returns its exit code, or `None` to run here.
///
/// Installing the service and updating Krabb need the administrator's rights themselves.
pub(crate) fn as_account(command: &Command) -> Option<std::process::ExitCode> {
    if !krabb_file::system()
        || !crate::access::superuser()
        || matches!(command, Command::Service { .. } | Command::Update(_) | Command::Version(_))
    {
        return None;
    }

    run_as_account()
}

#[cfg(unix)]
fn run_as_account() -> Option<std::process::ExitCode> {
    // Running on as root would leave files the service cannot read, so a failure stops here.
    let fail = |error: &dyn std::fmt::Display| {
        eprintln!("Could not run as the {ACCOUNT} service account: {error}");

        Some(std::process::ExitCode::FAILURE)
    };

    let mut command = match account_command(std::env::args_os().skip(1)) {
        Ok(command) => command,
        Err(error) => return fail(&error),
    };

    match command.status() {
        Ok(status) => {
            Some(std::process::ExitCode::from(status.code().unwrap_or(1).clamp(0, 255) as u8))
        }

        Err(error) => fail(&error),
    }
}

/// This Krabb executable with ARGS, set to run as the service account in the system home.
#[cfg(unix)]
pub(crate) fn account_command(
    args: impl IntoIterator<Item = impl AsRef<std::ffi::OsStr>>,
) -> Result<std::process::Command, PluginError> {
    use std::os::unix::process::CommandExt;

    let (uid, gid) = account()?;
    let executable = std::env::current_exe()?;
    let layout = krabb_file::Layout::current();

    if !layout.data().is_dir() {
        return Err(format!(
            "{} is missing; run `sudo krabb service install --system`",
            layout.data().display()
        )
        .into());
    }

    let mut command = std::process::Command::new(executable);

    // Std clears root's extra groups when it sets the user, so only the account's rights remain.
    command
        .args(args)
        .uid(uid)
        .gid(gid)
        .current_dir(layout.data())
        .env("KRABB_SYSTEM", "1")
        .env("KRABB_KEYRING", "0")
        .env("HOME", layout.data())
        .env("KRABB_CODEX_HOME", layout.data().join("codex"));

    Ok(command)
}

// Windows grants the service's virtual account access through folder permissions instead.
#[cfg(not(unix))]
fn run_as_account() -> Option<std::process::ExitCode> {
    None
}

/// The service account's user and group IDs.
#[cfg(unix)]
pub(crate) fn account() -> Result<(u32, u32), PluginError> {
    let id = |flag: &str| -> Result<u32, PluginError> {
        let output = command_output(std::process::Command::new("id").args([flag, ACCOUNT]))?;

        if !output.status.success() {
            return Err(format!("The {ACCOUNT} account does not exist.").into());
        }

        String::from_utf8_lossy(&output.stdout)
            .trim()
            .parse()
            .map_err(|_| format!("Could not read the {ACCOUNT} account.").into())
    };

    Ok((id("-u")?, id("-g")?))
}

/// Creates the service account when it is missing, and returns its IDs.
#[cfg(unix)]
pub(crate) fn ensure_account() -> Result<(u32, u32), PluginError> {
    if let Ok(ids) = account() {
        return Ok(ids);
    }

    create_account()?;
    account()
}

#[cfg(target_os = "linux")]
fn create_account() -> Result<(), PluginError> {
    let home = krabb_file::Layout::current().data().display().to_string();

    let useradd = std::process::Command::new("useradd")
        .args(["--system", "--user-group", "--no-create-home", "--home-dir", &home])
        .args(["--shell", "/usr/sbin/nologin", ACCOUNT])
        .output();

    // Distributions without shadow-utils, such as Alpine, have BusyBox `adduser` instead.
    let created = match useradd {
        Ok(output) => output.status.success(),
        Err(_) => command_output(std::process::Command::new("adduser").args([
            "-S",
            "-D",
            "-H",
            "-h",
            &home,
            "-s",
            "/sbin/nologin",
            ACCOUNT,
        ]))?
        .status
        .success(),
    };

    if !created {
        return Err(format!("Could not create the {ACCOUNT} service account.").into());
    }

    Ok(())
}

#[cfg(target_os = "macos")]
fn create_account() -> Result<(), PluginError> {
    let listed = command_output(
        std::process::Command::new("dscl").args([".", "-list", "/Users", "UniqueID"]),
    )?;

    let taken = String::from_utf8_lossy(&listed.stdout)
        .lines()
        .filter_map(|line| line.split_whitespace().nth(1)?.parse::<u32>().ok())
        .collect::<std::collections::BTreeSet<_>>();

    // Role accounts sit below 500, where macOS shows no login and creates no home.
    let id =
        (300..500).find(|id| !taken.contains(id)).ok_or("No free ID for the service account.")?;
    let user = format!("/Users/{ACCOUNT}");
    let group = format!("/Groups/{ACCOUNT}");
    let id = id.to_string();
    let (user, group, id) = (user.as_str(), group.as_str(), id.as_str());

    for args in [
        vec![".", "-create", group],
        vec![".", "-create", group, "PrimaryGroupID", id],
        vec![".", "-create", user],
        vec![".", "-create", user, "UniqueID", id],
        vec![".", "-create", user, "PrimaryGroupID", id],
        vec![".", "-create", user, "UserShell", "/usr/bin/false"],
        vec![".", "-create", user, "NFSHomeDirectory", "/var/empty"],
        vec![".", "-create", user, "IsHidden", "1"],
    ] {
        if !command_output(std::process::Command::new("dscl").args(args))?.status.success() {
            return Err(format!("Could not create the {ACCOUNT} service account.").into());
        }
    }

    Ok(())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
#[cfg(unix)]
fn create_account() -> Result<(), PluginError> {
    Err("Create the service account by hand on this platform.".into())
}

/// Creates the system folders and gives them to the service account.
///
/// Only the folders themselves change owner: walking into them as root would let the account
/// redirect the walk with a link and take over any file on the machine.
#[cfg(unix)]
pub(crate) fn prepare(uid: u32, gid: u32) -> Result<(), PluginError> {
    let layout = krabb_file::Layout::current();

    for kind in krabb_file::Kind::ALL {
        let folder = layout.path(kind);

        if ["/root", "/home", "/Users"].iter().any(|home| folder.starts_with(home)) {
            return Err(format!(
                "The {} folder {} is in a person's home, which the service cannot use.",
                kind.name(),
                folder.display()
            )
            .into());
        }

        std::fs::create_dir_all(folder)?;

        if std::fs::symlink_metadata(folder)?.file_type().is_symlink() {
            return Err(format!(
                "{} is a link, so it cannot be a system folder.",
                folder.display()
            )
            .into());
        }

        std::os::unix::fs::lchown(folder, Some(uid), Some(gid))?;
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700))?;
    }

    runtime_entry()?;

    #[cfg(target_os = "macos")]
    early_logs(uid, gid)?;

    Ok(())
}

/// Creates [`EARLY_LOGS`] owned by root and wheel, readable by everyone, and refuses one anyone
/// but root could change, where launchd could be led elsewhere. [`EARLY_LOG`] inside it belongs
/// to the service account, since launchd opens it as the account the daemon runs as, and the
/// daemon never starts when that account cannot open it; the account still cannot swap the file
/// for a link, because only root can change the folder.
#[cfg(target_os = "macos")]
pub(crate) fn early_logs(uid: u32, gid: u32) -> Result<(), PluginError> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

    let folder = Path::new(EARLY_LOGS);

    match std::fs::DirBuilder::new().mode(0o755).create(folder) {
        Ok(()) => {}

        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }

    if !guarded(folder)? {
        return Err(format!(
            "{} must be a folder only root can change, so the service was not installed.",
            folder.display()
        )
        .into());
    }

    std::os::unix::fs::lchown(folder, Some(0), Some(0))?;

    let log = Path::new(EARLY_LOG);
    let existing = std::fs::symlink_metadata(log).ok();

    if existing.is_some_and(|metadata| !metadata.is_file()) {
        return Err(format!(
            "{} must be a plain file, so the service was not installed.",
            log.display()
        )
        .into());
    }

    let file = std::fs::OpenOptions::new().append(true).create(true).mode(0o600).open(log)?;

    std::os::unix::fs::fchown(&file, Some(uid), Some(gid))?;

    Ok(())
}

/// Removes [`EARLY_LOG`] and its folder, which only the system service uses, once it is
/// uninstalled.
#[cfg(target_os = "macos")]
pub(crate) fn remove_early_logs() -> Result<(), PluginError> {
    match std::fs::remove_file(EARLY_LOG) {
        Ok(()) => {}

        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }

    match std::fs::remove_dir(EARLY_LOGS) {
        Ok(()) => Ok(()),

        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// How deep `give_back` walks, so a nested tree cannot exhaust its open files or stack.
#[cfg(unix)]
const GIVE_BACK_DEPTH: usize = 32;

/// The variable that tells an update's own child processes when the update began.
const UPDATE_BEGAN: &str = "KRABB_UPDATE_BEGAN";

static BEGAN: std::sync::OnceLock<i64> = std::sync::OnceLock::new();

/// Records when this administrator's command began, so `give_back` knows which files it wrote:
/// the update that started it, when this process is its child, or now.
pub(crate) fn begin() {
    let inherited = std::env::var(UPDATE_BEGAN).ok().and_then(|began| began.parse().ok());

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64);

    let _ = BEGAN.set(inherited.unwrap_or(now));
}

/// When the administrator's command this process belongs to began, as Unix seconds.
pub(crate) fn update_began() -> Option<i64> {
    BEGAN.get().copied()
}

/// The variables a child of this process needs to act for the same system update.
pub(crate) fn child_variables() -> Vec<(&'static str, PathBuf)> {
    if !krabb_file::system() {
        return Vec::new();
    }

    let mut variables = vec![("KRABB_SYSTEM", PathBuf::from("1"))];

    if let Some(began) = update_began() {
        variables.push((UPDATE_BEGAN, PathBuf::from(began.to_string())));
    }

    variables
}

/// Where a system install keeps update staging and recovery points: a folder only root can
/// change, beside the folders the service account owns, so root never runs, installs, or
/// restores a file the account could have swapped.
#[cfg(target_os = "linux")]
const UPDATES: &str = "/var/lib/krabb-updates";

#[cfg(target_os = "macos")]
const UPDATES: &str = "/Library/Application Support/Krabb Updates";

/// The file that marks root's update folder as holding an update's state.
const HOLDING: &str = "holding";

/// Whether this process is the update that prepares root's folder, which it uses before the
/// folder holds anything.
static PREPARING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Root's update folder, once it holds an update's state or this process prepares it. Until then
/// update state stays in the data folder, where a user install keeps it; root never restores a
/// recovery point from there, since the service account could have written it.
pub(crate) fn updates() -> Option<PathBuf> {
    let folder = updates_folder().filter(|_| krabb_file::system())?;
    let preparing = PREPARING.load(std::sync::atomic::Ordering::Relaxed);

    (preparing || std::fs::symlink_metadata(folder.join(HOLDING)).is_ok()).then_some(folder)
}

/// Where root's update folder sits on this system, if it has one.
fn updates_folder() -> Option<PathBuf> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    return Some(PathBuf::from(UPDATES));

    #[cfg(windows)]
    return krabb_process::elevation::program_data().ok().map(|data| data.join("krabb-updates"));

    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    None
}

/// Root's update folder while an update prepares it: dropped before `commit`, it clears what
/// this update put there, marker included, so a cancelled or failed update leaves nothing
/// behind. A process stopped before `hold` leaves no marker, so the folder is ignored; one
/// stopped after it leaves its intent to be settled.
pub(crate) struct Updates {
    preparing: Option<PathBuf>,
}

impl Updates {
    /// Marks the folder as holding this update's state before its intent is saved there, so a
    /// command after a crash settles it there.
    pub(crate) fn hold(&self) -> Result<(), PluginError> {
        if let Some(folder) = &self.preparing {
            krabb_file::save(folder.join(HOLDING), b"")?;
        }

        Ok(())
    }

    /// Keeps the folder and its marker, once it holds the recovery point or an intent that must
    /// outlive this command.
    pub(crate) fn commit(&mut self) {
        self.preparing = None;
    }
}

impl Drop for Updates {
    fn drop(&mut self) {
        if let Some(folder) = self.preparing.take() {
            PREPARING.store(false, std::sync::atomic::Ordering::Relaxed);

            let _ = std::fs::remove_dir_all(folder);
        }
    }
}

/// Clears root's update folder once it holds nothing to keep, so update state is looked for in
/// the data folder again.
pub(crate) fn release_updates() -> Result<(), PluginError> {
    if let Some(folder) = updates().filter(|_| crate::access::superuser()) {
        std::fs::remove_dir_all(folder)?;
    }

    Ok(())
}

/// Creates root's update folder when an administrator starts an update on a system install, and
/// refuses one that anyone but root could change, since root trusts what it holds.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn secure_updates() -> Result<Updates, PluginError> {
    use std::os::unix::fs::DirBuilderExt;

    if !krabb_file::system() || !crate::access::superuser() {
        return Ok(Updates { preparing: None });
    }

    let folder = Path::new(UPDATES);

    match std::fs::DirBuilder::new().mode(0o700).create(folder) {
        Ok(()) => {}

        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }

    for path in [folder, folder.parent().unwrap_or(Path::new("/"))] {
        if !guarded(path)? {
            return Err(format!(
                "{} must be a folder only root can change, so the update did not start.",
                path.display()
            )
            .into());
        }
    }

    // A folder that already holds an update's state stays; one an earlier update left before
    // holding anything is this update's to prepare and clear.
    let holding = std::fs::symlink_metadata(folder.join(HOLDING)).is_ok();
    let preparing = (!holding).then(|| folder.to_path_buf());

    PREPARING.store(true, std::sync::atomic::Ordering::Relaxed);

    Ok(Updates { preparing })
}

/// Whether PATH is a folder, not a link, that only root owns and can change.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn guarded(path: &Path) -> std::io::Result<bool> {
    use std::os::unix::fs::MetadataExt;

    let metadata = std::fs::symlink_metadata(path)?;
    let shared = metadata.mode() & 0o022 != 0;

    Ok(metadata.is_dir() && metadata.uid() == 0 && !shared)
}

/// Creates the administrators' update folder when one starts an update on a system install, and
/// refuses one another account made, since the update trusts what it holds.
#[cfg(windows)]
pub(crate) fn secure_updates() -> Result<Updates, PluginError> {
    use crate::access::elevation::{ADMINISTERED, folder};

    if !krabb_file::system() || !crate::access::superuser() {
        return Ok(Updates { preparing: None });
    }

    let path = updates_folder().ok_or("Could not find the ProgramData folder.")?;

    folder(&path, ADMINISTERED)?;

    let holding = std::fs::symlink_metadata(path.join(HOLDING)).is_ok();
    let preparing = (!holding).then_some(path);

    PREPARING.store(true, std::sync::atomic::Ordering::Relaxed);

    Ok(Updates { preparing })
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub(crate) fn secure_updates() -> Result<Updates, PluginError> {
    Ok(Updates { preparing: None })
}

/// Creates the system folders where only administrators, SYSTEM, and the service account reach
/// them, refusing any another account made, since the service trusts what they hold.
#[cfg(windows)]
pub(crate) fn prepare() -> Result<(), PluginError> {
    use crate::access::elevation::{ADMINISTERED, folder, modifiable};

    let layout = windows_layout();
    let aces = format!("{ADMINISTERED}{}", modifiable(krabb_file::SERVICE_SID));

    let mut folders = krabb_file::Kind::ALL.map(|kind| layout.path(kind).to_path_buf()).to_vec();

    // Parents first, so each folder is made inside one already protected.
    folders.sort_by_key(|folder| folder.components().count());
    folders.dedup();

    for path in folders {
        folder(&path, &aces)?;
    }

    Ok(())
}

/// Gives what an administrator's update wrote in the system folders back to the service
/// account, so the service can read what its migrations, plugins, and restores wrote.
///
/// The account owns these folders and may change them while root walks them, so the walk never
/// follows a link, and it changes only what can be nothing but the update's own output: folders
/// and regular files root owns, with a single name, on the folder's own device, created since
/// the update began. Anything else, such as an older file the account linked in, keeps its owner.
#[cfg(unix)]
pub(crate) fn give_back() -> Result<(), PluginError> {
    let Some(began) = update_began() else {
        return Ok(());
    };

    if !krabb_file::system() || !crate::access::superuser() {
        return Ok(());
    }

    let (uid, gid) = account()?;
    let layout = krabb_file::Layout::current();

    let mut folders =
        krabb_file::Kind::ALL.iter().map(|kind| layout.path(*kind)).collect::<Vec<_>>();

    folders.sort();
    folders.dedup();

    let mut skipped = 0;

    for folder in folders {
        let Ok(opened) = rustix::fs::open(folder, DIRECTORY, rustix::fs::Mode::empty()) else {
            continue;
        };

        let top = rustix::fs::fstat(&opened)?;

        // Only the folders the install gave the account; one a variable points elsewhere keeps
        // its files as they are.
        if top.st_uid != uid {
            continue;
        }

        let files = linking_protected();

        let mut claim = Claim {
            owner: 0,
            uid,
            gid,
            began,
            device: device(&top),
            files,
            claimed: 0,
            skipped: 0,
        };

        claim.walk(&opened, 0);
        skipped += claim.skipped;

        tracing::info!(folder = %folder.display(), claimed = claim.claimed, "Gave update files back.");
    }

    if skipped > 0 {
        eprintln!(
            "{skipped} entries the update may have written in the system folders keep root as \
             their owner, since they could not be proven to be its own.\nIf the service cannot \
             read one, give it to the {ACCOUNT} account by hand."
        );
    }

    Ok(())
}

/// Gives what an administrator's command made in the system folders the folders' own grants,
/// which include the service account: a file an update moved in keeps the permissions it had
/// where only administrators reach. Each item is checked and changed through one handle, and
/// only what an administrator made there changes; what fails stays, and Krabb says how much.
#[cfg(windows)]
pub(crate) fn give_back() -> Result<(), PluginError> {
    use std::os::windows::fs::MetadataExt;

    const REPARSE: u32 = 0x400;

    if !krabb_file::system() || !crate::access::superuser() {
        return Ok(());
    }

    let Some(began) = update_began() else {
        return Ok(());
    };

    let since = std::time::UNIX_EPOCH + std::time::Duration::from_secs(began.max(0) as u64);
    let layout = windows_layout();
    let home = layout.data().to_path_buf();
    let mut pending = krabb_file::Kind::ALL.map(|kind| layout.path(kind).to_path_buf()).to_vec();
    let mut seen = std::collections::HashSet::new();
    let mut failed = 0;

    while let Some(folder) = pending.pop() {
        if !seen.insert(folder.clone()) {
            continue;
        }

        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };

        for entry in entries.flatten() {
            let path = entry.path();

            let Ok(metadata) = std::fs::symlink_metadata(&path) else {
                continue;
            };

            if metadata.file_attributes() & REPARSE != 0 {
                continue;
            }

            // What the walk refuses, such as what the service made itself, stays as it is.
            // A file the service made may refuse administrators, and stays as it is too.
            let refused =
                |error: &std::io::Error| error.kind() == std::io::ErrorKind::PermissionDenied;

            if metadata.created().is_ok_and(|created| created >= since)
                && krabb_file::hand_back(&path, &home).is_err_and(|error| !refused(&error))
            {
                failed += 1;
            }

            if metadata.is_dir() {
                pending.push(path);
            }
        }
    }

    if failed > 0 {
        eprintln!("Could not give {failed} new items in the system folders back to the service.");
    }

    Ok(())
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn give_back() -> Result<(), PluginError> {
    Ok(())
}

#[cfg(unix)]
const DIRECTORY: rustix::fs::OFlags = rustix::fs::OFlags::RDONLY
    .union(rustix::fs::OFlags::DIRECTORY)
    .union(rustix::fs::OFlags::NOFOLLOW)
    .union(rustix::fs::OFlags::CLOEXEC);

/// One folder's walk: what OWNER made since BEGAN on DEVICE goes to UID and GID.
#[cfg(unix)]
struct Claim {
    owner: u32,
    uid: u32,
    gid: u32,
    began: i64,
    device: u64,
    /// Whether files may change owner too; folders always may, since none has a second name.
    files: bool,
    claimed: usize,
    skipped: usize,
}

#[cfg(unix)]
impl Claim {
    fn walk(&mut self, folder: &rustix::fd::OwnedFd, depth: usize) {
        use rustix::fs::{AtFlags, FileType, Mode, OFlags};

        let Ok(names) = entries(folder) else {
            self.skipped += 1;
            return;
        };

        for name in names {
            let Ok(stat) = rustix::fs::statat(folder, name.as_c_str(), AtFlags::SYMLINK_NOFOLLOW)
            else {
                continue;
            };

            match FileType::from_raw_mode(stat.st_mode) {
                FileType::Directory if depth < GIVE_BACK_DEPTH && device(&stat) == self.device => {
                    let Ok(child) = rustix::fs::openat(folder, &name, DIRECTORY, Mode::empty())
                    else {
                        self.skipped += 1;
                        continue;
                    };

                    if self.claim(&child, FileType::Directory) {
                        self.walk(&child, depth + 1);
                    }
                }

                FileType::RegularFile if stat.st_uid == self.owner && !self.files => {
                    self.skipped += 1;
                }

                FileType::RegularFile if stat.st_uid == self.owner && stat.st_nlink == 1 => {
                    // Opening never blocks or takes a terminal, and a link fails to open at all.
                    let flags = OFlags::RDONLY
                        | OFlags::NOFOLLOW
                        | OFlags::NONBLOCK
                        | OFlags::NOCTTY
                        | OFlags::CLOEXEC;

                    match rustix::fs::openat(folder, &name, flags, Mode::empty()) {
                        Ok(file) => {
                            self.claim(&file, FileType::RegularFile);
                        }

                        Err(_) => self.skipped += 1,
                    }
                }

                _ => {}
            }
        }
    }

    /// Gives FILE to the account when it is still of KIND on the folder's device, and is the
    /// owner's single-named output since the update began; returns whether a folder may be
    /// walked.
    fn claim(&mut self, file: &rustix::fd::OwnedFd, kind: rustix::fs::FileType) -> bool {
        let Ok(stat) = rustix::fs::fstat(file) else {
            self.skipped += 1;
            return false;
        };

        let directory = kind == rustix::fs::FileType::Directory;

        let same = rustix::fs::FileType::from_raw_mode(stat.st_mode) == kind
            && device(&stat) == self.device;

        if !same || stat.st_uid != self.owner || !(directory || stat.st_nlink == 1) {
            return same;
        }

        // Without a creation time nothing proves the update made it, so it keeps its owner.
        let Some(born) = born(file, &stat) else {
            self.skipped += 1;
            return same;
        };

        if born >= self.began {
            let (uid, gid) =
                (rustix::fs::Uid::from_raw(self.uid), rustix::fs::Gid::from_raw(self.gid));

            match rustix::fs::fchown(file, Some(uid), Some(gid)) {
                Ok(()) => self.claimed += 1,
                Err(_) => self.skipped += 1,
            }
        }

        same
    }
}

/// The names in FOLDER, read before any is opened so the walk holds one folder open per level.
#[cfg(unix)]
fn entries(folder: &rustix::fd::OwnedFd) -> rustix::io::Result<Vec<std::ffi::CString>> {
    let mut names = Vec::new();

    for entry in rustix::fs::Dir::read_from(folder)? {
        let name = entry?.file_name().to_owned();

        if name.as_bytes() != b"." && name.as_bytes() != b".." {
            names.push(name);
        }
    }

    Ok(names)
}

/// The device STAT's file is on, whose type differs between systems.
#[cfg(unix)]
#[allow(clippy::unnecessary_cast)]
fn device(stat: &rustix::fs::Stat) -> u64 {
    stat.st_dev as u64
}

/// When FILE was created, as Unix seconds, where the system and its file system record it.
#[cfg(target_os = "linux")]
fn born(file: &rustix::fd::OwnedFd, _: &rustix::fs::Stat) -> Option<i64> {
    use rustix::fs::{AtFlags, StatxFlags};

    let stat = rustix::fs::statx(file, c"", AtFlags::EMPTY_PATH, StatxFlags::BTIME).ok()?;

    StatxFlags::from_bits_retain(stat.stx_mask)
        .contains(StatxFlags::BTIME)
        .then_some(stat.stx_btime.tv_sec)
}

#[cfg(target_os = "macos")]
fn born(_: &rustix::fd::OwnedFd, stat: &rustix::fs::Stat) -> Option<i64> {
    Some(stat.st_birthtime)
}

/// Whether the kernel stops a user from linking a file it does not own into its folders, so a
/// single-named root file there can only be one root made. Linux does by default; macOS and
/// other systems never do, so there only folders change owner.
#[cfg(target_os = "linux")]
fn linking_protected() -> bool {
    std::fs::read_to_string("/proc/sys/fs/protected_hardlinks")
        .is_ok_and(|value| value.trim() == "1")
}

#[cfg(all(unix, not(target_os = "linux")))]
fn linking_protected() -> bool {
    false
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
fn born(_: &rustix::fd::OwnedFd, _: &rustix::fs::Stat) -> Option<i64> {
    None
}

/// Recreates the runtime folder at boot, so the CLI finds it while the service is stopped.
#[cfg(target_os = "linux")]
fn runtime_entry() -> Result<(), PluginError> {
    let runtime = krabb_file::Layout::current().runtime().display().to_string();

    let entry = format!("d {runtime} 0700 {ACCOUNT} {ACCOUNT} -\n");

    std::fs::create_dir_all("/etc/tmpfiles.d")?;
    std::fs::write("/etc/tmpfiles.d/krabb.conf", entry)?;

    Ok(())
}

#[cfg(all(unix, not(target_os = "linux")))]
fn runtime_entry() -> Result<(), PluginError> {
    Ok(())
}

/// The folders a system service writes, for systemd's `ReadWritePaths=`.
#[cfg(target_os = "linux")]
pub(crate) fn writable() -> String {
    let layout = krabb_file::Layout::current();
    let mut folders =
        krabb_file::Kind::ALL.iter().map(|kind| layout.path(*kind)).collect::<Vec<_>>();

    folders.dedup();

    folders.iter().map(|folder| folder.display().to_string()).collect::<Vec<_>>().join(" ")
}

/// The systemd unit of the system service.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn systemd_unit(executable: &str, environment: &str, writable: &str) -> String {
    format!(
        "[Unit]\nDescription=Krabb agent\nAfter=network-online.target\nWants=network-online.target\n\
         StartLimitIntervalSec=0\n\n[Service]\nExecStart=\"{executable}\"\n{environment}\
         User={ACCOUNT}\nGroup={ACCOUNT}\nStateDirectory=krabb\nCacheDirectory=krabb\n\
         LogsDirectory=krabb\nRuntimeDirectory=krabb\nRuntimeDirectoryPreserve=yes\n\
         ConfigurationDirectory=krabb\nReadWritePaths={writable}\nUMask=0077\n\
         NoNewPrivileges=yes\nProtectSystem=strict\nProtectHome=yes\nPrivateTmp=yes\n\
         Restart=always\nRestartSec=5s\n\n[Install]\nWantedBy=multi-user.target\n"
    )
}

/// The folder where launchd keeps what the macOS system service prints before its own logs
/// start, such as an early panic. Only root may change it: launchd opens the file as root, so
/// it must never sit where the service account could place a link.
#[cfg(any(target_os = "macos", test))]
pub(crate) const EARLY_LOGS: &str = "/Library/Logs/Krabb Service";

/// The file in [`EARLY_LOGS`] that launchd writes.
#[cfg(any(target_os = "macos", test))]
pub(crate) const EARLY_LOG: &str = "/Library/Logs/Krabb Service/daemon.log";

/// The launchd property list of the system service. Its early output goes to [`EARLY_LOG`],
/// and the daemon writes its own logs in the folder the service account owns.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn launchd_daemon(label: &str, executable: &str, environment: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST \
         1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\
         <dict><key>Label</key><string>{label}</string><key>UserName</key><string>{ACCOUNT}\
         </string><key>GroupName</key><string>{ACCOUNT}</string><key>ProgramArguments</key>\
         <array><string>{executable}</string></array><key>EnvironmentVariables</key><dict>\
         {environment}</dict><key>Umask</key><integer>63</integer><key>RunAtLoad</key><true/>\
         <key>KeepAlive</key><true/><key>StandardErrorPath</key><string>{EARLY_LOG}</string>\
         </dict></plist>\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_administrator_runs_no_account_file_on_a_system_install() {
        assert!(!trusts(true, true));
        assert!(trusts(true, false));
        assert!(trusts(false, true));
        assert!(trusts(false, false));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn root_trusts_only_an_update_folder_no_one_else_can_change() {
        use std::os::unix::fs::PermissionsExt;

        let root = std::env::temp_dir().join(format!("krabb-guarded-{}", std::process::id()));
        let private = root.join("private");
        let shared = root.join("shared");
        let link = root.join("link");

        let _ = std::fs::remove_dir_all(&root);

        std::fs::create_dir_all(&private).unwrap();
        std::fs::create_dir_all(&shared).unwrap();
        std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o777)).unwrap();
        std::os::unix::fs::symlink(&private, &link).unwrap();

        assert_eq!(guarded(&private).unwrap(), crate::access::superuser());
        assert!(!guarded(&shared).unwrap());
        assert!(!guarded(&link).unwrap());
        assert_eq!(updates(), None);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn giving_back_claims_only_new_single_named_files_and_never_follows_a_link() {
        use std::os::unix::fs::MetadataExt;

        let root = std::env::temp_dir().join(format!("krabb-give-back-{}", std::process::id()));
        let home = root.join("home");
        let outside = root.join("outside");

        let _ = std::fs::remove_dir_all(&root);

        std::fs::create_dir_all(home.join("plugins/tools")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(home.join("plugins/tools/manifest.json"), "").unwrap();
        std::fs::write(outside.join("secret"), "").unwrap();
        std::fs::hard_link(outside.join("secret"), home.join("linked")).unwrap();
        std::os::unix::fs::symlink(&outside, home.join("away")).unwrap();
        std::os::unix::fs::symlink(outside.join("secret"), home.join("pointer")).unwrap();

        let opened = rustix::fs::open(&home, DIRECTORY, rustix::fs::Mode::empty()).unwrap();
        let top = rustix::fs::fstat(&opened).unwrap();
        let me = top.st_uid;
        let manifest = home.join("plugins/tools/manifest.json");

        // Some file systems record no creation time, and then nothing is ever claimed.
        let file =
            rustix::fs::open(&manifest, rustix::fs::OFlags::RDONLY, rustix::fs::Mode::empty())
                .unwrap();

        let Some(created) = born(&file, &rustix::fs::fstat(&file).unwrap()) else {
            return;
        };

        let walk = |began| {
            let mut claim = Claim {
                owner: me,
                uid: me,
                gid: top.st_gid,
                began,
                device: device(&top),
                files: true,
                claimed: 0,
                skipped: 0,
            };

            claim.walk(&opened, 0);
            (claim.claimed, claim.skipped)
        };

        // The two folders and the manifest; never the hard-linked secret or either link.

        assert_eq!(walk(created - 60), (3, 0));
        assert_eq!(walk(created + 3600), (0, 0));

        let mut folders_only = Claim {
            owner: me,
            uid: me,
            gid: top.st_gid,
            began: created - 60,
            device: device(&top),
            files: false,
            claimed: 0,
            skipped: 0,
        };

        folders_only.walk(&opened, 0);

        assert_eq!((folders_only.claimed, folders_only.skipped), (2, 2));

        let secret = std::fs::metadata(outside.join("secret")).unwrap();

        assert_eq!(secret.nlink(), 2);
        assert_eq!(std::fs::metadata(&manifest).unwrap().uid(), me);
        assert!(std::fs::symlink_metadata(home.join("away")).unwrap().file_type().is_symlink());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_systemd_unit_runs_as_the_account_with_its_own_folders() {
        let unit = systemd_unit(
            "/usr/local/bin/krabb-daemon",
            "Environment=\"KRABB_SYSTEM=1\"\n",
            "/etc/krabb /var/lib/krabb",
        );

        let user = format!("User={ACCOUNT}");

        for line in [
            "ExecStart=\"/usr/local/bin/krabb-daemon\"",
            "Environment=\"KRABB_SYSTEM=1\"",
            user.as_str(),
            "StateDirectory=krabb",
            "ConfigurationDirectory=krabb",
            "ReadWritePaths=/etc/krabb /var/lib/krabb",
            "ProtectSystem=strict",
            "WantedBy=multi-user.target",
        ] {
            assert!(unit.lines().any(|candidate| candidate == line), "{line} missing:\n{unit}");
        }
    }

    #[test]
    fn the_launchd_daemon_names_its_account_and_logs_early_output_where_only_root_writes() {
        let plist = launchd_daemon("ai.krabb", "/usr/local/bin/krabb-daemon", "");

        let account = format!("<key>UserName</key><string>{ACCOUNT}</string>");

        assert!(plist.contains(&account), "{plist}");

        assert!(!plist.contains("/Library/Logs/Krabb/"), "the service account owns that folder");
        assert!(!plist.contains("StandardOutPath"));

        assert!(plist.contains(
            "<key>StandardErrorPath</key><string>/Library/Logs/Krabb Service/daemon.log</string>"
        ));

        assert!(EARLY_LOG.starts_with(&format!("{EARLY_LOGS}/")));
        assert!(plist.contains("<string>/usr/local/bin/krabb-daemon</string>"));
    }
}
