//! Pins the exit codes documented in krabb-docs/commands.md.

use std::process::{Command, Output, Stdio};

fn krabb(home: &std::path::Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_krabb"))
        .args(args)
        .env("KRABB_HOME", home)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

#[test]
fn documented_exit_codes() {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();

    let home = std::env::temp_dir().join(format!(
        "krabb-exits-{}-{}",
        std::process::id(),
        nanos.as_nanos()
    ));

    std::fs::create_dir_all(&home).unwrap();

    assert_eq!(krabb(&home, &["--version"]).status.code(), Some(0));
    assert_eq!(krabb(&home, &["--no-such-option"]).status.code(), Some(2));

    let rollback = krabb(&home, &["update", "--rollback", "--yes"]);

    assert_eq!(rollback.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&rollback.stderr).contains("nothing to roll back"));

    let prompt = krabb(&home, &["init", "--force"]);

    assert_eq!(prompt.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&prompt.stderr).contains("Use --yes"));

    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn a_reader_that_goes_away_ends_the_command_quietly() {
    let home = std::env::temp_dir().join(format!("krabb-closed-pipe-{}", std::process::id()));

    std::fs::create_dir_all(&home).unwrap();

    let (reader, writer) = std::io::pipe().unwrap();

    drop(reader);

    let output = Command::new(env!("CARGO_BIN_EXE_krabb"))
        .arg("status")
        .env("KRABB_HOME", &home)
        .stdin(Stdio::null())
        .stdout(writer)
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
        .wait_with_output()
        .unwrap();

    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    assert_eq!(output.status.code(), Some(141));

    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn doctor_names_what_is_wrong_with_a_client_that_lacks_a_token() {
    let home = std::env::temp_dir().join(format!("krabb-doctor-token-{}", std::process::id()));

    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("config.toml"), "[clients.partner]\ngrants = [\"read\"]\n").unwrap();

    let doctor = krabb(&home, &["doctor"]);
    let stderr = String::from_utf8_lossy(&doctor.stderr);

    assert_eq!(doctor.status.code(), Some(1));
    assert!(stderr.contains("Client `partner` has grants but no token"), "{stderr}");
    assert!(!stderr.contains("[redacted]"), "{stderr}");

    let _ = std::fs::remove_dir_all(home);
}
