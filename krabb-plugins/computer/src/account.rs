//! The dedicated macOS account behind the isolated desktop: the administrator's one-time setup,
//! and the helper that runs inside that account's session.
//!
//! The plugin binary plays both parts when called with `desktop-setup` or `session`, so one
//! install carries everything and the helper always matches the plugin that set it up.

use std::{
    ffi::OsString,
    fs,
    io::Write,
    os::unix::fs::{PermissionsExt, chown},
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
};

use krabb_desktop::{
    Window,
    session::{self, FOLDER, Session},
};

/// The launchd job that runs the helper in the desktop account's session.
const LABEL: &str = "dev.krabb.computer.session";

/// The group macOS gives every standard account.
const STAFF: u32 = 20;

const ACCOUNT: &str = "krabb-desktop";

/// The screens a person clicks through at an account's first sign-in, which no one is there to
/// finish when Screen Sharing opens the session.
const SETUP_SCREENS: [&str; 18] = [
    "DidSeeCloudSetup",
    "DidSeeSiriSetup",
    "DidSeePrivacy",
    "DidSeeScreenTime",
    "DidSeeAppearanceSetup",
    "DidSeeAccessibility",
    "DidSeeTouchIDSetup",
    "DidSeeActivationLock",
    "DidSeeiCloudLoginForStorageServices",
    "DidSeeTrueTone",
    "DidSeeLockdownMode",
    "DidSeeIntelligence",
    "DidSeeTermsOfAddress",
    "DidSeeApplePaySetup",
    "DidSeeAvatarSetup",
    "DidSeeSyncSetup",
    "DidSeeSyncSetup2",
    "SkipFirstLoginOptimization",
];

/// Runs the command ARGUMENTS name, when they name one of this module's.
pub(super) fn command(arguments: &[OsString]) -> Option<ExitCode> {
    let (name, rest) = arguments.split_first()?;

    let result = match name.to_str()? {
        "desktop-setup" => setup(rest),
        "session" => serve(rest),
        _ => return None,
    };

    Some(match result {
        Ok(()) => ExitCode::SUCCESS,

        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    })
}

/// The value after FLAG in ARGUMENTS.
fn option(arguments: &[OsString], flag: &str) -> Option<String> {
    let at = arguments.iter().position(|argument| argument == flag)?;

    arguments.get(at + 1)?.to_str().map(str::to_owned)
}

struct Here;

impl Session for Here {
    fn windows(&self) -> std::io::Result<Vec<Window>> {
        Ok(krabb_desktop::windows())
    }

    fn start(&self, program: &str, arguments: &[String]) -> std::io::Result<u32> {
        if !Path::new(program).is_absolute() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "The program must be an absolute path.",
            ));
        }

        let mut child = Command::new(program)
            .args(arguments)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;

        let process = child.id();

        // The program outlives the request; waiting for it keeps it from lingering as a zombie.
        std::thread::spawn(move || child.wait());

        Ok(process)
    }
}

/// The helper: answers the person who set the account up, inside the account's own session.
fn serve(arguments: &[OsString]) -> Result<(), String> {
    let owner = option(arguments, "--owner")
        .and_then(|owner| owner.parse::<u32>().ok())
        .ok_or("session needs --owner with the account ID it answers.")?;

    let socket = option(arguments, "--socket").ok_or("session needs --socket.")?;

    session::serve(Path::new(&socket), owner, &Here)
        .map_err(|error| format!("The desktop helper stopped: {error}"))
}

/// Prepares the dedicated account: creates it when missing, skips its first sign-in screens,
/// and installs the helper that starts with its session.
fn setup(arguments: &[OsString]) -> Result<(), String> {
    if !rustix::process::geteuid().is_root() {
        return Err("Run the desktop setup as an administrator, with sudo.".into());
    }

    let account = option(arguments, "--account").unwrap_or_else(|| ACCOUNT.into());

    if !valid(&account) {
        return Err("The account name must be lowercase letters, digits, - or _.".into());
    }

    let owner = owner(arguments)?;

    let (user, home) = match session::account(&account) {
        Ok(found) => found,

        Err(_) => {
            create(&account)?;
            session::account(&account).map_err(|error| error.to_string())?
        }
    };

    if user == 0 || user == owner {
        return Err("The desktop account must be its own account, not root or yours.".into());
    }

    skip_setup_screens(&home)?;

    let helper = install_helper()?;
    let socket = session::socket(&account);

    socket_folder(&socket, user)?;

    let agent = launch_agent(&home, &helper, &socket, owner)?;

    chown_tree(&home.join("Library"), user)?;

    // launchd loads an agent only when its file is owned by the account or root and nobody
    // else may write it; root keeps the account from changing whom its helper answers.
    chown(&agent, Some(0), Some(0)).map_err(|error| error.to_string())?;

    // A session already open picks the helper up now; a new one loads it at sign-in.
    let _ = Command::new("/bin/launchctl")
        .args(["bootstrap", &format!("gui/{user}")])
        .arg(&agent)
        .stderr(Stdio::null())
        .status();

    println!(
        "The account {account} is ready. Two steps remain for a person:\n\
         1. Turn on Screen Sharing in System Settings, General, Sharing, and allow {account}.\n\
         2. Run `krabb computer setup` to save the account's password.\n\
         Window titles also need Screen Recording for the helper, granted in {account}'s own \
         session; without it, windows are listed by their program's name."
    );

    Ok(())
}

fn valid(account: &str) -> bool {
    account.len() <= 31
        && account.starts_with(|character: char| character.is_ascii_lowercase())
        && account.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-' || byte == b'_'
        })
}

/// The account ID the helper answers: `--owner`, or the person who ran sudo.
fn owner(arguments: &[OsString]) -> Result<u32, String> {
    let owner = match option(arguments, "--owner") {
        Some(name) => session::account(&name).map_err(|error| error.to_string())?.0,

        None => std::env::var("SUDO_UID")
            .ok()
            .and_then(|user| user.parse::<u32>().ok())
            .ok_or("Pass --owner with the account that runs Krabb.")?,
    };

    if owner == 0 {
        return Err("Krabb runs as a person's account, not root; pass --owner.".into());
    }

    Ok(owner)
}

/// Creates the standard account ACCOUNT; sysadminctl asks the person for its password.
fn create(account: &str) -> Result<(), String> {
    println!("Creating the account {account}; choose its password when asked.");

    run(Command::new("/usr/sbin/sysadminctl").args([
        "-addUser",
        account,
        "-fullName",
        "Krabb Desktop",
        "-password",
        "-",
    ]))?;

    run(Command::new("/usr/sbin/createhomedir").args(["-c", "-u", account]))
}

fn skip_setup_screens(home: &Path) -> Result<(), String> {
    let preferences = home.join("Library/Preferences/com.apple.SetupAssistant");

    for key in SETUP_SCREENS {
        run(Command::new("/usr/bin/defaults")
            .arg("write")
            .arg(&preferences)
            .args([key, "-bool", "true"]))?;
    }

    let versions = [
        ("LastSeenCloudProductVersion", "-productVersion"),
        ("LastSeenBuddyBuildVersion", "-buildVersion"),
    ];

    for (key, flag) in versions {
        let version = Command::new("/usr/bin/sw_vers")
            .arg(flag)
            .output()
            .map_err(|error| error.to_string())?;

        let version = String::from_utf8_lossy(&version.stdout).trim().to_owned();

        run(Command::new("/usr/bin/defaults")
            .arg("write")
            .arg(&preferences)
            .args([key, &version]))?;
    }

    run(Command::new("/usr/bin/defaults")
        .arg("write")
        .arg(&preferences)
        .args(["LastPrivacyBundleVersion", "2"]))
}

/// Copies this binary where the desktop account can run it and only root can change it.
fn install_helper() -> Result<PathBuf, String> {
    let folder = Path::new(FOLDER);

    real_folder(folder, 0, 0o755)?;

    let helper = folder.join("krabb-computer-session");
    let staged = folder.join(".krabb-computer-session.new");
    let current = std::env::current_exe().map_err(|error| error.to_string())?;

    fs::copy(&current, &staged).map_err(|error| format!("Could not copy the helper: {error}"))?;
    chown(&staged, Some(0), Some(0)).map_err(|error| error.to_string())?;
    fs::set_permissions(&staged, fs::Permissions::from_mode(0o755))
        .map_err(|error| error.to_string())?;
    fs::rename(&staged, &helper).map_err(|error| error.to_string())?;

    Ok(helper)
}

/// The folder of SOCKET, which only the desktop account USER may write.
fn socket_folder(socket: &Path, user: u32) -> Result<(), String> {
    let folder = socket.parent().ok_or("The helper's socket has no folder.")?;

    real_folder(folder, user, 0o755)
}

/// Makes FOLDER a real folder owned by USER with MODE, refusing a link in its place.
fn real_folder(folder: &Path, user: u32, mode: u32) -> Result<(), String> {
    if fs::symlink_metadata(folder).is_ok_and(|metadata| !metadata.is_dir()) {
        return Err(format!(
            "{} is not a folder; remove it and run setup again.",
            folder.display()
        ));
    }

    fs::create_dir_all(folder).map_err(|error| error.to_string())?;

    let group = if user == 0 { 0 } else { STAFF };

    chown(folder, Some(user), Some(group)).map_err(|error| error.to_string())?;
    fs::set_permissions(folder, fs::Permissions::from_mode(mode)).map_err(|error| error.to_string())
}

fn launch_agent(home: &Path, helper: &Path, socket: &Path, owner: u32) -> Result<PathBuf, String> {
    let folder = home.join("Library/LaunchAgents");

    fs::create_dir_all(&folder).map_err(|error| error.to_string())?;

    let agent = folder.join(format!("{LABEL}.plist"));

    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{helper}</string>
        <string>session</string>
        <string>--owner</string>
        <string>{owner}</string>
        <string>--socket</string>
        <string>{socket}</string>
    </array>
    <key>LimitLoadToSessionType</key>
    <string>Aqua</string>
    <key>ProcessType</key>
    <string>Interactive</string>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <true/>
</dict>
</plist>
"#,
        helper = helper.display(),
        socket = socket.display(),
    );

    let _ = fs::remove_file(&agent);

    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&agent)
        .map_err(|error| error.to_string())?;

    file.write_all(plist.as_bytes()).map_err(|error| error.to_string())?;
    fs::set_permissions(&agent, fs::Permissions::from_mode(0o644))
        .map_err(|error| error.to_string())?;

    Ok(agent)
}

fn chown_tree(folder: &Path, user: u32) -> Result<(), String> {
    run(Command::new("/usr/sbin/chown").arg("-R").arg(format!("{user}:{STAFF}")).arg(folder))
}

fn run(command: &mut Command) -> Result<(), String> {
    let status = command.status().map_err(|error| error.to_string())?;

    if !status.success() {
        return Err(format!("{command:?} failed with {status}."));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_names_stay_plain() {
        assert!(valid("krabb-desktop"));
        assert!(valid("agent_2"));
        assert!(!valid("Krabb"));
        assert!(!valid("../root"));
        assert!(!valid("a b"));
        assert!(!valid("-x"));
        assert!(!valid(&"a".repeat(32)));
    }
}
