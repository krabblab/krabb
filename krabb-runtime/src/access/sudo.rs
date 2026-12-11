//! The sudoers rule that lets approved admin commands run with `sudo` and no password.
//!
//! Krabb asks before each admin command unless an exact Always allow rule covers it; the rule
//! only removes the password prompt that a daemon has no terminal to show.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use super::Elevation;
use crate::PluginError;

pub(crate) const PATH: &str = "/etc/sudoers.d/krabb";

const PACKAGES: &[&str] = &["apt-get", "apt", "dnf", "pacman", "zypper"];

/// The program that manages services and the actions the `services` level lets it take.
const SERVICES: (&str, &[&str]) = ("systemctl", &["start", "stop", "restart"]);

/// Only root-owned system folders: a rule naming a program in a folder Krabb's user can write
/// would let that user replace the program and run anything as root.
const FOLDERS: [&str; 4] = ["/usr/bin", "/usr/sbin", "/bin", "/sbin"];

const CHECK: Duration = Duration::from_secs(5);

/// Whether sudo lets Krabb's user run commands without a password.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Root,
    Rule,
    Missing,
}

impl Status {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Root => "root",
            Self::Rule => "rule",
            Self::Missing => "missing",
        }
    }
}

/// The rule for USER at LEVEL, naming only the programs FIND locates, or none when the level
/// needs no rule or no program it covers is installed.
pub(crate) fn rule(
    user: &str,
    level: Elevation,
    find: impl Fn(&str) -> Option<PathBuf>,
) -> Result<Option<String>, PluginError> {
    if !valid_user(user) {
        return Err(format!("The user name {user:?} cannot go in a sudoers rule.").into());
    }

    // macOS has no no-new-privileges lock to keep other plugins from a rule that names programs,
    // so its rule names only root's helper, which checks who asks and what it runs.
    if cfg!(target_os = "macos") {
        let helper = krabb_process::caller::HELPER;
        let flag = krabb_process::caller::SUDO;

        return Ok((level != Elevation::None).then(|| {
            format!(
                "# Written by krabb init for the {level} admin level.\n# Krabb asks before each \
                 admin command unless an Always allow rule covers it.\n{user} ALL=(root) \
                 NOPASSWD: {helper} {flag}\n"
            )
        }));
    }

    let commands = match level {
        Elevation::None => return Ok(None),
        Elevation::Full => vec!["ALL".to_owned()],
        Elevation::Packages => packages(&find),

        Elevation::Services => {
            let mut commands = packages(&find);

            let (manager, actions) = SERVICES;

            if let Some(program) = find(manager) {
                let rules =
                    actions.iter().map(|action| format!("{} {action} *", program.display()));

                commands.extend(rules);
            }

            commands
        }
    };

    if commands.is_empty() {
        return Ok(None);
    }

    let target = if level == Elevation::Full { "ALL" } else { "root" };

    Ok(Some(format!(
        "# Written by krabb init for the {level} admin level.\n# Krabb asks before each admin \
         command unless an Always allow rule covers it.\n{user} ALL=({target}) NOPASSWD: {}\n",
        commands.join(", ")
    )))
}

fn packages(find: &impl Fn(&str) -> Option<PathBuf>) -> Vec<String> {
    PACKAGES.iter().filter_map(|name| find(name)).map(|path| path.display().to_string()).collect()
}

/// A program in one of the system folders.
pub(crate) fn system(name: &str) -> Option<PathBuf> {
    FOLDERS.iter().map(|folder| Path::new(folder).join(name)).find(|path| path.is_file())
}

/// Sudoers takes a plain user name; anything else could change the rule's meaning.
fn valid_user(user: &str) -> bool {
    let mut bytes = user.bytes();

    let first = bytes.next().is_some_and(|byte| byte.is_ascii_lowercase() || byte == b'_');

    first
        && user.len() <= 32
        && bytes
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"_-".contains(&byte))
}

/// The name of the user Krabb runs as.
pub(crate) fn user() -> Result<String, PluginError> {
    let id = system("id").ok_or("id is not installed.")?;
    let output = Command::new(id).arg("-un").stdin(Stdio::null()).output()?;

    if !output.status.success() {
        return Err("The current user name could not be read.".into());
    }

    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Installs RULE at [`PATH`] as root, through sudo when Krabb is not root, which asks for
/// the person's password in this terminal. The rule travels over stdin and visudo checks it
/// inside the root-only folder, so no file Krabb's user can change is ever installed, and
/// sudo ignores the temporary name because it contains a dot. On macOS, root's helper records
/// PINS, the programs it lets ask.
pub(crate) fn install(rule: &str, level: Elevation, pins: &[String]) -> Result<(), PluginError> {
    use std::io::Write;

    let mut command = match super::superuser() {
        true => Command::new(SHELL),

        false => {
            let mut command = Command::new(system("sudo").ok_or("sudo is not installed.")?);

            command.arg(SHELL);
            command
        }
    };

    // On macOS the same run puts root's helper and its level in place, so one password does.
    let script = if cfg!(target_os = "macos") {
        format!("{HELPER_INSTALL}\n{INSTALL}")
    } else {
        INSTALL.to_owned()
    };

    let executable = std::env::current_exe()?;

    // The helper accepts only a daemon or CLI from this folder, as the process reports its path.
    let canonical = std::fs::canonicalize(&executable)?;
    let programs = canonical.parent().ok_or("Krabb's own folder could not be found.")?;

    command.args(["-c", &script, "sh"]).arg(executable).arg(level.to_string()).arg(programs);

    if cfg!(target_os = "macos") {
        command.args(pins);
    }

    let mut child = command.stdin(Stdio::piped()).spawn()?;

    child.stdin.take().ok_or("The installer has no stdin.")?.write_all(rule.as_bytes())?;

    match child.wait()?.success() {
        true => Ok(()),

        false => {
            Err(format!("visudo rejected the rule or it could not be written to {PATH}.").into())
        }
    }
}

const SHELL: &str = "/bin/sh";

/// Copies Krabb, the first argument, to root's helper and saves the second, the level, and the
/// third, Krabb's own folder, beside it, with the pins after it, all owned by root in a folder
/// only root may change.
const HELPER_INSTALL: &str = "set -e
PATH=/usr/sbin:/usr/bin:/sbin:/bin
folder=/Library/PrivilegedHelperTools
mkdir -p \"$folder\"
test \"$(stat -f %u \"$folder\")\" = 0
install -o 0 -g 0 -m 0755 \"$1\" \"$folder/it.airscript.krabb.elevate\"
umask 0022
printf '%s\\n' \"$2\" > \"$folder/.it.airscript.krabb.level.new\"
chown 0:0 \"$folder/.it.airscript.krabb.level.new\"
mv -f \"$folder/.it.airscript.krabb.level.new\" \"$folder/it.airscript.krabb.elevate.level\"
programs=$3
shift 3
printf '%s\\n' \"$programs\" \"$@\" > \"$folder/.it.airscript.krabb.programs.new\"
chown 0:0 \"$folder/.it.airscript.krabb.programs.new\"
mv -f \"$folder/.it.airscript.krabb.programs.new\" \"$folder/it.airscript.krabb.elevate.programs\"";

const INSTALL: &str = "set -e
PATH=/usr/sbin:/usr/bin:/sbin:/bin
umask 0337
draft=/etc/sudoers.d/.krabb.new
rm -f \"$draft\"
cat > \"$draft\"
chown 0:0 \"$draft\"
if visudo -cqf \"$draft\"; then mv -f \"$draft\" /etc/sudoers.d/krabb; else rm -f \"$draft\"; exit 1; fi";

/// Runs the admin command on stdin as root and exits when sudo started this as root's helper;
/// `krabb` checks first thing in `main`.
#[cfg(target_os = "macos")]
pub(crate) fn serve_if_asked() {
    if std::env::args_os().nth(1).as_deref() != Some(krabb_process::caller::SUDO.as_ref()) {
        return;
    }

    let code = helper().unwrap_or_else(|error| {
        eprintln!("Could not run the admin command: {error}");
        1
    });

    std::process::exit(code);
}

/// Runs the command on stdin when sudo's caller is the tools plugin the daemon started and the
/// level root saved covers it.
#[cfg(target_os = "macos")]
fn helper() -> Result<i32, PluginError> {
    use std::io::Read;

    use krabb_process::caller::{Grant, LEVEL, PROGRAMS, Verdict, lookup, started};

    const LIMIT: u64 = 64 * 1024;

    // A helper installed before Krabb recorded its folder checks names alone, and one installed
    // before it pinned programs checks paths alone, until `krabb init preset` installs it again.
    let grant = match std::fs::read_to_string(PROGRAMS) {
        Ok(text) => Grant::record(&text).ok_or("the admin helper's record is damaged")?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Grant::default(),
        Err(error) => return Err(error.into()),
    };

    // This runs as sudo's child, so sudo's own caller is the one asking.
    let asking = lookup(std::os::unix::process::parent_id()).map(|sudo| sudo.parent);
    let digest = super::pins::digest;

    match asking.map(|pid| started(pid, &lookup, &grant, &digest)) {
        Some(Verdict::Accepted) => {}

        Some(Verdict::Changed) => {
            return Err("Krabb or its tools plugin changed since admin access was granted. Grant \
                        it again with `krabb init preset`"
                .into());
        }

        _ => return Err("only Krabb's tools plugin may ask for admin rights".into()),
    }

    let saved = std::fs::read_to_string(LEVEL)?;
    let level = serde_json::from_value::<Elevation>(serde_json::json!(saved.trim()))?;

    let mut command = String::new();

    std::io::stdin().take(LIMIT + 1).read_to_string(&mut command)?;

    if command.len() as u64 > LIMIT {
        return Err("the admin command is too long".into());
    }

    if !super::admin::permitted(&command, level) {
        return Err(format!("the {level} admin level does not cover this command").into());
    }

    // Root's own folders only, so no program the person placed runs as root.
    let status = Command::new("/bin/sh")
        .arg("-c")
        .arg(&command)
        .env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .stdin(Stdio::null())
        .status()?;

    Ok(status.code().unwrap_or(1))
}

/// Whether sudo would run commands for Krabb's user without a password. `sudo -n -l` never
/// prompts, so this cannot hang.
pub(crate) fn status() -> Status {
    if super::superuser() {
        return Status::Root;
    }

    let Some(sudo) = system("sudo") else {
        return Status::Missing;
    };

    let child = Command::new(sudo)
        .args(["-n", "-l"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();

    let Ok(mut child) = child else {
        return Status::Missing;
    };

    let deadline = std::time::Instant::now() + CHECK;

    while child.try_wait().ok().flatten().is_none() {
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Status::Missing;
        }

        std::thread::sleep(Duration::from_millis(50));
    }

    let output = child.wait_with_output();

    match output {
        Ok(output) if listed(&String::from_utf8_lossy(&output.stdout)) => Status::Rule,
        _ => Status::Missing,
    }
}

fn listed(listing: &str) -> bool {
    listing.contains("NOPASSWD")
}

#[cfg(all(test, unix))]
mod tests;
