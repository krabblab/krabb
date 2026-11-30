//! Runs commands under the built-in macOS sandbox with a generated profile.

use std::process::{Command, Stdio};

pub(crate) const PROGRAM: &str = "/usr/bin/sandbox-exec";

/// The system folders commands read, which `profile` grants as `SYSTEM<n>` parameters once the
/// hidden paths are carved out, since a system install keeps its data in `/Library`.
pub(crate) const SYSTEM: [&str; 11] = [
    "/usr",
    "/bin",
    "/sbin",
    "/System",
    "/Library",
    "/Applications",
    "/opt",
    "/private/etc",
    "/private/var/db/dyld",
    "/private/var/db/timezone",
    "/private/var/select",
];

/// Denies everything except running programs, IP networking and name lookups but no other Unix
/// socket, and reading a few runtime paths; `profile` adds the system folders, the TEMP
/// parameter, and the granted folders.
pub(crate) const PROFILE: &str = r#"(version 1)
(deny default)
(allow process-exec process-fork process-info* pseudo-tty sysctl-read user-preference-read)
(allow signal (target same-sandbox))
(allow network-outbound (remote ip))
(allow network-bind network-inbound (local ip))
(allow network-outbound (literal "/private/var/run/mDNSResponder"))
(allow mach-lookup
    (global-name "com.apple.system.opendirectoryd.libinfo")
    (global-name "com.apple.system.DirectoryService.libinfo_v1")
    (global-name "com.apple.system.logger")
    (global-name "com.apple.system.notification_center")
    (global-name "com.apple.logd")
    (global-name "com.apple.dnssd.service")
    (global-name "com.apple.SystemConfiguration.configd")
    (global-name "com.apple.SystemConfiguration.DNSConfiguration")
    (global-name "com.apple.trustd")
    (global-name "com.apple.trustd.agent")
    (global-name "com.apple.cfprefsd.daemon")
    (global-name "com.apple.cfprefsd.agent"))
(allow ipc-posix-shm-read-data ipc-posix-shm-read-metadata
    (ipc-posix-name "apple.shm.notification_center"))
(allow file-read-metadata)
(allow file-read*
    (literal "/")
    (literal "/private/var/db/xcode_select_link")
    (literal "/dev")
    (literal "/dev/random")
    (literal "/dev/urandom"))
(allow file-read* file-write* file-ioctl
    (literal "/dev/null")
    (literal "/dev/zero")
    (literal "/dev/tty")
    (literal "/dev/dtracehelper")
    (subpath "/dev/fd"))
"#;

/// The rule that keeps a command from starting sudo, which macOS has no no-new-privileges lock to
/// refuse. The system volume is sealed and apart from the data volume, so no hard link can give
/// sudo another path.
const NO_SUDO: &str = "(deny process-exec (literal \"/usr/bin/sudo\"))\n";

/// Allows everything a command could do anyway, except starting sudo, for the commands that run
/// outside the sandbox without being approved as admin commands. A launchd job or an app opened
/// through LaunchServices would start outside this profile, where sudo is open again.
pub(crate) fn unprivileged() -> String {
    format!("(version 1)\n(allow default)\n(deny job-creation lsopen)\n{NO_SUDO}")
}

/// The profile with a read rule for each SYSTEM part, a denial for each HIDDEN path, and a grant
/// for the TEMP parameter and each granted path, passed as `SYSTEM<n>`, `HIDDEN<n>`, and
/// `GRANT<n>` parameters so no path is ever spliced into the profile text; WRITABLE says which
/// granted paths commands may also write. The carved system parts keep hidden paths out even when a path is spelled
/// another way, and the denials back that up. The last matching rule wins, so a workspace
/// granted inside a hidden folder stays reachable. Metadata stays readable, as under Landlock,
/// so tools that walk up from the workspace still work.
pub(crate) fn profile(system: usize, hidden: usize, writable: &[bool]) -> String {
    let mut profile = PROFILE.to_owned();

    for index in 0..system {
        profile.push_str(&format!("(allow file-read* (subpath (param \"SYSTEM{index}\")))\n"));
    }

    for index in 0..hidden {
        profile.push_str(&format!(
            "(deny file-read-data file-read-xattr file-write* process-exec \
             (subpath (param \"HIDDEN{index}\")))\n"
        ));
    }

    profile.push_str("(allow file-read* file-write* process-exec (subpath (param \"TEMP\")))\n");

    for (index, writable) in writable.iter().enumerate() {
        let rights = if *writable { "file-read* file-write*" } else { "file-read*" };

        profile.push_str(&format!(
            "(allow {rights} process-exec (subpath (param \"GRANT{index}\")))\n"
        ));
    }

    // Last, so no grant can allow sudo again.
    profile.push_str(NO_SUDO);
    profile
}

/// Whether sandbox-exec can apply a profile here; it cannot inside another sandbox.
pub(crate) fn available() -> bool {
    Command::new(PROGRAM)
        .args(["-p", "(version 1)(allow default)", "/usr/bin/true"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

#[cfg(test)]
mod tests {
    use super::{NO_SUDO, PROFILE, available, profile};

    #[test]
    fn applies_profiles_on_this_mac() {
        assert!(available());
        assert!(PROFILE.starts_with("(version 1)\n(deny default)"));
        assert!(
            profile(1, 0, &[true, false])
                .contains("(allow file-read* process-exec (subpath (param \"GRANT1\")))")
        );
    }

    #[test]
    fn denies_hidden_paths_after_system_reads_and_before_any_grant() {
        let profile = profile(1, 2, &[true]);

        let system = profile.find("(param \"SYSTEM0\")");
        let denial = profile.find("(param \"HIDDEN1\")");
        let grant = profile.find("(param \"GRANT0\")");

        assert!(system < denial && denial < grant && system.is_some());
    }

    #[test]
    fn no_grant_can_allow_sudo_again() {
        assert!(profile(1, 1, &[true, false]).ends_with(NO_SUDO));
    }

    #[test]
    fn an_unprivileged_command_cannot_start_sudo() {
        let sudo = |mut command: std::process::Command| {
            command.args(["-c", "sudo -n true"]).output().unwrap().status.success()
        };

        assert!(!sudo(crate::unprivileged("/bin/sh")));

        let plain = crate::unprivileged("/bin/sh").args(["-c", "echo fine"]).output().unwrap();

        assert!(plain.status.success(), "{}", String::from_utf8_lossy(&plain.stderr));

        // The runners let sudo run without a password, so the check above is not vacuous there.
        if std::env::var_os("CI").is_some() {
            assert!(sudo(std::process::Command::new("/bin/sh")));
        }
    }
}
