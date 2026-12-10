use super::*;

#[test]
fn advisory_lock_releases_after_drop() {
    let root = test_root("lock");
    let first = daemon_lock(&root).unwrap();

    drop(first);

    assert!(daemon_lock(&root).is_ok());
}

#[test]
fn a_lock_released_while_a_child_starts_is_acquired_and_a_held_one_is_not() {
    let root = test_root("lock-grace");
    let held = super::super::lock_at(&root, ".grace.lock").unwrap();
    let started = std::sync::Arc::new(std::sync::Barrier::new(2));
    let running = started.clone();

    // Stands in for a starting child that keeps the lock for a moment after it is dropped.
    // It drops the lock as soon as it runs, because a slow runner can delay a sleeping
    // thread past the retry window.
    let release = std::thread::spawn(move || {
        running.wait();
        drop(held);
    });

    started.wait();

    assert!(super::super::lock_at(&root, ".grace.lock").is_ok());

    release.join().unwrap();

    let _held = super::super::lock_at(&root, ".grace.lock").unwrap();
    let busy = super::super::lock_at(&root, ".grace.lock").err().map(|error| error.kind());

    assert_eq!(busy, Some(std::io::ErrorKind::AlreadyExists));

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn aborts_process_when_staging_exceeds_limit() {
    let root = test_root("staging-limit");

    fs::create_dir_all(&root).unwrap();

    let output = command_output_limited(
        std::process::Command::new("sh").args([
            "-c",
            "printf 123456 > \"$1\"; sleep 1",
            "sh",
            root.join("payload").to_str().unwrap(),
        ]),
        Some(&root),
        5,
    );

    assert_eq!(output.unwrap_err().kind(), std::io::ErrorKind::FileTooLarge);

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn a_download_counts_only_its_own_file_against_the_limit() {
    let root = test_root("staging-file");

    fs::create_dir_all(&root).unwrap();

    // An archive staged earlier in the same update, larger than the next one's limit.
    fs::write(root.join("earlier.tar.gz"), [0_u8; 64]).unwrap();

    let payload = root.join("next.tar.gz");

    let write = |bytes: &str| {
        command_output_limited(
            std::process::Command::new("sh").args([
                "-c",
                "printf \"$2\" > \"$1\"",
                "sh",
                payload.to_str().unwrap(),
                bytes,
            ]),
            Some(&payload),
            8,
        )
    };

    assert!(write("1234").is_ok());
    assert_eq!(write("123456789").unwrap_err().kind(), std::io::ErrorKind::FileTooLarge);

    let _ = fs::remove_dir_all(root);
}

#[test]
fn offline_lock_ignores_stale_ipc_files() {
    let root = test_root("offline-lock");

    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("ipc.token"), "stale").unwrap();
    fs::write(root.join("ipc.port"), "1").unwrap();

    let lock = super::super::offline_lock(&root).unwrap();

    drop(lock);

    let _ = fs::remove_dir_all(root);
}
