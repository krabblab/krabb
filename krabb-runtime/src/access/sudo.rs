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

#[cfg(not(target_os = "macos"))]
const PACKAGES: &[&str] = &["apt-get", "apt", "dnf", "pacman", "zypper"];

#[cfg(target_os = "macos")]
const PACKAGES: &[&str] = &["softwareupdate"];

/// The program that manages services and the actions the `services` level lets it take.
#[cfg(not(target_os = "macos"))]
const SERVICES: (&str, &[&str]) = ("systemctl", &["start", "stop", "restart"]);

#[cfg(target_os = "macos")]
const SERVICES: (&str, &[&str]) = ("launchctl", &["kickstart", "start", "stop"]);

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
/// sudo ignores the temporary name because it contains a dot.
pub(crate) fn install(rule: &str) -> Result<(), PluginError> {
    use std::io::Write;

    let mut command = match super::superuser() {
        true => Command::new(SHELL),

        false => {
            let mut command = Command::new(system("sudo").ok_or("sudo is not installed.")?);

            command.arg(SHELL);
            command
        }
    };

    let mut child = command.args(["-c", INSTALL]).stdin(Stdio::piped()).spawn()?;

    child.stdin.take().ok_or("The installer has no stdin.")?.write_all(rule.as_bytes())?;

    match child.wait()?.success() {
        true => Ok(()),

        false => {
            Err(format!("visudo rejected the rule or it could not be written to {PATH}.").into())
        }
    }
}

const SHELL: &str = "/bin/sh";

const INSTALL: &str = "set -e
PATH=/usr/sbin:/usr/bin:/sbin:/bin
umask 0337
draft=/etc/sudoers.d/.krabb.new
rm -f \"$draft\"
cat > \"$draft\"
chown 0:0 \"$draft\"
if visudo -cqf \"$draft\"; then mv -f \"$draft\" /etc/sudoers.d/krabb; else rm -f \"$draft\"; exit 1; fi";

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
