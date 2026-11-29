//! Runs commands under the built-in macOS sandbox with a generated profile.

use std::process::{Command, Stdio};

pub(crate) const PROGRAM: &str = "/usr/bin/sandbox-exec";

/// Denies everything except running programs, IP networking and name lookups but no other Unix
/// socket, reading the system's runtime paths, and reading and writing the TEMP parameter;
/// `profile` adds the granted folders.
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
    (subpath "/usr")
    (subpath "/bin")
    (subpath "/sbin")
    (subpath "/System")
    (subpath "/Library")
    (subpath "/Applications")
    (subpath "/opt")
    (subpath "/private/etc")
    (subpath "/private/var/db/dyld")
    (subpath "/private/var/db/timezone")
    (subpath "/private/var/select")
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
(allow file-read* file-write* (subpath (param "TEMP")))
"#;

/// The profile with one grant for each granted path, passed as `GRANT<n>` parameters so no path
/// is ever spliced into the profile text; WRITABLE says which of them commands may also write.
pub(crate) fn profile(writable: &[bool]) -> String {
    let mut profile = PROFILE.to_owned();

    for (index, writable) in writable.iter().enumerate() {
        let rights = if *writable { "file-read* file-write*" } else { "file-read*" };

        profile.push_str(&format!("(allow {rights} (subpath (param \"GRANT{index}\")))\n"));
    }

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
    use super::{PROFILE, available, profile};

    #[test]
    fn applies_profiles_on_this_mac() {
        assert!(available());
        assert!(PROFILE.starts_with("(version 1)\n(deny default)"));
        assert!(
            profile(&[true, false]).contains("(allow file-read* (subpath (param \"GRANT1\")))")
        );
    }
}
