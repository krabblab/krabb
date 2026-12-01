//! The private channel between the computer plugin and its helper inside the dedicated macOS
//! account's session. Screen Sharing carries only pixels, so the helper answers what pixels
//! cannot: which windows are open, and starting a program in that session.
//!
//! Each side checks who is at the other end by the account that owns the connected process:
//! the helper answers only the person who set it up, and the plugin trusts only a helper that
//! runs as the desktop account.

use std::{
    ffi::CString,
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{FileTypeExt, PermissionsExt},
        io::AsRawFd,
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

use crate::Window;

/// The version of the messages; a helper from another version is set up again.
pub const PROTOCOL: u32 = 1;

/// Where setup installs the helper, with one folder per desktop account for its socket.
pub const FOLDER: &str = "/Library/Application Support/Krabb Computer";

const FOREIGN: &str =
    "The desktop helper is from another Krabb version; run the desktop setup again.";

/// The longest message either side reads.
const LIMIT: u64 = 1024 * 1024;

/// How long either side waits for the other to read or write a message.
const TIMEOUT: Duration = Duration::from_secs(10);

/// The most windows one answer carries, and the longest title or program name in it, which
/// together keep an answer within the message limit even when every character is escaped.
const WINDOWS: usize = 256;
const TEXT: usize = 256;

/// What the plugin asks the helper.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    Windows,
    Start { program: String, arguments: Vec<String> },
}

#[derive(Debug, Serialize, Deserialize)]
struct Asked {
    protocol: u32,
    #[serde(flatten)]
    request: Request,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Answer {
    protocol: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    windows: Option<Vec<Window>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    process: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

/// What the helper does inside the desktop account's session.
pub trait Session {
    /// The visible windows, the one on top first.
    fn windows(&self) -> io::Result<Vec<Window>>;

    /// Starts PROGRAM with ARGUMENTS and returns its process ID.
    fn start(&self, program: &str, arguments: &[String]) -> io::Result<u32>;
}

/// The socket of the helper for the desktop account ACCOUNT.
pub fn socket(account: &str) -> PathBuf {
    Path::new(FOLDER).join(account).join("session.sock")
}

/// Answers the account OWNER on SOCKET until the process ends.
pub fn serve(socket: &Path, owner: u32, session: &impl Session) -> io::Result<()> {
    let listener = bind(socket)?;

    for stream in listener.incoming() {
        // Running out of descriptors fails every accept at once; a pause keeps that from spinning.
        let Ok(stream) = stream else {
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };

        // Anyone may connect to the socket, so a stranger is dropped before reading a byte.
        if peer(&stream).ok() != Some(owner) {
            continue;
        }

        let _ = answer(&stream, session);
    }

    Ok(())
}

fn bind(socket: &Path) -> io::Result<UnixListener> {
    // A socket from an earlier run stops the bind; anything else at the path is left alone.
    if fs::symlink_metadata(socket).is_ok_and(|metadata| metadata.file_type().is_socket()) {
        fs::remove_file(socket)?;
    }

    let listener = UnixListener::bind(socket)?;

    // The person's account must be able to connect; the peer check decides who is answered.
    fs::set_permissions(socket, fs::Permissions::from_mode(0o666))?;

    Ok(listener)
}

fn answer(stream: &UnixStream, session: &impl Session) -> io::Result<()> {
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;

    let line = read_line(stream)?;

    // A newer plugin may ask for something this helper does not know, so the version is read
    // on its own first to tell the person to set the helper up again.
    let version = serde_json::from_str::<serde_json::Value>(&line)
        .ok()
        .and_then(|message| message.get("protocol")?.as_u64());

    let result = match serde_json::from_str::<Asked>(&line) {
        _ if version.is_some_and(|version| version != u64::from(PROTOCOL)) => {
            Err(io::Error::other(FOREIGN))
        }

        Ok(Asked { request: Request::Windows, .. }) => session.windows().map(|mut windows| {
            windows.truncate(WINDOWS);

            for window in &mut windows {
                window.title = window.title.chars().take(TEXT).collect();
                window.app = window.app.chars().take(TEXT).collect();
            }

            Answer { windows: Some(windows), ..Answer::default() }
        }),

        Ok(Asked { request: Request::Start { program, arguments }, .. }) => session
            .start(&program, &arguments)
            .map(|process| Answer { process: Some(process), ..Answer::default() }),

        Err(_) => Err(io::Error::new(io::ErrorKind::InvalidData, "The request is malformed.")),
    };

    let mut answer = result
        .unwrap_or_else(|error| Answer { error: Some(error.to_string()), ..Answer::default() });

    answer.protocol = PROTOCOL;

    write_line(stream, &answer)
}

/// The plugin's end of the channel to the helper of one desktop account.
pub struct Helper {
    socket: PathBuf,
    account: u32,
}

impl Helper {
    /// The helper listening on SOCKET, which must run as the account with ID ACCOUNT.
    pub fn new(socket: PathBuf, account: u32) -> Self {
        Self { socket, account }
    }

    /// The visible windows of the desktop account's session, the one on top first.
    pub fn windows(&self) -> io::Result<Vec<Window>> {
        let answer = self.call(Request::Windows)?;

        answer.windows.ok_or_else(|| io::Error::other("The desktop helper sent no windows."))
    }

    /// Starts PROGRAM with ARGUMENTS in the desktop account's session.
    pub fn start(&self, program: &str, arguments: &[String]) -> io::Result<u32> {
        let request = Request::Start { program: program.into(), arguments: arguments.to_vec() };

        let answer = self.call(request)?;

        answer.process.ok_or_else(|| io::Error::other("The desktop helper started nothing."))
    }

    /// Waits up to PATIENCE for the helper to answer, as it starts with the account's session.
    pub fn wait(&self, patience: Duration) -> io::Result<()> {
        let deadline = Instant::now() + patience;

        loop {
            match self.connect() {
                Ok(_) => return Ok(()),
                Err(error) if error.kind() == io::ErrorKind::PermissionDenied => return Err(error),
                Err(error) if Instant::now() >= deadline => return Err(error),
                Err(_) => std::thread::sleep(Duration::from_millis(500)),
            }
        }
    }

    fn connect(&self) -> io::Result<UnixStream> {
        // The helper opens its socket to everyone just after binding it, so a refusal here is
        // a moment to wait out; only the peer check below is final.
        let stream = UnixStream::connect(&self.socket).map_err(|error| {
            if error.kind() == io::ErrorKind::PermissionDenied {
                return io::Error::new(io::ErrorKind::ConnectionRefused, error);
            }

            error
        })?;

        if peer(&stream)? != self.account {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Something other than the desktop account's helper answers on its socket.",
            ));
        }

        Ok(stream)
    }

    fn call(&self, request: Request) -> io::Result<Answer> {
        let stream = self.connect()?;

        stream.set_read_timeout(Some(TIMEOUT))?;
        stream.set_write_timeout(Some(TIMEOUT))?;

        write_line(&stream, &Asked { protocol: PROTOCOL, request })?;

        let answer = serde_json::from_str::<Answer>(&read_line(&stream)?).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidData, "The helper's answer is malformed.")
        })?;

        if let Some(error) = answer.error {
            return Err(io::Error::other(error));
        }

        if answer.protocol != PROTOCOL {
            return Err(io::Error::other(FOREIGN));
        }

        Ok(answer)
    }
}

fn read_line(stream: &UnixStream) -> io::Result<String> {
    let mut line = String::new();

    BufReader::new(stream.take(LIMIT)).read_line(&mut line)?;

    if !line.ends_with('\n') {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "The message is too long or cut."));
    }

    Ok(line)
}

fn write_line(mut stream: &UnixStream, message: &impl Serialize) -> io::Result<()> {
    let mut line = serde_json::to_vec(message).map_err(io::Error::other)?;

    line.push(b'\n');
    stream.write_all(&line)
}

/// The ID of the account that runs the process at the other end of STREAM.
#[cfg(target_os = "linux")]
pub fn peer(stream: &UnixStream) -> io::Result<u32> {
    let mut credentials = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;

    // SAFETY: CREDENTIALS and LENGTH describe a buffer the size the option fills.
    let read = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut credentials as *mut libc::ucred).cast(),
            &mut length,
        )
    };

    if read != 0 {
        return Err(io::Error::last_os_error());
    }

    Ok(credentials.uid)
}

/// The ID of the account that runs the process at the other end of STREAM.
#[cfg(not(target_os = "linux"))]
pub fn peer(stream: &UnixStream) -> io::Result<u32> {
    let (mut user, mut group) = (0, 0);

    // SAFETY: the descriptor is the open socket, and both IDs are valid to write.
    if unsafe { libc::getpeereid(stream.as_raw_fd(), &mut user, &mut group) } != 0 {
        return Err(io::Error::last_os_error());
    }

    Ok(user)
}

/// The ID and home folder of the account NAME.
pub fn account(name: &str) -> io::Result<(u32, PathBuf)> {
    let wanted = CString::new(name)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "The account name is invalid."))?;

    // SAFETY: the record is plain C data the call fills.
    let mut record = unsafe { std::mem::zeroed::<libc::passwd>() };

    let mut buffer = vec![0 as libc::c_char; 16 * 1024];
    let mut found = std::ptr::null_mut();

    // SAFETY: WANTED is terminated, and BUFFER holds the strings RECORD points into.
    let status = unsafe {
        libc::getpwnam_r(
            wanted.as_ptr(),
            &mut record,
            buffer.as_mut_ptr(),
            buffer.len(),
            &mut found,
        )
    };

    if status != 0 || found.is_null() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("There is no account named {name}."),
        ));
    }

    // SAFETY: PW_DIR points into BUFFER, terminated, while BUFFER lives.
    let home = unsafe { std::ffi::CStr::from_ptr(record.pw_dir) };

    Ok((record.pw_uid, PathBuf::from(std::ffi::OsStr::from_bytes(home.to_bytes()))))
}
