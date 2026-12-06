use super::*;

use krabb_file::Origin;

fn home(name: &str) -> (PathBuf, Layout) {
    let root = std::env::temp_dir().join(format!("krabb-backup-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();

    let layout = Layout::single(&root, Origin::Home);

    (root, layout)
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn secrets() -> crate::credentials::Secrets {
    [("KRABB_TELEGRAM_TOKEN".to_owned(), "123:secret".to_owned())].into()
}

/// A home in use: settings, a session, a personality, workspace and media files, a plugin
/// program, credentials, and an earlier backup a new one must not copy.
fn populated(name: &str) -> (PathBuf, Layout) {
    let (root, layout) = home(name);

    write(&root.join("config.toml"), "model = 'test'\n");
    write(&root.join("plugins.lock"), r#"{"plugins":{}}"#);
    write(&root.join("data/sessions/index.json"), r#"{"sessions":{}}"#);
    write(&root.join("data/system/KRAB.md"), "# Personality Instructions\n\nYou are Pinch.\n");
    write(&root.join("workspace/notes.md"), "notes");
    write(&root.join("data/media/photo.jpg"), "photo");
    write(&root.join("plugins/echo/bin/krabb-plugin-echo"), "program");
    write(&root.join("backups/krabb-old/manifest.json"), "{}");
    write(&root.join("logs/krabb.log"), "log");

    crate::credentials::save(
        &crate::credentials::path(&root),
        &crate::credentials::key_path(&root),
        secrets(),
        Some(false),
    )
    .unwrap();

    (root, layout)
}

#[test]
fn a_backup_with_sealed_credentials_restores_a_fresh_home() {
    let (source, layout) = populated("roundtrip-source");
    let destination = source.join("backups/krabb-now");
    let args = CreateArgs { offline: true, ..CreateArgs::default() };

    let mut manifest = create(&layout, &destination, &args, None).unwrap();

    add_secrets(&source, &destination, &mut manifest, "correct horse battery").unwrap();

    let paths = manifest.files.iter().map(|entry| entry.path.as_str()).collect::<Vec<_>>();

    assert!(paths.contains(&"config/config.toml") && paths.contains(&"data/workspace/notes.md"));
    assert!(paths.contains(&"data/plugins/echo/bin/krabb-plugin-echo"));
    assert!(paths.iter().all(|path| !path.contains("credentials") && !path.contains("backups")));
    assert!(paths.iter().all(|path| !path.contains("logs")));

    let verified = verify(&destination).unwrap();

    assert!(verified.sealed && verified.offline);

    let (fresh, fresh_layout) = home("roundtrip-fresh");
    let sealed = serde_json::from_slice(&fs::read(destination.join(SECRETS)).unwrap()).unwrap();
    let values = seal::open(&sealed, "correct horse battery").unwrap();

    restore(&fresh_layout, &destination, &verified, Some(values)).unwrap();

    for (relative, text) in [
        ("config.toml", "model = 'test'\n"),
        ("data/system/KRAB.md", "# Personality Instructions\n\nYou are Pinch.\n"),
        ("workspace/notes.md", "notes"),
        ("data/media/photo.jpg", "photo"),
        ("plugins/echo/bin/krabb-plugin-echo", "program"),
    ] {
        assert_eq!(fs::read_to_string(fresh.join(relative)).unwrap(), text, "{relative}");
    }

    let restored = crate::credentials::read(
        &crate::credentials::path(&fresh),
        &crate::credentials::key_path(&fresh),
    )
    .unwrap();

    assert_eq!(restored, secrets());

    let _ = fs::remove_dir_all(source);
    let _ = fs::remove_dir_all(fresh);
}

#[test]
fn verify_refuses_a_changed_missing_or_escaping_file() {
    let (root, layout) = populated("verify");
    let destination = root.join("backups/krabb-now");

    create(&layout, &destination, &CreateArgs::default(), None).unwrap();

    fs::write(destination.join("data/workspace/notes.md"), "edited").unwrap();

    let changed = verify(&destination).unwrap_err().to_string();

    assert_eq!(changed, "data/workspace/notes.md changed since the backup was made.");

    fs::remove_file(destination.join("data/workspace/notes.md")).unwrap();

    let missing = verify(&destination).unwrap_err().to_string();

    assert_eq!(missing, "The backup is missing data/workspace/notes.md.");

    let mut manifest: Manifest =
        serde_json::from_slice(&fs::read(destination.join(MANIFEST)).unwrap()).unwrap();

    manifest.files = vec![Entry {
        path: "data/../../etc/passwd".into(),
        size: 0,
        sha256: String::new(),
        executable: false,
    }];

    write_manifest(&destination, &manifest).unwrap();

    let escaping = verify(&destination).unwrap_err().to_string();

    assert!(escaping.contains("which it may not hold"), "{escaping}");

    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_wrong_passphrase_opens_nothing() {
    let sealed = seal::seal(&secrets(), "correct horse battery").unwrap();
    let error = seal::open(&sealed, "wrong horse battery").unwrap_err().to_string();

    assert_eq!(error, "The passphrase is wrong, or the backup's credentials are damaged.");
    assert_eq!(seal::open(&sealed, "correct horse battery").unwrap(), secrets());
}

#[test]
fn excluded_parts_stay_out_of_the_backup_and_in_place_on_restore() {
    let (root, layout) = populated("exclude");
    let destination = root.join("backups/krabb-now");

    let args =
        CreateArgs { exclude: vec!["workspace".into(), "media".into()], ..CreateArgs::default() };

    let manifest = create(&layout, &destination, &args, None).unwrap();

    assert!(manifest.files.iter().all(|entry| {
        !entry.path.starts_with("data/workspace") && !entry.path.starts_with("data/data/media")
    }));

    assert!(manifest.files.iter().all(|entry| !entry.path.starts_with("data/plugins/")));

    write(&root.join("workspace/notes.md"), "newer notes");
    write(&root.join("data/system/KRAB.md"), "changed");

    restore(&layout, &destination, &manifest, None).unwrap();

    assert_eq!(fs::read_to_string(root.join("workspace/notes.md")).unwrap(), "newer notes");
    assert_eq!(fs::read_to_string(root.join("data/media/photo.jpg")).unwrap(), "photo");

    assert_eq!(
        fs::read_to_string(root.join("data/system/KRAB.md")).unwrap(),
        "# Personality Instructions\n\nYou are Pinch.\n"
    );

    // A backup without credentials leaves the ones this machine has.

    assert_eq!(
        crate::credentials::read(
            &crate::credentials::path(&root),
            &crate::credentials::key_path(&root)
        )
        .unwrap(),
        secrets()
    );

    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_backup_never_overwrites_or_lands_loose_in_the_data_folder() {
    let (root, layout) = populated("refused");

    let unknown = CreateArgs { exclude: vec!["sessions".into()], ..CreateArgs::default() };
    let error = create(&layout, &root.join("backups/a"), &unknown, None).unwrap_err();

    assert_eq!(error.to_string(), "Krabb can leave out workspace or media, not sessions.");

    let loose = create(&layout, &root.join("data/copy"), &CreateArgs::default(), None);

    assert!(loose.unwrap_err().to_string().contains("must go in its backups folder"));

    let full = root.join("backups/krabb-old");
    let error = create(&layout, &full, &CreateArgs::default(), None).unwrap_err();

    assert!(error.to_string().ends_with("is not empty, so the backup did not start."));

    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_backup_may_list_only_what_create_writes() {
    for path in [
        "config/config.toml",
        "config/plugins.lock",
        "data/data/sessions/index.json",
        "data/workspace/notes.md",
        SECRETS,
    ] {
        assert!(allowed(path, false, &[]), "{path}");
    }

    for path in [
        "config/service.xml",
        "data/../outside",
        #[cfg(windows)]
        "data/..\\..\\outside",
        #[cfg(windows)]
        "data/C:/outside",
        "data/credentials.json",
        "data/run/ipc.token",
        "data/updates/recovery/point.json",
        "data/backups/krabb-old/manifest.json",
        "data/plugins/echo/bin/krabb-plugin-echo",
        "other/file",
    ] {
        assert!(!allowed(path, false, &[]), "{path}");
    }

    assert!(allowed("data/plugins/echo/bin/krabb-plugin-echo", true, &[]));

    assert!(!allowed("data/workspace/notes.md", false, &["workspace".into()]));

    for path in ["data/Credentials.json", "data/CREDENTIALS.KEY", "data/Updates/x", "data/run./x"] {
        assert!(!allowed(path, false, &[]), "{path}");
    }
}

#[cfg(unix)]
#[test]
fn restore_never_writes_through_a_link_and_keeps_programs_runnable() {
    use std::os::unix::fs::PermissionsExt;

    let (root, layout) = populated("links");
    let script = root.join("workspace/run.sh");

    write(&script, "#!/bin/sh\n");
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

    let destination = root.join("backups/krabb-now");
    let manifest = create(&layout, &destination, &CreateArgs::default(), None).unwrap();

    restore(&layout, &destination, &manifest, None).unwrap();

    let mode = fs::metadata(&script).unwrap().permissions().mode();

    assert_ne!(mode & 0o100, 0, "{mode:o}");

    // A folder turned into a link after the backup must not carry the restore elsewhere.
    let outside = std::env::temp_dir().join(format!("krabb-backup-outside-{}", std::process::id()));

    fs::create_dir_all(&outside).unwrap();
    fs::remove_dir_all(root.join("workspace")).unwrap();
    std::os::unix::fs::symlink(&outside, root.join("workspace")).unwrap();

    let error = restore(&layout, &destination, &manifest, None);

    assert!(error.is_ok() || error.unwrap_err().to_string().contains("is a link"));
    assert!(fs::read_dir(&outside).unwrap().next().is_none());

    let _ = fs::remove_dir_all(outside);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_file_changed_after_verify_stops_the_restore() {
    let (root, layout) = populated("swapped");
    let destination = root.join("backups/krabb-now");
    let manifest = create(&layout, &destination, &CreateArgs::default(), None).unwrap();

    fs::write(destination.join("config/config.toml"), "model = 'swapped'\n").unwrap();

    let error = restore(&layout, &destination, &manifest, None).unwrap_err().to_string();

    assert_eq!(error, "config/config.toml changed since the backup was verified.");
    assert_ne!(fs::read_to_string(root.join("config.toml")).unwrap(), "model = 'swapped'\n");

    let _ = fs::remove_dir_all(root);
}

#[test]
fn only_real_short_names_count_as_windows_short_names() {
    assert!(short("CREDEN~1.JSO") && short("PROGRA~2"));

    for name in ["draft~2.markdown", "notes~.md", "a-long-name~1.md", "~1"] {
        assert!(!short(name), "{name}");
    }
}

#[test]
fn a_home_with_any_data_counts_as_in_use() {
    let (root, _) = home("in-use");

    assert!(!holds_data(&root).unwrap());

    write(&root.join("backups/krabb-old/manifest.json"), "{}");
    write(&root.join("logs/krabb.log"), "log");

    assert!(!holds_data(&root).unwrap());

    write(&root.join("plugins/custom/bin/krabb-plugin-custom"), "program");

    assert!(holds_data(&root).unwrap());

    fs::remove_dir_all(root.join("plugins")).unwrap();
    write(&root.join("workspace/notes.md"), "notes");

    assert!(holds_data(&root).unwrap());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn pruning_keeps_the_newest_backups_krabb_made_and_nothing_else() {
    let (root, _) = home("prune");
    let folder = root.join(FOLDER);

    for stamp in ["20261201T000000Z", "20261203T000000Z", "20261202T000000Z", "20261204T000000Z"] {
        write(&folder.join(format!("krabb-{stamp}")).join(MANIFEST), "{}");
    }

    write(&folder.join("mine/notes.md"), "kept");
    write(&folder.join("krabb-20261130T000000Z/notes.md"), "no manifest, so not Krabb's");

    let doomed = old(&root, 2).unwrap();

    assert_eq!(
        doomed,
        [folder.join("krabb-20261201T000000Z"), folder.join("krabb-20261202T000000Z")]
    );

    assert!(old(&root, 0).unwrap().is_empty());
    assert!(old(&root, 9).unwrap().is_empty());

    prune(&doomed).unwrap();

    let mut left = fs::read_dir(&folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();

    left.sort();

    assert_eq!(
        left,
        ["krabb-20261130T000000Z", "krabb-20261203T000000Z", "krabb-20261204T000000Z", "mine"]
    );

    assert!(!stamped("krabb-2026120T000000Z") && !stamped("krabb-20261201X000000Z"));

    let _ = fs::remove_dir_all(root);
}

#[test]
fn the_configuration_export_never_holds_credentials() {
    let (root, _) = populated("export");
    let krabfile = root.join("Krabfile");

    crate::export_krabfile_at(
        crate::cli::KrabfileExport {
            destination: None,
            path: Some(krabfile.clone()),
            force: false,
        },
        &root,
    )
    .unwrap();

    let text = fs::read_to_string(krabfile).unwrap();

    assert!(text.contains("model = \"test\""), "{text}");
    assert!(!text.contains("123:secret") && !text.contains("KRABB_TELEGRAM_TOKEN"), "{text}");

    let _ = fs::remove_dir_all(root);
}

#[test]
fn the_default_retention_stays_out_of_configuration_files() {
    let text = toml::to_string(&crate::Config::default()).unwrap();

    assert!(!text.contains("[backups]"), "{text}");

    let kept: crate::Config = toml::from_str("[backups]\nkeep = 0\n").unwrap();

    assert!(toml::to_string(&kept).unwrap().contains("keep = 0"));
}

#[test]
fn a_running_backup_reports_the_state_and_media_copied_before_the_workspace() {
    let (root, layout) = populated("running-order");
    let destination = root.join(FOLDER).join("krabb-running");
    let store = Arc::new(Mutex::new(state::Store::load(root.join("store.json")).unwrap()));
    let seen = Arc::new(Mutex::new(None));
    let observed = Arc::clone(&seen);
    let watched = destination.clone();

    let copied = Box::new(move || {
        let config = watched.join("config/config.toml").is_file();
        let media = watched.join("data/data/media/photo.jpg").is_file();
        let workspace = watched.join("data/workspace/notes.md").exists();

        *observed.lock().unwrap() = Some((config, media, workspace));
    });

    let running = Running { store: &store, live: vec!["memory".into()], copied };
    let manifest = create(&layout, &destination, &CreateArgs::default(), Some(running)).unwrap();

    assert_eq!(*seen.lock().unwrap(), Some((true, true, false)));
    assert!(destination.join("data/workspace/notes.md").is_file());
    assert_eq!(manifest.live, ["memory"]);

    let _ = fs::remove_dir_all(root);
}
