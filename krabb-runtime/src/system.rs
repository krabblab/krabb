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

    let (uid, gid) = account().ok()?;
    let executable = std::env::current_exe().ok()?;
    let layout = krabb_file::Layout::current();

    // Std clears root's extra groups when it sets the user, so only the account's rights remain.
    let status = std::process::Command::new(executable)
        .args(std::env::args_os().skip(1))
        .uid(uid)
        .gid(gid)
        .env("KRABB_SYSTEM", "1")
        .env("HOME", layout.data())
        .status()
        .ok()?;

    let code = status.code().unwrap_or(1).clamp(0, 255) as u8;

    Some(std::process::ExitCode::from(code))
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

/// Creates the system folders and gives them, and anything an administrator wrote there
/// before, to the service account.
#[cfg(unix)]
pub(crate) fn prepare(uid: u32, gid: u32) -> Result<(), PluginError> {
    let layout = krabb_file::Layout::current();

    for kind in krabb_file::Kind::ALL {
        let folder = layout.path(kind);

        std::fs::create_dir_all(folder)?;
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700))?;
        own(folder, uid, gid)?;
    }

    Ok(())
}

#[cfg(unix)]
fn own(path: &Path, uid: u32, gid: u32) -> std::io::Result<()> {
    std::os::unix::fs::lchown(path, Some(uid), Some(gid))?;

    let metadata = std::fs::symlink_metadata(path)?;

    if metadata.is_dir() {
        for entry in std::fs::read_dir(path)? {
            own(&entry?.path(), uid, gid)?;
        }
    }

    Ok(())
}

/// The systemd unit of the system service.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn systemd_unit(executable: &str, environment: &str) -> String {
    format!(
        "[Unit]\nDescription=Krabb agent\nAfter=network-online.target\nWants=network-online.target\n\
         StartLimitIntervalSec=0\n\n[Service]\nExecStart=\"{executable}\"\n{environment}\
         User={ACCOUNT}\nGroup={ACCOUNT}\nStateDirectory=krabb\nCacheDirectory=krabb\n\
         LogsDirectory=krabb\nRuntimeDirectory=krabb\nRuntimeDirectoryPreserve=yes\n\
         ConfigurationDirectory=krabb\nReadWritePaths=/etc/krabb\nUMask=0077\n\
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

    #[test]
    fn the_systemd_unit_runs_as_the_account_with_its_own_folders() {
        let unit = systemd_unit("/usr/local/bin/krabb-daemon", "Environment=\"KRABB_SYSTEM=1\"\n");

        for line in [
            "ExecStart=\"/usr/local/bin/krabb-daemon\"",
            "Environment=\"KRABB_SYSTEM=1\"",
            "User=krabb",
            "StateDirectory=krabb",
            "ConfigurationDirectory=krabb",
            "ReadWritePaths=/etc/krabb",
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
