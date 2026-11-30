//! Runs approved admin commands on Windows, which has no sudo rule a daemon could use.
//!
//! An administrator registers, once, a Task Scheduler task that runs as SYSTEM and that only
//! the owner's account may start. The task's program is a copy of Krabb kept where only
//! administrators can write, as a sudoers rule names only root-owned programs. The owner's
//! processes leave a request in a folder of their own that confined commands cannot write, start
//! the task, and wait for its answer. The task claims each request, runs it only when its
//! admin level allows the command, and writes back the output and exit code.

use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{self, Read, Write},
    os::windows::{ffi::OsStringExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, LocalFree},
    Security::{
        Authorization::ConvertSidToStringSidW, GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY,
        TOKEN_USER, TokenElevation, TokenUser,
    },
    System::{
        Com::CoTaskMemFree,
        Threading::{GetCurrentProcess, OpenProcessToken},
    },
    UI::Shell::{FOLDERID_ProgramData, KF_FLAG_DEFAULT, SHGetKnownFolderPath},
};

/// The flag the owner's own program starts with to hand one admin command to the task.
pub const REQUEST: &str = "--krabb-elevate";

/// The flag the task's program starts with to run the requests waiting for it.
pub const SERVE: &str = "--krabb-elevation";

/// How long a command may run as SYSTEM; the tools plugin gives up on a command sooner.
const LIMIT: Duration = Duration::from_secs(150);

/// How long a request waits for the task to answer, beyond the command's own limit.
const ANSWER: Duration = Duration::from_secs(30);

/// How often a request looks for its answer.
const POLL: Duration = Duration::from_millis(100);

/// The longest command a request carries, so a request file stays small.
const COMMAND_LIMIT: u64 = 64 * 1024;

/// The programs a command names to ask for admin rights; as SYSTEM they only run the rest.
pub const SHIMS: [&str; 2] = ["sudo", "gsudo"];

/// The folder that holds the task's program and the shims, which only administrators write.
pub fn programs() -> io::Result<PathBuf> {
    Ok(root()?.join("bin"))
}

/// The folder where the account with SID leaves its requests.
pub fn requests(sid: &str) -> io::Result<PathBuf> {
    Ok(root()?.join(sid))
}

/// The name of the task that runs admin commands for the account with SID.
pub fn task(sid: &str) -> String {
    format!("Krabb Elevation {sid}")
}

fn root() -> io::Result<PathBuf> {
    let mut path = std::ptr::null_mut();

    // SAFETY: the folder ID is a valid static GUID and PATH receives a string CoTaskMemFree
    // releases.
    let result = unsafe {
        SHGetKnownFolderPath(
            &FOLDERID_ProgramData,
            KF_FLAG_DEFAULT as u32,
            std::ptr::null_mut(),
            &mut path,
        )
    };

    let folder = (result >= 0).then(|| {
        // SAFETY: PATH is a terminated string the call allocated.
        unsafe { terminated(path) }
    });

    // SAFETY: PATH came from the call above, which allocates it even when it fails.
    unsafe { CoTaskMemFree(path.cast()) };

    folder
        .map(|folder| PathBuf::from(OsString::from_wide(&folder)).join("Krabb").join("elevation"))
        .ok_or_else(|| io::Error::from_raw_os_error(result))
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
    let sid = unsafe { (*(buffer.as_ptr() as *const TOKEN_USER)).User.Sid };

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

struct Token(HANDLE);

impl Drop for Token {
    fn drop(&mut self) {
        // SAFETY: the handle came from OpenProcessToken and is closed once.
        unsafe {
            CloseHandle(self.0);
        }
    }
}

fn token() -> io::Result<Token> {
    let mut token = std::ptr::null_mut();

    // SAFETY: TOKEN receives this process's token, which `Token` closes.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(io::Error::last_os_error());
    }

    Ok(Token(token))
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

    io::stdin().take(COMMAND_LIMIT).read_to_string(&mut command)?;

    let sid = account()?;
    let folder = requests(&sid)?;
    let id = format!("{}-{}", std::process::id(), nonce());
    let files = Files::new(&folder, &id);

    let text = format!("{}\n{command}", std::env::current_dir()?.display());
    let draft = folder.join(format!("{id}.draft"));

    // A request appears whole, so the task never reads half of one.
    fs::write(&draft, text).map_err(|error| missing(error, &sid))?;
    fs::rename(&draft, &files.request)?;

    let started = schtasks(&["/Run", "/TN", &task(&sid)]);

    if let Err(error) = started {
        let _ = fs::remove_file(&files.request);

        return Err(missing(error, &sid));
    }

    let deadline = Instant::now() + LIMIT + ANSWER;

    while !files.code.exists() {
        if Instant::now() > deadline {
            let _ = fs::remove_file(&files.request);

            return Err(io::Error::new(io::ErrorKind::TimedOut, "the admin task did not answer"));
        }

        std::thread::sleep(POLL);
    }

    let code = fs::read_to_string(&files.code)?.trim().parse().unwrap_or(1);

    io::stdout().write_all(&fs::read(&files.out).unwrap_or_default())?;
    io::stderr().write_all(&fs::read(&files.err).unwrap_or_default())?;
    files.remove();

    Ok(code)
}

/// ERROR, explained when the task or its folder is missing.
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

fn nonce() -> u64 {
    use std::hash::{BuildHasher, Hasher};

    std::collections::hash_map::RandomState::new().build_hasher().finish()
}

fn schtasks(args: &[&str]) -> io::Result<()> {
    let system = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let program = Path::new(&system).join("System32").join("schtasks.exe");

    let output = Command::new(program).args(args).stdin(Stdio::null()).output()?;

    if output.status.success() {
        return Ok(());
    }

    Err(io::Error::other(String::from_utf8_lossy(&output.stderr).trim().to_owned()))
}

/// The files of one request, named by its ID.
struct Files {
    request: PathBuf,
    claimed: PathBuf,
    out: PathBuf,
    err: PathBuf,
    code: PathBuf,
}

impl Files {
    fn new(folder: &Path, id: &str) -> Self {
        let file = |extension: &str| folder.join(format!("{id}.{extension}"));

        Self {
            request: file("request"),
            claimed: file("claimed"),
            out: file("out"),
            err: file("err"),
            code: file("code"),
        }
    }

    fn remove(&self) {
        for file in [&self.request, &self.claimed, &self.out, &self.err, &self.code] {
            let _ = fs::remove_file(file);
        }
    }
}

/// Runs every request waiting in FOLDER whose command ALLOWED accepts, with the shims in
/// PROGRAMS first on `PATH`, and answers each one. Several tasks can run at once; renaming a
/// request claims it, so each runs once.
pub fn serve(folder: &Path, programs: &Path, allowed: impl Fn(&str) -> bool) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();

        if path.extension() != Some(OsStr::new("request")) {
            continue;
        }

        let Some(id) = path.file_stem().and_then(OsStr::to_str).map(str::to_owned) else {
            continue;
        };

        let files = Files::new(folder, &id);

        if fs::rename(&files.request, &files.claimed).is_err() {
            continue;
        }

        let code = answer(&files, programs, &allowed).unwrap_or_else(|error| {
            let _ = fs::write(&files.err, format!("Could not run the admin command: {error}\n"));
            1
        });

        let _ = fs::remove_file(&files.claimed);

        fs::write(&files.code, code.to_string())?;
    }

    Ok(())
}

fn answer(files: &Files, programs: &Path, allowed: &impl Fn(&str) -> bool) -> io::Result<i32> {
    let text = fs::read_to_string(&files.claimed)?;

    let Some((folder, command)) = text.split_once('\n') else {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "the request is malformed"));
    };

    if !allowed(command) {
        fs::write(
            &files.err,
            "This command needs a higher admin level than the task that runs admin commands \
             was set up for, so it did not run.\n",
        )?;

        return Ok(1);
    }

    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut search = OsString::from(programs);

    search.push(";");
    search.push(path);

    let system = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let shell = Path::new(&system).join("System32").join("cmd.exe");
    let job = crate::TerminalJob::new()?;

    // cmd reads the rest of its command line as the script, so it goes as written.
    let mut child = Command::new(shell)
        .arg("/C")
        .raw_arg(command)
        .current_dir(folder)
        .env("PATH", search)
        .env("NoDefaultCurrentDirectoryInExePath", "1")
        .stdin(Stdio::null())
        .stdout(fs::File::create(&files.out)?)
        .stderr(fs::File::create(&files.err)?)
        .creation_flags(crate::CREATE_SUSPENDED)
        .spawn()?;

    job.assign_and_resume(child.id())?;

    let deadline = Instant::now() + LIMIT;

    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status.code().unwrap_or(1));
        }

        if Instant::now() > deadline {
            job.terminate();
            let _ = child.wait();

            return Ok(1);
        }

        std::thread::sleep(POLL);
    }
}

/// The batch file that runs the rest of its command line, so `sudo X` runs X as SYSTEM.
pub const SHIM: &str = "@%*\r\n";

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

    fn requested(folder: &Path, id: &str, command: &str) -> Files {
        let files = Files::new(folder, id);

        fs::write(&files.request, format!("{}\n{command}", folder.display())).unwrap();
        files
    }

    #[test]
    fn runs_allowed_requests_through_the_shims_and_refuses_the_rest() {
        let folder = Folder::new("serve");
        let programs = Folder::new("programs");

        for name in SHIMS {
            fs::write(programs.0.join(format!("{name}.cmd")), SHIM).unwrap();
        }

        let allowed = requested(&folder.0, "1", "sudo echo made");
        let failed = requested(&folder.0, "2", "exit /b 3");
        let refused = requested(&folder.0, "3", "sudo del everything");

        serve(&folder.0, &programs.0, |command| !command.contains("del")).unwrap();

        assert_eq!(fs::read_to_string(&allowed.code).unwrap(), "0");
        assert!(fs::read_to_string(&allowed.out).unwrap().contains("made"));
        assert_eq!(fs::read_to_string(&failed.code).unwrap(), "3");
        assert!(!allowed.request.exists() && !allowed.claimed.exists());

        assert_eq!(fs::read_to_string(&refused.code).unwrap(), "1");
        assert!(fs::read_to_string(&refused.err).unwrap().contains("higher admin level"));
    }

    #[test]
    fn names_the_task_and_folder_for_this_account() {
        let sid = account().unwrap();

        assert!(sid.starts_with("S-1-5-"), "{sid}");
        assert!(task(&sid).ends_with(&sid));
        assert!(requests(&sid).unwrap().ends_with(Path::new("Krabb").join("elevation").join(&sid)));
    }
}
