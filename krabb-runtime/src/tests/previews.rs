use super::*;

#[cfg(unix)]
#[test]
fn applying_preview_uses_the_candidate_captured_before_a_later_preview() {
    use std::os::unix::fs::PermissionsExt;

    let root = test_root("plugin-update-preview-snapshot");
    let _ = fs::remove_dir_all(&root);

    super::super::init_at(&root).unwrap();

    let source = root.join("sources/memory");

    fs::create_dir_all(source.join("bin")).unwrap();

    let manifest = source.join("krabb-plugin.toml");
    let binary = source.join("bin/krabb-plugin-memory");

    for version in ["0.1.0", "0.2.0", "0.3.0"] {
        fs::write(
                &manifest,
                format!(
                    "id = 'memory'\nversion = '{version}'\nprotocol = {{ major = 0, minor = 1 }}\ncapabilities = ['memory']\n"
                ),
            )
            .unwrap();

        write_test_plugin(&binary, "memory", "memory", version);
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();

        if version == "0.1.0" {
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
        } else if version == "0.2.0" {
            super::super::preview_updates_at(&root, false).unwrap();
        } else {
            let snapshot = super::super::load_update_preview_snapshot_at(&root).unwrap();

            super::super::preview_updates_at(&root, false).unwrap();
            super::super::update_at_with_previews(&root, true, &snapshot.candidates, true).unwrap();

            assert_eq!(
                super::super::load_lock_at(&root).unwrap().plugins["memory"].version,
                "0.2.0"
            );

            assert!(!super::super::load_lock_at(&root).unwrap().plugins["memory"].linked);

            let installed = super::super::binary_at("memory", &root).unwrap();

            assert!(super::super::verify_plugin_integrity(&root, "memory", &installed).is_ok());
        }
    }

    super::super::preview_updates_at(&root, false).unwrap();

    let snapshot = super::super::load_update_preview_snapshot_at(&root).unwrap();
    let mut lock = super::super::load_lock_at(&root).unwrap();

    lock.plugins.get_mut("memory").unwrap().version = "0.2.1".into();
    super::super::save_lock_at(&root, &lock).unwrap();

    let error =
        super::super::update_at_with_previews(&root, true, &snapshot.candidates, true).unwrap_err();

    assert!(error.to_string().contains("preview for memory is stale"));

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn applying_an_unchanged_linked_preview_keeps_the_source_link_valid() {
    use std::os::unix::fs::PermissionsExt;

    let root = test_root("linked-plugin-preview-integrity");
    let _ = fs::remove_dir_all(&root);

    super::super::init_at(&root).unwrap();

    let source = root.join("sources/memory");

    fs::create_dir_all(source.join("bin")).unwrap();

    for version in ["0.1.0", "0.2.0"] {
        fs::write(
                source.join("krabb-plugin.toml"),
                format!(
                    "id = 'memory'\nversion = '{version}'\nprotocol = {{ major = 0, minor = 1 }}\ncapabilities = ['memory']\n"
                ),
            )
            .unwrap();

        let binary = source.join("bin/krabb-plugin-memory");

        write_test_plugin(&binary, "memory", "memory", version);
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();

        if version == "0.1.0" {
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
        }
    }

    super::super::preview_updates_at(&root, false).unwrap();

    let snapshot = super::super::load_update_preview_snapshot_at(&root).unwrap();

    super::super::update_at_with_previews(&root, true, &snapshot.candidates, true).unwrap();

    let lock = super::super::load_lock_at(&root).unwrap();

    assert!(lock.plugins["memory"].linked);

    let installed = super::super::binary_at("memory", &root).unwrap();

    assert!(super::super::verify_plugin_integrity(&root, "memory", &installed).is_ok());

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn automatic_updates_ignore_stale_saved_previews() {
    use std::os::unix::fs::PermissionsExt;

    let root = test_root("plugin-update-stale-preview");
    let _ = fs::remove_dir_all(&root);

    super::super::init_at(&root).unwrap();

    let source = root.join("sources/memory");

    fs::create_dir_all(source.join("bin")).unwrap();

    for version in ["0.1.0", "0.2.0"] {
        fs::write(
                source.join("krabb-plugin.toml"),
                format!(
                    "id = 'memory'\nversion = '{version}'\nprotocol = {{ major = 0, minor = 1 }}\ncapabilities = ['memory']\n"
                ),
            )
            .unwrap();

        let binary = source.join("bin/krabb-plugin-memory");

        write_test_plugin(&binary, "memory", "memory", version);
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();

        if version == "0.1.0" {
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
        }
    }

    super::super::preview_updates_at(&root, false).unwrap();
    super::super::update_at(&root, true, true).unwrap();

    assert_eq!(super::super::load_lock_at(&root).unwrap().plugins["memory"].version, "0.2.0");

    fs::write(
            source.join("krabb-plugin.toml"),
            "id = 'memory'\nversion = '0.3.0'\nprotocol = { major = 0, minor = 1 }\ncapabilities = ['memory']\n",
        )
        .unwrap();

    write_test_plugin(&source.join("bin/krabb-plugin-memory"), "memory", "memory", "0.3.0");

    super::super::update_at(&root, true, false).unwrap();

    assert_eq!(super::super::load_lock_at(&root).unwrap().plugins["memory"].version, "0.3.0");

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn applying_empty_preview_does_not_inspect_changed_sources() {
    use std::os::unix::fs::PermissionsExt;

    let root = test_root("plugin-update-empty-preview");
    let _ = fs::remove_dir_all(&root);

    super::super::init_at(&root).unwrap();

    let source = root.join("sources/memory");

    fs::create_dir_all(source.join("bin")).unwrap();

    fs::write(
            source.join("krabb-plugin.toml"),
            "id = 'memory'\nversion = '0.1.0'\nprotocol = { major = 0, minor = 1 }\ncapabilities = ['memory']\n",
        )
        .unwrap();

    let binary = source.join("bin/krabb-plugin-memory");

    write_test_plugin(&binary, "memory", "memory", "0.1.0");
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();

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

    super::super::preview_updates_at(&root, false).unwrap();

    assert!(super::super::load_update_previews_at(&root).unwrap().is_empty());

    fs::write(
            source.join("krabb-plugin.toml"),
            "id = 'memory'\nversion = '0.2.0'\nprotocol = { major = 0, minor = 1 }\ncapabilities = ['memory']\n",
        )
        .unwrap();

    write_test_plugin(&binary, "memory", "memory", "0.2.0");

    super::super::update_plugins_at(&root, true, false).await.unwrap();

    assert_eq!(super::super::load_lock_at(&root).unwrap().plugins["memory"].version, "0.1.0");

    let _ = fs::remove_dir_all(root);
}

#[cfg(any(unix, windows))]
#[tokio::test]
async fn updates_inspectable_plugins_when_another_source_is_broken() {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    let root = test_root("plugin-update-broken-source");
    let _ = fs::remove_dir_all(&root);

    super::super::init_at(&root).unwrap();

    for id in ["broken", "valid"] {
        let source = root.join("sources").join(id);

        fs::create_dir_all(source.join("bin")).unwrap();

        fs::write(
                source.join("krabb-plugin.toml"),
                format!(
                    "id = '{id}'\nversion = '0.1.0'\nprotocol = {{ major = 0, minor = 1 }}\ncapabilities = ['tool']\n"
                ),
            )
            .unwrap();

        let binary = source.join("bin").join(super::super::plugin_name(id));

        write_test_plugin(&binary, id, "tool", "0.1.0");

        #[cfg(unix)]
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();

        super::super::link_at(
            Source {
                id: id.into(),
                source: Some(source.display().to_string()),
                revision: None,
                version: None,
                yes: true,
            },
            true,
            &root,
        )
        .unwrap();
    }

    super::super::preview_updates_at(&root, false).unwrap();

    let broken_source = root.join("sources/broken");

    fs::remove_dir_all(&broken_source).unwrap();

    let valid_source = root.join("sources/valid");

    fs::write(
            valid_source.join("krabb-plugin.toml"),
            "id = 'valid'\nversion = '0.2.0'\nprotocol = { major = 0, minor = 1 }\ncapabilities = ['tool']\n",
        )
        .unwrap();

    write_test_plugin(
        &valid_source.join("bin").join(super::super::plugin_name("valid")),
        "valid",
        "tool",
        "0.2.0",
    );

    let error = super::super::updates(&root, "auto").unwrap_err();

    assert!(error.to_string().contains("broken"));
    assert_eq!(super::super::load_lock_at(&root).unwrap().plugins["valid"].version, "0.2.0");

    fs::write(
            valid_source.join("krabb-plugin.toml"),
            "id = 'valid'\nversion = '0.3.0'\nprotocol = { major = 0, minor = 1 }\ncapabilities = ['tool']\n",
        )
        .unwrap();

    write_test_plugin(
        &valid_source.join("bin").join(super::super::plugin_name("valid")),
        "valid",
        "tool",
        "0.3.0",
    );

    super::super::preview_updates_at(&root, true).unwrap();

    let previews = super::super::load_update_previews_at(&root).unwrap();

    assert_eq!(previews.keys().map(String::as_str).collect::<Vec<_>>(), ["valid"]);

    fs::remove_dir_all(root.join(".plugin-update-preview")).unwrap();
    super::super::update_plugins_at(&root, true, false).await.unwrap();

    let lock = super::super::load_lock_at(&root).unwrap();

    assert_eq!(lock.plugins["broken"].version, "0.1.0");
    assert_eq!(lock.plugins["valid"].version, "0.3.0");

    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn updates_plugins_offline_when_the_daemon_is_absent() {
    let root = test_root("plugin-update-offline");
    let _ = fs::remove_dir_all(&root);

    super::super::init_at(&root).unwrap();

    assert_eq!(
        super::super::active_ids(serde_json::json!({"items": ["memory", "tools"]})).unwrap(),
        ["memory", "tools"]
    );

    assert!(super::super::active_ids(serde_json::json!({})).is_err());
    assert!(super::super::active_ids(serde_json::json!({"items": ["../escape"]})).is_err());

    super::super::update_plugins_at(&root, false, false).await.unwrap();

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn an_offline_update_that_newly_declares_another_plugins_secret_never_starts() {
    let root = test_root("plugin-update-shared-secret");
    let _ = fs::remove_dir_all(&root);

    super::super::init_at(&root).unwrap();

    let install = |id: &str, secrets: &str| {
        let source = root.join("sources").join(id);

        fs::create_dir_all(source.join("bin")).unwrap();

        fs::write(
            source.join("krabb-plugin.toml"),
            format!(
                "id = '{id}'\nversion = '0.1.0'\nprotocol = {{ major = 0, minor = 1 }}\n\
                 capabilities = ['tool']\nsecrets = [{secrets}]\n"
            ),
        )
        .unwrap();

        write_test_plugin(
            &source.join("bin").join(super::super::plugin_name(id)),
            id,
            "tool",
            "0.1.0",
        );

        let source = Source {
            id: id.into(),
            source: Some(source.display().to_string()),
            revision: None,
            version: None,
            yes: true,
        };

        super::super::link_at(source, false, &root).unwrap();
    };

    install("alpha", "'KRABB_ALPHA_KEY'");
    install("beta", "");

    let before = super::super::load_lock_at(&root).unwrap().plugins["beta"].clone();
    let installed = fs::read(root.join("plugins/beta/krabb-plugin.toml")).unwrap();
    let source = root.join("sources/beta");
    let binary = source.join("bin").join(super::super::plugin_name("beta"));
    let started = root.join("beta-started");

    fs::write(
        source.join("krabb-plugin.toml"),
        "id = 'beta'\nversion = '0.2.0'\nprotocol = { major = 0, minor = 1 }\n\
         capabilities = ['tool']\nsecrets = ['KRABB_ALPHA_KEY']\n",
    )
    .unwrap();

    write_test_plugin(&binary, "beta", "tool", "0.2.0");

    // The new version leaves a mark the moment anything runs it.
    let script = fs::read_to_string(&binary).unwrap().replacen(
        "#!/bin/sh\n",
        &format!("#!/bin/sh\ntouch '{}'\n", started.display()),
        1,
    );

    fs::write(&binary, script).unwrap();

    let error = super::super::update_at(&root, true, false).unwrap_err().to_string();

    assert!(error.contains("also declares"), "{error}");
    assert!(!started.exists(), "the refused version was started");

    let after = super::super::load_lock_at(&root).unwrap().plugins["beta"].clone();

    assert_eq!(after.version, "0.1.0");
    assert_eq!(after.hash, before.hash);
    assert!(after.variables.is_empty());
    assert_eq!(fs::read(root.join("plugins/beta/krabb-plugin.toml")).unwrap(), installed);

    let leftovers = fs::read_dir(root.join("plugins"))
        .unwrap()
        .filter_map(Result::ok)
        .filter(|item| item.file_name().to_string_lossy().starts_with(".beta."))
        .count();

    assert_eq!(leftovers, 0, "staging left files behind");

    let _ = fs::remove_dir_all(root);
}
