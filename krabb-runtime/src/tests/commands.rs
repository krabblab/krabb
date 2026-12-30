use super::*;

#[tokio::test]
async fn main_reports_success_and_failure() {
    assert_eq!(
        super::super::main_with(Cli {
            json: false,
            debug: false,
            verbose: false,
            version_flag: None,
            help: None,
            command: Command::Version(Output { json: false }),
        })
        .await,
        std::process::ExitCode::SUCCESS
    );

    assert_eq!(
        super::super::main_with(Cli {
            json: false,
            debug: false,
            verbose: false,
            version_flag: None,
            help: None,
            command: Command::External(Vec::new())
        })
        .await,
        std::process::ExitCode::FAILURE
    );
}

#[cfg(unix)]
#[test]
fn secure_files_are_private() {
    use std::os::unix::fs::PermissionsExt;

    let path = std::env::temp_dir().join(format!("krabb-secure-{}", std::process::id()));

    super::super::secure(&path, b"secret").unwrap();

    assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);

    let _ = std::fs::remove_file(path);
}

#[tokio::test]
async fn runs_non_interactive_commands() {
    for command in [Command::Version(Output { json: true }), Command::Status(Output { json: true })]
    {
        let result = super::super::run(Cli {
            json: false,
            debug: false,
            verbose: false,
            version_flag: None,
            help: None,
            command,
        })
        .await;
        result.unwrap();
    }

    let root = test_root("doctor-command");

    super::super::doctor_at(&root, false, false, None).unwrap();
}

#[tokio::test]
async fn manages_local_sessions_and_plugins() {
    let root = test_root("host");
    let memory_binary = super::super::plugin_name("memory");
    let _ = fs::remove_dir_all(&root);

    local_session(SessionCommand::List(super::super::ListOutput { page: 1, json: false }), &root)
        .unwrap();

    local_session(
        SessionCommand::New(SessionNew { id: "main".into(), model: Some("test".into()) }),
        &root,
    )
    .unwrap();

    local_session(SessionCommand::List(super::super::ListOutput { page: 1, json: false }), &root)
        .unwrap();

    local_session(SessionCommand::List(super::super::ListOutput { page: 1, json: true }), &root)
        .unwrap();

    local_session(
        SessionCommand::Show(crate::cli::SessionShow { id: "main".into(), message: None }),
        &root,
    )
    .unwrap();

    local_session(
        SessionCommand::Fork(Fork { source: "main".into(), target: "copy".into() }),
        &root,
    )
    .unwrap();

    local_session(
        SessionCommand::Model(SessionModel { id: "copy".into(), model: "next".into() }),
        &root,
    )
    .unwrap();

    local_session(SessionCommand::Cancel(crate::cli::SessionId { id: "copy".into() }), &root)
        .unwrap();

    super::super::init_at(&root).unwrap();

    super::super::init_at(&root).unwrap();
    fs::create_dir_all(root.join("plugins/memory/bin")).unwrap();

    write_test_plugin(
        &root.join("plugins/memory/bin").join(&memory_binary),
        "memory",
        "memory",
        "0.1.0",
    );

    assert!(super::super::binary_at("memory", &root).is_some());
    assert!(super::super::binary_at("missing", &root).is_none());
    assert!(super::super::binary_at("../escape", &root).is_none());
    assert_eq!(super::super::installed_at(&root), vec!["memory"]);
    assert!(super::super::installed_at(&root.join("missing")).is_empty());

    let plugin_root = root.join("source");

    fs::create_dir_all(plugin_root.join("bin")).unwrap();

    fs::write(
            plugin_root.join("krabb-plugin.toml"),
            "id = 'memory'\nversion = '0.1.0'\nprotocol = { major = 0, minor = 1 }\ncapabilities = ['memory']\n",
        )
        .unwrap();

    write_test_plugin(&plugin_root.join("bin").join(&memory_binary), "memory", "memory", "0.1.0");

    let source = Source {
        id: "memory".into(),
        source: Some(plugin_root.display().to_string()),
        revision: None,
        version: None,
        yes: true,
    };

    super::super::link_at(source, true, &root).unwrap();

    assert_eq!(super::super::installed_at(&root), vec!["memory"]);

    assert!(
        super::super::link_at(
            Source {
                id: "memory".into(),
                source: Some(root.join("plugins/memory").display().to_string()),
                revision: None,
                version: None,
                yes: true,
            },
            true,
            &root,
        )
        .is_err()
    );

    #[cfg(unix)]

    assert!(
        fs::symlink_metadata(root.join("plugins/memory/bin").join(&memory_binary))
            .unwrap()
            .file_type()
            .is_symlink()
    );

    super::super::list_at(&root, None, 1, true).unwrap();
    super::super::list_at(&root, None, 1, false).unwrap();

    let lock = super::super::load_lock_at(&root).unwrap();

    assert!(lock.plugins.contains_key("memory"));
    assert_eq!(lock.plugins["memory"].hash.len(), 64);
    assert!(!lock.plugins["memory"].revision.is_empty());

    fs::write(
            plugin_root.join("krabb-plugin.toml"),
            "id = 'memory'\nversion = '0.2.0'\nprotocol = { major = 0, minor = 1 }\ncapabilities = ['memory']\n",
        )
        .unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let mut permissions =
            fs::metadata(plugin_root.join("bin").join(&memory_binary)).unwrap().permissions();
        permissions.set_mode(0o700);
        fs::set_permissions(plugin_root.join("bin").join(&memory_binary), permissions).unwrap();
    }

    write_test_plugin(&plugin_root.join("bin").join(&memory_binary), "memory", "memory", "0.2.0");

    update_at(&root, true, false).unwrap();

    assert_eq!(read_manifest(&root.join("plugins/memory")).unwrap().version, "0.2.0");

    fs::write(
        plugin_root.join("krabb-plugin.toml"),
        "id = 'memory'\nversion = '0.3.0'\ncapabilities = ['memory']\npermissions = ['network']\n",
    )
    .unwrap();

    assert!(update_at(&root, true, false).is_err());
    assert_eq!(read_manifest(&root.join("plugins/memory")).unwrap().version, "0.2.0");

    fs::write(
            plugin_root.join("krabb-plugin.toml"),
            "id = 'memory'\nversion = '0.2.0'\nprotocol = { major = 0, minor = 1 }\ncapabilities = ['memory']\n",
        )
        .unwrap();

    assert!(
        super::super::link_at(
            Source {
                id: "memory".into(),
                source: Some(plugin_root.display().to_string()),
                revision: None,
                version: None,
                yes: false
            },
            true,
            &root,
        )
        .is_err()
    );

    assert!(
        super::super::link_at(
            Source { id: "bad_id".into(), source: None, revision: None, version: None, yes: true },
            false,
            &root,
        )
        .is_err()
    );

    fs::write(
            plugin_root.join("krabb-plugin.toml"),
            "id = 'memory'\nversion = '0.1.0'\nprotocol = { major = 1, minor = 0 }\ncapabilities = ['memory']\n",
        )
        .unwrap();

    assert!(
        super::super::link_at(
            Source {
                id: "memory".into(),
                source: Some(plugin_root.display().to_string()),
                revision: None,
                version: None,
                yes: true,
            },
            true,
            &root,
        )
        .is_err()
    );

    fs::remove_file(plugin_root.join("bin").join(&memory_binary)).unwrap();

    assert!(
        super::super::link_at(
            Source {
                id: "memory".into(),
                source: Some(plugin_root.display().to_string()),
                revision: None,
                version: None,
                yes: true,
            },
            true,
            &root,
        )
        .is_err()
    );

    assert!(update_at(&root, false, false).is_err());

    super::super::remove_at(super::super::PluginRemove { id: "memory".into(), yes: true }, &root)
        .unwrap();

    assert!(super::super::installed_at(&root).is_empty());

    super::super::list_at(&root, None, 1, false).unwrap();

    assert!(
        super::super::remove_at(
            super::super::PluginRemove { id: "missing".into(), yes: false },
            &root
        )
        .is_err()
    );

    assert!(
        super::super::remove_at(
            super::super::PluginRemove { id: "missing".into(), yes: true },
            &root
        )
        .is_err()
    );

    assert!(
        super::super::plugin(
            super::super::PluginCommand::Install(super::super::PluginInstall {
                ids: vec!["bad_id".into()],
                source: None,
                revision: None,
                link: false,
                unstable: false,
                yes: true,
                quiet: false,
            }),
            false,
        )
        .await
        .is_err()
    );

    assert!(
        super::super::remove(super::super::PluginRemove { id: "bad_id".into(), yes: true })
            .is_err()
    );

    local_session(SessionCommand::List(super::super::ListOutput { page: 1, json: false }), &root)
        .unwrap();

    let _ = fs::remove_dir_all(root);
}

#[test]
fn missing_local_sources_are_not_treated_as_remote_git_urls() {
    let root = test_root("missing-local-source");

    for source in [
        root.join("missing.git").display().to_string(),
        format!("file://{}", root.join("missing").display()),
        format!("./missing-plugin-source-{}/plugin", super::super::now()),
        format!("../missing-plugin-source-{}/plugin", super::super::now()),
    ] {
        let error = resolve(&source, None).err().unwrap().to_string();

        assert!(error.contains("Local plugin source"), "{error}");
        assert!(error.contains("reinstall the plugin with --yes"), "{error}");
        assert!(!error.contains("Git URL"), "{error}");
    }

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn moved_linked_sources_can_be_reinstalled_without_resetting_configuration() {
    let root = test_root("moved-plugin-source");
    let source = root.join("source");
    let moved = root.join("moved");
    let binary = source.join("bin/krabb-plugin-memory");

    fs::create_dir_all(source.join("bin")).unwrap();

    fs::write(
            source.join("krabb-plugin.toml"),
            "id = 'memory'\nversion = '0.1.0'\ncapabilities = ['memory']\n\n[protocol]\nmajor = 0\nminor = 1\n",
        )
        .unwrap();

    write_test_plugin(&binary, "memory", "memory", "0.1.0");
    super::super::init_at(&root).unwrap();

    let config = super::super::load_config_text(&root).unwrap();

    let install = |path: &Path| {
        super::super::link_at(
            Source {
                id: "memory".into(),
                source: Some(path.display().to_string()),
                revision: None,
                version: None,
                yes: true,
            },
            true,
            &root,
        )
        .unwrap();
    };

    install(&source);
    fs::rename(&source, &moved).unwrap();

    assert!(super::super::binary_at("memory", &root).is_none());

    let lock = super::super::load_lock_at(&root).unwrap();

    let error = super::super::inspect_update(&root, "memory", &lock.plugins["memory"])
        .err()
        .unwrap()
        .to_string();

    assert!(error.contains("Local plugin source"));
    assert!(!super::super::preview_updates_at(&root, false).unwrap());

    install(&moved);

    let binary = super::super::binary_at("memory", &root).unwrap();
    let lock = super::super::load_lock_at(&root).unwrap();

    assert_eq!(lock.plugins["memory"].source, moved.canonicalize().unwrap().display().to_string());

    assert!(lock.plugins["memory"].linked);
    assert_eq!(super::super::load_config_text(&root).unwrap(), config);
    assert!(super::super::verify_plugin_integrity(&root, "memory", &binary).is_ok());
    assert!(!super::super::preview_updates_at(&root, false).unwrap());

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn linked_plugin_integrity_survives_source_relocation() {
    let root = test_root("linked-plugin-relocation");

    for (id, legacy, current) in
        [("telegram", "messaging/telegram", "channels/telegram"), ("tui", "tui", "clients/tui")]
    {
        let source = root.join("krabb-plugins").join(legacy);
        let relocated = root.join("krabb-plugins").join(current);
        let binary = root.join("target/debug").join(super::super::plugin_name(id));
        let installed = root.join("plugins").join(id);

        fs::create_dir_all(&source).unwrap();
        fs::create_dir_all(binary.parent().unwrap()).unwrap();
        fs::create_dir_all(installed.join("bin")).unwrap();
        fs::create_dir_all(relocated.parent().unwrap()).unwrap();
        fs::write(&binary, "binary").unwrap();
        fs::write(source.join("krabb-plugin.toml"), "manifest").unwrap();
        fs::write(installed.join("krabb-plugin.toml"), "manifest").unwrap();

        let link = installed.join("bin").join(super::super::plugin_name(id));
        let entry: super::super::Entry = serde_json::from_value(serde_json::json!({
            "source": source.display().to_string(),
            "default": true,
            "linked": true,
            "version": "0.1.0",
            "protocol": {"major": 0, "minor": 1},
            "capabilities": []
        }))
        .unwrap();

        super::super::link_binary(&binary, &link).unwrap();
        fs::rename(&source, &relocated).unwrap();
        super::super::verify_plugin_binary(id, &entry, &installed.join("krabb-plugin.toml"), &link)
            .unwrap();
        fs::write(relocated.join("krabb-plugin.toml"), "changed").unwrap();

        assert!(
            super::super::verify_plugin_binary(
                id,
                &entry,
                &installed.join("krabb-plugin.toml"),
                &link
            )
            .is_err()
        );
    }

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn linked_plugin_binary_rebuilds_keep_passing_integrity_checks() {
    let root = test_root("linked-plugin-rebuild");
    let source = root.join("source");
    let binary = source.join("bin/krabb-plugin-memory");
    let manifest = source.join("krabb-plugin.toml");

    fs::create_dir_all(source.join("bin")).unwrap();

    fs::write(
            &manifest,
            "id = 'memory'\nversion = '0.1.0'\ncapabilities = ['memory']\n\n[protocol]\nmajor = 0\nminor = 1\n",
        )
        .unwrap();

    write_test_plugin(&binary, "memory", "memory", "0.1.0");

    super::super::init_at(&root).unwrap();

    super::super::link_at(
        Source {
            id: "memory".into(),
            source: Some(source.display().to_string()),
            revision: None,
            version: None,
            yes: true,
        },
        true,
        &root,
    )
    .unwrap();

    let installed = super::super::binary_at("memory", &root).unwrap();

    assert!(super::super::verify_plugin_integrity(&root, "memory", &installed).is_ok());

    use std::io::Write;

    let mut rebuilt = fs::OpenOptions::new().append(true).open(&binary).unwrap();

    rebuilt.write_all(b"# rebuilt\n").unwrap();
    rebuilt.flush().unwrap();

    assert!(super::super::verify_plugin_integrity(&root, "memory", &installed).is_ok());

    fs::write(&manifest, "id = 'memory'\nversion = '0.2.0'\n").unwrap();

    assert!(super::super::verify_plugin_integrity(&root, "memory", &installed).is_err());

    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn covers_offline_delivery_and_krabbfile_commands() {
    let root = test_root("offline-delivery");
    let _ = fs::remove_dir_all(&root);

    super::super::init_at(&root).unwrap();

    let mut store =
        super::super::state::Store::load(root.join("data/sessions/index.json")).unwrap();

    store.create("main", "test").unwrap();

    store
        .reply(
            "main",
            Message {
                id: "message".into(),
                session: "main".into(),
                role: Role::User,
                sender: None,
                content: vec![Content::Text { text: "hello".into() }],
            },
            "delivery",
            "telegram",
            "chat",
            None,
            "reply",
        )
        .unwrap();

    store.uncertain("delivery", "interrupted").unwrap();

    delivery_at(DeliveryCommand::List(super::super::ListOutput { page: 1, json: false }), &root)
        .await
        .unwrap();

    delivery_at(DeliveryCommand::List(super::super::ListOutput { page: 1, json: true }), &root)
        .await
        .unwrap();

    assert!(
        super::super::delivery_at_json(
            DeliveryCommand::Retry(Name { id: "delivery".into(), yes: false }),
            &root,
            true,
        )
        .await
        .is_err()
    );

    delivery_at(DeliveryCommand::Retry(Name { id: "delivery".into(), yes: true }), &root)
        .await
        .unwrap();

    assert!(
        delivery_at(
            DeliveryCommand::Drop(super::super::delivery::Drop {
                id: Some("missing".into()),
                yes: true,
                ..Default::default()
            }),
            &root
        )
        .await
        .is_err()
    );

    delivery_at(
        DeliveryCommand::Drop(super::super::delivery::Drop {
            id: Some("delivery".into()),
            yes: true,
            ..Default::default()
        }),
        &root,
    )
    .await
    .unwrap();

    let krabbfile = root.join("Krabbfile");

    export_krabbfile_at(
        KrabbfileExport { destination: None, path: Some(krabbfile.clone()), force: false },
        &root,
    )
    .unwrap();

    assert!(
        export_krabbfile_at(
            KrabbfileExport { destination: None, path: Some(krabbfile.clone()), force: false },
            &root,
        )
        .is_err()
    );

    export_krabbfile_at(
        KrabbfileExport { destination: None, path: Some(krabbfile.clone()), force: true },
        &root,
    )
    .unwrap();

    let export_dir = root.join("export");

    fs::create_dir_all(&export_dir).unwrap();

    export_krabbfile_at(
        KrabbfileExport { destination: Some(export_dir.clone()), path: None, force: false },
        &root,
    )
    .unwrap();

    assert!(export_dir.join("Krabbfile").is_file());

    // The own export has nothing to ask about.
    let other = root.join("other-krabbfile");

    fs::write(&other, "version = \"0.1\"\nplugins = []\n\n[config]\nname = \"Other\"\n").unwrap();

    let error = super::super::import_krabbfile_at_mode(
        KrabbfileImport { path: Some(other), yes: false, force: true },
        &root,
        true,
    )
    .await
    .unwrap_err()
    .to_string();

    assert!(error.contains("Use --yes to continue without a prompt."));

    let missing = root.join("missing-krabbfile");

    let error = import_krabbfile_at(
        KrabbfileImport { path: Some(missing.clone()), yes: true, force: false },
        &root,
    )
    .await
    .unwrap_err()
    .to_string();

    assert!(error.contains("Krabbfile not found"));
    assert!(error.contains(&missing.display().to_string()));

    let invalid = root.join("invalid-krabbfile");

    fs::write(&invalid, "version = [\n").unwrap();

    let error = import_krabbfile_at(
        KrabbfileImport { path: Some(invalid.clone()), yes: true, force: false },
        &root,
    )
    .await
    .unwrap_err()
    .to_string();

    assert!(error.contains("Krabbfile at"));
    assert!(error.contains("is invalid at line 1, column"));

    import_krabbfile_at(
        KrabbfileImport { path: Some(root.join("Krabbfile")), yes: true, force: true },
        &root,
    )
    .await
    .unwrap();

    let _ = fs::remove_dir_all(root);
}
