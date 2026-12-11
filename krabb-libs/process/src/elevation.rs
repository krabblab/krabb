//! Runs approved admin commands on Windows, which has no sudo rule a daemon could use.
//!
//! An administrator registers, once, a Task Scheduler task that runs as SYSTEM and that only
//! the owner's account may start. Its program is a copy of Krabb kept where only administrators
//! write, as a sudoers rule names only root-owned programs. The owner's processes leave a request
//! in a folder where they may only add files, which confined commands cannot write, start the
//! task, and read its answer from a folder only SYSTEM writes. The command itself travels over a
//! pipe the request's process serves and only SYSTEM may open, so Windows names the process
//! that asked, which the request's file name cannot prove. The task claims each request, runs it
//! only when its admin level allows the command, and stops it when that process has gone. SYSTEM
//! never writes where the owner could have placed a link.

use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{self, Read, Write},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant, SystemTime},
};

use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE, LocalFree, WAIT_TIMEOUT,
    },
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            GetNamedSecurityInfoW, SDDL_REVISION_1, SE_FILE_OBJECT, SetNamedSecurityInfoW,
        },
        DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, GetTokenInformation,
        OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSID, SECURITY_ATTRIBUTES,
        TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_USER, TokenElevation, TokenUser,
    },
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_FIRST_PIPE_INSTANCE,
        FILE_FLAG_OPEN_REPARSE_POINT, GetFileInformationByHandle, PIPE_ACCESS_OUTBOUND,
        SECURITY_IDENTIFICATION,
    },
    System::{
        Com::CoTaskMemFree,
        Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeServerProcessId,
            PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
        },
        Threading::{
            GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_SYNCHRONIZE,
            WaitForSingleObject,
        },
    },
    UI::Shell::{
        FOLDERID_ProgramData, FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
    },
};

/// The flag the owner's own program starts with to hand one admin command to the task.
pub const REQUEST: &str = "--krabb-elevate";

/// The flag the task's program starts with to run the requests waiting for it.
pub const SERVE: &str = "--krabb-elevation";

/// How long a command may run as SYSTEM; the tools plugin gives up on a command sooner.
const LIMIT: Duration = Duration::from_secs(150);

/// How long a request may wait for the task before it no longer runs.
const FRESH: Duration = Duration::from_secs(30);

/// How long an answer stays for its request to read.
const KEPT: Duration = Duration::from_secs(600);

/// How often a request looks for its answer and the task checks its command.
const POLL: Duration = Duration::from_millis(100);

/// The longest command a request carries, so a request file stays small.
const COMMAND_LIMIT: u64 = 64 * 1024;

/// The programs a command names to ask for admin rights; as SYSTEM they only run the rest.
pub const SHIMS: [&str; 2] = ["sudo", "gsudo"];

/// The batch file that runs the rest of its command line, so `sudo X` runs X as SYSTEM.
pub const SHIM: &str = "@%*\r\n";

const REFUSED: &str =
    "Only Krabb's tools plugin may ask for admin rights, so the command did not run.\n";

const CHANGED: &str = "Krabb or its tools plugin changed since admin access was granted, so the \
                       command did not run. Grant it again with `krabb init preset` in an \
                       administrator terminal.\n";

/// Who may open a request's pipe: SYSTEM alone, reading, so no other process takes the command.
const OFFERED: &str = "D:P(A;;GR;;;SY)";

static REQUESTS: AtomicU64 = AtomicU64::new(0);

/// The folder that holds everything the task uses. It sits right in ProgramData, which lets no
/// one but administrators remove or rename what another account made there.
pub fn root() -> io::Result<PathBuf> {
    Ok(program_data()?.join("krabb-elevation"))
}

/// The machine's ProgramData folder, from Windows rather than a variable anyone can set.
pub fn program_data() -> io::Result<PathBuf> {
    known(&FOLDERID_ProgramData)
}

/// The machine's Program Files folder, which only administrators can change.
pub fn program_files() -> io::Result<PathBuf> {
    known(&FOLDERID_ProgramFiles)
}

fn known(id: &windows_sys::core::GUID) -> io::Result<PathBuf> {
    let mut path = std::ptr::null_mut();

    // SAFETY: ID is a valid static GUID, and PATH receives a string CoTaskMemFree releases.
    let result = unsafe {
        SHGetKnownFolderPath(id, KF_FLAG_DEFAULT as u32, std::ptr::null_mut(), &mut path)
    };

    // SAFETY: PATH is a terminated string the call allocated when it succeeded.
    let folder = (result >= 0).then(|| unsafe { terminated(path) });

    // SAFETY: PATH came from the call above, which allocates it even when it fails.
    unsafe { CoTaskMemFree(path.cast()) };

    folder
        .map(|folder| PathBuf::from(OsString::from_wide(&folder)))
        .ok_or_else(|| io::Error::from_raw_os_error(result))
}

/// The folder that holds the task's program and the shims.
pub fn programs() -> io::Result<PathBuf> {
    Ok(root()?.join("bin"))
}

/// The folder where the account with SID adds its requests.
pub fn requests(sid: &str) -> io::Result<PathBuf> {
    Ok(root()?.join("requests").join(sid))
}

/// The folder where the task answers the account with SID.
pub fn answers(sid: &str) -> io::Result<PathBuf> {
    Ok(root()?.join("answers").join(sid))
}

/// The name of the task that runs admin commands for the account with SID.
pub fn task(sid: &str) -> String {
    format!("Krabb Elevation {sid}")
}

/// A program in the Windows system folder, never one found on `PATH`.
pub fn system(program: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());

    Path::new(&root).join("System32").join(program)
}

/// The SID of the account this process runs as, as text.
pub fn account() -> io::Result<String> {
    let token = token()?;
    let mut buffer = [0_u64; 16];
    let mut size = 0;

    // SAFETY: TOKEN is valid and BUFFER, aligned for the structure, holds it and its SID.
    let read = unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            std::mem::size_of_val(&buffer) as u32,
            &mut size,
        )
    };

    if read == 0 {
        return Err(io::Error::last_os_error());
    }

    // SAFETY: BUFFER now holds a TOKEN_USER.
    text(unsafe { (*(buffer.as_ptr() as *const TOKEN_USER)).User.Sid })
}

/// SID as text.
fn text(sid: PSID) -> io::Result<String> {
    let mut text = std::ptr::null_mut();

    // SAFETY: SID is valid, and TEXT receives a string LocalFree releases.
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return Err(io::Error::last_os_error());
    }

    // SAFETY: TEXT is a terminated string the call allocated.
    let units = unsafe { terminated(text) };

    // SAFETY: TEXT came from the call above and is freed once.
    unsafe { LocalFree(text.cast()) };

    Ok(String::from_utf16_lossy(&units))
}

/// Whether PATH is a real folder owned by administrators or SYSTEM, so no other account can
/// change what is in it; a folder someone else made, or a link, is not.
pub fn administered(path: &Path) -> io::Result<bool> {
    Ok(matches!(owner(path)?.as_deref(), Some("S-1-5-32-544" | "S-1-5-18")))
}

/// The SID of the account that owns PATH, or none when PATH is a link.
pub fn owner(path: &Path) -> io::Result<Option<String>> {
    if fs::symlink_metadata(path)?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Ok(None);
    }

    let name = path.as_os_str().encode_wide().chain(Some(0)).collect::<Vec<_>>();
    let (mut owner, mut descriptor) = (std::ptr::null_mut(), std::ptr::null_mut());

    // SAFETY: NAME is terminated, and DESCRIPTOR receives the buffer OWNER points into, which
    // LocalFree releases.
    let read = unsafe {
        GetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut descriptor,
        )
    };

    if read != 0 {
        return Err(io::Error::from_raw_os_error(read as i32));
    }

    let sid = text(owner);

    // SAFETY: DESCRIPTOR came from the call above and is freed once.
    unsafe { LocalFree(descriptor) };

    sid.map(Some)
}

/// Gives PATH only the access entries in ACES, written in SDDL, and none from the folders above.
/// Windows passes them on to what PATH holds. Unlike `icacls`, SDDL takes any SID, such as a
/// service's before the service exists.
pub fn protect(path: &Path, aces: &str) -> io::Result<()> {
    // An empty list would deny everyone, administrators included.
    if aces.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "no access entries to give"));
    }

    let mut name = path.as_os_str().encode_wide().chain(Some(0)).collect::<Vec<_>>();
    let sddl = format!("D:PAI{aces}").encode_utf16().chain(Some(0)).collect::<Vec<_>>();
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
        return Err(io::Error::last_os_error());
    }

    let (mut present, mut defaulted, mut dacl) = (0, 0, std::ptr::null_mut());

    // SAFETY: SECURITY is valid, and DACL points into it.
    let got =
        unsafe { GetSecurityDescriptorDacl(security, &mut present, &mut dacl, &mut defaulted) };

    let failed = io::Error::last_os_error();

    // SAFETY: NAME is terminated and DACL is the list read above.
    let written = (got != 0).then(|| unsafe {
        SetNamedSecurityInfoW(
            name.as_mut_ptr(),
            SE_FILE_OBJECT,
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
        Some(0) => Ok(()),
        Some(error) => Err(io::Error::from_raw_os_error(error as i32)),
        None => Err(failed),
    }
}

/// Whether this process runs with an administrator's full rights, as registering the task needs.
pub fn elevated() -> bool {
    let Ok(token) = token() else {
        return false;
    };

    let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut size = 0;

    // SAFETY: TOKEN is valid and ELEVATION is sized for the answer.
    let read = unsafe {
        GetTokenInformation(
            token.0,
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        )
    };

    read != 0 && elevation.TokenIsElevated != 0
}

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle was opened by this module and is closed once.
        unsafe {
            CloseHandle(self.0);
        }
    }
}

fn token() -> io::Result<Handle> {
    let mut token = std::ptr::null_mut();

    // SAFETY: TOKEN receives this process's token, which `Handle` closes.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }

    Ok(Handle(token))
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

/// Hands the admin command on stdin to the task and exits with its exit code when this process
/// started as a request; a program that runs admin commands calls it first thing in `main`.
pub fn requester() {
    if std::env::args_os().nth(1).as_deref() == Some(OsStr::new(REQUEST)) {
        let code = request().unwrap_or_else(|error| {
            eprintln!("Could not run the admin command: {error}");
            1
        });

        std::process::exit(code);
    }
}

fn request() -> io::Result<i32> {
    let mut command = String::new();

    io::stdin().take(COMMAND_LIMIT + 1).read_to_string(&mut command)?;

    if command.len() as u64 > COMMAND_LIMIT {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "the admin command is too long"));
    }

    let sid = account()?;
    let folder = requests(&sid)?;
    let answer = Answer::new(&answers(&sid)?, &id());
    let draft = folder.join(format!("{}.draft", answer.id));
    let request = folder.join(format!("{}.request", answer.id));

    // The pipe exists before the request does, so no other process can serve its name first.
    offer(&answer.id, &command, OFFERED)?;

    // A request appears whole, so the task never reads half of one. It still holds the command
    // for a task registered before commands travelled over the pipe.
    fs::write(&draft, &command).map_err(|error| missing(error, &sid))?;
    fs::rename(&draft, &request)?;

    if let Err(error) = schtasks(&["/Run", "/TN", &task(&sid)]) {
        let _ = fs::remove_file(&request);

        return Err(missing(error, &sid));
    }

    let deadline = Instant::now() + FRESH + LIMIT;

    while !answer.code.exists() {
        if Instant::now() > deadline {
            let _ = fs::remove_file(&request);

            return Err(io::Error::new(io::ErrorKind::TimedOut, "the admin task did not answer"));
        }

        std::thread::sleep(POLL);
    }

    io::stdout().write_all(&fs::read(&answer.out).unwrap_or_default())?;
    io::stderr().write_all(&fs::read(&answer.err).unwrap_or_default())?;

    Ok(fs::read_to_string(&answer.code)?.trim().parse().unwrap_or(1))
}

/// A request's ID: the requesting process, so the task can tell when it has gone, and a count
/// and the time, so no two requests share one.
fn id() -> String {
    let count = REQUESTS.fetch_add(1, Ordering::Relaxed);

    let time =
        SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_nanos();

    format!("{}-{count}-{time}", std::process::id())
}

/// Serves COMMAND on the pipe of the request ID to the first process that opens it, which
/// SDDL lets only SYSTEM do, from a thread that ends with this process if no one does.
fn offer(id: &str, command: &str, sddl: &str) -> io::Result<()> {
    let name = crate::caller::channel(id)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "a bad request ID"))?;

    let name = OsStr::new(&name).encode_wide().chain(Some(0)).collect::<Vec<_>>();
    let sddl = sddl.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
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
        return Err(io::Error::last_os_error());
    }

    let attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: security,
        bInheritHandle: 0,
    };

    // SAFETY: NAME is terminated and ATTRIBUTES points at the descriptor made above.
    let pipe = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            PIPE_ACCESS_OUTBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            COMMAND_LIMIT as u32,
            0,
            0,
            &attributes,
        )
    };

    let failed = io::Error::last_os_error();

    // SAFETY: SECURITY came from the conversion above and is freed once.
    unsafe { LocalFree(security.cast()) };

    if pipe == INVALID_HANDLE_VALUE {
        return Err(failed);
    }

    // SAFETY: PIPE is a fresh handle this file now owns and closes.
    let pipe = unsafe { <fs::File as std::os::windows::io::FromRawHandle>::from_raw_handle(pipe) };

    let command = command.to_owned();

    std::thread::spawn(move || {
        // SAFETY: the pipe stays open for the call, which waits for its reader.
        let connected = unsafe { ConnectNamedPipe(pipe.as_raw_handle(), std::ptr::null_mut()) };

        if connected == 0
            && io::Error::last_os_error().raw_os_error() != Some(ERROR_PIPE_CONNECTED as i32)
        {
            return;
        }

        // Flushing waits until the task has read it all, so closing loses nothing.
        let _ = (&pipe).write_all(command.as_bytes()).and_then(|()| pipe.sync_all());
    });

    Ok(())
}

/// The pipe of the request ID and the process that serves it, which is the process that asked.
/// Opened for identification only, so that process can never act as SYSTEM.
fn connect(id: &str) -> io::Result<(fs::File, u32)> {
    let name = crate::caller::channel(id)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "the request has a bad name"))?;

    let pipe = fs::OpenOptions::new()
        .read(true)
        .security_qos_flags(SECURITY_IDENTIFICATION)
        .open(name)
        .map_err(|error| {
            io::Error::new(error.kind(), format!("its process offered no command ({error})"))
        })?;

    let mut server = 0;

    // SAFETY: the pipe is open for the call and SERVER receives the process ID.
    if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut server) } == 0 {
        return Err(io::Error::last_os_error());
    }

    Ok((pipe, server))
}

/// The command on PIPE, refused when longer than a request may carry.
fn command(pipe: fs::File) -> io::Result<String> {
    let mut command = String::new();

    pipe.take(COMMAND_LIMIT + 1).read_to_string(&mut command)?;

    if command.len() as u64 > COMMAND_LIMIT {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "the admin command is too long"));
    }

    Ok(command)
}

/// ERROR, explained when the task or its folders are missing.
fn missing(error: io::Error, sid: &str) -> io::Error {
    io::Error::new(
        error.kind(),
        format!(
            "{error}. The task that runs approved admin commands for this account ({}) is not \
             set up; an administrator can add it with `krabb init preset`.",
            task(sid)
        ),
    )
}

fn schtasks(args: &[&str]) -> io::Result<()> {
    let output = Command::new(system("schtasks.exe")).args(args).stdin(Stdio::null()).output()?;

    if output.status.success() {
        return Ok(());
    }

    Err(io::Error::other(String::from_utf8_lossy(&output.stderr).trim().to_owned()))
}

/// The files the task answers a request with, named by its ID; the code comes last.
struct Answer {
    id: String,
    out: PathBuf,
    err: PathBuf,
    code: PathBuf,
}

impl Answer {
    fn new(folder: &Path, id: &str) -> Self {
        let file = |extension: &str| folder.join(format!("{id}.{extension}"));

        Self { id: id.to_owned(), out: file("out"), err: file("err"), code: file("code") }
    }

    fn finish(&self, code: i32) -> io::Result<()> {
        let draft = self.code.with_extension("code-draft");

        fs::write(&draft, code.to_string())?;
        fs::rename(&draft, &self.code)
    }
}

/// Where the task works: the account's REQUESTS and ANSWERS, and the PROGRAMS whose shims come
/// first on `PATH`.
pub struct Folders {
    pub requests: PathBuf,
    pub answers: PathBuf,
    pub programs: PathBuf,
}

/// Runs every fresh request waiting in FOLDERS whose command ALLOWED accepts, and answers each
/// one, carrying on past any that fails. Several tasks can run at once; renaming a request
/// claims it, so each runs once.
pub fn serve(
    folders: &Folders,
    trusted: impl Fn(u32) -> crate::caller::Verdict,
    allowed: impl Fn(&str) -> bool,
) -> io::Result<()> {
    sweep(&folders.answers);

    for entry in fs::read_dir(&folders.requests)? {
        let path = entry?.path();

        if path.extension() != Some(OsStr::new("request")) {
            continue;
        }

        let Some(id) = path.file_stem().and_then(OsStr::to_str).map(str::to_owned) else {
            continue;
        };

        let claimed = path.with_extension("claimed");

        if fs::rename(&path, &claimed).is_err() {
            continue;
        }

        let fresh = claim(&claimed);
        let _ = fs::remove_file(&claimed);
        let answer = Answer::new(&folders.answers, &id);

        let code = fresh
            .and_then(|fresh| match fresh {
                true => run(&id, &answer, folders, &trusted, &allowed),

                false => {
                    fs::write(
                        &answer.err,
                        "The admin command waited too long, so it did not run.\n",
                    )?;
                    Ok(1)
                }
            })
            .unwrap_or_else(|error| {
                let _ =
                    fs::write(&answer.err, format!("Could not run the admin command: {error}\n"));

                1
            });

        if let Err(error) = answer.finish(code) {
            eprintln!("Could not answer an admin command: {error}");
        }
    }

    Ok(())
}

/// Whether the request at PATH is fresh enough to run. A link would let the owner point SYSTEM
/// at a file they could not read, so a reparse point or a file with another name is refused.
fn claim(path: &Path) -> io::Result<bool> {
    let file =
        fs::OpenOptions::new().read(true).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(path)?;

    let metadata = file.metadata()?;

    // SAFETY: the structure is plain C data that the call fills.
    let mut information = unsafe { std::mem::zeroed::<BY_HANDLE_FILE_INFORMATION>() };

    // SAFETY: the handle is open for the call and INFORMATION is sized for its answer.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut information) } == 0 {
        return Err(io::Error::last_os_error());
    }

    let linked = metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || information.nNumberOfLinks != 1;

    if linked {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "the request is a link"));
    }

    Ok(metadata.modified()?.elapsed().unwrap_or_default() <= FRESH)
}

/// Runs the command the request ID's process offers as this process when ALLOWED accepts it,
/// writing its output to ANSWER, and stops it when it runs too long or that process has gone.
fn run(
    id: &str,
    answer: &Answer,
    folders: &Folders,
    trusted: &impl Fn(u32) -> crate::caller::Verdict,
    allowed: &impl Fn(&str) -> bool,
) -> io::Result<i32> {
    use crate::caller::Verdict;

    let (pipe, requester) = connect(id)?;

    // Only the tools plugin's own request, so another plugin of the account cannot ask. The
    // command is read only then, so no other process can keep the task waiting on its pipe.
    let refusal = match trusted(requester) {
        Verdict::Accepted => None,
        Verdict::Refused => Some(REFUSED),
        Verdict::Changed => Some(CHANGED),
    };

    if let Some(refusal) = refusal {
        fs::write(&answer.err, refusal)?;

        return Ok(1);
    }

    let command = command(pipe)?;

    if !allowed(&command) {
        fs::write(
            &answer.err,
            "This command is not one the task that runs admin commands was set up for, so it did \
             not run.\n",
        )?;

        return Ok(1);
    }

    let mut search = OsString::from(&folders.programs);

    search.push(";");
    search.push(std::env::var_os("PATH").unwrap_or_default());

    let job = crate::TerminalJob::new()?;

    // The system folder, not one the request names, so no program or library the owner left
    // in a folder of theirs loads as SYSTEM.
    let mut child = Command::new(system("cmd.exe"))
        .raw_arg(crate::cmd_arguments(&command))
        .current_dir(system(""))
        .env("PATH", search)
        .env("NoDefaultCurrentDirectoryInExePath", "1")
        .stdin(Stdio::null())
        .stdout(fs::File::create(&answer.out)?)
        .stderr(fs::File::create(&answer.err)?)
        .creation_flags(crate::CREATE_SUSPENDED)
        .spawn()?;

    job.assign_and_resume(child.id())?;

    let deadline = Instant::now() + LIMIT;

    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status.code().unwrap_or(1));
        }

        if Instant::now() > deadline || !alive(requester) {
            job.terminate();
            let _ = child.wait();

            return Ok(1);
        }

        std::thread::sleep(POLL);
    }
}

/// Whether the process PID still runs.
fn alive(pid: u32) -> bool {
    // SAFETY: OpenProcess only opens a handle, which `Handle` closes.
    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };

    if handle.is_null() {
        return false;
    }

    let handle = Handle(handle);

    // SAFETY: the handle is open and a zero wait only reads its state.
    unsafe { WaitForSingleObject(handle.0, 0) == WAIT_TIMEOUT }
}

/// Removes the answers in FOLDER no request will read any more.
fn sweep(folder: &Path) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };

    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .is_ok_and(|modified| modified.elapsed().unwrap_or_default() > KEPT);

        if old {
            let _ = fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("krabb-el-{name}-{}", std::process::id()));

            let _ = fs::remove_dir_all(&path);

            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn requested(folders: &Folders, number: u32, command: &str) -> Answer {
        let id = format!("{}-{number}-0", std::process::id());

        // The test runs as an administrator rather than SYSTEM, so its account opens the pipe.
        offer(&id, command, &format!("D:P(A;;GR;;;{})", account().unwrap())).unwrap();

        fs::write(folders.requests.join(format!("{id}.request")), "").unwrap();
        Answer::new(&folders.answers, &id)
    }

    #[test]
    fn runs_allowed_requests_through_the_shims_and_refuses_the_rest() {
        let (requests, answers, programs) =
            (Folder::new("requests"), Folder::new("answers"), Folder::new("programs"));

        let folders = Folders {
            requests: requests.0.clone(),
            answers: answers.0.clone(),
            programs: programs.0.clone(),
        };

        for name in SHIMS {
            fs::write(programs.0.join(format!("{name}.cmd")), SHIM).unwrap();
        }

        let allowed = requested(&folders, 1, "sudo echo made");
        let failed = requested(&folders, 2, "exit /b 3");
        let refused = requested(&folders, 3, "sudo del everything");
        let quoted = requested(&folders, 4, r#""sudo" echo "x & echo hidden""#);

        let linked = Answer::new(&folders.answers, &format!("{}-5-0", std::process::id()));
        let target = requests.0.join("target");

        fs::write(&target, "sudo echo linked").unwrap();
        fs::hard_link(&target, requests.0.join(format!("{}.request", linked.id))).unwrap();

        // A request that names this process in its file name but serves no pipe.
        let named = Answer::new(&folders.answers, &format!("{}-6-0", std::process::id()));

        fs::write(requests.0.join(format!("{}.request", named.id)), "sudo echo named").unwrap();

        // Windows, not the file name, tells who serves each pipe.
        let own = std::process::id();

        let trusted = |pid| match pid == own {
            true => crate::caller::Verdict::Accepted,
            false => crate::caller::Verdict::Refused,
        };

        serve(&folders, trusted, |command| !command.contains("del")).unwrap();

        assert_eq!(fs::read_to_string(&allowed.code).unwrap(), "0");
        assert!(fs::read_to_string(&allowed.out).unwrap().contains("made"));
        assert_eq!(fs::read_to_string(&failed.code).unwrap(), "3");

        assert_eq!(fs::read_to_string(&refused.code).unwrap(), "1");
        assert!(fs::read_to_string(&refused.err).unwrap().contains("not one the task"));

        let echoed = fs::read_to_string(&quoted.out).unwrap();

        assert!(echoed.contains("x & echo hidden"), "{echoed}");

        assert_eq!(fs::read_to_string(&named.code).unwrap(), "1");
        assert!(fs::read_to_string(&named.err).unwrap().contains("offered no command"));

        assert_eq!(fs::read_to_string(&linked.code).unwrap(), "1");
        assert!(fs::read_to_string(&linked.err).unwrap().contains("link"));
        assert_eq!(fs::read_dir(&requests.0).unwrap().count(), 1, "only the link's target stays");
    }

    #[test]
    fn names_the_task_and_folders_for_this_account() {
        let sid = account().unwrap();

        assert!(sid.starts_with("S-1-5-"), "{sid}");
        assert!(task(&sid).ends_with(&sid));
        assert!(requests(&sid).unwrap().ends_with(Path::new("requests").join(&sid)));
        assert!(answers(&sid).unwrap().ends_with(Path::new("answers").join(&sid)));
    }
}
