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
fn an_agents_shell_cannot_update_or_roll_back_krabb() {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();

    let home = std::env::temp_dir().join(format!(
        "krabb-agent-update-{}-{}",
        std::process::id(),
        nanos.as_nanos()
    ));

    std::fs::create_dir_all(&home).unwrap();

    // The refusal comes first, and a home of its own keeps the account's service out of reach.
    for args in [&["update", "--yes"][..], &["update", "--rollback", "--yes"]] {
        let output = Command::new(env!("CARGO_BIN_EXE_krabb"))
            .args(args)
            .env("KRABB_HOME", &home)
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join("xdg"))
            .env("KRABB_RELEASE_BASE", "file:///nonexistent")
            .env("KRABB_AGENT", "shell")
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .output()
            .unwrap();

        let stderr = String::from_utf8_lossy(&output.stderr);

        assert_eq!(output.status.code(), Some(1), "{stderr}");
        assert!(stderr.contains("In a chat, send /update."), "{stderr}");
    }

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

/// Unit tests make releases that nobody signed, so only this one sees that `krabb update` asks.
#[test]
fn an_update_without_a_proof_of_origin_changes_nothing() {
    let home = std::env::temp_dir().join(format!("krabb-origin-{}", std::process::id()));
    let release = home.join("release");

    std::fs::create_dir_all(&release).unwrap();

    let mut sums = String::new();

    for (system, extension) in
        [("unknown-linux-gnu", "tar.gz"), ("apple-darwin", "tar.gz"), ("pc-windows-msvc", "zip")]
    {
        for processor in ["x86_64", "aarch64"] {
            let name = format!("krabb-v0.9.0-{processor}-{system}.{extension}");

            sums.push_str(&format!("{}  {name}\n", "0".repeat(64)));
            std::fs::write(release.join(name), "not from us").unwrap();
        }
    }

    std::fs::write(release.join("SHA256SUMS"), sums).unwrap();

    let run = |arguments: &[&str], unverified: &str| {
        let path = release.display().to_string().replace('\\', "/");

        let output = Command::new(env!("CARGO_BIN_EXE_krabb"))
            .args(arguments)
            .env("KRABB_HOME", &home)
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join("xdg"))
            .env("KRABB_RELEASE_BASE", format!("file:///{}", path.trim_start_matches('/')))
            .env("KRABB_UNVERIFIED", unverified)
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .output()
            .unwrap();

        assert_eq!(output.status.code(), Some(1));

        String::from_utf8(output.stderr).unwrap()
    };

    let update = |unverified: &str| run(&["update", "0.9.0", "--yes"], unverified);
    let missing = update("");

    assert!(missing.contains("Krabb 0.9.0 has no proof of origin"), "{missing}");

    std::fs::write(release.join("krabb-v0.9.0.sigstore.json"), "{}").unwrap();

    let broken = update("0");

    assert!(broken.contains("This Krabb cannot check the proof of origin"), "{broken}");

    // What our own release tests use goes on, and stops at the made-up archive.
    let unverified = update("1");

    assert!(unverified.contains("verification"), "{unverified}");
    assert!(!unverified.contains("proof") && !unverified.contains("workflow"), "{unverified}");

    // A lockfile names the checksums of a release, so it asks for the proof, too.
    let sums = std::fs::read_to_string(release.join("SHA256SUMS")).unwrap();
    let current = env!("CARGO_PKG_VERSION");

    std::fs::write(release.join("SHA256SUMS"), sums.replace("0.9.0", current)).unwrap();

    let lockfile = home.join("krabb.lock").display().to_string();
    let locked = run(&["update", "--write-lockfile", &lockfile], "");

    assert!(locked.contains("proof of origin") || locked.contains("release workflow"), "{locked}");
    assert!(!std::path::Path::new(&lockfile).exists());

    let _ = std::fs::remove_dir_all(home);
}
