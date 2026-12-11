//! Tells whether an admin request comes from the real tools plugin, which only the daemon starts,
//! rather than from another plugin of the same account, which Linux keeps from admin rights with
//! no-new-privileges and macOS and Windows cannot.
//!
//! The request's process must run the tools plugin, its parent the same program, and that
//! parent's parent Krabb's daemon or CLI, each started before the next, so a reused process ID
//! cannot stand in. As on Linux, a plugin that rewrites Krabb's own programs on disk is beyond
//! this check; it stops a plugin from asking for admin rights itself.
//!
//! When the helper knows the folder this install keeps its programs in, the daemon or CLI must
//! run from that folder, so a copy of another program given their name elsewhere is refused.
//! The tools plugin must run from a private image under a home's `run/plugin-images` folder,
//! which is where Krabb starts every plugin. That folder belongs to the account Krabb runs as,
//! so the account itself can still place a program there: only the starter's folder, when an
//! administrator owns it, is beyond the account's reach.

use std::path::{Path, PathBuf};

/// The program a request must come from.
const TOOLS: &str = "krabb-plugin-tools";

/// The programs that start the tools plugin.
const STARTERS: [&str; 2] = ["krabb-daemon", "krabb"];

/// Root's copy of Krabb that the macOS sudoers rule names, in the folder only root may change.
pub const HELPER: &str = "/Library/PrivilegedHelperTools/it.airscript.krabb.elevate";

/// The admin level the helper runs commands up to, which only root may change.
pub const LEVEL: &str = "/Library/PrivilegedHelperTools/it.airscript.krabb.elevate.level";

/// The folder of the Krabb programs that the helper was installed from, which only root may
/// change.
pub const PROGRAMS: &str = "/Library/PrivilegedHelperTools/it.airscript.krabb.elevate.programs";

/// The flag the helper starts with when sudo runs it for the tools plugin.
pub const SUDO: &str = "--krabb-sudo";

/// The folder, below a home, where Krabb copies each plugin it starts.
const IMAGES: [&str; 2] = ["run", "plugin-images"];

/// What the check needs to know about one running process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Process {
    pub parent: u32,
    pub path: PathBuf,
    /// When it started, in any unit that orders processes on this machine.
    pub started: u64,
}

/// Whether the process PID is the tools plugin's own request, started by the plugin the daemon
/// in PROGRAMS started.
pub fn verified(pid: u32, programs: Option<&Path>) -> bool {
    accepted(pid, &|pid| process(pid), programs)
}

/// Whether PID, looked up with FIND, is the tools plugin's request: the tools program, started
/// by the tools plugin.
pub fn accepted(pid: u32, find: &impl Fn(u32) -> Option<Process>, programs: Option<&Path>) -> bool {
    let Some(request) = find(pid) else {
        return false;
    };

    let plugin = find(request.parent);

    named(&request.path, &[TOOLS])
        && plugin
            .as_ref()
            .is_some_and(|plugin| plugin.path == request.path && plugin.started <= request.started)
        && started(request.parent, find, programs)
}

/// Whether PID, looked up with FIND, is the tools plugin the daemon or CLI started, as sudo's
/// caller is on macOS. With PROGRAMS, the starter must run from that folder.
pub fn started(pid: u32, find: &impl Fn(u32) -> Option<Process>, programs: Option<&Path>) -> bool {
    let Some(plugin) = find(pid) else {
        return false;
    };

    let starter = find(plugin.parent);

    named(&plugin.path, &[TOOLS])
        && imaged(&plugin.path)
        && starter.is_some_and(|starter| {
            named(&starter.path, &STARTERS)
                && programs.is_none_or(|programs| within(&starter.path, programs))
                && starter.started <= plugin.started
        })
}

/// The pipe a Windows admin request with ID offers its command on, or none for an ID that is
/// not one a request makes: its process, a count, and the time, in digits.
pub fn channel(id: &str) -> Option<String> {
    let parts = id.split('-').collect::<Vec<_>>();

    let made = parts.len() == 3
        && id.len() <= 64
        && parts.iter().all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()));

    made.then(|| format!(r"\\.\pipe\krabb-elevation-{id}"))
}

/// The process PID as this system reports it, for `started` and `accepted`.
pub fn lookup(pid: u32) -> Option<Process> {
    process(pid)
}

fn named(path: &Path, names: &[&str]) -> bool {
    let stem = path.file_stem().map(|stem| stem.to_string_lossy().to_lowercase());

    stem.is_some_and(|stem| names.contains(&stem.as_str()))
}

/// Whether PATH is a plugin image: a file in its own folder under `run/plugin-images`.
fn imaged(path: &Path) -> bool {
    let path = normal(path);
    let mut folders = path.rsplit('/').skip(2);

    folders.next() == Some(IMAGES[1]) && folders.next() == Some(IMAGES[0])
}

/// Whether the program at PATH sits directly in FOLDER.
fn within(path: &Path, folder: &Path) -> bool {
    let path = normal(path);

    path.rsplit_once('/').is_some_and(|(parent, _)| parent == normal(folder))
}

/// PATH in one spelling for comparing: forward slashes, no Windows verbatim prefix or trailing
/// slash, and lowercase, since macOS and Windows match names regardless of case by default.
fn normal(path: &Path) -> String {
    let path = path.to_string_lossy().replace('\\', "/");

    let path = match path.strip_prefix("//?/") {
        Some(rest) => match rest.strip_prefix("UNC/") {
            Some(share) => format!("//{share}"),
            None => rest.to_owned(),
        },

        None => path,
    };

    path.trim_end_matches('/').to_lowercase()
}

#[cfg(windows)]
fn process(pid: u32) -> Option<Process> {
    use std::os::windows::ffi::OsStringExt;

    use windows_sys::Win32::{
        Foundation::{CloseHandle, FILETIME, INVALID_HANDLE_VALUE},
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
                TH32CS_SNAPPROCESS,
            },
            Threading::{
                GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32,
                PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
            },
        },
    };

    // SAFETY: OpenProcess only opens a handle, closed below.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };

    if handle.is_null() {
        return None;
    }

    let mut buffer = vec![0_u16; 32_768];
    let mut length = buffer.len() as u32;

    // SAFETY: HANDLE is open and BUFFER holds LENGTH units.
    let named = unsafe {
        QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, buffer.as_mut_ptr(), &mut length)
    } != 0;

    let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);

    // SAFETY: HANDLE is open and the four times are valid for the call.
    let timed =
        unsafe { GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) } != 0;

    // SAFETY: HANDLE is owned here and closed once.
    unsafe { CloseHandle(handle) };

    if !named || !timed {
        return None;
    }

    let path = PathBuf::from(std::ffi::OsString::from_wide(&buffer[..length as usize]));
    let started = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);

    // SAFETY: a snapshot of processes, closed below.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };

    if snapshot == INVALID_HANDLE_VALUE {
        return None;
    }

    // SAFETY: the structure is plain C data, sized before the first call.
    let mut entry = unsafe { std::mem::zeroed::<PROCESSENTRY32W>() };

    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;

    let mut parent = None;

    // SAFETY: SNAPSHOT is valid and ENTRY is sized.
    let mut more = unsafe { Process32FirstW(snapshot, &mut entry) } != 0;

    while more && parent.is_none() {
        parent = (entry.th32ProcessID == pid).then_some(entry.th32ParentProcessID);

        // SAFETY: as above.
        more = unsafe { Process32NextW(snapshot, &mut entry) } != 0;
    }

    // SAFETY: SNAPSHOT is owned here and closed once.
    unsafe { CloseHandle(snapshot) };

    Some(Process { parent: parent?, path, started })
}

#[cfg(target_os = "macos")]
fn process(pid: u32) -> Option<Process> {
    let pid = i32::try_from(pid).ok()?;
    let mut buffer = vec![0_u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];

    // SAFETY: BUFFER holds the size given.
    let length =
        unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr().cast(), buffer.len() as u32) };

    if length <= 0 {
        return None;
    }

    buffer.truncate(length as usize);

    // SAFETY: the structure is plain C data that the call fills.
    let mut info = unsafe { std::mem::zeroed::<libc::proc_bsdinfo>() };

    let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;

    // SAFETY: INFO holds SIZE bytes.
    let read = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdinfo).cast(),
            size,
        )
    };

    if read != size {
        return None;
    }

    let path =
        PathBuf::from(std::ffi::OsString::from(String::from_utf8_lossy(&buffer).into_owned()));

    let started = info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec;

    Some(Process { parent: info.pbi_ppid, path, started })
}

#[cfg(not(any(windows, target_os = "macos")))]
fn process(_: u32) -> Option<Process> {
    None
}

/// Keeps other processes of this account from writing into this one or starting processes as
/// its child, which would let a plugin pass as the daemon or the tools plugin. They may still
/// wait for it, read its basic state, and end it.
#[cfg(windows)]
pub fn shield() -> std::io::Result<()> {
    use windows_sys::Win32::{
        Foundation::{ERROR_SUCCESS, LocalFree},
        Security::{
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
                SE_KERNEL_OBJECT, SetSecurityInfo,
            },
            DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl,
            PROTECTED_DACL_SECURITY_INFORMATION,
        },
        System::Threading::GetCurrentProcess,
    };

    // SYNCHRONIZE, PROCESS_QUERY_LIMITED_INFORMATION, and PROCESS_TERMINATE.
    const LIMITED: &str = "0x101001";

    let user = crate::elevation::account()?;

    // OWNER RIGHTS takes away the owner's implicit right to change these entries back.
    let sddl = format!(
        "D:P(A;;0x1fffff;;;SY)(A;;0x1fffff;;;BA)(A;;{LIMITED};;;OW)(A;;{LIMITED};;;{user})"
    )
    .encode_utf16()
    .chain(Some(0))
    .collect::<Vec<_>>();

    let mut security = std::ptr::null_mut();

    // SAFETY: SDDL is terminated, and SECURITY receives a descriptor LocalFree releases.
    let made = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut security,
            std::ptr::null_mut(),
        )
    };

    if made == 0 {
        return Err(std::io::Error::last_os_error());
    }

    let (mut present, mut defaulted, mut dacl) = (0, 0, std::ptr::null_mut());

    // SAFETY: SECURITY is valid, and DACL points into it.
    let got =
        unsafe { GetSecurityDescriptorDacl(security, &mut present, &mut dacl, &mut defaulted) };

    let failed = std::io::Error::last_os_error();

    // SAFETY: the pseudo handle names this process with every right, and DACL is read above.
    let written = (got != 0).then(|| unsafe {
        SetSecurityInfo(
            GetCurrentProcess(),
            SE_KERNEL_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            dacl,
            std::ptr::null(),
        )
    });

    // SAFETY: SECURITY came from the conversion above and is freed once.
    unsafe { LocalFree(security.cast()) };

    match written {
        Some(ERROR_SUCCESS) => Ok(()),
        Some(error) => Err(std::io::Error::from_raw_os_error(error as i32)),
        None => Err(failed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(rows: &[(u32, u32, &str, u64)]) -> impl Fn(u32) -> Option<Process> + use<> {
        let rows = rows
            .iter()
            .map(|(pid, parent, path, started)| {
                (*pid, Process { parent: *parent, path: PathBuf::from(path), started: *started })
            })
            .collect::<Vec<_>>();

        move |pid| rows.iter().find(|(id, _)| *id == pid).map(|(_, process)| process.clone())
    }

    const TOOLS_IMAGE: &str = "/home/u/.krabb/run/plugin-images/41-7/krabb-plugin-tools";

    #[test]
    fn accepts_only_the_tools_plugin_started_by_the_daemon() {
        let tools = TOOLS_IMAGE;

        let real =
            table(&[(1, 0, "/opt/krabb/bin/krabb-daemon", 1), (2, 1, tools, 2), (3, 2, tools, 3)]);

        assert!(accepted(3, &real, None));
        assert!(accepted(3, &real, Some(Path::new("/opt/krabb/bin"))));

        // Another plugin starts the tools program to ask in its name.
        let forged = table(&[
            (1, 0, "/opt/krabb/bin/krabb-daemon", 1),
            (5, 1, "/x/evil", 2),
            (3, 5, tools, 3),
        ]);

        assert!(!accepted(3, &forged, None));

        // A plugin starts its own copy of the tools plugin, which then asks.
        let copied = table(&[(5, 1, "/x/evil", 2), (6, 5, tools, 3), (7, 6, tools, 4)]);

        assert!(!accepted(7, &copied, None));

        // A process that took a gone parent's ID after the request started.
        let reused =
            table(&[(1, 0, "/opt/krabb/bin/krabb-daemon", 9), (2, 1, tools, 2), (3, 2, tools, 3)]);

        assert!(!accepted(3, &reused, None));
        assert!(!accepted(99, &real, None));
    }

    #[test]
    fn a_starter_with_the_right_name_elsewhere_is_refused() {
        let programs = Path::new("/opt/krabb/bin");

        // A renamed copy of another program, run from a folder of the account's.
        let renamed = table(&[(1, 0, "/tmp/x/krabb-daemon", 1), (2, 1, TOOLS_IMAGE, 2)]);

        assert!(started(2, &renamed, None));
        assert!(!started(2, &renamed, Some(programs)));

        let nested = table(&[(1, 0, "/opt/krabb/bin/x/krabb", 1), (2, 1, TOOLS_IMAGE, 2)]);

        assert!(!started(2, &nested, Some(programs)));

        let cli = table(&[(1, 0, "/opt/krabb/bin/krabb", 1), (2, 1, TOOLS_IMAGE, 2)]);

        assert!(started(2, &cli, Some(programs)));
        assert!(started(2, &cli, Some(Path::new("/opt/krabb/bin/"))));
    }

    #[test]
    fn the_tools_plugin_must_run_from_a_plugin_image() {
        let daemon = "/opt/krabb/bin/krabb-daemon";

        for tools in [
            "/tmp/krabb-plugin-tools",
            "/home/u/.krabb/plugins/tools/bin/krabb-plugin-tools",
            "/home/u/.krabb/run/plugin-images/krabb-plugin-tools",
            "/home/u/.krabb/run/x/41-7/krabb-plugin-tools",
        ] {
            let found = table(&[(1, 0, daemon, 1), (2, 1, tools, 2), (3, 2, tools, 3)]);

            assert!(!started(2, &found, None), "{tools}");
            assert!(!accepted(3, &found, None), "{tools}");
        }

        let system = "/Library/Application Support/Krabb/run/plugin-images/9-1/krabb-plugin-tools";

        assert!(started(2, &table(&[(1, 0, daemon, 1), (2, 1, system, 2)]), None));
    }

    #[test]
    fn only_a_request_id_names_a_pipe() {
        assert_eq!(channel("41-0-17").as_deref(), Some(r"\\.\pipe\krabb-elevation-41-0-17"));

        let long = format!("1-1-{}", "1".repeat(70));

        for id in ["", "41", "41-0", "41-0-", "41-0-1-2", r"41-0-1\..\x", "a-0-1", &long] {
            assert_eq!(channel(id), None, "{id}");
        }
    }

    #[test]
    fn paths_compare_in_one_spelling() {
        assert_eq!(normal(Path::new(r"\\?\C:\Program Files\Krabb\")), "c:/program files/krabb");
        assert_eq!(normal(Path::new(r"\\?\UNC\host\share\Krabb")), "//host/share/krabb");
        assert_eq!(normal(Path::new(r"C:\Program Files\Krabb")), "c:/program files/krabb");
        assert_eq!(normal(Path::new("/Applications/Krabb/")), "/applications/krabb");
    }
}
