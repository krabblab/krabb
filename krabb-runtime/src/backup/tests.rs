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
    write(&root.join("codex/auth.json"), "sign-in");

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
    assert!(paths.iter().all(|path| !path.contains("logs") && !path.contains("codex")));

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
fn a_restored_home_has_its_folders_also_when_they_were_empty() {
    let (source, layout) = home("empty-workspace-source");
    let destination = source.join("backups/krabb-now");

    write(&source.join("config.toml"), "model = 'test'\n");

    for folder in ["workspace", "plugins"] {
        fs::create_dir_all(source.join(folder)).unwrap();
    }

    create(&layout, &destination, &CreateArgs::default(), None).unwrap();

    let verified = verify(&destination).unwrap();
    let (fresh, fresh_layout) = home("empty-workspace-fresh");

    restore(&fresh_layout, &destination, &verified, None).unwrap();

    for folder in ["workspace", "plugins"].map(|name| fresh.join(name)) {
        assert!(folder.is_dir());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            assert_eq!(fs::metadata(&folder).unwrap().permissions().mode() & 0o777, 0o700);
        }
    }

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
fn a_backup_of_a_newer_home_is_refused() {
    let (source, layout) = populated("newer-schema");
    let destination = source.join("backups/krabb-now");
    let args = CreateArgs { offline: true, ..CreateArgs::default() };

    let mut manifest = create(&layout, &destination, &args, None).unwrap();

    readable(&manifest).unwrap();

    manifest.schema = crate::schema::latest() + 1;

    let error = readable(&manifest).unwrap_err().to_string();

    assert!(error.contains("newer Krabb"), "{error}");

    let _ = fs::remove_dir_all(source);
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
fn an_older_backup_with_a_codex_sign_in_restores_without_it() {
    let (root, layout) = populated("codex");
    let destination = root.join("backups/krabb-now");
    let mut manifest = create(&layout, &destination, &CreateArgs::default(), None).unwrap();

    // Backups made up to 0.1.4 copied the folder like any other.
    copy_file(
        &root.join("codex/auth.json"),
        &destination,
        "data/codex/auth.json",
        &mut manifest.files,
    )
    .unwrap();

    write_manifest(&destination, &manifest).unwrap();
    write(&root.join("codex/auth.json"), "newer sign-in");

    let verified = verify(&destination).unwrap();

    restore(&layout, &destination, &verified, None).unwrap();

    let (text, _) = restored(&verified, None, &[], (&[], None));
    let count = verified.files.len() - 1;

    assert!(text.starts_with(&format!("Restored {count} files from ")), "{text}");
    assert_eq!(fs::read_to_string(root.join("codex/auth.json")).unwrap(), "newer sign-in");

    let (fresh, fresh_layout) = home("codex-fresh");

    restore(&fresh_layout, &destination, &verified, None).unwrap();

    assert_eq!(fs::read_to_string(fresh.join("workspace/notes.md")).unwrap(), "notes");
    assert!(!fresh.join("codex").exists());

    let _ = fs::remove_dir_all(root);
    let _ = fs::remove_dir_all(fresh);
}

#[test]
fn a_backup_may_list_only_what_create_writes() {
    for path in [
        "config/config.toml",
        "config/plugins.lock",
        "data/data/sessions/index.json",
        "data/workspace/notes.md",
        "data/codex/auth.json",
        SECRETS,
    ] {
        assert!(allowed(path, false, &[]), "{path}");
    }

    for path in [
        "config/service.xml",
        "data/../outside",
        "data/codex/../credentials.json",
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

    prune(&root, &doomed).unwrap();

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
    let krabbfile = root.join("Krabbfile");

    crate::export_krabbfile_at(
        crate::cli::KrabbfileExport {
            destination: None,
            path: Some(krabbfile.clone()),
            force: false,
        },
        &root,
    )
    .unwrap();

    let text = fs::read_to_string(krabbfile).unwrap();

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

#[test]
fn listing_shows_backups_newest_first_with_what_they_hold_and_whether_they_are_whole() {
    let (root, layout) = populated("catalog-list");
    let folder = root.join(FOLDER);
    let older = folder.join("krabb-20261201T000000Z");
    let newer = folder.join("krabb-20261202T000000Z");

    create(&layout, &older, &CreateArgs { offline: true, ..CreateArgs::default() }, None).unwrap();

    let lean = CreateArgs { exclude: vec!["workspace".into()], ..CreateArgs::default() };

    create(&layout, &newer, &lean, None).unwrap();

    write(&older.join("data/data/system/KRAB.md"), "shorter");
    fs::create_dir_all(folder.join("unfinished")).unwrap();

    let backups = catalog::listed(&root).unwrap();
    let names = backups.iter().map(|backup| backup.name.as_str()).collect::<Vec<_>>();

    // The earlier backup `populated` planted has a manifest Krabb cannot read.

    assert_eq!(names[..2], ["krabb-20261202T000000Z", "krabb-20261201T000000Z"]);
    assert_eq!(backups[0].status, catalog::Status::Complete);
    assert_eq!(backups[1].status, catalog::Status::Damaged);
    assert!(!backups[0].workspace && backups[0].media && !backups[0].offline);
    assert!(backups[1].workspace && backups[1].offline);

    assert!(
        backups[2..].iter().all(|backup| backup.status == catalog::Status::Unreadable),
        "{backups:?}"
    );

    let first = catalog::ListArgs { page: 1, page_size: 1 };
    let (text, value) = catalog::list(&backups, &first).unwrap();

    assert!(
        text.starts_with("Backups (1–1 of 4, page 1 of 4)\n└─ krabb-20261202T000000Z | complete")
    );

    assert!(text.contains("Holds the configuration, state, media"), "{text}");
    assert!(text.ends_with("Show the next page with `krabb backup list 2`."), "{text}");
    assert_eq!((value["total"].clone(), value["pages"].clone()), (json!(4), json!(4)));
    assert_eq!(value["items"][0]["status"], "complete");

    let beyond = catalog::ListArgs { page: 5, page_size: 1 };

    assert!(catalog::list(&backups, &beyond).is_err());
    assert!(catalog::list(&[], &first).unwrap().0.starts_with("No backups yet."));

    let _ = fs::remove_dir_all(root);
}

#[test]
fn showing_a_backup_sizes_each_branch_and_names_what_it_left_out() {
    let (root, layout) = populated("catalog-show");
    let path = root.join(FOLDER).join("krabb-20261201T000000Z");
    let args = CreateArgs { exclude: vec!["media".into()], ..CreateArgs::default() };

    create(&layout, &path, &args, None).unwrap();

    let found = catalog::find(&root, Path::new("krabb-20261201T000000Z")).unwrap();
    let (text, value) = catalog::show(&found).unwrap();

    assert!(text.contains("├─ Configuration: "), "{text}");
    assert!(text.contains("config.toml: 15 bytes"), "{text}");
    assert!(text.contains("data/system: "), "{text}");
    assert!(text.contains("├─ Workspace: 5 bytes"), "{text}");
    assert!(text.contains("├─ Media: left out"), "{text}");
    assert!(text.contains("└─ Credentials: not included"), "{text}");
    assert_eq!(value["parts"][3]["name"], "Workspace");
    assert_eq!(value["parts"][3]["bytes"], 5);

    assert!(catalog::find(&root, Path::new("missing")).is_err());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn removal_deletes_only_backups_in_the_folder_that_nothing_is_using() {
    let (root, layout) = populated("catalog-remove");
    let folder = root.join(FOLDER);
    let busy = folder.join("krabb-20261201T000000Z");
    let idle = folder.join("krabb-20261202T000000Z");

    let outside =
        std::env::temp_dir().join(format!("krabb-backup-elsewhere-{}", std::process::id()));

    let elsewhere = outside.join("krabb-mine");

    for path in [&busy, &idle, &elsewhere] {
        create(&layout, path, &CreateArgs::default(), None).unwrap();
    }

    let remove = |backup: &Path| {
        let args = catalog::RemoveArgs { backup: backup.to_path_buf(), yes: true };

        catalog::remove(&root, &args, true)
    };

    let error = remove(&elsewhere).unwrap_err();

    assert!(error.to_string().contains("is not in the backups folder"), "{error}");
    assert!(elsewhere.join(MANIFEST).is_file());

    let held = catalog::hold(&root, &busy).unwrap();
    let error = remove(Path::new("krabb-20261201T000000Z")).unwrap_err();

    assert!(error.to_string().contains("is being written or restored"), "{error}");

    let listed = catalog::listed(&root).unwrap();
    let held_one = listed.iter().find(|backup| backup.name == "krabb-20261201T000000Z").unwrap();

    assert_eq!(held_one.status, catalog::Status::Busy);
    assert_eq!(prune(&root, std::slice::from_ref(&busy)).unwrap(), Vec::<PathBuf>::new());
    assert!(busy.is_dir());

    drop(held);

    remove(Path::new("krabb-20261202T000000Z")).unwrap();
    remove(&busy).unwrap();

    assert!(!busy.exists() && !idle.exists());
    assert!(!folder.join(".krabb-20261201T000000Z.lock").exists());

    let _ = fs::remove_dir_all(root);
    let _ = fs::remove_dir_all(outside);
}

#[test]
fn untrusted_backups_cannot_reach_outside_or_drive_the_terminal() {
    let (root, layout) = populated("catalog-untrusted");
    let folder = root.join(FOLDER);
    let crafted = folder.join("krabb-crafted");

    create(&layout, &crafted, &CreateArgs::default(), None).unwrap();

    let mut manifest = verify(&crafted).unwrap();

    manifest.files[0].path = "../../outside".into();
    manifest.files[0].size = u64::MAX;
    manifest.version = "\u{1b}[31mred".into();
    write_manifest(&crafted, &manifest).unwrap();

    let backups = catalog::listed(&root).unwrap();
    let listed = backups.iter().find(|backup| backup.name == "krabb-crafted").unwrap();

    assert_eq!(listed.status, catalog::Status::Damaged);

    let (text, _) = catalog::list(&backups, &catalog::ListArgs { page: 1, page_size: 9 }).unwrap();

    assert!(!text.contains('\u{1b}'), "{text:?}");
    assert!(!catalog::show(&crafted).unwrap().0.contains('\u{1b}'));

    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_bare_name_means_the_backups_folder_only_when_a_backup_there_has_it() {
    let (root, layout) = populated("catalog-find");
    let name = "krabb-20261201T000000Z";

    // Without a backup of that name in the folder, the name is a path in the current folder.
    let error = catalog::find(&root, Path::new(name)).unwrap_err().to_string();

    assert!(error.starts_with(&format!("No backup was found at {name}.")), "{error}");

    create(&layout, &root.join(FOLDER).join(name), &CreateArgs::default(), None).unwrap();

    assert_eq!(catalog::find(&root, Path::new(name)).unwrap(), root.join(FOLDER).join(name));

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn removal_refuses_a_link_into_the_backups_folder_that_points_elsewhere() {
    let (root, layout) = populated("catalog-link");
    let outside = std::env::temp_dir().join(format!("krabb-backup-target-{}", std::process::id()));
    let link = root.join(FOLDER).join("krabb-linked");

    create(&layout, &outside, &CreateArgs::default(), None).unwrap();
    std::os::unix::fs::symlink(&outside, &link).unwrap();

    let args = catalog::RemoveArgs { backup: "krabb-linked".into(), yes: true };
    let error = catalog::remove(&root, &args, true).unwrap_err();

    assert!(error.to_string().contains("is not in the backups folder"), "{error}");
    assert!(outside.join(MANIFEST).is_file());

    let _ = fs::remove_dir_all(root);
    let _ = fs::remove_dir_all(outside);
}

/// A backup of a populated home, kept outside the homes it is restored into.
fn kept_backup(name: &str) -> PathBuf {
    let (source, layout) = populated(&format!("{name}-source"));

    let destination =
        std::env::temp_dir().join(format!("krabb-backup-{name}-kept-{}", std::process::id()));

    let _ = fs::remove_dir_all(&destination);

    create(&layout, &destination, &CreateArgs { offline: true, ..CreateArgs::default() }, None)
        .unwrap();

    let _ = fs::remove_dir_all(source);

    destination
}

async fn restore_into(layout: &Layout, backup: &Path) -> Result<(), Error> {
    restore_here(layout, &RestoreArgs { path: backup.to_path_buf(), yes: true }, true).await
}

/// The safety backup restore made of ROOT, beside the backup the home already had.
fn safety(root: &Path) -> PathBuf {
    // The folder also keeps each backup's lock file, and listing order differs between systems.
    fs::read_dir(root.join(FOLDER))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.is_dir() && path.file_name().is_some_and(|name| name != "krabb-old"))
        .unwrap()
}

#[tokio::test]
async fn restore_opens_a_home_that_krabb_cannot_open() {
    let backup = kept_backup("blocked");

    let stuck = r#"{"from":0,"to":1,"paths":[{"path":"schema.json","present":true}]}"#;

    for (label, journal, schema) in [
        ("newer", None, Some(r#"{"schema":99}"#)),
        ("damaged", Some("{"), None),
        ("stuck", Some(stuck), None),
    ] {
        let (root, layout) = populated(&format!("blocked-{label}"));

        write(&root.join("data/system/KRAB.md"), "changed");

        if let Some(journal) = journal {
            write(&root.join(".migration.json"), journal);
            fs::create_dir_all(root.join(".migration")).unwrap();
        }

        if let Some(schema) = schema {
            write(&root.join(krabb_migrations::MARKER), schema);
        }

        let blocked = crate::schema::check(&root).and_then(|()| crate::schema::migrate(&root));

        assert!(blocked.is_err(), "{label}");

        restore_into(&layout, &backup).await.unwrap();

        crate::schema::check(&root).unwrap();

        assert_eq!(krabb_migrations::version(&root).unwrap(), crate::schema::latest(), "{label}");

        assert_eq!(
            fs::read_to_string(root.join("data/system/KRAB.md")).unwrap(),
            "# Personality Instructions\n\nYou are Pinch.\n"
        );

        assert!(!root.join(".migration.json").exists() && !root.join(".migration").exists());

        let safety = safety(&root);

        assert_eq!(
            fs::read_to_string(safety.join("data/data/system/KRAB.md")).unwrap(),
            "changed",
            "{label}"
        );

        if let Some(journal) = journal {
            let kept = fs::read_to_string(safety.join("migration/.migration.json")).unwrap();

            assert_eq!(kept, journal);
            assert!(safety.join("migration/.migration").is_dir());
        }

        let _ = fs::remove_dir_all(root);
    }

    let _ = fs::remove_dir_all(backup);
}

#[tokio::test]
async fn restore_still_waits_for_a_running_daemon() {
    let backup = kept_backup("owned");
    let (root, layout) = populated("owned");

    write(&root.join("data/system/KRAB.md"), "changed");

    let _daemon = crate::owner_lock(&root).unwrap();
    let error = restore_into(&layout, &backup).await.unwrap_err().to_string();

    assert!(error.contains("krabb service stop"), "{error}");
    assert_eq!(fs::read_to_string(root.join("data/system/KRAB.md")).unwrap(), "changed");

    let _ = fs::remove_dir_all(root);
    let _ = fs::remove_dir_all(backup);
}

#[cfg(unix)]
#[tokio::test]
async fn restore_names_the_reason_the_home_could_not_be_locked() {
    let backup = kept_backup("unlockable");
    let (root, layout) = populated("unlockable");

    fs::create_dir_all(root.join("run")).unwrap();
    std::os::unix::fs::symlink(root.join("elsewhere"), root.join("run/daemon.lock")).unwrap();

    let error = restore_into(&layout, &backup).await.unwrap_err().to_string();

    assert!(error.contains("symbolic link"), "{error}");
    assert!(!error.contains("krabb service stop"), "{error}");

    let _ = fs::remove_dir_all(root);
    let _ = fs::remove_dir_all(backup);
}

#[test]
fn backup_times_and_counts_read_as_sentences() {
    let created = "2026-12-14T07:48:04.635599803Z";

    assert_eq!(catalog::moment(created), "2026-12-14 07:48:04 UTC");
    assert_eq!(catalog::moment("yesterday\n"), "yesterday ", "an unparsed time stays readable");

    assert_eq!(catalog::files(1), "1 file");
    assert_eq!(catalog::files(0), "0 files");
    assert_eq!(catalog::files(4), "4 files");
}

const SERVERS: &str = "data/plugins/mcp/servers.json";

fn servers(home: &Path) -> Value {
    serde_json::from_slice(&fs::read(home.join(SERVERS)).unwrap()).unwrap()
}

/// What restores set aside in HOME.
fn kept(home: &Path) -> Vec<String> {
    let folder = home.join(SERVERS).parent().unwrap().to_path_buf();
    let files = fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path());
    let aside = |path: &PathBuf| path.to_string_lossy().contains("before-restore");

    files.filter(aside).map(|path| fs::read_to_string(path).unwrap()).collect()
}

/// Connects an MCP server with a token, one with none, and a local program.
fn connect(home: &Path, token: &str) {
    let servers = json!({"servers": [
        {"name": "docs", "transport": "http", "url": "https://docs.test/mcp", "token": token,
            "tools": []},
        {"name": "open", "transport": "http", "url": "https://open.test/mcp", "tools": []},
        {"name": "files", "transport": "stdio", "command": "files", "args": ["a"], "tools": []},
    ]});

    let path = home.join(SERVERS);

    krabb_file::save(&path, serde_json::to_vec(&servers).unwrap()).unwrap();
}

#[test]
fn mcp_tokens_stay_out_of_backups_and_come_back_only_where_they_still_are() {
    let (root, layout) = populated("mcp");
    let destination = root.join("backups/krabb-now");

    connect(&root, "mcp-secret");

    for offline in [false, true] {
        let _ = fs::remove_dir_all(&destination);
        let args = CreateArgs { offline, ..CreateArgs::default() };

        create(&layout, &destination, &args, None).unwrap();

        let copied = fs::read_to_string(destination.join("data").join(SERVERS)).unwrap();

        assert!(!copied.contains("mcp-secret"), "{copied}");
        assert!(copied.contains("https://docs.test/mcp") && copied.contains("files"), "{copied}");
    }

    let verified = verify(&destination).unwrap();

    // The same machine has the token still, even a newer one.
    connect(&root, "mcp-newer");
    restore(&layout, &destination, &verified, None).unwrap();

    assert_eq!(servers(&root)["servers"][0]["token"], "mcp-newer");
    assert!(tokens::missing(&root).is_empty());

    let (fresh, fresh_layout) = home("mcp-fresh");

    restore(&fresh_layout, &destination, &verified, None).unwrap();

    assert_eq!(servers(&fresh)["servers"][0].get("token"), None);
    assert_eq!(tokens::missing(&fresh), ["docs"]);

    let (text, value) = restored(&verified, None, &[], (&tokens::missing(&fresh), None));

    assert!(text.contains("so these need theirs again: docs.\nRemove each with"), "{text}");
    assert_eq!(value["tokens"], json!(["docs"]));

    let _ = fs::remove_dir_all(root);
    let _ = fs::remove_dir_all(fresh);
}

#[test]
fn a_token_never_moves_to_a_server_with_another_address() {
    let (root, layout) = populated("mcp-address");
    let destination = root.join("backups/krabb-now");

    connect(&root, "mcp-secret");
    create(&layout, &destination, &CreateArgs::default(), None).unwrap();

    let moved = fs::read_to_string(root.join(SERVERS)).unwrap().replace("docs.test", "new.test");

    krabb_file::save(root.join(SERVERS), moved).unwrap();
    restore(&layout, &destination, &verify(&destination).unwrap(), None).unwrap();

    assert_eq!(servers(&root)["servers"][0]["url"], "https://docs.test/mcp");
    assert_eq!(tokens::missing(&root), ["docs"]);
    assert_eq!(kept(&root).len(), 1);
    assert!(kept(&root)[0].contains("mcp-secret"));

    let _ = fs::remove_dir_all(root);
}

#[test]
fn an_older_backup_brings_the_mcp_tokens_it_holds() {
    let (root, layout) = populated("mcp-older");
    let destination = root.join("backups/krabb-now");

    connect(&root, "mcp-secret");

    let mut manifest = create(&layout, &destination, &CreateArgs::default(), None).unwrap();
    let name = format!("data/{SERVERS}");

    // Backups made up to 0.1.4 copied the file like any other.
    manifest.files.retain(|entry| entry.path != name);
    copy_file(&root.join(SERVERS), &destination, &name, &mut manifest.files).unwrap();
    write_manifest(&destination, &manifest).unwrap();

    let verified = verify(&destination).unwrap();

    fs::remove_file(root.join(SERVERS)).unwrap();
    restore(&layout, &destination, &verified, None).unwrap();

    assert_eq!(servers(&root)["servers"][0]["token"], "mcp-secret");

    // A token replaced since then is the one that works.
    connect(&root, "mcp-newer");
    restore(&layout, &destination, &verified, None).unwrap();

    assert_eq!(servers(&root)["servers"][0]["token"], "mcp-newer");
    assert!(kept(&root).is_empty());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn mcp_servers_that_cannot_be_read_stay_out_and_are_named() {
    let (root, layout) = populated("mcp-broken");

    for (index, broken) in [
        r#"{"servers": [{"token": "mcp-secret""#,
        r#"["mcp-secret"]"#,
        r#"{"servers": ["mcp-secret"]}"#,
    ]
    .iter()
    .enumerate()
    {
        let destination = root.join(format!("backups/krabb-{index}"));

        krabb_file::save(root.join(SERVERS), broken).unwrap();

        let manifest = create(&layout, &destination, &CreateArgs::default(), None).unwrap();

        assert!(!destination.join("data").join(SERVERS).exists());
        assert!(manifest.left_out.iter().any(|left| Path::new(left) == Path::new(SERVERS)));

        // The restore has no copy to bring, so the file here stays.
        restore(&layout, &destination, &verify(&destination).unwrap(), None).unwrap();

        assert_eq!(fs::read_to_string(root.join(SERVERS)).unwrap(), *broken);
    }

    let _ = fs::remove_dir_all(root);
}

#[test]
fn leftovers_beside_the_mcp_servers_stay_out_of_backups_and_in_the_home() {
    let (root, layout) = populated("mcp-leftovers");
    let destination = root.join("backups/krabb-now");
    let folder = root.join("data/plugins/mcp");

    connect(&root, "mcp-secret");

    // An interrupted save, an editor's copy, and other spellings hold the same token.
    let names =
        [".servers.json.tmp-1", ".servers.json.backup-1", "servers.json~", "Servers.JSON.bak"];

    for name in names {
        write(&folder.join(name), "mcp-secret");
    }

    write(&folder.join("notes.json"), "{}");

    let manifest = create(&layout, &destination, &CreateArgs::default(), None).unwrap();
    let copied = fs::read_dir(destination.join("data/data/plugins/mcp")).unwrap();

    assert_eq!(copied.count(), 2);
    assert_eq!(manifest.left_out.iter().filter(|path| path.contains("ervers")).count(), 4);

    restore(&layout, &destination, &verify(&destination).unwrap(), None).unwrap();

    assert!(names.iter().all(|name| folder.join(name).exists()));

    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_restore_sets_aside_mcp_servers_it_would_lose() {
    let (root, layout) = populated("mcp-aside");
    let without = root.join("backups/krabb-without");
    let with = root.join("backups/krabb-with");

    create(&layout, &without, &CreateArgs::default(), None).unwrap();
    connect(&root, "mcp-secret");
    create(&layout, &with, &CreateArgs::default(), None).unwrap();

    // The backup is older than the server.
    let aside = restore(&layout, &without, &verify(&without).unwrap(), None).unwrap().unwrap();

    assert!(!root.join(SERVERS).exists());
    assert!(fs::read_to_string(&aside).unwrap().contains("mcp-secret"));

    let (text, _) = restored(&verify(&without).unwrap(), None, &[], (&[], Some(&aside)));

    assert!(text.contains(&format!("so they are kept in {}.", aside.display())), "{text}");

    // A slip of the hand in the file must not cost the tokens in it either.
    fs::remove_file(aside).unwrap();
    write(&root.join(SERVERS), r#"{"servers": [{"token": "mcp-secret"},]}"#);
    restore(&layout, &with, &verify(&with).unwrap(), None).unwrap();

    assert_eq!(tokens::missing(&root), ["docs"]);
    assert!(kept(&root)[0].contains("mcp-secret"));

    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_restore_changes_nothing_in_an_older_backup() {
    let (root, layout) = populated("mcp-journal");
    let destination = root.join("backups/krabb-now");

    connect(&root, "mcp-secret");

    let mut manifest = create(&layout, &destination, &CreateArgs::default(), None).unwrap();

    // Backups made up to 0.1.4 copied what an interrupted save left, too.
    let leftover = root.join("data/plugins/mcp/.servers.json.tmp-1");
    let name = "data/data/plugins/mcp/.servers.json.tmp-1";

    write(&leftover, "{}");
    copy_file(&leftover, &destination, name, &mut manifest.files).unwrap();
    write_manifest(&destination, &manifest).unwrap();

    for _ in 0..2 {
        restore(&layout, &destination, &verify(&destination).unwrap(), None).unwrap();
    }

    verify(&destination).unwrap();

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn a_linked_file_of_mcp_servers_is_set_aside_and_never_written_through() {
    let (root, layout) = populated("mcp-link");
    let destination = root.join("backups/krabb-now");
    let elsewhere = root.with_extension("servers");

    connect(&root, "mcp-secret");
    create(&layout, &destination, &CreateArgs::default(), None).unwrap();

    fs::rename(root.join(SERVERS), &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, root.join(SERVERS)).unwrap();

    let before = fs::read_to_string(&elsewhere).unwrap();
    let aside = restore(&layout, &destination, &verify(&destination).unwrap(), None).unwrap();

    assert_eq!(fs::read_to_string(&elsewhere).unwrap(), before);
    assert_eq!(fs::read_link(aside.unwrap()).unwrap(), elsewhere);
    assert_eq!(tokens::missing(&root), ["docs"]);

    let _ = fs::remove_file(elsewhere);
    let _ = fs::remove_dir_all(root);
}
