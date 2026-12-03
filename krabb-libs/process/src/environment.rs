use std::ffi::OsString;

/// The variables a program needs from its environment to run at all, kept when Krabb starts a
/// process with an otherwise cleared environment. Most are Windows': it loads its network stack
/// from `SystemRoot`, finds `.cmd` and `.bat` programs through `PATHEXT` and `ComSpec`, and tools
/// such as Node, npm, Python, Java, and .NET look for their caches and settings in the profile
/// folders. A system that does not use a name simply has none to pass.
pub const SYSTEM: [&str; 28] = [
    "PATH",
    "PATHEXT",
    "SystemRoot",
    "SystemDrive",
    "WINDIR",
    "ComSpec",
    "TEMP",
    "TMP",
    "TMPDIR",
    "USERPROFILE",
    "HOMEDRIVE",
    "HOMEPATH",
    "APPDATA",
    "LOCALAPPDATA",
    "ProgramData",
    "ProgramFiles",
    "ProgramFiles(x86)",
    "ProgramW6432",
    "CommonProgramFiles",
    "CommonProgramFiles(x86)",
    "CommonProgramW6432",
    "USERNAME",
    "USERDOMAIN",
    "COMPUTERNAME",
    "NUMBER_OF_PROCESSORS",
    "PROCESSOR_ARCHITECTURE",
    "OS",
    "JAVA_HOME",
];

/// This process's values for the [`SYSTEM`] variables it has.
pub fn system() -> Vec<(&'static str, OsString)> {
    SYSTEM.iter().filter_map(|name| std::env::var_os(name).map(|value| (*name, value))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_what_windows_programs_need_to_start_and_connect() {
        for name in ["PATH", "PATHEXT", "SystemRoot", "ComSpec", "USERPROFILE", "LOCALAPPDATA"] {
            assert!(SYSTEM.contains(&name), "{name}");
        }

        let names = system().into_iter().map(|(name, _)| name).collect::<Vec<_>>();

        assert!(names.iter().all(|name| SYSTEM.contains(name)));
    }
}
