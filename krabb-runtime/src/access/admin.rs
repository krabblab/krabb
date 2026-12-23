//! Which admin commands the Windows admin task and the macOS admin helper run for each level, as
//! a sudoers rule on Linux names the programs its level covers.

use super::Elevation;

/// Whether COMMAND is an admin command LEVEL covers. The whole line runs with admin rights here,
/// not only the program after `sudo`, so below `full` every part of it must ask for them and
/// run one program the level names, in its plain form, with nothing set or redirected: `packages` the system
/// package manager, `services` also starting and stopping services, since changing a service's
/// program would run anything with admin rights.
pub(crate) fn permitted(command: &str, level: Elevation) -> bool {
    let Some(needed) = super::needs(command) else {
        return false;
    };

    if needed > level {
        return false;
    }

    if level == Elevation::Full {
        return true;
    }

    if !located(command) {
        return false;
    }

    let parsed = krabb_core::command::parse(command, super::dialect());

    if !plain(&parsed.findings().reasons) {
        return false;
    }

    parsed.segments.iter().all(|segment| {
        let program = segment.program.to_ascii_lowercase();
        let program = program.strip_suffix(".exe").unwrap_or(&program);

        segment.elevated && listed(program, &segment.args, level)
    })
}

/// Whether nothing in a command changes which program runs or where its output goes: a variable
/// set before `sudo` would choose the program, and a redirect would write a file of its choice.
fn plain(reasons: &[krabb_core::command::Reason]) -> bool {
    use krabb_core::command::Reason;

    !reasons.iter().any(|reason| {
        matches!(
            reason,
            Reason::Assigns
                | Reason::Redirects(_)
                | Reason::Hazard(_)
                | Reason::Variable
                | Reason::ProgramVariable
                | Reason::ProgramWildcard
                | Reason::ProgramQuoted(_)
        )
    })
}

/// Whether COMMAND names its programs only by name, so they come from the system's own folders:
/// a path would name a program or a package source of the owner's own.
#[cfg(windows)]
fn located(command: &str) -> bool {
    // cmd reads a `/` as a switch, so no program is named by path without these.
    !command.contains(['\\', ':']) && !command.contains("//")
}

// The parser keeps only a program's name, so the path it was given by shows as a reason.
#[cfg(target_os = "macos")]
fn located(command: &str) -> bool {
    use krabb_core::command::Reason;

    let verdict = krabb_core::command::parse(command, super::dialect()).findings();

    !verdict.reasons.iter().any(|reason| matches!(reason, Reason::ProgramPath(_)))
}

#[cfg(windows)]
fn listed(program: &str, args: &[String], level: Elevation) -> bool {
    let action = args.first().map(|action| action.to_ascii_lowercase());

    match program {
        "choco" => chocolatey(args),

        "sc" => {
            level >= Elevation::Services
                && args.len() == 2
                && matches!(action.as_deref(), Some("start" | "stop"))
        }

        _ => false,
    }
}

#[cfg(target_os = "macos")]
fn listed(program: &str, args: &[String], level: Elevation) -> bool {
    let action = args.first().map(String::as_str);

    match program {
        "softwareupdate" => matches!(action, Some("-i" | "--install" | "-l" | "--list")),

        "launchctl" => {
            level >= Elevation::Services && matches!(action, Some("kickstart" | "start" | "stop"))
        }

        _ => false,
    }
}

#[cfg(windows)]
/// Whether ARGS ask Chocolatey only for a package change or query by name. Its options have many
/// spellings that point it at other sources or installer arguments, so only these few count.
fn chocolatey(args: &[String]) -> bool {
    const ACTIONS: [&str; 7] =
        ["install", "upgrade", "uninstall", "list", "search", "info", "outdated"];
    const FLAGS: [&str; 6] = ["-y", "--yes", "--confirm", "--no-progress", "--limit-output", "-r"];

    let mut args = args.iter().map(|arg| arg.to_ascii_lowercase());

    if !args.next().is_some_and(|action| ACTIONS.contains(&action.as_str())) {
        return false;
    }

    let mut version = false;

    let known = args.all(|arg| {
        if std::mem::take(&mut version) {
            return !arg.starts_with(['-', '/']);
        }

        version = arg == "--version";

        version
            || FLAGS.contains(&arg.as_str())
            || arg.starts_with("--version=")
            || !arg.starts_with(['-', '/'])
    });

    known && !version
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn each_level_runs_only_the_programs_it_names() {
        assert!(permitted("sudo choco install git", Elevation::Packages));
        assert!(!permitted("sudo msiexec /i x.msi", Elevation::Services));
        assert!(!permitted("sudo sc stop spooler", Elevation::Packages));
        assert!(permitted("sudo sc stop spooler", Elevation::Services));
        assert!(!permitted("sudo sc config spooler binPath= x.exe", Elevation::Services));
        assert!(!permitted("sudo del C:\\Windows\\x", Elevation::Services));
        assert!(permitted("sudo del C:\\Windows\\x", Elevation::Full));
        assert!(!permitted("dir", Elevation::Full));
        assert!(!permitted(r"sudo C:\Users\owner\choco.exe install git", Elevation::Packages));
        assert!(!permitted(r"sudo .\sc.exe start x", Elevation::Services));
        assert!(!permitted(r"sudo choco install evil -s C:\feed", Elevation::Packages));
        assert!(!permitted("sudo choco install evil --source=//host/feed", Elevation::Packages));
        assert!(!permitted("sudo choco install x --install-arguments=y", Elevation::Packages));
        assert!(!permitted("sudo choco install git --installargs=x", Elevation::Packages));
        assert!(!permitted("sudo choco install git /ia x", Elevation::Packages));
        assert!(permitted("sudo choco upgrade git -y --version 2.4.0", Elevation::Packages));
        assert!(!permitted("sudo sc start x extra", Elevation::Services));
        assert!(!permitted("sudo choco install git --version", Elevation::Packages));
        assert!(!permitted("sudo choco install git > /Windows/x", Elevation::Packages));
        assert!(!permitted("sudo choco install git & del x", Elevation::Packages));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_levels_run_only_the_programs_they_name() {
        assert!(permitted("sudo softwareupdate -i -a", Elevation::Packages));
        assert!(!permitted("sudo launchctl kickstart -k system/x", Elevation::Packages));
        assert!(permitted("sudo launchctl kickstart -k system/x", Elevation::Services));
        assert!(!permitted("sudo launchctl bootout system/x", Elevation::Services));
        assert!(!permitted("sudo /tmp/softwareupdate -i -a", Elevation::Packages));
        assert!(permitted("sudo rm /etc/x", Elevation::Full));
        assert!(!permitted("ls", Elevation::Full));
        assert!(!permitted("PATH=bin sudo softwareupdate -i -a", Elevation::Packages));
        assert!(!permitted("sudo softwareupdate -i -a > /etc/x", Elevation::Packages));
        assert!(!permitted("sudo softwareupdate -i -a; rm x", Elevation::Packages));
        assert!(permitted("sudo softwareupdate -i -a > /etc/x", Elevation::Full));
    }
}
