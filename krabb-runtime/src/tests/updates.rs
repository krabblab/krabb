use crate::*;
use std::fs;

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[tokio::test]
async fn progress_precedes_lifecycle_waits_and_keeps_json_silent() {
    let Ok(mode) = std::env::var("KRABB_PROGRESS_FIXTURE") else {
        for json in [false, true] {
            let fixture = Fixture(tests::test_root("progress"));
            let mut command = tokio::process::Command::new(std::env::current_exe().unwrap());

            command
                .args([
                    "--exact",
                    "tests::updates::progress_precedes_lifecycle_waits_and_keeps_json_silent",
                    "--nocapture",
                ])
                .env_clear()
                .env("KRABB_PROGRESS_FIXTURE", json.to_string())
                .env("KRABB_HOME", &fixture.0)
                .kill_on_drop(true);

            for key in ["PATH", "SystemRoot", "WINDIR", "TEMP", "TMP", "LLVM_PROFILE_FILE"] {
                if let Some(value) = std::env::var_os(key) {
                    command.env(key, value);
                }
            }

            let output = tokio::time::timeout(Duration::from_secs(30), command.output())
                .await
                .unwrap()
                .unwrap();
            let stderr = String::from_utf8(output.stderr).unwrap();

            assert!(output.status.success(), "{stderr}");

            if json {
                assert_eq!(stderr, "");
            } else {
                assert!(stderr.contains("Installing plugin memory...\n"), "{stderr}");
                assert!(stderr.contains("Activating plugin memory...\n"), "{stderr}");
                assert!(stderr.ends_with("Uninstalling plugin memory...\n"), "{stderr}");
                assert!(!stderr.contains('\r'));
                assert!(!stderr.contains('\u{1b}'));
            }
        }

        return;
    };

    let json = mode == "true";
    let root = home();

    init_at(&root).unwrap();

    let source = root.join("source");

    fs::create_dir_all(source.join("bin")).unwrap();

    fs::write(
        source.join("krabb-plugin.toml"),
        "id='memory'\nversion='0.1.0'\nprotocol={major=0,minor=1}\ncapabilities=['memory']\n",
    )
    .unwrap();

    tests::write_test_plugin(&source.join("bin/krabb-plugin-memory"), "memory", "memory", "0.1.0");

    plugin(
        PluginCommand::Install(PluginInstall {
            ids: vec!["memory".into()],
            source: Some(source.display().to_string()),
            revision: None,
            link: false,
            unstable: false,
            yes: true,
            quiet: false,
        }),
        json,
    )
    .await
    .unwrap();

    plugin(
        PluginCommand::Remove(PluginUninstall {
            ids: vec!["memory".into()],
            yes: true,
            force: false,
        }),
        json,
    )
    .await
    .unwrap();
}

#[test]
fn lock_commit_failure_restores_installed_plugin_before_recovery() {
    let fixture = Fixture(tests::test_root("update-rollback"));
    let root = &fixture.0;

    init_at(root).unwrap();

    let source = root.join("source");

    fs::create_dir_all(source.join("bin")).unwrap();

    let source_manifest = source.join("krabb-plugin.toml");
    let source_binary = source.join("bin/krabb-plugin-memory");

    let write_version = |version: &str| {
        fs::write(
            &source_manifest,
            format!(
                "id = 'memory'\nversion = '{version}'\n\
                 protocol = {{ major = 0, minor = 1 }}\ncapabilities = ['memory']\n"
            ),
        )
        .unwrap();
        tests::write_test_plugin(&source_binary, "memory", "memory", version);
    };

    write_version("0.1.0");

    link_at(
        Source {
            id: "memory".into(),
            source: Some(source.display().to_string()),
            revision: None,
            version: None,
            yes: true,
        },
        false,
        root,
    )
    .unwrap();

    let installed = root.join("plugins/memory");
    let binary = installed.join("bin/krabb-plugin-memory");
    let manifest = installed.join("krabb-plugin.toml");
    let lock_path = root.join("plugins.lock");
    let previous_binary = fs::read(&binary).unwrap();
    let previous_manifest = fs::read(&manifest).unwrap();
    let previous_lock = fs::read(&lock_path).unwrap();

    assert!(!load_lock_at(root).unwrap().plugins["memory"].linked);
    assert!(!fs::symlink_metadata(&binary).unwrap().file_type().is_symlink());

    write_version("0.2.0");

    let replacement_binary = fs::read(&source_binary).unwrap();
    let replacement_manifest = fs::read(&source_manifest).unwrap();
    let mut commits = 0;

    let error = update_with_commit(root, true, &BTreeMap::new(), false, |root, lock| {
        commits += 1;

        if commits != 1 {
            return save_lock_at(root, lock);
        }

        // Inject the filesystem fault only after the replacement has been activated.

        assert_eq!(fs::read(&binary).unwrap(), replacement_binary);
        assert_eq!(fs::read(&manifest).unwrap(), replacement_manifest);
        assert_eq!(fs::read(&lock_path).unwrap(), previous_lock);
        assert_eq!(lock.plugins["memory"].version, "0.2.0");

        let saved = root.join("committed.lock");
        fs::rename(&lock_path, &saved).unwrap();
        fs::create_dir(&lock_path).unwrap();
        let result = save_lock_at(root, lock);
        fs::remove_dir(&lock_path).unwrap();
        fs::rename(saved, &lock_path).unwrap();

        assert!(result.is_err(), "a directory cannot be replaced by lock metadata");
        result
    })
    .unwrap_err();

    assert!(error.to_string().contains("Could not save the plugin lock"), "{error}");
    assert!(!error.to_string().contains("Rollback failed"), "{error}");

    // Inspect bytes before any recovery or metadata-reading entrypoint can repair them.

    assert_eq!(fs::read(&binary).unwrap(), previous_binary);
    assert_eq!(fs::read(&manifest).unwrap(), previous_manifest);
    assert_eq!(fs::read(&lock_path).unwrap(), previous_lock);
    assert_eq!(verify_plugin_integrity(root, "memory", &binary).unwrap().version, "0.1.0");

    health(root, binary.clone(), "memory", &load_config_at(root).unwrap()).unwrap();

    update_at_with_previews(root, true, &BTreeMap::new(), false).unwrap();

    assert_eq!(fs::read(&binary).unwrap(), replacement_binary);
    assert_eq!(fs::read(&manifest).unwrap(), replacement_manifest);
    assert_eq!(load_lock_at(root).unwrap().plugins["memory"].version, "0.2.0");
    assert_eq!(verify_plugin_integrity(root, "memory", &binary).unwrap().version, "0.2.0");

    health(root, binary, "memory", &load_config_at(root).unwrap()).unwrap();

    assert_eq!(fs::read_dir(root.join("plugins")).unwrap().count(), 1);
}

#[cfg(unix)]
fn install(root: &Path, source: &Path, id: &str) {
    link_at(
        Source {
            id: id.into(),
            source: Some(source.display().to_string()),
            revision: None,
            version: None,
            yes: true,
        },
        false,
        root,
    )
    .unwrap();
}

#[cfg(unix)]
fn checks_left(root: &Path) -> Vec<String> {
    fs::read_dir(root.join("plugins"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".check-"))
        .collect()
}

#[cfg(unix)]
#[test]
fn start_checks_run_in_a_scratch_home_and_leave_saved_state_alone() {
    let fixture = Fixture(tests::test_root("start-check"));

    let root = &fixture.0;

    init_at(root).unwrap();

    let source = tests::plugin_source(root, "memory", "memory", "0.1.0");
    let binary = source.join("bin/krabb-plugin-memory");

    // Fails unless its home exists, as a plugin opening its database at start would.
    tests::prefix_test_plugin(
        &binary,
        r#"printf started > "$KRABB_HOME/state" || exit 1
case "$KRABB_ROOT" in "$KRABB_HOME"/*) ;; *) exit 1 ;; esac"#,
    );

    health(root, binary, "memory", &load_config_at(root).unwrap()).unwrap();

    assert!(!root.join("state").exists());
    assert_eq!(checks_left(root), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn a_version_that_fails_its_start_check_stays_out_while_other_plugins_update() {
    let fixture = Fixture(tests::test_root("start-check-update"));
    let root = &fixture.0;

    init_at(root).unwrap();

    let memory = tests::plugin_source(root, "memory", "memory", "0.1.0");
    let sqlite = tests::plugin_source(root, "sqlite", "store", "0.1.0");

    install(root, &memory, "memory");
    install(root, &sqlite, "sqlite");

    let installed = fs::read(root.join("plugins/memory/bin/krabb-plugin-memory")).unwrap();

    tests::plugin_source(root, "memory", "memory", "0.2.0");
    tests::plugin_source(root, "sqlite", "store", "0.2.0");
    tests::prefix_test_plugin(&memory.join("bin/krabb-plugin-memory"), "exit 3");

    let error = update_at_with_previews(root, true, &BTreeMap::new(), false).unwrap_err();
    let lock = load_lock_at(root).unwrap();

    assert!(
        error
            .to_string()
            .contains("The memory plugin could not be updated, so version 0.1.0 stays."),
        "{error}"
    );

    assert!(error.to_string().contains("exited before hello"), "{error}");

    assert_eq!(lock.plugins["memory"].version, "0.1.0");
    assert_eq!(lock.plugins["sqlite"].version, "0.2.0");
    assert_eq!(fs::read(root.join("plugins/memory/bin/krabb-plugin-memory")).unwrap(), installed);
    assert_eq!(checks_left(root), Vec::<String>::new());
}
