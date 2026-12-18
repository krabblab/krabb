//! Pins how `krabb-daemon` answers before it starts, as the command guide documents. These
//! requests return before any daemon runs, so the tests never start one.

use std::process::{Command, Output, Stdio};

fn daemon(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_krabb-daemon"))
        .args(args)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

#[test]
fn the_daemon_answers_version_and_help_and_refuses_arguments() {
    let version = daemon(&["--version"]);

    assert_eq!(version.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&version.stdout).starts_with("krabb-daemon "));

    let help = daemon(&["--help"]);

    assert_eq!(help.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&help.stdout).contains("Usage: krabb-daemon"));

    let refused = daemon(&["--no-such-option"]);

    assert_eq!(refused.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("takes no arguments"));
}
