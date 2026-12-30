//! The dedicated macOS account behind the isolated desktop: the administrator's one-time setup,
//! and the helper that runs inside that account's session.
//!
//! The plugin binary plays both parts when called with `desktop-setup` or `session`, so one
//! install carries everything and the helper always matches the plugin that set it up.

use std::{
    ffi::OsString,
    fs,
    io::{IsTerminal, Write},
    os::unix::{
        fs::{PermissionsExt, chown},
        process::CommandExt,
    },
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

/// TEXT in bold Coral, as DESIGN.md sets titles and marks, on a terminal that shows color.
fn accent(text: &str) -> String {
    let plain = std::env::var_os("NO_COLOR").is_some()
        || std::env::var("TERM").is_ok_and(|term| matches!(term.as_str(), "dumb" | "mono"))
        || !std::io::stdout().is_terminal();

    if plain { text.to_owned() } else { format!("{}{text}\x1b[0m", krabb_text::shade::accent()) }
}

/// Prints a finished step.
fn done(step: &str) {
    println!("{} {step}", accent("✓"));
}

/// A failure that names its cause and the next action, as every setup error does.
fn fault(what: &str, cause: impl std::fmt::Display) -> String {
    format!("Could not {what} because {cause}.\nRun the desktop setup again once that is fixed.")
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
    let owner = option(arguments, "--owner-id")
        .and_then(|owner| owner.parse::<u32>().ok())
        .ok_or("session needs --owner-id with the account ID it answers.")?;

    let socket = option(arguments, "--socket").ok_or("session needs --socket.")?;

    session::serve(Path::new(&socket), owner, &Here)
        .map_err(|error| format!("The desktop helper stopped: {error}"))
}

/// Prepares the dedicated account: creates it when missing, skips its first sign-in screens,
/// and installs the helper that starts with its session.
fn setup(arguments: &[OsString]) -> Result<(), String> {
    if !rustix::process::geteuid().is_root() {
        return Err("The desktop setup changes another account, so it needs an administrator.\n\
                    Run it again with sudo."
            .into());
    }

    let account = option(arguments, "--account").unwrap_or_else(|| ACCOUNT.into());

    if !valid(&account) {
        return Err("The account name must use lowercase letters, digits, - or _.\n\
                    Pass --account with a name such as krabb-desktop."
            .into());
    }

    let owner = owner(arguments)?;

    let (user, home) = match session::account(&account) {
        Ok(found) => found,

        Err(_) => {
            create(&account)?;
            done(&format!("Created the account {account}."));

            session::account(&account).map_err(|error| fault("find the new account", error))?
        }
    };

    // macOS numbers the accounts people sign in to from 501, and lower ones belong to the
    // system.
    if user < 501 || user == owner {
        return Err("The desktop account must be a separate account that people sign in to.\n\
                    Pass --account with another name, such as krabb-desktop."
            .into());
    }

    // A home an interrupted earlier setup never made; /Users is root's, so making it is safe.
    if !home.is_dir() {
        run(Command::new("/usr/sbin/createhomedir").args(["-c", "-u", &account]))?;
    }

    // The account owns its home and may plant links there, so everything written inside it
    // is written as the account: a link can then reach only what the account could anyway.
    skip_setup_screens(&home, user)?;
    done(&format!("Skipped the first sign-in screens of {account}."));

    let helper = install_helper()?;
    let socket = session::socket(&account);

    socket_folder(&socket, user)?;

    let agent = launch_agent(&home, user, &helper, &socket, owner)?;

    reload(user, &agent);
    done(&format!("Installed the desktop helper for {account}."));

    // macOS lets only a person turn on Screen Sharing and grant its permissions.
    println!();
    println!("{}", accent("▌ Screen Sharing"));
    println!("Turn on Screen Sharing in System Settings, General, Sharing, and allow {account}.");

    println!(
        "Window titles also need Screen Recording for the helper, granted in {account}'s own \
         session."
    );

    println!("Without it, windows show their program's name.");
    println!();
    println!("Save the account's password with `krabb computer setup`.");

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
        Some(name) => {
            session::account(&name)
                .map_err(|_| {
                    format!(
                        "There is no account named {name}.\n\
                     Pass --owner with the account that runs Krabb."
                    )
                })?
                .0
        }

        None => std::env::var("SUDO_UID").ok().and_then(|user| user.parse::<u32>().ok()).ok_or(
            "Krabb could not tell which account runs it.\n\
                 Pass --owner with that account's name.",
        )?,
    };

    if owner == 0 {
        return Err("Krabb runs in a person's account, not as root.\n\
                    Pass --owner with that account's name."
            .into());
    }

    Ok(owner)
}

/// Creates the standard account ACCOUNT; sysadminctl asks the person for its password.
fn create(account: &str) -> Result<(), String> {
    println!("{}", accent("▌ Desktop Account"));
    println!("Choose a password for {account} when asked.");

    run(Command::new("/usr/sbin/sysadminctl").args([
        "-addUser",
        account,
        "-fullName",
        "Krabb Desktop",
        "-password",
        "-",
    ]))
}

fn skip_setup_screens(home: &Path, user: u32) -> Result<(), String> {
    let version = |flag: &str| -> Result<String, String> {
        let output = Command::new("/usr/bin/sw_vers")
            .arg(flag)
            .output()
            .map_err(|error| fault("prepare the desktop account", error))?;

        let version = String::from_utf8_lossy(&output.stdout).trim().to_owned();

        // A version is digits, dots, and letters; anything else would not be a version.
        let plain = version.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'.');

        if !output.status.success() || version.is_empty() || !plain {
            return Err(fault("read the macOS version", "sw_vers returned none"));
        }

        Ok(version)
    };

    let mut entries = SETUP_SCREENS
        .iter()
        .map(|key| format!("    <key>{key}</key>\n    <true/>\n"))
        .collect::<String>();

    let versions = [
        ("LastSeenCloudProductVersion", version("-productVersion")?),
        ("LastSeenBuddyBuildVersion", version("-buildVersion")?),
    ];

    for (key, value) in versions {
        entries.push_str(&format!("    <key>{key}</key>\n    <string>{value}</string>\n"));
    }

    entries.push_str("    <key>LastPrivacyBundleVersion</key>\n    <string>2</string>\n");

    // The file is written whole rather than through `defaults`: under sudo, `defaults` reaches
    // the preferences daemon of the person who ran sudo, not the desktop account's.
    let preferences = home.join("Library/Preferences");

    run(as_account(user, home, "/bin/mkdir").arg("-p").arg(&preferences))?;

    write_as_account(
        user,
        home,
        &preferences.join("com.apple.SetupAssistant.plist"),
        &plist(&entries),
    )
}

/// A property list holding ENTRIES, which are already keys and values.
fn plist(entries: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN"
    "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
{entries}</dict>
</plist>
"#
    )
}

/// Copies this binary where the desktop account can run it and only root can change it.
fn install_helper() -> Result<PathBuf, String> {
    let folder = Path::new(FOLDER);

    real_folder(folder, 0, 0o755)?;

    let helper = folder.join("krabb-computer-session");
    let staged = folder.join(".krabb-computer-session.new");

    let current =
        std::env::current_exe().map_err(|error| fault("prepare the desktop account", error))?;

    fs::copy(&current, &staged).map_err(|error| fault("copy the desktop helper", error))?;
    chown(&staged, Some(0), Some(0))
        .map_err(|error| fault("prepare the desktop account", error))?;
    fs::set_permissions(&staged, fs::Permissions::from_mode(0o755))
        .map_err(|error| fault("prepare the desktop account", error))?;

    fs::rename(&staged, &helper).map_err(|error| fault("prepare the desktop account", error))?;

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
            "{} is not a folder.\nRemove it, then run the desktop setup again.",
            folder.display()
        ));
    }

    fs::create_dir_all(folder).map_err(|error| fault("prepare the desktop account", error))?;

    let group = if user == 0 { 0 } else { STAFF };

    chown(folder, Some(user), Some(group))
        .map_err(|error| fault("prepare the desktop account", error))?;
    fs::set_permissions(folder, fs::Permissions::from_mode(mode))
        .map_err(|error| fault("prepare the desktop account", error))
}

fn launch_agent(
    home: &Path,
    user: u32,
    helper: &Path,
    socket: &Path,
    owner: u32,
) -> Result<PathBuf, String> {
    let folder = home.join("Library/LaunchAgents");

    run(as_account(user, home, "/bin/mkdir").arg("-p").arg(&folder))?;

    let agent = folder.join(format!("{LABEL}.plist"));

    let arguments = [
        helper.display().to_string(),
        "session".into(),
        "--owner-id".into(),
        owner.to_string(),
        "--socket".into(),
        socket.display().to_string(),
    ];

    let arguments =
        arguments.iter().map(|argument| format!("        <string>{argument}</string>\n"));

    let entries = format!(
        r#"    <key>Label</key>
    <string>{LABEL}</string>
    <key>ProgramArguments</key>
    <array>
{}    </array>
    <key>LimitLoadToSessionType</key>
    <string>Aqua</string>
    <key>ProcessType</key>
    <string>Interactive</string>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <true/>
"#,
        arguments.collect::<String>(),
    );

    write_as_account(user, home, &agent, &plist(&entries))?;

    Ok(agent)
}

/// Writes CONTENTS to PATH as the account USER, readable by everyone, so a link planted at
/// the path only ever reaches the account's own files.
fn write_as_account(user: u32, home: &Path, path: &Path, contents: &str) -> Result<(), String> {
    let mut writer = as_account(user, home, "/usr/bin/tee")
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .map_err(|error| fault("prepare the desktop account", error))?;

    writer
        .stdin
        .take()
        .ok_or("Could not write as the desktop account.")?
        .write_all(contents.as_bytes())
        .map_err(|error| fault("prepare the desktop account", error))?;

    let status = writer.wait().map_err(|error| fault("prepare the desktop account", error))?;

    if !status.success() {
        return Err(fault(
            &format!("write {}", path.display()),
            format!("tee ended with {status}"),
        ));
    }

    run(as_account(user, home, "/bin/chmod").arg("644").arg(path))
}

/// Loads AGENT into the account's open session, if there is one; a new session loads it at
/// sign-in.
fn reload(user: u32, agent: &Path) {
    let domain = format!("gui/{user}");

    let open = Command::new("/bin/launchctl")
        .args(["print", &domain])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success());

    if !open {
        return;
    }

    let _ = Command::new("/bin/launchctl")
        .args(["bootout", &format!("{domain}/{LABEL}")])
        .stderr(Stdio::null())
        .status();

    let loaded = Command::new("/bin/launchctl")
        .args(["bootstrap", &domain])
        .arg(agent)
        .status()
        .is_ok_and(|status| status.success());

    if !loaded {
        println!("The helper starts at the account's next sign-in.");
        println!("Sign the account out to start it now.");
    }
}

/// PROGRAM run as the account USER, so it can reach only what that account may.
fn as_account(user: u32, home: &Path, program: &str) -> Command {
    let mut command = Command::new(program);

    command
        .uid(user)
        .gid(STAFF)
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .current_dir(home);

    command
}

fn run(command: &mut Command) -> Result<(), String> {
    let program = command.get_program().to_string_lossy().into_owned();
    let status = command.status().map_err(|error| fault(&format!("run {program}"), error))?;

    if !status.success() {
        return Err(fault(&format!("finish {program}"), format!("it ended with {status}")));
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
