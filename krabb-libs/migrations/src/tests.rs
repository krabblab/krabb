use std::{fs, io, path::PathBuf};

use super::{
    BACKUP, Error, JOURNAL, MARKER, Plan, Registry, Step, migrate, plan, restore, version,
};

fn home(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("krabb-migrations-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();

    root
}

fn mark(root: &std::path::Path) -> io::Result<()> {
    fs::write(root.join("data/state.txt"), "migrated")
}

fn move_config(root: &std::path::Path) -> io::Result<()> {
    fs::rename(root.join("old.toml"), root.join("config.toml"))
}

fn fail(root: &std::path::Path) -> io::Result<()> {
    fs::write(root.join("data/state.txt"), "partial")?;
    fs::write(root.join("created.txt"), "partial")?;

    Err(io::Error::other("disk full"))
}

static STEPS: &[Step] = &[
    Step { name: "baseline", paths: &[], apply: |_| Ok(()) },
    Step { name: "mark state", paths: &["data"], apply: mark },
    Step { name: "rename config", paths: &["old.toml", "config.toml"], apply: move_config },
];

static FAILING: &[Step] = &[
    Step { name: "baseline", paths: &[], apply: |_| Ok(()) },
    Step { name: "break", paths: &["data", "created.txt"], apply: fail },
];

#[test]
fn unversioned_homes_migrate_through_every_skipped_step() {
    let root = home("skip");
    let registry = Registry::new(STEPS);

    fs::create_dir_all(root.join("data")).unwrap();
    fs::write(root.join("data/state.txt"), "original").unwrap();
    fs::write(root.join("old.toml"), "model = 'x'").unwrap();

    assert_eq!(version(&root).unwrap(), 0);

    assert_eq!(
        plan(&root, &registry).unwrap(),
        Plan {
            from: 0,
            to: 3,
            steps: vec!["baseline", "mark state", "rename config"],
            interrupted: false
        }
    );

    let outcome = migrate(&root, &registry).unwrap();

    assert_eq!((outcome.from, outcome.to), (0, 3));
    assert_eq!(version(&root).unwrap(), 3);
    assert_eq!(fs::read_to_string(root.join("data/state.txt")).unwrap(), "migrated");
    assert_eq!(fs::read_to_string(root.join("config.toml")).unwrap(), "model = 'x'");
    assert!(!root.join("old.toml").exists());
    assert!(!root.join(JOURNAL).exists());
    assert!(!root.join(BACKUP).exists());

    let again = migrate(&root, &registry).unwrap();

    assert_eq!((again.from, again.to, again.steps.len()), (3, 3, 0));

    let _ = fs::remove_dir_all(root);
}

#[test]
fn intermediate_versions_run_only_remaining_steps() {
    let root = home("partial");

    fs::create_dir_all(root.join("data")).unwrap();
    fs::write(root.join(MARKER), r#"{"schema":2}"#).unwrap();
    krabb_file::private(root.join(MARKER)).unwrap();
    fs::write(root.join("old.toml"), "a").unwrap();

    let outcome = migrate(&root, &Registry::new(STEPS)).unwrap();

    assert_eq!(outcome.steps, ["rename config"]);
    assert!(!root.join("data/state.txt").exists());
    assert!(root.join("config.toml").is_file());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn failed_steps_restore_the_recovery_point() {
    let root = home("failed");

    fs::create_dir_all(root.join("data")).unwrap();
    fs::write(root.join("data/state.txt"), "original").unwrap();

    let error = migrate(&root, &Registry::new(FAILING)).unwrap_err();

    assert!(matches!(error, Error::Step { name: "break", .. }));
    assert!(error.to_string().contains("rolled back: disk full"));
    assert_eq!(fs::read_to_string(root.join("data/state.txt")).unwrap(), "original");
    assert!(!root.join("created.txt").exists());
    assert_eq!(version(&root).unwrap(), 0);
    assert!(!root.join(JOURNAL).exists());
    assert!(!root.join(BACKUP).exists());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn interrupted_migrations_are_restored_before_retrying() {
    let root = home("interrupted");
    let registry = Registry::new(STEPS);

    fs::create_dir_all(root.join(BACKUP).join("data")).unwrap();
    fs::write(root.join(BACKUP).join("data/state.txt"), "original").unwrap();
    fs::create_dir_all(root.join("data")).unwrap();
    fs::write(root.join("data/state.txt"), "half written").unwrap();
    fs::write(root.join("config.toml"), "half written").unwrap();
    fs::write(root.join(MARKER), r#"{"schema":3}"#).unwrap();
    krabb_file::private(root.join(MARKER)).unwrap();

    fs::write(
        root.join(JOURNAL),
        r#"{"from":0,"to":3,"paths":[
            {"path":"schema.json","present":false},
            {"path":"data","present":true},
            {"path":"config.toml","present":false}]}"#,
    )
    .unwrap();

    krabb_file::private(root.join(JOURNAL)).unwrap();

    assert!(plan(&root, &registry).unwrap().interrupted);
    assert_eq!(plan(&root, &registry).unwrap().from, 0);

    assert!(restore(&root).unwrap());
    assert_eq!(fs::read_to_string(root.join("data/state.txt")).unwrap(), "original");
    assert!(!root.join("config.toml").exists());
    assert_eq!(version(&root).unwrap(), 0);
    assert!(!restore(&root).unwrap());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn newer_and_invalid_homes_are_rejected_before_changes() {
    let root = home("newer");
    let registry = Registry::new(STEPS);

    fs::write(root.join(MARKER), r#"{"schema":9}"#).unwrap();
    krabb_file::private(root.join(MARKER)).unwrap();

    let error = migrate(&root, &registry).unwrap_err();

    assert!(matches!(error, Error::Newer { found: 9, supported: 3 }));
    assert!(error.to_string().contains("install a newer Krabb"));
    assert_eq!(io::Error::from(error).kind(), io::ErrorKind::InvalidData);

    fs::write(root.join(MARKER), r#"{"schema":"one"}"#).unwrap();

    assert!(matches!(version(&root), Err(Error::Invalid(_))));

    fs::remove_file(root.join(MARKER)).unwrap();
    fs::write(root.join(JOURNAL), r#"{"from":0,"to":1,"paths":[{"path":"../x","present":true}]}"#)
        .unwrap();

    krabb_file::private(root.join(JOURNAL)).unwrap();

    assert!(matches!(plan(&root, &registry), Err(Error::Invalid(_))));

    let _ = fs::remove_dir_all(root);
}

#[test]
fn step_paths_must_stay_inside_the_home() {
    static ESCAPE: &[Step] = &[Step { name: "escape", paths: &["../outside"], apply: |_| Ok(()) }];
    static RESERVED: &[Step] = &[Step { name: "journal", paths: &[JOURNAL], apply: |_| Ok(()) }];

    let root = home("escape");

    assert!(matches!(migrate(&root, &Registry::new(ESCAPE)), Err(Error::Invalid(_))));
    assert!(matches!(migrate(&root, &Registry::new(RESERVED)), Err(Error::Invalid(_))));
    assert_eq!(version(&root).unwrap(), 0);

    let _ = fs::remove_dir_all(root);
}

#[test]
fn concurrent_migrations_are_refused() {
    let root = home("busy");
    let _held = super::lock(&root).unwrap();

    assert!(matches!(migrate(&root, &Registry::new(STEPS)), Err(Error::Busy)));
    assert_eq!(io::Error::from(Error::Busy).kind(), io::ErrorKind::WouldBlock);

    let _ = fs::remove_dir_all(root);
}

#[test]
fn symbolic_links_are_restored_as_links() {
    let root = home("link");
    let store = root.join("store");

    fs::create_dir_all(root.join("plugins/tui")).unwrap();

    #[cfg(unix)]
    std::os::unix::fs::symlink("/opt/build/tui", root.join("plugins/tui/bin")).unwrap();

    // Windows lets only administrators, or Developer Mode, make links.
    #[cfg(windows)]
    if std::os::windows::fs::symlink_file("/opt/build/tui", root.join("plugins/tui/bin")).is_err() {
        let _ = fs::remove_dir_all(root);

        return;
    }

    let entries = super::recovery::save(&root, &store, &["plugins".into(), "gone".into()]).unwrap();

    assert_eq!(entries[1], super::recovery::Entry { path: "gone".into(), present: false });

    fs::remove_dir_all(root.join("plugins")).unwrap();
    fs::write(root.join("gone"), "new").unwrap();
    super::recovery::restore(&root, &store, &entries).unwrap();

    assert_eq!(
        fs::read_link(root.join("plugins/tui/bin")).unwrap(),
        PathBuf::from("/opt/build/tui")
    );

    assert!(!root.join("gone").exists());

    fs::remove_dir_all(&store).unwrap();

    let missing = super::recovery::restore(&root, &store, &entries).unwrap_err();

    assert!(missing.to_string().contains("recovery point is missing plugins"));

    let _ = fs::remove_dir_all(root);
}

#[cfg(windows)]
#[test]
fn read_only_files_stay_read_only() {
    let root = home("readonly");
    let store = root.join("store");
    let readonly = |path: &std::path::Path| fs::metadata(path).unwrap().permissions().readonly();

    fs::create_dir_all(root.join("data")).unwrap();
    fs::write(root.join("data/locked.txt"), "locked").unwrap();

    let mut permissions = fs::metadata(root.join("data/locked.txt")).unwrap().permissions();

    permissions.set_readonly(true);
    fs::set_permissions(root.join("data/locked.txt"), permissions).unwrap();

    let entries = super::recovery::save(&root, &store, &["data".into()]).unwrap();

    assert!(readonly(&store.join("data/locked.txt")));

    super::recovery::restore(&root, &store, &entries).unwrap();

    assert_eq!(fs::read_to_string(root.join("data/locked.txt")).unwrap(), "locked");
    assert!(readonly(&root.join("data/locked.txt")));

    // A read-only file cannot be removed on Windows until it is writable again.
    for path in [root.join("data/locked.txt"), store.join("data/locked.txt")] {
        let mut permissions = fs::metadata(&path).unwrap().permissions();

        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);

        let _ = fs::set_permissions(&path, permissions);
    }

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn read_only_and_executable_files_keep_their_permissions() {
    use std::os::unix::fs::PermissionsExt;

    let root = home("modes");
    let store = root.join("store");
    let mode = |path: &std::path::Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;

    fs::create_dir_all(root.join("data")).unwrap();
    fs::write(root.join("data/locked.txt"), "locked").unwrap();
    fs::write(root.join("data/tool"), "tool").unwrap();
    fs::set_permissions(root.join("data/locked.txt"), fs::Permissions::from_mode(0o400)).unwrap();
    fs::set_permissions(root.join("data/tool"), fs::Permissions::from_mode(0o755)).unwrap();

    let entries = super::recovery::save(&root, &store, &["data".into()]).unwrap();

    assert_eq!(mode(&store.join("data/locked.txt")), 0o400);
    assert_eq!(mode(&store.join("data/tool")), 0o755);

    fs::remove_dir_all(root.join("data")).unwrap();
    super::recovery::restore(&root, &store, &entries).unwrap();

    assert_eq!(fs::read_to_string(root.join("data/locked.txt")).unwrap(), "locked");
    assert_eq!(mode(&root.join("data/locked.txt")), 0o400);
    assert_eq!(mode(&root.join("data/tool")), 0o755);

    let _ = fs::remove_dir_all(root);
}

/// Prepares `name` at schema `origin` from an unversioned home with the original content.
fn origin_home(name: &str, origin: usize) -> PathBuf {
    let root = home(name);

    fs::create_dir_all(root.join("data")).unwrap();
    fs::write(root.join("data/state.txt"), "original").unwrap();
    fs::write(root.join("old.toml"), "model = 'x'").unwrap();

    if origin > 0 {
        migrate(&root, &Registry::new(&STEPS[..origin])).unwrap();
    }

    assert_eq!(version(&root).unwrap(), origin as u32);

    root
}

/// Runs `migrate`'s phases in order and stops after `cut` of them, as a crash would.
fn interrupt(root: &std::path::Path, origin: usize, cut: usize) {
    let steps = &STEPS[origin..];
    let mut paths = vec![MARKER.to_owned()];

    for step in steps {
        paths.extend(step.paths.iter().map(|path| (*path).to_owned()));
    }

    paths.dedup();

    let mut phase = 0;

    let mut next = |action: &mut dyn FnMut()| {
        if phase < cut {
            action();
        }

        phase += 1;
    };

    let mut entries = Vec::new();

    next(&mut || {
        entries = super::recovery::save(root, &root.join(BACKUP), &paths).unwrap();
    });

    if cut == 0 {
        fs::create_dir_all(root.join(BACKUP).join("partial")).unwrap();
    }

    next(&mut || {
        let journal = super::journal::Journal {
            from: origin as u32,
            to: STEPS.len() as u32,
            paths: entries.clone(),
        };

        super::journal::write(root, &journal).unwrap();
    });

    for step in steps {
        next(&mut || (step.apply)(root).unwrap());
    }

    next(&mut || {
        let marker = format!(r#"{{"schema":{}}}"#, STEPS.len());

        krabb_file::save(root.join(MARKER), marker.into_bytes()).unwrap();
    });

    next(&mut || super::journal::remove(root).unwrap());
    next(&mut || super::recovery::remove(&root.join(BACKUP)).unwrap());
}

#[test]
fn every_origin_recovers_from_interruption_at_every_phase() {
    let registry = Registry::new(STEPS);

    for origin in 0..STEPS.len() {
        let phases = 4 + STEPS.len() - origin;

        for cut in 0..=phases {
            let root = origin_home(&format!("phase-{origin}-{cut}"), origin);

            interrupt(&root, origin, cut);

            let outcome = migrate(&root, &registry).unwrap();
            let case = format!("origin {origin}, cut after {cut} phase(s)");

            assert_eq!(outcome.to, STEPS.len() as u32, "{case}");
            assert_eq!(version(&root).unwrap(), STEPS.len() as u32, "{case}");

            assert_eq!(
                fs::read_to_string(root.join("data/state.txt")).unwrap(),
                "migrated",
                "{case}"
            );

            assert_eq!(
                fs::read_to_string(root.join("config.toml")).unwrap(),
                "model = 'x'",
                "{case}"
            );

            assert!(!root.join("old.toml").exists(), "{case}");
            assert!(!root.join(JOURNAL).exists() && !root.join(BACKUP).exists(), "{case}");

            let _ = fs::remove_dir_all(root);
        }
    }
}

/// A home whose state file is several copy chunks long, so a full disk can stop a copy partway.
fn large_home(name: &str) -> (PathBuf, String) {
    let root = home(name);
    let state = "original ".repeat(20_000);

    fs::create_dir_all(root.join("data")).unwrap();
    fs::write(root.join("data/state.txt"), &state).unwrap();
    fs::write(root.join("old.toml"), "model = 'x'").unwrap();

    (root, state)
}

#[test]
fn a_full_disk_while_saving_the_recovery_point_changes_nothing() {
    let (root, state) = large_home("full-save");
    let registry = Registry::new(STEPS);

    let full = super::recovery::fault::Full::after(70_000);
    let error = migrate(&root, &registry).unwrap_err();

    drop(full);

    assert!(matches!(error, Error::Unsaved(_)), "{error:?}");

    let message = error.to_string();

    assert!(message.contains("nothing was migrated"), "{message}");
    assert!(message.ends_with("Free some disk space, then try again."), "{message}");
    assert!(!root.join(BACKUP).exists());
    assert_eq!(version(&root).unwrap(), 0);
    assert_eq!(fs::read_to_string(root.join("data/state.txt")).unwrap(), state);
    assert!(root.join("old.toml").exists() && !root.join(JOURNAL).exists());

    migrate(&root, &registry).unwrap();

    assert_eq!(version(&root).unwrap(), STEPS.len() as u32);
    assert!(!root.join(BACKUP).exists());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_full_disk_during_rollback_keeps_the_recovery_point_and_both_causes() {
    let (root, state) = large_home("full-rollback");
    let registry = Registry::new(FAILING);

    // Room for the recovery point, but not for copying the state back after the step fails.
    let full = super::recovery::fault::Full::after(state.len() + 1_000);
    let error = migrate(&root, &registry).unwrap_err();

    drop(full);

    let message = error.to_string();

    assert!(matches!(error, Error::Stuck { .. }), "{error:?}");
    assert!(message.starts_with("Migration \"break\" failed: disk full."), "{message}");
    assert!(message.contains("recovery point stays in .migration"), "{message}");
    assert!(message.ends_with("Free some disk space, then try again."), "{message}");
    assert!(root.join(JOURNAL).exists() && root.join(BACKUP).exists());

    assert!(restore(&root).unwrap());
    assert_eq!(fs::read_to_string(root.join("data/state.txt")).unwrap(), state);
    assert!(!root.join("created.txt").exists());
    assert!(!root.join(JOURNAL).exists() && !root.join(BACKUP).exists());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_restore_killed_halfway_is_finished_by_the_next_run() {
    let registry = Registry::new(STEPS);
    let root = origin_home("restore-killed", 0);

    // A migration that applied its first steps, then a restore that removed a live path
    // before it was killed.
    interrupt(&root, 0, 4);
    fs::remove_dir_all(root.join("data")).unwrap();

    let outcome = migrate(&root, &registry).unwrap();

    assert!(outcome.interrupted);
    assert_eq!(version(&root).unwrap(), STEPS.len() as u32);
    assert_eq!(fs::read_to_string(root.join("data/state.txt")).unwrap(), "migrated");
    assert_eq!(fs::read_to_string(root.join("config.toml")).unwrap(), "model = 'x'");
    assert!(!root.join(JOURNAL).exists() && !root.join(BACKUP).exists());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_stuck_home_names_one_next_step_without_doubled_punctuation() {
    let damaged = Error::Stuck {
        failed: None,
        source: Box::new(Error::Invalid(
            "The migration journal .migration.json is not valid; restore the home from a backup."
                .into(),
        )),
    };

    let linked = Error::Stuck {
        failed: None,
        source: Box::new(Error::Invalid("data is a link, so it is not copied.".into())),
    };

    let damaged = damaged.to_string();
    let linked = linked.to_string();

    assert!(damaged.ends_with("does not start until it is restored."), "{damaged}");
    assert!(linked.ends_with("restored. Try again."), "{linked}");
    assert!(!damaged.contains("..") && !linked.contains(".."), "{damaged} {linked}");
}

/// Fails as a full disk does after a partial write.
fn fill(root: &std::path::Path) -> io::Result<()> {
    fs::write(root.join("data/state.txt"), "part")?;

    Err(io::Error::new(io::ErrorKind::StorageFull, "No space left on device"))
}

#[test]
fn a_step_that_fills_the_disk_rolls_back_and_says_to_free_space() {
    static FILLING: &[Step] = &[Step { name: "fill", paths: &["data"], apply: fill }];

    let (root, state) = large_home("full-step");
    let error = migrate(&root, &Registry::new(FILLING)).unwrap_err();

    assert_eq!(
        error.to_string(),
        "Migration \"fill\" failed and was rolled back: No space left on device. Free some disk \
         space, then try again."
    );

    assert_eq!(fs::read_to_string(root.join("data/state.txt")).unwrap(), state);
    assert!(!root.join(JOURNAL).exists() && !root.join(BACKUP).exists());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_disk_that_fills_at_any_point_never_loses_the_state() {
    let registry = Registry::new(FAILING);
    let mut seen = [0; 3];

    // From no room at all to room for the recovery point and for putting it back.
    for room in (0..=400_000).step_by(40_000) {
        let (root, state) = large_home(&format!("full-sweep-{room}"));
        let full = super::recovery::fault::Full::after(room);
        let error = migrate(&root, &registry).unwrap_err();

        drop(full);

        match error {
            Error::Unsaved(_) => seen[0] += 1,

            Error::Stuck { .. } => {
                seen[1] += 1;

                assert!(restore(&root).unwrap(), "{room}");
            }

            Error::Step { .. } => seen[2] += 1,
            other => panic!("{room}: {other:?}"),
        }

        assert_eq!(fs::read_to_string(root.join("data/state.txt")).unwrap(), state, "{room}");
        assert!(!root.join(JOURNAL).exists() && !root.join(BACKUP).exists(), "{room}");

        let _ = fs::remove_dir_all(root);
    }

    assert!(seen.iter().all(|count| *count > 0), "{seen:?}");
}

/// Puts a folder where the schema marker goes, so saving the marker fails.
fn block(root: &std::path::Path) -> io::Result<()> {
    fs::write(root.join("data/state.txt"), "migrated")?;
    fs::create_dir(root.join(MARKER))
}

#[test]
fn a_marker_that_cannot_be_saved_rolls_the_migration_back() {
    static BLOCKED: &[Step] = &[Step { name: "block", paths: &["data"], apply: block }];

    let (root, state) = large_home("unmarked");
    let error = migrate(&root, &Registry::new(BLOCKED)).unwrap_err();

    assert!(matches!(error, Error::Unmarked(_)), "{error:?}");
    assert!(error.to_string().ends_with(". Try again."), "{error}");
    assert_eq!(fs::read_to_string(root.join("data/state.txt")).unwrap(), state);
    assert_eq!(version(&root).unwrap(), 0);
    assert!(!root.join(JOURNAL).exists() && !root.join(BACKUP).exists());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_cause_that_ends_in_a_period_is_not_given_another() {
    let full = || io::Error::new(io::ErrorKind::StorageFull, "The disk is full.");

    for error in [
        Error::Unsaved(full()),
        Error::Unmarked(full()),
        Error::Step { name: "fill", source: full() },
    ] {
        let text = error.to_string();

        assert!(
            text.ends_with("The disk is full. Free some disk space, then try again."),
            "{text}"
        );
    }
}
