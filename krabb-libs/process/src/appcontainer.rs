//! Confines commands on Windows, where a process cannot sandbox itself once it runs.
//!
//! A command that may reach only one folder runs in an AppContainer: it reads and writes that
//! folder and its temporary folder, which grant the container's own SID, and reads only what
//! Windows opens to every app, such as the system folders. A command that may also read the
//! person's files runs at low integrity instead: it reads what the person can, except paths
//! labelled to refuse reading from below, and writes only folders labelled low. Granting an
//! AppContainer the whole profile would rewrite the security of every file in it, and nothing
//! hides a path inside a container's folder, so such a folder gets no container.
//!
//! Neither can be set on a running process, so the confined program starts again through this
//! crate's helper, `--krabb-confine`, which launches the command with the right token in a job
//! that ends it and keeps it from the clipboard and other programs' windows, and hands it the
//! same standard streams, folder, and exit code.

use std::{
    ffi::OsStr,
    io,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    sync::OnceLock,
};

use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_SUCCESS, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, LocalFree,
        SetHandleInformation, WAIT_FAILED,
    },
    Security::{
        ACE_HEADER, ACL,
        Authorization::{
            ConvertSecurityDescriptorToStringSecurityDescriptorW,
            ConvertStringSecurityDescriptorToSecurityDescriptorW, ConvertStringSidToSidW,
            EXPLICIT_ACCESS_W, GRANT_ACCESS, GetNamedSecurityInfoW, NO_MULTIPLE_TRUSTEE,
            REVOKE_ACCESS, SDDL_REVISION_1, SE_FILE_OBJECT, SetEntriesInAclW,
            SetNamedSecurityInfoW, TRUSTEE_IS_SID, TRUSTEE_IS_UNKNOWN, TRUSTEE_W,
        },
        CreateRestrictedToken, DACL_SECURITY_INFORMATION, DISABLE_MAX_PRIVILEGE, EqualSid, FreeSid,
        GetAce, GetLengthSid, GetSecurityDescriptorSacl, GetTokenInformation,
        Isolation::{CreateAppContainerProfile, DeriveAppContainerSidFromAppContainerName},
        LABEL_SECURITY_INFORMATION, LUA_TOKEN, PSID, SECURITY_CAPABILITIES, SID_AND_ATTRIBUTES,
        SUB_CONTAINERS_AND_OBJECTS_INHERIT, SetTokenInformation, TOKEN_ADJUST_DEFAULT,
        TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
        TokenIntegrityLevel, TokenIsAppContainer,
    },
    System::{
        Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE},
        Environment::GetCommandLineW,
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_BASIC_UI_RESTRICTIONS, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JobObjectBasicUIRestrictions, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        },
        Threading::{
            CREATE_SUSPENDED, CreateProcessAsUserW, CreateProcessW, DeleteProcThreadAttributeList,
            EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess, GetExitCodeProcess, INFINITE,
            InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST, OpenProcessToken,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
            PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW, STARTUPINFOW,
            TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
        },
    },
    UI::Shell::GetUserProfileDirectoryW,
};

/// The flag a confined program's own binary starts with to run the helper.
pub(crate) const FLAG: &str = "--krabb-confine";

/// Read, write, run, and delete, the rights a confined command has in a granted folder.
const MODIFY: u32 = 0x0013_01BF;

/// The attribute that turns a capability on in the confined token, `SE_GROUP_ENABLED`.
const ENABLED: u32 = 0x4;

/// The attribute that marks a token's integrity SID, `SE_GROUP_INTEGRITY`.
const INTEGRITY: u32 = 0x20;

/// The type of an access entry that allows, `ACCESS_ALLOWED_ACE_TYPE`.
const ACCESS_ALLOWED: u8 = 0;

/// The flag of an access entry a folder passed down rather than one set on the path itself.
const INHERITED: u8 = 0x10;

/// The SIDs of the AppContainer capabilities that open IP networking, as on Linux and macOS.
const NETWORK: [&str; 3] = ["S-1-15-3-1", "S-1-15-3-2", "S-1-15-3-3"];

/// The integrity SID a lowered command runs with, and the level a helper must start at.
const LOW_LEVEL: &str = "S-1-16-4096";
const MEDIUM_LEVEL: u32 = 0x2000;

/// The label that lets low-integrity commands write a folder and everything in it.
const LOW: &str = "S:(ML;OICI;NW;;;LW)";

/// The labels that keep low-integrity commands from reading or writing a hidden folder and
/// everything in it, and a hidden file, which passes nothing down.
const HIDDEN: &str = "S:(ML;OICI;NWNR;;;ME)";
const HIDDEN_FILE: &str = "S:(ML;;NWNR;;;ME)";

/// Every UI restriction a job can set: the confined command cannot use the clipboard, reach
/// other programs' windows, global atoms, or another desktop, or change system settings.
const UI_LIMITS: u32 = 0x1FF;

static KEY: OnceLock<String> = OnceLock::new();

/// Sets the secret that names this machine's containers, which Krabb keeps where confined
/// commands cannot read it, so no command can derive another folder's container.
pub fn sandbox_key(key: &str) {
    let _ = KEY.set(key.to_owned());
}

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
/// conversation's folder never opens another's, keyed by the machine's secret so no one
/// without it can name it, and hashed with FNV-1a so the name stays the same across releases.
pub(crate) fn container(root: &Path) -> String {
    // Without a key every process gets its own, so its containers match no one else's.
    let key = KEY.get_or_init(|| {
        use std::hash::{BuildHasher, Hasher};

        let random = std::collections::hash_map::RandomState::new().build_hasher().finish();

        format!("{random:016x}")
    });

    let text = format!("{key}\0{}", plain(root).to_string_lossy().to_lowercase());
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;

    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
    }

    format!("krabb.sandbox.{hash:016x}")
}

/// PROGRAM as a full path found on `PATH`, as Rust looks programs up, so CreateProcess does not
/// search the folder a command starts in first, where a workspace could plant its own `git.exe`.
/// A path, or a name found nowhere on `PATH`, goes as given, and still runs confined.
pub(crate) fn locate(program: &OsStr) -> PathBuf {
    let path = Path::new(program);

    if path.components().count() != 1 || path.is_absolute() {
        return path.to_path_buf();
    }

    // Only programs, as Rust looks them up: a `.cmd` shim would reparse the arguments.
    let names = match path.extension() {
        Some(_) => vec![path.to_path_buf()],

        None => [".exe", ".com"]
            .iter()
            .map(|extension| {
                let mut name = program.to_os_string();

                name.push(extension);
                PathBuf::from(name)
            })
            .collect(),
    };

    let folders = std::env::var_os("PATH").unwrap_or_default();

    std::env::split_paths(&folders)
        .filter(|folder| folder.is_absolute())
        .flat_map(|folder| names.iter().map(move |name| folder.join(name)))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| path.to_path_buf())
}

/// PATH without the `\\?\` prefix canonical Windows paths carry, which cmd and some programs
/// cannot use as a folder.
pub(crate) fn plain(path: &Path) -> PathBuf {
    let text = path.as_os_str().to_string_lossy();

    match text.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC\\") => PathBuf::from(rest),
        _ => path.to_path_buf(),
    }
}

/// Opens ROOT and TEMP to the commands MODE runs, and keeps every HIDDEN path below ROOT, or
/// anywhere for a low-integrity command, out of their reach. Grants stay on the folders, so a
/// later command finds them in place and the folder's tree is walked only once.
pub(crate) fn prepare(mode: &Mode, root: &Path, temp: &Path, hidden: &[&Path]) -> io::Result<()> {
    refuse_profile(root)?;

    match mode {
        Mode::Container(name) => {
            // An AppContainer's grant on its folder reaches everything below, and on Windows
            // neither a deny entry nor an integrity label holds against it, so a folder that
            // holds a hidden path gets no container at all.
            let below = hidden.iter().filter(|path| path.starts_with(root) && **path != root);

            if below.into_iter().any(|path| path.exists()) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "The workspace holds a folder Krabb keeps hidden, which the Windows sandbox \
                     cannot hide inside it; choose a workspace beside it.",
                ));
            }

            register(name)?;

            let sid = Sid::container(name)?;

            for folder in [root, temp] {
                grant(folder, &sid)?;
            }
        }

        Mode::Low => {
            for path in hidden.iter().filter(|path| path.exists()) {
                hide(path)?;
            }
        }
    }

    label(root, LOW)?;
    label(temp, LOW)?;

    Ok(())
}

/// Registers the AppContainer NAME for this account, which Windows needs before a process can
/// start in it; a container registered before stays as it is.
fn register(name: &str) -> io::Result<()> {
    const EXISTS: i32 = 0x8007_00B7_u32 as i32;

    let text = wide(OsStr::new(name));
    let description = wide(OsStr::new("Krabb sandbox"));
    let mut sid = std::ptr::null_mut();

    // SAFETY: the strings are terminated, no capabilities are listed, and SID receives a SID
    // FreeSid releases.
    let result = unsafe {
        CreateAppContainerProfile(
            text.as_ptr(),
            text.as_ptr(),
            description.as_ptr(),
            std::ptr::null(),
            0,
            &mut sid,
        )
    };

    if result >= 0 {
        // SAFETY: SID came from the call above and is freed once.
        unsafe {
            FreeSid(sid);
        }
    }

    match result {
        EXISTS => Ok(()),
        result if result >= 0 => Ok(()),
        result => Err(io::Error::from_raw_os_error(result)),
    }
}

/// Refuses a folder that holds the person's profile, whose startup items, settings, and shell
/// profiles a confined command, or any low-integrity program, could then change to run later
/// outside the sandbox. The profile is resolved like ROOT, so a junction cannot hide it.
fn refuse_profile(root: &Path) -> io::Result<()> {
    let refused = || {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "The workspace holds the user profile, which commands cannot write from the \
             sandbox; choose a narrower workspace.",
        )
    };

    // A drive root holds every profile on it.
    if root.parent().is_none() {
        return Err(refused());
    }

    let Some(profile) = profile() else {
        return Err(refused());
    };

    let lower = |path: &Path| plain(path).to_string_lossy().to_lowercase();
    let profile = lower(&profile.canonicalize().map_err(|_| refused())?);
    let root = lower(root);
    let root = root.trim_end_matches('\\');

    if profile == root || profile.starts_with(&format!("{root}\\")) {
        return Err(refused());
    }

    Ok(())
}

/// The profile folder of the account this process runs as, read from its token rather than
/// the environment, which a plugin starts without.
fn profile() -> Option<PathBuf> {
    let token = token(TOKEN_QUERY).ok()?;
    let mut buffer = vec![0_u16; 1024];
    let mut size = buffer.len() as u32;

    // SAFETY: TOKEN is valid, and BUFFER holds SIZE units.
    let read = unsafe { GetUserProfileDirectoryW(token, buffer.as_mut_ptr(), &mut size) };

    // SAFETY: TOKEN is owned here and closed once.
    unsafe { CloseHandle(token) };

    if read == 0 {
        return None;
    }

    let length = buffer.iter().position(|unit| *unit == 0)?;

    Some(PathBuf::from(std::ffi::OsString::from_wide(&buffer[..length])))
}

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

/// PATH's access list, and the buffer that holds it, freed on drop.
struct AccessList {
    dacl: *mut ACL,
    descriptor: *mut core::ffi::c_void,
}

impl AccessList {
    fn read(path: &Path) -> io::Result<Self> {
        let name = wide(path.as_os_str());
        let mut dacl = std::ptr::null_mut();
        let mut descriptor = std::ptr::null_mut();

        // SAFETY: NAME is terminated, and DESCRIPTOR receives the buffer DACL points into.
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

        Ok(Self { dacl, descriptor })
    }

    /// Whether the list already grants SID on the path itself; a grant passed down from a
    /// folder above does not count.
    fn holds(&self, sid: &Sid) -> bool {
        // SAFETY: DACL is null or points at the access list GetNamedSecurityInfoW returned.
        let Some(list) = (unsafe { self.dacl.as_ref() }) else {
            return false;
        };

        let count = list.AceCount;

        (0..u32::from(count)).any(|index| {
            let mut ace = std::ptr::null_mut();

            // SAFETY: INDEX is below the list's entry count.
            if unsafe { GetAce(self.dacl, index, &mut ace) } == 0 {
                return false;
            }

            // SAFETY: ACE is null or points at an entry of the list, whose header gives its type
            // and flags.
            let Some(header) = (unsafe { (ace as *const ACE_HEADER).as_ref() }) else {
                return false;
            };

            if header.AceType != ACCESS_ALLOWED || header.AceFlags & INHERITED != 0 {
                return false;
            }

            // An allowed entry holds its SID after a 4-byte header and a 4-byte mask.
            // SAFETY: for this type the SID starts 8 bytes into the entry.
            let entry = unsafe { (ace as *mut u8).add(8) } as PSID;

            // SAFETY: both SIDs are valid.
            unsafe { EqualSid(entry, sid.pointer) != 0 }
        })
    }

    /// Writes the list with an inherited entry of MODE for SID added to PATH.
    fn write(&self, path: &Path, sid: &Sid, mode: i32) -> io::Result<()> {
        let mut name = wide(path.as_os_str());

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
        let built = unsafe { SetEntriesInAclW(1, &access, self.dacl, &mut merged) };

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
    }
}

impl Drop for AccessList {
    fn drop(&mut self) {
        // SAFETY: DESCRIPTOR came from GetNamedSecurityInfoW and is freed once.
        unsafe {
            LocalFree(self.descriptor);
        }
    }
}

/// Grants SID an inherited entry on PATH, unless PATH sets one itself. When Windows cannot pass
/// it down to everything below, the entry goes again, so the next command tries the whole
/// folder anew rather than finding the entry and trusting half of the tree.
fn grant(path: &Path, sid: &Sid) -> io::Result<()> {
    let list = AccessList::read(path)?;

    if list.holds(sid) {
        return Ok(());
    }

    list.write(path, sid, GRANT_ACCESS).inspect_err(|_| {
        if let Ok(list) = AccessList::read(path) {
            let _ = list.write(path, sid, REVOKE_ACCESS);
        }
    })
}

/// Hides PATH from low-integrity commands.
fn hide(path: &Path) -> io::Result<()> {
    label(path, if path.is_dir() { HIDDEN } else { HIDDEN_FILE })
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

/// Whether PATH's own label already reads as SDDL, so its tree is not walked again.
fn labelled(path: &Path, sddl: &str) -> io::Result<bool> {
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

    // SAFETY: TEXT is a terminated string the call allocated, when it succeeded.
    let current = (converted != 0).then(|| String::from_utf16_lossy(&unsafe { terminated(text) }));

    // SAFETY: both buffers came from the calls above and are freed once.
    unsafe {
        if !text.is_null() {
            LocalFree(text.cast());
        }

        LocalFree(descriptor.cast());
    }

    // A label passed down from above carries `ID`, and does not count as the path's own.
    Ok(current.is_some_and(|current| current.contains(&sddl[2..])))
}

/// The UTF-16 units of the terminated string at TEXT.
///
/// # Safety
///
/// TEXT must point at a terminated UTF-16 string.
unsafe fn terminated(text: *const u16) -> Vec<u16> {
    // SAFETY: the caller guarantees a terminator.
    let length = (0..).take_while(|index| unsafe { *text.add(*index) } != 0).count();

    // SAFETY: TEXT holds LENGTH units before its terminator.
    unsafe { std::slice::from_raw_parts(text, length) }.to_vec()
}

/// Runs the helper and exits with the confined command's exit code when this process started
/// as one; a program that confines commands calls it first thing in `main`.
pub fn helper() {
    if std::env::args_os().nth(1).as_deref() == Some(OsStr::new(FLAG)) {
        std::process::exit(run());
    }
}

fn run() -> i32 {
    let mode = std::env::args_os().nth(2).and_then(|spec| Mode::parse(&spec.to_string_lossy()));

    // SAFETY: Windows keeps this process's command line, a terminated string, for its whole life.
    let line = unsafe { terminated(GetCommandLineW()) };

    let result = match (mode, rest(&line, 3)) {
        _ if !trusted() => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "a confined command cannot start another one",
        )),

        (Some(mode), Some(command)) => launch(&mode, command),
        _ => Err(io::Error::new(io::ErrorKind::InvalidInput, "the confined command is missing")),
    };

    result.unwrap_or_else(|error| {
        eprintln!("Could not start the confined command: {error}");
        1
    })
}

/// LINE after its first SKIP arguments, exactly as written and terminated, so the confined
/// command gets its arguments as the caller quoted them, `cmd /C` scripts included.
pub(crate) fn rest(line: &[u16], skip: usize) -> Option<Vec<u16>> {
    let space = |unit: u16| unit == u16::from(b' ') || unit == u16::from(b'\t');
    let mut index = 0;

    for _ in 0..skip {
        while index < line.len() && space(line[index]) {
            index += 1;
        }

        let mut quoted = false;

        while index < line.len() && (quoted || !space(line[index])) {
            if line[index] == u16::from(b'"') {
                quoted = !quoted;
            }

            index += 1;
        }
    }

    while index < line.len() && space(line[index]) {
        index += 1;
    }

    (index < line.len()).then(|| line[index..].iter().copied().chain(Some(0)).collect())
}

/// Whether this process may start confined commands: never from inside a container or below
/// medium integrity, so a confined command cannot use the helper to reach another container.
fn trusted() -> bool {
    let Ok(token) = token(TOKEN_QUERY) else {
        return false;
    };

    let mut container = 0_u32;
    let mut size = 0;

    // SAFETY: TOKEN is valid and CONTAINER is a 4-byte buffer for the flag.
    let read_container = unsafe {
        GetTokenInformation(
            token,
            TokenIsAppContainer,
            (&mut container as *mut u32).cast(),
            4,
            &mut size,
        )
    };

    let mut buffer = [0_u64; 16];

    // SAFETY: TOKEN is valid and BUFFER, aligned for the structure, holds it and its SID.
    let read_level = unsafe {
        GetTokenInformation(
            token,
            TokenIntegrityLevel,
            buffer.as_mut_ptr().cast(),
            std::mem::size_of_val(&buffer) as u32,
            &mut size,
        )
    };

    let level = (read_level != 0).then(|| {
        // SAFETY: BUFFER now holds a TOKEN_MANDATORY_LABEL.
        let sid = unsafe { (*(buffer.as_ptr() as *const TOKEN_MANDATORY_LABEL)).Label.Sid };

        // SAFETY: the level is the SID's last subauthority, the 4 bytes at its end.
        unsafe {
            let length = GetLengthSid(sid) as usize;

            std::ptr::read_unaligned((sid as *const u8).add(length - 4) as *const u32)
        }
    });

    // SAFETY: TOKEN is owned here and closed once.
    unsafe { CloseHandle(token) };

    read_container != 0 && container == 0 && level.is_some_and(|level| level >= MEDIUM_LEVEL)
}

/// This process's token, opened with RIGHTS; the caller closes it.
fn token(rights: u32) -> io::Result<HANDLE> {
    let mut token = std::ptr::null_mut();

    // SAFETY: TOKEN receives this process's token.
    if unsafe { OpenProcessToken(GetCurrentProcess(), rights, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }

    Ok(token)
}

/// Starts COMMAND under MODE with this process's standard streams and folder, inside a job that
/// ends it with the helper and keeps it from the person's session, and waits for it.
fn launch(mode: &Mode, mut command: Vec<u16>) -> io::Result<i32> {
    let job = Job::new()?;
    let mut handles = streams();

    // Only the standard streams pass on: any other inheritable handle the caller held would
    // open what the container and the integrity level close.
    let container = match mode {
        Mode::Container(name) => Some(Capabilities::new(name)?),
        Mode::Low => None,
    };

    let mut attributes = Attributes::new(1 + usize::from(container.is_some()))?;

    if !handles.is_empty() {
        attributes.set(
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
            handles.as_mut_ptr().cast(),
            std::mem::size_of_val(handles.as_slice()),
        )?;
    }

    if let Some(container) = &container {
        attributes.set(
            PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES as usize,
            (&container.security as *const SECURITY_CAPABILITIES).cast_mut().cast(),
            std::mem::size_of::<SECURITY_CAPABILITIES>(),
        )?;
    }

    // SAFETY: the structure is plain C data, zero-initialized and filled below.
    let mut startup = unsafe { std::mem::zeroed::<STARTUPINFOEXW>() };

    startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.lpAttributeList = attributes.list;

    // SAFETY: GetStdHandle only reads this process's standard handles.
    unsafe {
        startup.StartupInfo.hStdInput = GetStdHandle(STD_INPUT_HANDLE);
        startup.StartupInfo.hStdOutput = GetStdHandle(STD_OUTPUT_HANDLE);
        startup.StartupInfo.hStdError = GetStdHandle(STD_ERROR_HANDLE);
    }

    // SAFETY: the structure is plain C data that CreateProcess fills.
    let mut process = unsafe { std::mem::zeroed::<PROCESS_INFORMATION>() };

    let inherit = i32::from(!handles.is_empty());
    let flags = EXTENDED_STARTUPINFO_PRESENT | CREATE_SUSPENDED;
    let info = (&startup as *const STARTUPINFOEXW).cast::<STARTUPINFOW>();

    match mode {
        // SAFETY: COMMAND is a mutable terminated string, and STARTUP, whose attribute list
        // lives until here, and PROCESS are valid.
        Mode::Container(_) => unsafe {
            let created = CreateProcessW(
                std::ptr::null(),
                command.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                inherit,
                flags,
                std::ptr::null(),
                std::ptr::null(),
                info,
                &mut process,
            );

            if created == 0 {
                return Err(io::Error::last_os_error());
            }
        },

        Mode::Low => {
            let token = low_token()?;

            // SAFETY: TOKEN is a primary token of this account, and the rest as above.
            let created = unsafe {
                CreateProcessAsUserW(
                    token,
                    std::ptr::null(),
                    command.as_mut_ptr(),
                    std::ptr::null(),
                    std::ptr::null(),
                    inherit,
                    flags,
                    std::ptr::null(),
                    std::ptr::null(),
                    info,
                    &mut process,
                )
            };

            let error = io::Error::last_os_error();

            // SAFETY: TOKEN is owned here and closed once.
            unsafe { CloseHandle(token) };

            if created == 0 {
                return Err(error);
            }
        }
    }

    // SAFETY: PROCESS holds the handles CreateProcess opened, closed once; the process is still
    // suspended, so the job holds it before its first instruction.
    unsafe {
        if AssignProcessToJobObject(job.0, process.hProcess) == 0 {
            let error = io::Error::last_os_error();

            TerminateProcess(process.hProcess, 1);
            CloseHandle(process.hThread);
            CloseHandle(process.hProcess);

            return Err(error);
        }

        let resumed = ResumeThread(process.hThread) != u32::MAX;

        CloseHandle(process.hThread);

        if !resumed {
            let error = io::Error::last_os_error();

            TerminateProcess(process.hProcess, 1);
            CloseHandle(process.hProcess);

            return Err(error);
        }

        let waited = WaitForSingleObject(process.hProcess, INFINITE);
        let mut code = 1_u32;
        let read = waited != WAIT_FAILED && GetExitCodeProcess(process.hProcess, &mut code) != 0;
        let error = io::Error::last_os_error();

        CloseHandle(process.hProcess);

        if read { Ok(code as i32) } else { Err(error) }
    }
}

/// This process's distinct, valid standard handles, made inheritable so the confined command
/// can receive them through a handle list.
fn streams() -> Vec<HANDLE> {
    let mut handles = Vec::new();

    for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: GetStdHandle only reads this process's standard handles.
        let handle = unsafe { GetStdHandle(which) };

        if handle.is_null() || handle == INVALID_HANDLE_VALUE || handles.contains(&handle) {
            continue;
        }

        // SAFETY: HANDLE is one of this process's open standard handles.
        if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) } != 0 {
            handles.push(handle);
        }
    }

    handles
}

/// The AppContainer NAME, with the capabilities that open IP networking, in the form
/// CreateProcess takes; the SIDs it points to live as long as it does.
struct Capabilities {
    security: SECURITY_CAPABILITIES,
    _container: Sid,
    _network: Vec<Sid>,
    _capabilities: Vec<SID_AND_ATTRIBUTES>,
}

impl Capabilities {
    fn new(name: &str) -> io::Result<Self> {
        let container = Sid::container(name)?;
        let network = NETWORK.iter().map(|sid| Sid::parse(sid)).collect::<io::Result<Vec<_>>>()?;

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

        Ok(Self { security, _container: container, _network: network, _capabilities: capabilities })
    }
}

/// A process attribute list for COUNT attributes, deleted on drop. Values it points to must
/// outlive the process creation that reads them.
struct Attributes {
    list: LPPROC_THREAD_ATTRIBUTE_LIST,
    _buffer: Vec<u64>,
}

impl Attributes {
    fn new(count: usize) -> io::Result<Self> {
        let count = count as u32;
        let mut size = 0;

        // SAFETY: a null list asks for the size COUNT attributes need.
        unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), count, 0, &mut size) };

        let mut buffer = vec![0_u64; size.div_ceil(8)];
        let list = buffer.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;

        // SAFETY: LIST has at least the size asked for above, and moving the vector later does
        // not move its heap buffer.
        if unsafe { InitializeProcThreadAttributeList(list, count, 0, &mut size) } == 0 {
            return Err(io::Error::last_os_error());
        }

        Ok(Self { list, _buffer: buffer })
    }

    fn set(
        &mut self,
        attribute: usize,
        value: *mut core::ffi::c_void,
        size: usize,
    ) -> io::Result<()> {
        // SAFETY: LIST is initialized, and the caller keeps VALUE alive until the process exists.
        let updated = unsafe {
            UpdateProcThreadAttribute(
                self.list,
                0,
                attribute,
                value,
                size,
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        };

        if updated == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: LIST was initialized in `new` and is deleted once.
        unsafe {
            DeleteProcThreadAttributeList(self.list);
        }
    }
}

/// A primary token of this account without administrator rights, at low integrity.
fn low_token() -> io::Result<HANDLE> {
    let current =
        token(TOKEN_DUPLICATE | TOKEN_QUERY | TOKEN_ADJUST_DEFAULT | TOKEN_ASSIGN_PRIMARY)?;
    let mut restricted = std::ptr::null_mut();

    // SAFETY: CURRENT is valid, no SIDs or privileges are listed, and RESTRICTED receives a new
    // primary token the caller closes.
    let created = unsafe {
        CreateRestrictedToken(
            current,
            DISABLE_MAX_PRIVILEGE | LUA_TOKEN,
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            &mut restricted,
        )
    };

    let error = io::Error::last_os_error();

    // SAFETY: CURRENT is owned here and closed once.
    unsafe { CloseHandle(current) };

    if created == 0 {
        return Err(error);
    }

    let lowered = Sid::parse(LOW_LEVEL).and_then(|low| {
        let level = TOKEN_MANDATORY_LABEL {
            Label: SID_AND_ATTRIBUTES { Sid: low.pointer, Attributes: INTEGRITY },
        };

        // SAFETY: LOW is a valid SID.
        let size = std::mem::size_of::<TOKEN_MANDATORY_LABEL>() as u32
            + unsafe { GetLengthSid(low.pointer) };

        // SAFETY: RESTRICTED is valid and LEVEL names the low integrity SID.
        let set = unsafe {
            SetTokenInformation(
                restricted,
                TokenIntegrityLevel,
                (&level as *const TOKEN_MANDATORY_LABEL).cast(),
                size,
            )
        };

        if set == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    });

    if let Err(error) = lowered {
        // SAFETY: RESTRICTED is owned here and closed once.
        unsafe { CloseHandle(restricted) };

        return Err(error);
    }

    Ok(restricted)
}

/// A job that ends its processes when the helper ends and keeps them from the person's session.
struct Job(HANDLE);

impl Job {
    fn new() -> io::Result<Self> {
        // SAFETY: null attributes and name ask for a new unnamed job, closed on drop.
        let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };

        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }

        let job = Self(handle);

        // SAFETY: the structure is plain C data, zero-initialized and filled below.
        let mut limits = unsafe { std::mem::zeroed::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() };

        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;

        let ui = JOBOBJECT_BASIC_UI_RESTRICTIONS { UIRestrictionsClass: UI_LIMITS };

        // SAFETY: both structures live for the calls, which only read them.
        let configured = unsafe {
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            ) != 0
                && SetInformationJobObject(
                    job.0,
                    JobObjectBasicUIRestrictions,
                    (&ui as *const JOBOBJECT_BASIC_UI_RESTRICTIONS).cast(),
                    std::mem::size_of::<JOBOBJECT_BASIC_UI_RESTRICTIONS>() as u32,
                ) != 0
        };

        if configured { Ok(job) } else { Err(io::Error::last_os_error()) }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: the handle came from CreateJobObjectW and is closed once.
        unsafe {
            CloseHandle(self.0);
        }
    }
}

fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(Some(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tail(line: &str, skip: usize) -> Option<String> {
        let units = line.encode_utf16().collect::<Vec<_>>();

        rest(&units, skip).map(|rest| String::from_utf16(&rest[..rest.len() - 1]).unwrap())
    }

    #[test]
    fn passes_the_command_on_exactly_as_the_caller_wrote_it() {
        let line = r#""C:\Program Files\krabb.exe" --krabb-confine low cmd.exe /C type "a b\c""#;

        assert_eq!(tail(line, 3).as_deref(), Some(r#"cmd.exe /C type "a b\c""#));
        assert_eq!(tail("krabb.exe --krabb-confine low", 3), None);

        assert_eq!(Mode::parse(&Mode::Low.spec()), Some(Mode::Low));
        assert_eq!(Mode::parse("container:krabb.x"), Some(Mode::Container("krabb.x".into())));
        assert_eq!(Mode::parse("other"), None);
    }

    #[test]
    fn names_one_container_per_folder_whatever_the_path_spelling() {
        let first = container(Path::new(r"C:\work\a"));

        assert_eq!(first, container(Path::new(r"C:\WORK\A")));
        assert_eq!(first, container(Path::new(r"\\?\C:\work\a")));
        assert_ne!(first, container(Path::new(r"C:\work\b")));

        assert_eq!(plain(Path::new(r"\\?\C:\work")), PathBuf::from(r"C:\work"));
        assert_eq!(plain(Path::new(r"\\?\UNC\host\share")), PathBuf::from(r"\\?\UNC\host\share"));
    }

    #[test]
    fn finds_a_program_on_path_and_never_in_the_starting_folder() {
        let found = locate(OsStr::new("cmd"));

        assert!(found.is_absolute(), "{}", found.display());
        assert!(found.to_string_lossy().to_lowercase().ends_with("cmd.exe"));
        assert_eq!(locate(OsStr::new(r".\git.exe")), PathBuf::from(r".\git.exe"));
        assert_eq!(locate(OsStr::new("krabb-missing")), PathBuf::from("krabb-missing"));
    }
}
