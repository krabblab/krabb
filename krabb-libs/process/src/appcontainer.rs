//! Confines commands on Windows, where a process cannot sandbox itself once it runs.
//!
//! A command that may reach only one folder runs in an AppContainer: it reads and writes that
//! folder and its temporary folder, which grant the container's own SID, and reads only what
//! Windows opens to every app, such as the system folders. A command that may also read the
//! person's files runs at low integrity instead: it reads what the person can, except paths
//! labelled to refuse reading from below, and writes only folders labelled low. Granting an
//! AppContainer the whole profile would rewrite the security of every file in it.
//!
//! Neither can be set on a running process, so the confined program starts again through this
//! crate's helper, `--krabb-confine`, which launches the command with the right token and hands
//! it the same standard streams, folder, and exit code.

use std::{
    ffi::{OsStr, OsString},
    io,
    os::windows::ffi::OsStrExt,
    path::Path,
};

use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE, LocalFree, WAIT_FAILED},
    Security::{
        ACE_HEADER, ACL,
        Authorization::{
            ConvertStringSecurityDescriptorToSecurityDescriptorW, ConvertStringSidToSidW,
            DENY_ACCESS, EXPLICIT_ACCESS_W, GRANT_ACCESS, GetNamedSecurityInfoW,
            NO_MULTIPLE_TRUSTEE, SDDL_REVISION_1, SE_FILE_OBJECT, SetEntriesInAclW,
            SetNamedSecurityInfoW, TRUSTEE_IS_SID, TRUSTEE_IS_UNKNOWN, TRUSTEE_W,
        },
        DACL_SECURITY_INFORMATION, EqualSid, FreeSid, GetAce, GetSecurityDescriptorSacl,
        Isolation::DeriveAppContainerSidFromAppContainerName,
        LABEL_SECURITY_INFORMATION, PSID, SECURITY_CAPABILITIES, SID_AND_ATTRIBUTES,
        SUB_CONTAINERS_AND_OBJECTS_INHERIT,
    },
    System::Threading::{
        CreateProcessAsUserW, CreateProcessW, DeleteProcThreadAttributeList,
        EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess, GetExitCodeProcess, INFINITE,
        InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST, OpenProcessToken,
        PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, PROCESS_INFORMATION, STARTUPINFOEXW,
        STARTUPINFOW, UpdateProcThreadAttribute, WaitForSingleObject,
    },
};

/// The flag a confined program's own binary starts with to run the helper.
pub(crate) const FLAG: &str = "--krabb-confine";

/// Read, write, run, and delete, the rights a confined command has in a granted folder.
const MODIFY: u32 = 0x0013_01BF;

/// The attribute that turns a capability on in the confined token, `SE_GROUP_ENABLED`.
const ENABLED: u32 = 0x4;

/// The SIDs of the AppContainer capabilities that open IP networking, as on Linux and macOS.
const NETWORK: [&str; 3] = ["S-1-15-3-1", "S-1-15-3-2", "S-1-15-3-3"];

/// How the helper starts a confined command.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Mode {
    /// In the AppContainer named here, which reaches one folder.
    Container(String),
    /// At low integrity, which reads broadly and writes only low folders.
    Low,
}

impl Mode {
    pub(crate) fn spec(&self) -> String {
        match self {
            Self::Container(name) => format!("container:{name}"),
            Self::Low => "low".into(),
        }
    }

    fn parse(spec: &str) -> Option<Self> {
        match spec.split_once(':') {
            Some(("container", name)) if !name.is_empty() => Some(Self::Container(name.into())),
            None if spec == "low" => Some(Self::Low),
            _ => None,
        }
    }
}

/// The AppContainer for commands that start in ROOT: one per folder, so a grant to one
/// conversation's folder never opens another's.
pub(crate) fn container(root: &Path) -> String {
    use std::hash::{Hash, Hasher};

    let mut hasher = std::collections::hash_map::DefaultHasher::new();

    root.as_os_str().to_ascii_lowercase().hash(&mut hasher);
    format!("krabb.sandbox.{:016x}", hasher.finish())
}

/// Opens ROOT and TEMP to the commands MODE runs, and keeps every HIDDEN path below ROOT, or
/// anywhere for a low-integrity command, out of their reach. Grants stay on the folders, so a
/// later command finds them in place and the folder's tree is walked only once.
pub(crate) fn prepare(mode: &Mode, root: &Path, temp: &Path, hidden: &[&Path]) -> io::Result<()> {
    match mode {
        Mode::Container(name) => {
            let sid = Sid::container(name)?;

            allow(root, &sid)?;
            allow(temp, &sid)?;

            for path in hidden.iter().filter(|path| path.starts_with(root) && **path != root) {
                if path.exists() {
                    deny(path, &sid)?;
                }
            }
        }

        Mode::Low => {
            label(root, LOW)?;
            label(temp, LOW)?;

            for path in hidden.iter().filter(|path| path.exists()) {
                label(path, HIDDEN)?;
            }
        }
    }

    Ok(())
}

/// The label that lets low-integrity commands write a folder and everything in it.
const LOW: &str = "S:(ML;OICI;NW;;;LW)";

/// The label that keeps low-integrity commands from reading or writing a folder.
const HIDDEN: &str = "S:(ML;OICI;NWNR;;;ME)";

/// A SID this module allocated, freed with the call that matches how it was made.
struct Sid {
    pointer: PSID,
    local: bool,
}

impl Sid {
    fn container(name: &str) -> io::Result<Self> {
        let name = wide(OsStr::new(name));
        let mut pointer = std::ptr::null_mut();

        // SAFETY: NAME is a terminated UTF-16 string and POINTER receives a SID FreeSid releases.
        let result =
            unsafe { DeriveAppContainerSidFromAppContainerName(name.as_ptr(), &mut pointer) };

        if result < 0 {
            return Err(io::Error::from_raw_os_error(result));
        }

        Ok(Self { pointer, local: false })
    }

    fn parse(text: &str) -> io::Result<Self> {
        let text = wide(OsStr::new(text));
        let mut pointer = std::ptr::null_mut();

        // SAFETY: TEXT is a terminated UTF-16 string and POINTER receives a SID LocalFree releases.
        if unsafe { ConvertStringSidToSidW(text.as_ptr(), &mut pointer) } == 0 {
            return Err(io::Error::last_os_error());
        }

        Ok(Self { pointer, local: true })
    }
}

impl Drop for Sid {
    fn drop(&mut self) {
        // SAFETY: the SID came from the call whose release `local` records, and is freed once.
        unsafe {
            if self.local {
                LocalFree(self.pointer.cast());
            } else {
                FreeSid(self.pointer);
            }
        }
    }
}

fn allow(path: &Path, sid: &Sid) -> io::Result<()> {
    entry(path, sid, GRANT_ACCESS)
}

fn deny(path: &Path, sid: &Sid) -> io::Result<()> {
    entry(path, sid, DENY_ACCESS)
}

/// Adds an inherited entry for SID to PATH's access list, unless PATH has one already.
fn entry(path: &Path, sid: &Sid, mode: i32) -> io::Result<()> {
    let mut name = wide(path.as_os_str());
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut descriptor = std::ptr::null_mut();

    // SAFETY: NAME is terminated, and DESCRIPTOR receives the buffer DACL points into, which
    // LocalFree releases below.
    let read = unsafe {
        GetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut dacl,
            std::ptr::null_mut(),
            &mut descriptor,
        )
    };

    if read != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(read as i32));
    }

    let result = (|| {
        if listed(dacl, sid) {
            return Ok(());
        }

        let access = EXPLICIT_ACCESS_W {
            grfAccessPermissions: MODIFY,
            grfAccessMode: mode,
            grfInheritance: SUB_CONTAINERS_AND_OBJECTS_INHERIT,
            Trustee: TRUSTEE_W {
                pMultipleTrustee: std::ptr::null_mut(),
                MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_UNKNOWN,
                ptstrName: sid.pointer.cast(),
            },
        };

        let mut merged = std::ptr::null_mut();

        // SAFETY: ACCESS and DACL are valid for the call, and MERGED receives a list LocalFree
        // releases.
        let built = unsafe { SetEntriesInAclW(1, &access, dacl, &mut merged) };

        if built != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(built as i32));
        }

        // SAFETY: NAME is terminated and MERGED is the list built above.
        let written = unsafe {
            SetNamedSecurityInfoW(
                name.as_mut_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                merged,
                std::ptr::null(),
            )
        };

        // SAFETY: MERGED came from SetEntriesInAclW and is freed once.
        unsafe { LocalFree(merged.cast()) };

        if written == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(written as i32))
        }
    })();

    // SAFETY: DESCRIPTOR came from GetNamedSecurityInfoW and is freed once.
    unsafe { LocalFree(descriptor.cast()) };

    result
}

/// Whether DACL already holds an entry for SID.
fn listed(dacl: *mut ACL, sid: &Sid) -> bool {
    if dacl.is_null() {
        return false;
    }

    // SAFETY: DACL points at a valid access list whose AceCount entries GetAce returns.
    let count = unsafe { (*dacl).AceCount };

    (0..u32::from(count)).any(|index| {
        let mut ace = std::ptr::null_mut();

        // SAFETY: INDEX is below the list's entry count.
        if unsafe { GetAce(dacl, index, &mut ace) } == 0 {
            return false;
        }

        // Allowed and denied entries hold their SID right after the header and access mask.
        // SAFETY: ACE points at an entry of the list, whose header gives its type.
        let kind = unsafe { (*(ace as *const ACE_HEADER)).AceType };

        if kind > 1 {
            return false;
        }

        // SAFETY: for these two types the SID starts after a 4-byte header and a 4-byte mask.
        let entry = unsafe { (ace as *mut u8).add(8) } as PSID;

        // SAFETY: both SIDs are valid.
        unsafe { EqualSid(entry, sid.pointer) != 0 }
    })
}

/// Sets PATH's integrity label to the one in SDDL, unless it already has it.
fn label(path: &Path, sddl: &str) -> io::Result<()> {
    if labelled(path, sddl)? {
        return Ok(());
    }

    let mut name = wide(path.as_os_str());
    let text = wide(OsStr::new(sddl));
    let mut descriptor = std::ptr::null_mut();

    // SAFETY: TEXT is terminated and DESCRIPTOR receives a descriptor LocalFree releases.
    let converted = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            text.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            std::ptr::null_mut(),
        )
    };

    if converted == 0 {
        return Err(io::Error::last_os_error());
    }

    let (mut present, mut defaulted, mut sacl) = (0, 0, std::ptr::null_mut());

    // SAFETY: DESCRIPTOR is valid, and SACL points into it.
    let got =
        unsafe { GetSecurityDescriptorSacl(descriptor, &mut present, &mut sacl, &mut defaulted) };

    let written = if got == 0 {
        Err(io::Error::last_os_error())
    } else {
        // SAFETY: NAME is terminated and SACL is the label list read above.
        let result = unsafe {
            SetNamedSecurityInfoW(
                name.as_mut_ptr(),
                SE_FILE_OBJECT,
                LABEL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
                sacl,
            )
        };

        if result == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(result as i32))
        }
    };

    // SAFETY: DESCRIPTOR came from the conversion above and is freed once.
    unsafe { LocalFree(descriptor.cast()) };

    written
}

/// Whether PATH's label already reads as SDDL, so its tree is not walked again.
fn labelled(path: &Path, sddl: &str) -> io::Result<bool> {
    use windows_sys::Win32::Security::Authorization::ConvertSecurityDescriptorToStringSecurityDescriptorW;

    let name = wide(path.as_os_str());
    let mut descriptor = std::ptr::null_mut();

    // SAFETY: NAME is terminated and DESCRIPTOR receives a buffer LocalFree releases.
    let read = unsafe {
        GetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            LABEL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut descriptor,
        )
    };

    if read != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(read as i32));
    }

    let mut text = std::ptr::null_mut();

    // SAFETY: DESCRIPTOR is valid and TEXT receives a string LocalFree releases.
    let converted = unsafe {
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            descriptor,
            SDDL_REVISION_1,
            LABEL_SECURITY_INFORMATION,
            &mut text,
            std::ptr::null_mut(),
        )
    };

    let current = (converted != 0).then(|| {
        // SAFETY: TEXT is a terminated UTF-16 string the call allocated.
        let length = (0..).take_while(|index| unsafe { *text.add(*index) } != 0).count();

        // SAFETY: TEXT holds LENGTH units before its terminator.
        String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, length) })
    });

    // SAFETY: both buffers came from the calls above and are freed once.
    unsafe {
        if !text.is_null() {
            LocalFree(text.cast());
        }

        LocalFree(descriptor.cast());
    }

    Ok(current.is_some_and(|current| current.replace("ID", "").contains(&sddl[2..])))
}

/// Runs the helper and exits with the confined command's exit code when this process started
/// as one; a program that confines commands calls it first thing in `main`.
pub fn helper() {
    if std::env::args_os().nth(1).as_deref() == Some(OsStr::new(FLAG)) {
        std::process::exit(run());
    }
}

fn run() -> i32 {
    let mut arguments = std::env::args_os().skip(2);

    let mode = arguments.next().and_then(|spec| Mode::parse(&spec.to_string_lossy()));
    let command = arguments.collect::<Vec<_>>();

    match (mode, command.is_empty()) {
        (Some(mode), false) => launch(&mode, &command).unwrap_or_else(|error| {
            eprintln!("Could not start the confined command: {error}");
            1
        }),

        _ => {
            eprintln!("The confined command is missing.");
            1
        }
    }
}

/// Starts COMMAND under MODE with this process's standard streams and folder, and waits for it.
fn launch(mode: &Mode, command: &[OsString]) -> io::Result<i32> {
    let mut line = command_line(command);

    // SAFETY: the structure is plain C data, zero-initialized and sized below.
    let mut startup = unsafe { std::mem::zeroed::<STARTUPINFOEXW>() };

    startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;

    let mut process = PROCESS_INFORMATION {
        hProcess: std::ptr::null_mut(),
        hThread: std::ptr::null_mut(),
        dwProcessId: 0,
        dwThreadId: 0,
    };

    let started = match mode {
        Mode::Container(name) => {
            let container = Sid::container(name)?;
            let network =
                NETWORK.iter().map(|sid| Sid::parse(sid)).collect::<io::Result<Vec<_>>>()?;

            let mut capabilities = network
                .iter()
                .map(|sid| SID_AND_ATTRIBUTES { Sid: sid.pointer, Attributes: ENABLED })
                .collect::<Vec<_>>();

            let security = SECURITY_CAPABILITIES {
                AppContainerSid: container.pointer,
                Capabilities: capabilities.as_mut_ptr(),
                CapabilityCount: capabilities.len() as u32,
                Reserved: 0,
            };

            let mut size = 0;

            // SAFETY: a null list asks for the size one attribute needs.
            unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut size) };

            let mut buffer = vec![0_u8; size];
            let list = buffer.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;

            // SAFETY: LIST has the size asked for above.
            if unsafe { InitializeProcThreadAttributeList(list, 1, 0, &mut size) } == 0 {
                return Err(io::Error::last_os_error());
            }

            // SAFETY: SECURITY lives until the process is created below.
            let updated = unsafe {
                UpdateProcThreadAttribute(
                    list,
                    0,
                    PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES as usize,
                    (&security as *const SECURITY_CAPABILITIES).cast(),
                    std::mem::size_of::<SECURITY_CAPABILITIES>(),
                    std::ptr::null_mut(),
                    std::ptr::null(),
                )
            };

            startup.lpAttributeList = list;

            let created = if updated == 0 {
                Err(io::Error::last_os_error())
            } else {
                // SAFETY: LINE is a mutable terminated string, STARTUP and PROCESS are valid,
                // and inherited handles pass this process's standard streams on.
                let result = unsafe {
                    CreateProcessW(
                        std::ptr::null(),
                        line.as_mut_ptr(),
                        std::ptr::null(),
                        std::ptr::null(),
                        1,
                        EXTENDED_STARTUPINFO_PRESENT,
                        std::ptr::null(),
                        std::ptr::null(),
                        (&startup as *const STARTUPINFOEXW).cast::<STARTUPINFOW>(),
                        &mut process,
                    )
                };

                if result == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
            };

            // SAFETY: LIST was initialized above and is deleted once.
            unsafe { DeleteProcThreadAttributeList(list) };

            created
        }

        Mode::Low => {
            let token = low_token()?;

            // SAFETY: TOKEN is a primary token of this account at low integrity, LINE is a
            // mutable terminated string, and STARTUP and PROCESS are valid.
            let result = unsafe {
                CreateProcessAsUserW(
                    token,
                    std::ptr::null(),
                    line.as_mut_ptr(),
                    std::ptr::null(),
                    std::ptr::null(),
                    1,
                    0,
                    std::ptr::null(),
                    std::ptr::null(),
                    &startup.StartupInfo,
                    &mut process,
                )
            };

            // SAFETY: TOKEN is owned here and closed once.
            unsafe { CloseHandle(token) };

            if result == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
        }
    };

    started?;

    // SAFETY: PROCESS holds handles CreateProcess opened, which this waits on and closes once.
    unsafe {
        CloseHandle(process.hThread);

        let waited = WaitForSingleObject(process.hProcess, INFINITE);
        let mut code = 1_u32;

        let read = waited != WAIT_FAILED && GetExitCodeProcess(process.hProcess, &mut code) != 0;

        CloseHandle(process.hProcess);

        if read { Ok(code as i32) } else { Err(io::Error::last_os_error()) }
    }
}

/// A primary token of this process's account at low integrity.
fn low_token() -> io::Result<HANDLE> {
    use windows_sys::Win32::Security::{
        DuplicateTokenEx, SecurityImpersonation, SetTokenInformation, TOKEN_ADJUST_DEFAULT,
        TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
        TokenIntegrityLevel, TokenPrimary,
    };

    let mut current = std::ptr::null_mut();
    let rights = TOKEN_DUPLICATE | TOKEN_QUERY | TOKEN_ADJUST_DEFAULT | TOKEN_ASSIGN_PRIMARY;

    // SAFETY: CURRENT receives this process's token, closed below.
    if unsafe { OpenProcessToken(GetCurrentProcess(), rights, &mut current) } == 0 {
        return Err(io::Error::last_os_error());
    }

    let mut token = std::ptr::null_mut();

    // SAFETY: CURRENT is valid and TOKEN receives a new primary token.
    let duplicated = unsafe {
        DuplicateTokenEx(
            current,
            0,
            std::ptr::null(),
            SecurityImpersonation,
            TokenPrimary,
            &mut token,
        )
    };

    // SAFETY: CURRENT is owned here and closed once.
    unsafe { CloseHandle(current) };

    if duplicated == 0 {
        return Err(io::Error::last_os_error());
    }

    let low = Sid::parse("S-1-16-4096")?;

    let mut level =
        TOKEN_MANDATORY_LABEL { Label: SID_AND_ATTRIBUTES { Sid: low.pointer, Attributes: 0x20 } };

    // SAFETY: TOKEN is valid and LEVEL names the low integrity SID with SE_GROUP_INTEGRITY.
    let set = unsafe {
        SetTokenInformation(
            token,
            TokenIntegrityLevel,
            (&mut level as *mut TOKEN_MANDATORY_LABEL).cast(),
            std::mem::size_of::<TOKEN_MANDATORY_LABEL>() as u32 + 64,
        )
    };

    if set == 0 {
        let error = io::Error::last_os_error();

        // SAFETY: TOKEN is owned here and closed once.
        unsafe { CloseHandle(token) };

        return Err(error);
    }

    Ok(token)
}

/// COMMAND as a Windows command line, quoting each argument the way programs parse it back.
pub(crate) fn command_line(command: &[OsString]) -> Vec<u16> {
    let mut line = Vec::new();

    for (index, argument) in command.iter().enumerate() {
        if index > 0 {
            line.push(u16::from(b' '));
        }

        let units = argument.encode_wide().collect::<Vec<_>>();
        let plain = !units.is_empty()
            && !units
                .iter()
                .any(|unit| [u16::from(b' '), u16::from(b'\t'), u16::from(b'"')].contains(unit));

        if plain {
            line.extend(units);
            continue;
        }

        line.push(u16::from(b'"'));

        let mut slashes = 0;

        for unit in units {
            if unit == u16::from(b'\\') {
                slashes += 1;
                continue;
            }

            let doubled = if unit == u16::from(b'"') { slashes * 2 + 1 } else { slashes };

            line.extend(std::iter::repeat_n(u16::from(b'\\'), doubled));
            line.push(unit);
            slashes = 0;
        }

        line.extend(std::iter::repeat_n(u16::from(b'\\'), slashes * 2));
        line.push(u16::from(b'"'));
    }

    line.push(0);
    line
}

fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(Some(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(arguments: &[&str]) -> String {
        let units = command_line(&arguments.iter().map(OsString::from).collect::<Vec<_>>());

        String::from_utf16(&units[..units.len() - 1]).unwrap()
    }

    #[test]
    fn quotes_each_argument_the_way_windows_programs_read_it_back() {
        assert_eq!(line(&["cmd.exe", "/C", "echo hi"]), r#"cmd.exe /C "echo hi""#);
        assert_eq!(line(&["a", ""]), r#"a """#);
        assert_eq!(line(&[r#"say "hi""#]), r#""say \"hi\"""#);
        assert_eq!(line(&[r"C:\path with space\"]), r#""C:\path with space\\""#);
        assert_eq!(Mode::parse(&Mode::Low.spec()), Some(Mode::Low));
        assert_eq!(Mode::parse("container:krabb.x"), Some(Mode::Container("krabb.x".into())));
        assert_eq!(Mode::parse("other"), None);
    }
}
