//! The channel to the helper in the desktop account's session: it answers only its owner, the
//! plugin trusts only the desktop account, and malformed or foreign messages are refused.

#![cfg(unix)]

use std::{
    io::{BufRead, BufReader, ErrorKind, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    time::Duration,
};

use krabb_desktop::{
    Window,
    session::{Helper, Session, serve},
};

struct Fake;

impl Session for Fake {
    fn windows(&self) -> std::io::Result<Vec<Window>> {
        Ok(vec![Window {
            title: "Untitled".into(),
            app: "TextEdit".into(),
            x: 10,
            y: 20,
            width: 300,
            height: 200,
        }])
    }

    fn start(&self, program: &str, arguments: &[String]) -> std::io::Result<u32> {
        if program == "/missing" {
            return Err(std::io::Error::new(ErrorKind::NotFound, "No such program."));
        }

        Ok(arguments.len() as u32 + 100)
    }
}

fn own() -> u32 {
    // SAFETY: getuid only reads.
    unsafe { libc::getuid() }
}

/// A helper answering the account OWNER on a fresh socket.
fn helper(name: &str, owner: u32) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("krabb-session-{name}-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&folder);

    std::fs::create_dir_all(&folder).unwrap();

    // Short, so the path stays within the 104-byte Unix socket limit under a long macOS TMPDIR.
    let socket = folder.join("s.sock");
    let path = socket.clone();

    std::thread::spawn(move || serve(&path, owner, &Fake));

    Helper::new(socket.clone(), own()).wait(Duration::from_secs(10)).unwrap();

    socket
}

#[test]
fn the_owner_lists_windows_and_starts_programs() {
    let socket = helper("owner", own());
    let client = Helper::new(socket, own());

    let windows = client.windows().unwrap();

    assert_eq!(windows.len(), 1);
    assert_eq!((windows[0].app.as_str(), windows[0].width), ("TextEdit", 300));

    let arguments = ["-a".to_owned(), "TextEdit".to_owned()];

    assert_eq!(client.start("/usr/bin/open", &arguments).unwrap(), 102);

    let missing = client.start("/missing", &[]).unwrap_err();

    assert!(missing.to_string().contains("No such program"), "{missing}");
}

#[test]
fn the_plugin_refuses_a_helper_run_by_another_account() {
    let socket = helper("impostor", own());

    let refused = Helper::new(socket, own().wrapping_add(1)).windows().unwrap_err();

    assert_eq!(refused.kind(), ErrorKind::PermissionDenied);

    let waited = Helper::new(helper("impostor-wait", own()), own().wrapping_add(1))
        .wait(Duration::from_secs(1))
        .unwrap_err();

    assert_eq!(waited.kind(), ErrorKind::PermissionDenied);
}

#[test]
fn the_helper_drops_a_stranger_without_answering() {
    let socket = helper("stranger", own().wrapping_add(1));

    let refused = Helper::new(socket, own()).windows().unwrap_err();

    // The helper closes the connection, which reads as a cut message or a reset by timing.
    let closed = [ErrorKind::InvalidData, ErrorKind::ConnectionReset, ErrorKind::BrokenPipe];

    assert!(closed.contains(&refused.kind()), "{refused}");
}

#[test]
fn another_version_and_malformed_requests_are_refused() {
    let socket = helper("version", own());

    let foreign = ask(&socket, br#"{"protocol":99,"op":"windows"}"#);

    assert!(foreign.contains("another Krabb version"), "{foreign}");

    // A newer plugin's new request still learns that the helper must be set up again.
    let newer = ask(&socket, br#"{"protocol":2,"op":"record_screen"}"#);

    assert!(newer.contains("another Krabb version"), "{newer}");

    let malformed = ask(&socket, br#"{"protocol":1,"op":"delete_everything"}"#);

    assert!(malformed.contains("malformed"), "{malformed}");
}

#[test]
fn an_endless_request_is_cut_off() {
    let socket = helper("endless", own());

    let mut stream = UnixStream::connect(&socket).unwrap();

    // The helper stops reading at its limit, so the rest of this write may be refused.
    let _ = stream.write_all(&vec![b'x'; 512 * 1024]);

    let mut answer = String::new();

    let _ = BufReader::new(&stream).read_line(&mut answer);

    assert!(answer.is_empty() || answer.contains("error"), "{answer}");
}

fn ask(socket: &PathBuf, request: &[u8]) -> String {
    let mut stream = UnixStream::connect(socket).unwrap();

    stream.write_all(request).unwrap();
    stream.write_all(b"\n").unwrap();

    let mut answer = String::new();

    BufReader::new(&stream).read_line(&mut answer).unwrap();
    answer
}
