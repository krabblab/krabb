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

    let installed = unit_path().is_file()
        || krabb_file::Layout::system_standard(krabb_file::Os::current(), &|_| None)
            .config()
            .join("config.toml")
            .is_file();

    if installed {
        krabb_file::use_system();
    }
}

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
    use std::os::unix::process::CommandExt;

    // Running on as root would leave files the service cannot read, so a failure stops here.
    let fail = |error: &dyn std::fmt::Display| {
        eprintln!("Could not run as the {ACCOUNT} service account: {error}");

        Some(std::process::ExitCode::FAILURE)
    };

    let (uid, gid) = match account() {
        Ok(ids) => ids,
        Err(error) => return fail(&error),
    };

    let executable = match std::env::current_exe() {
        Ok(executable) => executable,
        Err(error) => return fail(&error),
    };

    let layout = krabb_file::Layout::current();

    if !layout.data().is_dir() {
        let missing = format!(
            "{} is missing; run `sudo krabb service install --system`",
            layout.data().display()
        );

        return fail(&missing);
    }

    // Std clears root's extra groups when it sets the user, so only the account's rights remain.
    let status = std::process::Command::new(executable)
        .args(std::env::args_os().skip(1))
        .uid(uid)
        .gid(gid)
        .current_dir(layout.data())
        .env("KRABB_SYSTEM", "1")
        .env("KRABB_KEYRING", "0")
        .env("HOME", layout.data())
        .env("KRABB_CODEX_HOME", layout.data().join("codex"))
        .status();

    match status {
        Ok(status) => {
            Some(std::process::ExitCode::from(status.code().unwrap_or(1).clamp(0, 255) as u8))
        }

        Err(error) => fail(&error),
    }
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

    Ok(())
}

/// How deep `give_back` walks, so a nested tree cannot exhaust its open files or stack.
#[cfg(unix)]
const GIVE_BACK_DEPTH: usize = 128;

/// Gives what an administrator's command left owned by root in the system folders back to the
/// service account, so the service can read what an update, its migrations, or a restore wrote.
///
/// The account owns these folders and could swap an entry for a link while root walks them, so
/// each entry is opened beside its parent without following links and changed through that open
/// file. A file with other names may be a hard link to a file outside, so it keeps its owner.
#[cfg(unix)]
pub(crate) fn give_back() -> Result<(), PluginError> {
    if !krabb_file::system() || !crate::access::superuser() {
        return Ok(());
    }

    let (uid, gid) = account()?;
    let (uid, gid) = (rustix::fs::Uid::from_raw(uid), rustix::fs::Gid::from_raw(gid));
    let layout = krabb_file::Layout::current();

    let mut folders =
        krabb_file::Kind::ALL.iter().map(|kind| layout.path(*kind)).collect::<Vec<_>>();

    folders.sort();
    folders.dedup();

    for folder in folders {
        let flags = rustix::fs::OFlags::RDONLY
            | rustix::fs::OFlags::DIRECTORY
            | rustix::fs::OFlags::NOFOLLOW
            | rustix::fs::OFlags::CLOEXEC;

        let opened = match rustix::fs::open(folder, flags, rustix::fs::Mode::empty()) {
            Ok(opened) => opened,
            Err(rustix::io::Errno::NOENT) => continue,
            Err(error) => return Err(std::io::Error::from(error).into()),
        };

        walk(opened, 0, &mut |file, stat| {
            if stat.st_uid == 0 && claimable(stat) {
                rustix::fs::fchown(file, Some(uid), Some(gid))?;
            }

            Ok(())
        })?;
    }

    Ok(())
}

/// Whether an entry with STAT can change owner: a folder, or a file with no other name.
#[cfg(unix)]
fn claimable(stat: &rustix::fs::Stat) -> bool {
    let kind = rustix::fs::FileType::from_raw_mode(stat.st_mode);

    kind == rustix::fs::FileType::Directory || stat.st_nlink == 1
}

/// Calls VISIT with FOLDER and each entry below it that opens without following a link, up to
/// `GIVE_BACK_DEPTH` folders deep.
#[cfg(unix)]
fn walk(
    folder: rustix::fd::OwnedFd,
    depth: usize,
    visit: &mut dyn FnMut(&rustix::fd::OwnedFd, &rustix::fs::Stat) -> rustix::io::Result<()>,
) -> Result<(), PluginError> {
    use rustix::fs::{FileType, Mode, OFlags};

    visit(&folder, &rustix::fs::fstat(&folder)?)?;

    if depth >= GIVE_BACK_DEPTH {
        return Ok(());
    }

    // Opening never blocks on a pipe or takes a terminal, and a link fails to open at all.
    let flags =
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC;

    for entry in rustix::fs::Dir::read_from(&folder)? {
        let entry = entry?;
        let name = entry.file_name();

        if name == c"." || name == c".." {
            continue;
        }

        let Ok(file) = rustix::fs::openat(&folder, name, flags, Mode::empty()) else {
            continue;
        };

        let stat = rustix::fs::fstat(&file)?;

        if FileType::from_raw_mode(stat.st_mode) == FileType::Directory {
            walk(file, depth + 1, visit)?;
        } else {
            visit(&file, &stat)?;
        }
    }

    Ok(())
}

#[cfg(not(unix))]
pub(crate) fn give_back() -> Result<(), PluginError> {
    Ok(())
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

/// The launchd property list of the system service.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn launchd_daemon(label: &str, executable: &str, environment: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST \
         1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\
         <dict><key>Label</key><string>{label}</string><key>UserName</key><string>{ACCOUNT}\
         </string><key>GroupName</key><string>{ACCOUNT}</string><key>ProgramArguments</key>\
         <array><string>{executable}</string></array><key>EnvironmentVariables</key><dict>\
         {environment}</dict><key>Umask</key><integer>63</integer><key>RunAtLoad</key><true/>\
         <key>KeepAlive</key><true/><key>StandardErrorPath</key><string>/Library/Logs/Krabb/\
         daemon.log</string></dict></plist>\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn giving_back_walks_the_tree_but_never_a_link_or_a_shared_file() {
        use std::os::unix::fs::MetadataExt;

        let root = std::env::temp_dir().join(format!("krabb-give-back-{}", std::process::id()));
        let home = root.join("home");
        let outside = root.join("outside");

        let _ = std::fs::remove_dir_all(&root);

        std::fs::create_dir_all(home.join("plugins/tools")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(home.join("config.toml"), "").unwrap();
        std::fs::write(home.join("plugins/tools/manifest.json"), "").unwrap();
        std::fs::write(outside.join("secret"), "").unwrap();
        std::fs::hard_link(outside.join("secret"), home.join("linked")).unwrap();
        std::os::unix::fs::symlink(&outside, home.join("away")).unwrap();
        std::os::unix::fs::symlink(outside.join("secret"), home.join("pointer")).unwrap();

        let opened = rustix::fs::open(
            &home,
            rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::DIRECTORY,
            rustix::fs::Mode::empty(),
        )
        .unwrap();

        let mut visited = Vec::new();
        let mut claimed = Vec::new();

        walk(opened, 0, &mut |_, stat| {
            visited.push(stat.st_ino);

            if claimable(stat) {
                claimed.push(stat.st_ino);
            }

            Ok(())
        })
        .unwrap();

        let inode = |path: &Path| std::fs::metadata(path).unwrap().ino();

        for path in [&home, &home.join("plugins/tools"), &home.join("plugins/tools/manifest.json")]
        {
            assert!(claimed.contains(&inode(path)), "{}", path.display());
        }

        assert!(!visited.contains(&inode(&outside)));
        assert!(!claimed.contains(&inode(&outside.join("secret"))));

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
    fn the_launchd_daemon_names_its_account_and_logs() {
        let plist = launchd_daemon("ai.krabb", "/usr/local/bin/krabb-daemon", "");

        let account = format!("<key>UserName</key><string>{ACCOUNT}</string>");

        assert!(plist.contains(&account), "{plist}");
        assert!(plist.contains("/Library/Logs/Krabb/daemon.log"));
        assert!(plist.contains("<string>/usr/local/bin/krabb-daemon</string>"));
    }
}
