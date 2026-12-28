use super::*;

#[test]
fn windows_service_uses_an_unprivileged_account_from_creation() {
    for (action, start, account) in [
        ("create", "disabled", r"NT AUTHORITY\LocalService"),
        ("config", "auto", r"NT AUTHORITY\LocalService"),
    ] {
        let command = super::super::windows_service_command(
            action,
            r#""C:\Krabb\daemon.exe" --service"#,
            start,
        );
        let args = command.get_args().map(|arg| arg.to_str().unwrap()).collect::<Vec<_>>();

        assert_eq!(command.get_program(), "sc.exe");
        assert_eq!(
            args,
            [
                action,
                "Krabb",
                "binPath=",
                r#""C:\Krabb\daemon.exe" --service"#,
                "start=",
                start,
                "obj=",
                account,
                "password=",
                "",
            ]
        );
    }
}

/// Windows translates the names of the fields, and keeps their order and the number of each state.
#[test]
fn windows_service_states_are_read_in_every_language() {
    use super::super::windows_service_state;

    for [name, kind, state] in [
        ["SERVICE_NAME", "TYPE", "STATE"],
        ["NOME_SERVIZIO", "TIPO", "STATO"],
        ["NOM_SERVICE", "TYPE", "ÉTAT"],
        ["サービス名", "種類", "状態"],
        ["ИМЯ_СЛУЖБЫ", "ТИП", "СОСТОЯНИЕ"],
    ] {
        let output = |number: &str| {
            format!(
                "\r\n{name}: Krabb \r\n        {kind}               : 10  WIN32_OWN_PROCESS  \r\n        \
                 {state}              : {number}  \r\n                                (STOPPABLE)\r\n        \
                 WIN32_EXIT_CODE    : 0  (0x0)\r\n"
            )
        };

        assert_eq!(windows_service_state(&output("4  RUNNING")), Some(ServiceState::Active));
        assert_eq!(windows_service_state(&output("2  X")), Some(ServiceState::Starting));
        assert_eq!(windows_service_state(&output("3  X")), Some(ServiceState::Stopping));
        assert_eq!(windows_service_state(&output("1  STOPPED")), Some(ServiceState::Inactive));
        assert_eq!(windows_service_state(&output("X")), None);
    }

    assert_eq!(windows_service_state(""), None);
}

#[test]
fn windows_registry_values_are_found_by_their_whole_name() {
    use super::super::windows_registry_field;

    let output = "\r\nHKEY_LOCAL_MACHINE\\SYSTEM\\CurrentControlSet\\Services\\Krabb\r\n    \
                  StartOverride    REG_DWORD    0x4\r\n    Start    REG_DWORD    0x2\r\n    \
                  ImagePath    REG_EXPAND_SZ    \"C:\\Program Files\\Krabb\\daemon.exe\" --service\r\n";

    assert_eq!(windows_registry_field(output, "Start").as_deref(), Some("0x2"));

    assert_eq!(
        windows_registry_field(output, "ImagePath").as_deref(),
        Some(r#""C:\Program Files\Krabb\daemon.exe" --service"#)
    );

    assert_eq!(windows_registry_field(output, "Environment"), None);
}

#[test]
fn windows_service_record_leaves_the_profile_root_unless_an_older_install_is_there() {
    let user = std::env::temp_dir().join(format!("krabb-windows-record-{}", std::process::id()));

    let roaming = user.join("Roaming").into_os_string();

    std::fs::create_dir_all(&user).unwrap();

    let path = super::super::windows_service_path(&user, |name| {
        (name == "APPDATA").then(|| roaming.clone())
    });

    assert_eq!(path, user.join("Roaming").join("Krabb").join("service.xml"));

    std::fs::write(user.join("krabb-service.xml"), "<service/>").unwrap();

    assert_eq!(super::super::windows_service_path(&user, |_| None), user.join("krabb-service.xml"));

    std::fs::remove_dir_all(user).unwrap();
}

#[test]
fn windows_service_private_state_includes_external_memory_and_its_lock() {
    let parent = Path::new("external");

    let memory = parent.join("memory.json");
    let paths = super::super::windows_service_private("KRABB_MEMORY", &memory);

    assert_eq!(paths, [memory.clone(), parent.join("memory.lock")]);
    assert!(!paths.contains(&parent.to_path_buf()));

    assert_eq!(
        super::super::windows_service_private("KRABB_MEMORY", Path::new("memory")),
        [PathBuf::from("memory"), PathBuf::from("memory.lock")]
    );

    for name in ["KRABB_HOME", "KRABB_CREDENTIALS", "KRABB_TIMER", "KRABB_CODEX_HOME"] {
        assert_eq!(
            super::super::windows_service_private(name, &memory),
            std::slice::from_ref(&memory)
        );
    }

    for name in ["KRABB_ROOT", "KRABB_MEDIA", "KRABB_DB", "KRABB_MODEL"] {
        assert!(super::super::windows_service_private(name, &memory).is_empty());
    }
}

#[test]
fn windows_service_persistence_access_includes_missing_stores_and_sidecars() {
    let root = test_root("service-persistence-access");
    let parent = root.join("external");
    let _ = std::fs::remove_dir_all(&root);

    for name in ["KRABB_MEMORY", "KRABB_DB"] {
        let store = parent.join("store");

        assert_eq!(super::super::windows_service_directory(name, &store), Some(parent.clone()));

        std::fs::create_dir_all(&parent).unwrap();
        std::fs::write(&store, "existing").unwrap();
        std::fs::write(parent.join("store-wal"), "sidecar").unwrap();

        assert_eq!(super::super::windows_service_directory(name, &store), Some(parent.clone()));

        assert_eq!(
            super::super::windows_service_directory(name, Path::new("store")),
            Some(".".into())
        );

        std::fs::remove_dir_all(&parent).unwrap();
    }

    for name in ["KRABB_ROOT", "KRABB_MEDIA"] {
        assert_eq!(super::super::windows_service_directory(name, &parent), Some(parent.clone()));
    }

    assert!(super::super::windows_service_directory("KRABB_MODEL", &parent).is_none());

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn windows_service_grants_external_directory_access_without_replacing_permissions() {
    let path = Path::new(r"C:\Users\Alice\private workspace");
    let command = super::super::windows_service_access(path, true);
    let args = command.get_args().map(|arg| arg.to_str().unwrap()).collect::<Vec<_>>();

    assert_eq!(command.get_program(), "icacls.exe");

    assert_eq!(args, [path.to_str().unwrap(), "/grant", r"NT SERVICE\Krabb:(OI)(CI)M", "/T", "/L"]);
}

#[test]
fn windows_service_grants_browser_dependencies_read_execute_access() {
    let root = test_root("service-browser-access");
    let modules = root.join("node_modules");
    let browsers = root.join("browsers");

    fs::create_dir_all(modules.join("playwright")).unwrap();
    fs::create_dir_all(modules.join("playwright-core")).unwrap();
    fs::create_dir_all(&browsers).unwrap();

    let node = root.join("node.exe");

    fs::write(&node, "fixture executable").unwrap();

    for (name, path, expected) in [
        ("KRABB_PLAYWRIGHT_MODULE", modules.join("playwright/index.js"), modules),
        ("KRABB_PLAYWRIGHT_BROWSERS_PATH", browsers.clone(), browsers),
        ("KRABB_NODE", node.clone(), node),
        ("KRABB_PLAYWRIGHT_MODULE", root.join("index.js"), root.clone()),
    ] {
        let dependency = super::super::windows_service_dependency(name, &path).unwrap();

        assert_eq!(dependency, expected);

        let command = super::super::windows_service_access(&dependency, false);
        let args = command.get_args().map(|arg| arg.to_str().unwrap()).collect::<Vec<_>>();
        let grant = if dependency.is_dir() {
            r"NT SERVICE\Krabb:(OI)(CI)RX"
        } else {
            r"NT SERVICE\Krabb:RX"
        };

        assert_eq!(command.get_program(), "icacls.exe");
        assert_eq!(&args[..3], [dependency.to_str().unwrap(), "/grant", grant]);
        assert_eq!(args.contains(&"/T"), dependency.is_dir());
        assert_eq!(args.last(), Some(&"/L"));
        assert!(!args.contains(&"/reset"));
    }

    assert!(
        super::super::windows_service_dependency("KRABB_BROWSER_EGRESS_PROXY", &root).is_none()
    );

    assert!(super::super::windows_service_dependency("KRABB_NODE", Path::new("node")).is_none());

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn service_definition_has_a_restart_policy() {
    let text = service_text(std::path::Path::new("/tmp/krabb"), &[]);

    #[cfg(target_os = "linux")]

    assert_eq!(service_name(), "Krabb");

    #[cfg(target_os = "macos")]
    {
        assert_eq!(MACOS_SERVICE_LABEL, "it.airscript.krabb");
        assert_eq!(service_name(), "Krabb");
    }

    #[cfg(target_os = "windows")]

    assert_eq!(service_name(), "Krabb");

    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]

    assert_eq!(service_name(), "Krabb");

    assert!(text.contains("/tmp/krabb"));
    assert!(!text.contains("serve"));

    #[cfg(target_os = "linux")]
    {
        assert!(text.contains("Restart=always"));
        assert!(text.contains("RestartSec=5s"));
        assert!(text.contains("StartLimitIntervalSec=0"));
        assert!(!text.contains("ExecStart=\\\""));
    }

    #[cfg(target_os = "macos")]
    {
        assert!(text.contains("<key>Label</key><string>it.airscript.krabb</string>"));
        assert_eq!(service_path().file_name().unwrap(), "it.airscript.krabb.plist");
    }

    let _ = ServiceCommand::Status;
}

#[test]
fn service_definition_preserves_paths_and_uses_credential_file() {
    let environment = vec![
        ("KRABB_HOME".into(), "/tmp/krabb-home".into()),
        ("KRABB_ROOT".into(), "/tmp/krabb-root".into()),
        ("KRABB_CREDENTIALS".into(), "/tmp/krabb-credentials.json".into()),
    ];

    let text = service_text(std::path::Path::new("/tmp/krabb"), &environment);

    assert!(text.contains("KRABB_HOME"));
    assert!(text.contains("/tmp/krabb-home"));
    assert!(text.contains("KRABB_ROOT"));
    assert!(text.contains("/tmp/krabb-root"));
    assert!(text.contains("KRABB_CREDENTIALS"));
    assert!(text.contains("/tmp/krabb-credentials.json"));
    assert!(!text.contains("secret"));
}

#[test]
#[cfg(target_os = "linux")]
fn service_definition_preserves_percent_encoded_proxy() {
    let environment = vec![(
        "KRABB_BROWSER_EGRESS_PROXY".into(),
        "http://user%40example.test:encoded%25value@proxy.example:8080".into(),
    )];

    let text = service_text(std::path::Path::new("/tmp/krabb"), &environment);

    assert!(text.contains(concat!(
        "Environment=\"KRABB_BROWSER_EGRESS_PROXY=http://user%%40example.test:",
        "encoded%%25value@proxy.example:8080\""
    )));
}

#[test]
fn service_environment_materializes_declared_credentials() {
    let root = test_root("service-env");

    fs::create_dir_all(&root).unwrap();

    let configured = root.join("credentials.json");

    super::super::secure(&configured, br#"{"KRABB_TELEGRAM_TOKEN":"old"}"#).unwrap();

    let mut environment = BTreeMap::new();

    environment.insert("KRABB_ROOT".into(), root.display().to_string());
    environment.insert("KRABB_MEMORY".into(), "memory.json".into());
    environment.insert("KRABB_TIMER".into(), "timer.json".into());
    environment.insert("KRABB_DB".into(), "krabb.db".into());
    environment.insert("KRABB_SANDBOX_RUNTIME".into(), "docker".into());
    environment.insert("KRABB_SANDBOX_IMAGE".into(), "local/tool:latest".into());
    environment.insert("KRABB_CREDENTIALS".into(), configured.display().to_string());
    environment.insert("KRABB_OPENAI_KEY".into(), "secret".into());

    let service = root.join("krabb.service");
    let values = service_environment_from(&service, root.clone(), &environment).unwrap();

    assert!(
        values
            .iter()
            .any(|(name, value)| { name == "KRABB_HOME" && value == &root.display().to_string() })
    );

    for (name, path) in
        [("KRABB_MEMORY", "memory.json"), ("KRABB_TIMER", "timer.json"), ("KRABB_DB", "krabb.db")]
    {
        let expected = service_path_value(PathBuf::from(path)).unwrap();

        assert!(
            values.iter().any(|(value_name, value)| { value_name == name && value == &expected })
        );
    }

    let credential_path = super::super::service_credentials_path(&service);

    assert!(values.iter().any(|(name, value)| {
        name == "KRABB_CREDENTIALS" && value == &credential_path.display().to_string()
    }));

    let credentials =
        super::super::credentials::read(&credential_path, &root.join("credentials.key")).unwrap();

    assert!(!fs::read_to_string(&credential_path).unwrap().contains("secret"));

    assert_eq!(credentials["KRABB_TELEGRAM_TOKEN"], "old");
    assert_eq!(credentials["KRABB_OPENAI_KEY"], "secret");

    assert!(
        values.iter().any(|(name, value)| name == "KRABB_SANDBOX_RUNTIME" && value == "docker")
    );

    assert!(
        values
            .iter()
            .any(|(name, value)| name == "KRABB_SANDBOX_IMAGE" && value == "local/tool:latest")
    );

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn services_find_programs_on_the_installing_shell_path_and_the_usual_folders() {
    let root = test_root("service-path");
    let home = root.join("home");
    let tools = root.join("tools");
    let open = root.join("open");

    fs::create_dir_all(home.join(".local/bin")).unwrap();
    fs::create_dir_all(&tools).unwrap();
    fs::create_dir_all(&open).unwrap();

    {
        use std::os::unix::fs::PermissionsExt;

        fs::set_permissions(&open, fs::Permissions::from_mode(0o777)).unwrap();
    }

    let shell = format!(
        "{}:relative/bin:{}:{}:/usr/bin:{}",
        tools.display(),
        open.display(),
        root.join("missing").display(),
        tools.display()
    );

    let environment =
        BTreeMap::from([("PATH".into(), shell), ("HOME".into(), home.display().to_string())]);

    let path = super::super::search_path(&environment);
    let folders = path.split(':').collect::<Vec<_>>();
    let local = home.join(".local/bin").display().to_string();
    let tools = tools.display().to_string();

    let position = |wanted: &str| folders.iter().position(|folder| *folder == wanted);

    assert!(position("/usr/bin") < position(&local));
    assert!(position(&local) < position(&tools));
    assert_eq!(folders.iter().filter(|folder| **folder == tools).count(), 1);
    assert!(!path.contains("relative") && !path.contains("missing"));
    assert!(!path.contains(&open.display().to_string()));

    let values = service_environment_from(&root.join("krabb.service"), root.clone(), &environment);
    let saved = values.unwrap().into_iter().find(|(name, _)| name == "PATH").map(|(_, path)| path);

    assert_eq!(saved, Some(path));

    let _ = fs::remove_dir_all(root);
}

#[test]
fn services_preserve_explicit_browser_and_computer_settings() {
    let root = test_root("service-desktop");

    fs::create_dir_all(&root).unwrap();

    let environment = BTreeMap::from([
        ("KRABB_PLAYWRIGHT_MODULE".into(), "/opt/playwright/index.js".into()),
        ("KRABB_PLAYWRIGHT_BROWSERS_PATH".into(), "/opt/browsers".into()),
        ("KRABB_NODE".into(), "/opt/node".into()),
        ("KRABB_BROWSER_ALLOWED_HOSTS".into(), "example.com".into()),
        ("KRABB_BROWSER_EGRESS_PROXY".into(), "http://127.0.0.1:8080".into()),
        ("KRABB_COMPUTER_MODE".into(), "interactive".into()),
        ("KRABB_COMPUTER_ALLOW_HOST_CONTROL".into(), "1".into()),
        ("KRABB_COMPUTER_DISPLAY".into(), ":99".into()),
        ("KRABB_XVFB".into(), "/opt/Xvfb".into()),
        ("KRABB_COMPUTER_STARTUP".into(), "/opt/desktop".into()),
        ("KRABB_COMPUTER_STARTUP_ARGS".into(), "[\"--session\"]".into()),
    ]);

    let service = root.join("krabb.service");
    let values = service_environment_from(&service, root.clone(), &environment).unwrap();

    for setting in &environment {
        assert!(values.iter().any(|(name, value)| (name, value) == setting));
    }

    let defaults = service_environment_from(&service, root.clone(), &BTreeMap::new()).unwrap();

    assert!(!defaults.iter().any(|(name, _)| name == "KRABB_COMPUTER_ALLOW_HOST_CONTROL"));

    let _ = fs::remove_dir_all(root);
}

#[test]
fn service_environment_pins_installing_codex_profile() {
    let root = test_root("service-codex-profile");
    let service = root.join("krabb.service");
    let mut environment = BTreeMap::new();

    for (name, path, expected) in [
        ("USERPROFILE", "windows-user", root.join("windows-user").join(".codex")),
        ("HOME", "home-user", root.join("home-user").join(".codex")),
        ("KRABB_CODEX_HOME", "custom-profile", root.join("custom-profile")),
    ] {
        environment.insert(name.into(), root.join(path).display().to_string());
        let values = service_environment_from(&service, root.clone(), &environment).unwrap();
        let profiles =
            values.iter().filter(|(name, _)| name == "KRABB_CODEX_HOME").collect::<Vec<_>>();

        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].1, expected.display().to_string());
    }
}

#[test]
fn service_environment_pins_codex_found_on_installing_path() {
    let root = test_root("service-codex-path");

    let bin = root.join("user-bin");

    fs::create_dir_all(&bin).unwrap();

    let executable = bin.join(if cfg!(windows) { "codex.exe" } else { "codex" });

    fs::write(&executable, b"codex").unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        fs::set_permissions(&bin, fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
    }

    let mut environment = BTreeMap::new();

    environment.insert("PATH".into(), bin.display().to_string());

    let home = root.join("state");
    let service = home.join("krabb.service");
    let values = service_environment_from(&service, home, &environment).unwrap();
    let expected = executable.canonicalize().unwrap().display().to_string();

    assert!(
        values.iter().any(|(name, value)| { name == "KRABB_CODEX_BINARY" && value == &expected })
    );

    let dependency =
        super::super::windows_service_dependency("KRABB_CODEX_BINARY", Path::new(&expected))
            .unwrap();

    let command = super::super::windows_service_access(&dependency, false);
    let args = command.get_args().map(|arg| arg.to_str().unwrap()).collect::<Vec<_>>();

    assert_eq!(dependency, executable.canonicalize().unwrap());
    assert_eq!(args, [expected.as_str(), "/grant", r"NT SERVICE\Krabb:RX", "/L"]);

    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn manages_service_definition() {
    if std::env::var_os("KRABB_SERVICE_FIXTURE").is_none() {
        let root = test_root("service-environment");

        fs::create_dir_all(&root).unwrap();

        let mut command = tokio::process::Command::new(std::env::current_exe().unwrap());

        command
            .args(["--exact", "tests::manages_service_definition", "--nocapture"])
            .env_clear()
            .env("KRABB_SERVICE_FIXTURE", "1")
            .env("KRABB_HOME", &root)
            .kill_on_drop(true);

        for name in ["SystemRoot", "WINDIR", "TEMP", "TMP", "LLVM_PROFILE_FILE"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }

        let output = tokio::time::timeout(PATIENCE, command.output())
            .await
            .expect("Service fixture timed out")
            .unwrap();

        assert!(
            output.status.success(),
            "Service fixture failed: {} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );

        fs::remove_dir_all(root).unwrap();
        return;
    }

    let path = std::env::temp_dir().join(format!("krabb-service-{}", std::process::id()));
    let _ = fs::remove_file(&path);

    super::super::service_at_with_status(
        &path,
        ServiceCommand::Status,
        |_, _| Ok(()),
        || panic!("status must not query the manager without an installed definition"),
        true,
    )
    .unwrap();

    assert!(
        super::super::service_at_with_status(
            &path,
            ServiceCommand::Restart,
            |_, _| panic!("restart must not run without an installed definition"),
            || panic!("restart must not query the manager without an installed definition"),
            true,
        )
        .is_err()
    );

    #[cfg(not(windows))]
    service_at(
        &path,
        ServiceCommand::Install(super::super::ServiceInstall { force: false, system: false }),
    )
    .unwrap();

    #[cfg(windows)]
    fs::write(&path, super::super::service_text(&daemon_executable().unwrap(), &[])).unwrap();

    assert!(path.is_file());

    assert!(
        super::super::service_at_with_status(
            &path,
            ServiceCommand::Install(super::super::ServiceInstall { force: false, system: false }),
            |_, _| panic!("an existing definition must not reach the service manager"),
            || panic!("an existing definition must not query the service manager"),
            false,
        )
        .is_err()
    );

    let copy = super::super::service_credentials_path(&path);

    fs::write(&copy, "stale copy").unwrap();

    #[cfg(not(windows))]
    {
        service_at(
            &path,
            ServiceCommand::Install(super::super::ServiceInstall { force: true, system: false }),
        )
        .unwrap();

        assert!(!copy.exists(), "a reinstall without secrets must not keep an older copy");

        fs::write(&copy, "copy").unwrap();
    }

    super::super::service_at_with_status(
        &path,
        ServiceCommand::Status,
        |_, _| Ok(()),
        || Ok(super::super::ServiceState::Inactive),
        false,
    )
    .unwrap();

    super::super::service_at_with_status(
        &path,
        ServiceCommand::Status,
        |_, _| Ok(()),
        || Ok(super::super::ServiceState::Active),
        true,
    )
    .unwrap();

    let mut restarted = false;

    super::super::service_at_with_status(
        &path,
        ServiceCommand::Restart,
        |_, action| {
            assert_eq!(action, super::super::ServiceAction::Restart);
            restarted = true;
            Ok(())
        },
        || panic!("restart delegates directly to the native service manager"),
        true,
    )
    .unwrap();

    assert!(restarted);

    {
        #[cfg(not(windows))]
        let mut stopped = false;

        #[cfg(not(windows))]
        service_at_with(
            &path,
            ServiceCommand::Remove(super::super::ServiceRemove { yes: true }),
            |_, action| {
                assert_eq!(action, super::super::ServiceAction::Stop);
                stopped = true;
                Ok(())
            },
        )
        .unwrap();

        #[cfg(not(windows))]

        assert!(stopped);

        #[cfg(windows)]
        fs::remove_file(&path).unwrap();

        assert!(!path.exists());

        if cfg!(not(windows)) {
            assert!(!copy.exists(), "uninstall must delete the service credential copy");
        }

        fs::write(&copy, "orphaned copy").unwrap();
        fs::write(copy.with_extension("json.new"), "staged copy").unwrap();
        service_at(&path, ServiceCommand::Remove(super::super::ServiceRemove { yes: true }))
            .unwrap();

        assert!(!copy.exists());
        assert!(!copy.with_extension("json.new").exists());
    }
}

#[test]
fn json_uninstall_folds_its_stop_into_one_result() {
    use super::super::ServiceReport::{Json, Silent, Text};

    let remove = ServiceCommand::Remove(super::super::ServiceRemove { yes: true });

    assert_eq!(super::super::service_report(&remove, true), Silent);
    assert_eq!(super::super::service_report(&remove, false), Text);
    assert_eq!(super::super::service_report(&ServiceCommand::Start, true), Json);
    assert_eq!(super::super::service_report(&ServiceCommand::Restart, false), Text);
    assert_eq!(super::super::ServiceReport::nested(true), Silent);
    assert_eq!(super::super::ServiceReport::nested(false), Text);
}

#[test]
fn service_actions_report_when_no_transition_is_needed() {
    use super::super::ServiceState::{Active, Failed, Inactive, NotInstalled, Starting, Stopping};

    assert!(super::super::service_action_is_noop(true, Active));
    assert!(!super::super::service_action_is_noop(true, Inactive));
    assert!(!super::super::service_action_is_noop(true, Starting));
    assert!(!super::super::service_action_is_noop(true, Stopping));
    assert!(!super::super::service_action_is_noop(false, Active));
    assert!(super::super::service_action_is_noop(false, Inactive));
    assert!(super::super::service_action_is_noop(false, Failed));
    assert!(super::super::service_action_is_noop(false, NotInstalled));
    assert!(!super::super::service_action_is_noop(false, Starting));
    assert!(!super::super::service_action_is_noop(false, Stopping));
    assert_eq!(super::super::service_action_start(super::super::ServiceAction::Restart), None);

    assert_eq!(
        super::super::service_action_text(super::super::ServiceAction::Start, None),
        "The service has been started."
    );

    assert_eq!(
        super::super::service_action_text(super::super::ServiceAction::Stop, None),
        "The service has been stopped."
    );

    assert_eq!(
        super::super::service_action_text(super::super::ServiceAction::Restart, None),
        "The service has been restarted."
    );

    assert_eq!(
        super::super::service_action_text(super::super::ServiceAction::Start, Some(Active)),
        "The service is already running."
    );

    assert_eq!(
        super::super::service_action_text(super::super::ServiceAction::Start, Some(Starting)),
        "The service is already starting."
    );

    assert_eq!(
        super::super::service_action_text(super::super::ServiceAction::Stop, Some(Inactive)),
        "The service is already stopped."
    );

    assert_eq!(
        super::super::service_action_text(super::super::ServiceAction::Stop, Some(Stopping)),
        "The service is already stopping."
    );

    assert_eq!(
        super::super::service_action_text(super::super::ServiceAction::Stop, Some(Failed)),
        "The service has failed, so there is nothing to stop."
    );

    assert_eq!(
        super::super::service_action_text(super::super::ServiceAction::Stop, Some(NotInstalled)),
        "The service is not installed."
    );

    for (action, previous) in [
        (super::super::ServiceAction::Start, Some(Active)),
        (super::super::ServiceAction::Stop, Some(Inactive)),
        (super::super::ServiceAction::Stop, Some(Failed)),
        (super::super::ServiceAction::Stop, Some(NotInstalled)),
        (super::super::ServiceAction::Restart, Some(Active)),
        (super::super::ServiceAction::Start, None),
        (super::super::ServiceAction::Stop, None),
        (super::super::ServiceAction::Restart, None),
    ] {
        for report in [
            super::super::ServiceReport::Text,
            super::super::ServiceReport::Json,
            super::super::ServiceReport::Silent,
        ] {
            super::super::service_action_message(action, previous, report).unwrap();
        }
    }
}

#[test]
fn service_status_uses_clear_sentences() {
    assert_eq!(
        super::super::service_status_text(
            "Krabb",
            super::super::ServiceState::Active,
            Path::new("/home/user/krabb.service"),
            true
        ),
        "The Krabb service is running\n└─ Definition: /home/user/krabb.service"
    );

    assert_eq!(
        super::super::service_status_text(
            "Krabb",
            super::super::ServiceState::Inactive,
            Path::new("/home/user/krabb.service"),
            true
        ),
        "The Krabb service is stopped\n└─ Definition: /home/user/krabb.service\n\n\
         Start it with `krabb service start`."
    );

    assert!(
        super::super::service_status_text(
            "Krabb",
            super::super::ServiceState::Failed,
            Path::new("/home/user/krabb.service"),
            true
        )
        .ends_with("\n\nRestart it with `krabb service restart`.")
    );

    assert_eq!(
        super::super::service_status_text(
            "Krabb",
            super::super::ServiceState::NotInstalled,
            Path::new("unused"),
            false
        ),
        "The Krabb service is not installed.\nInstall it with `krabb service install`."
    );
}

#[cfg(target_os = "linux")]
#[test]
fn maps_systemd_service_states_and_errors() {
    use super::super::ServiceState::{Active, Failed, Inactive, Starting, Stopping};

    for (text, expected) in [
        ("active", Active),
        ("activating", Starting),
        ("deactivating", Stopping),
        ("failed", Failed),
        ("inactive", Inactive),
        ("unknown", Inactive),
        ("not-found", Inactive),
    ] {
        assert_eq!(super::super::linux_service_state(false, text, "").unwrap(), expected);
    }

    assert!(super::super::linux_service_state(false, "", "").is_err());

    let error = super::super::linux_service_state(false, "", "systemd is unavailable")
        .unwrap_err()
        .to_string();

    assert!(error.to_ascii_lowercase().contains("systemd is unavailable"));
}

#[cfg(unix)]
#[test]
fn rejects_a_symlink_service_definition() {
    let root = std::env::temp_dir().join(format!("krabb-service-link-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();

    let target = root.join("target");
    let path = root.join("service");

    std::os::unix::fs::symlink(&target, &path).unwrap();

    let error = service_at(
        &path,
        ServiceCommand::Install(super::super::ServiceInstall { force: false, system: false }),
    )
    .unwrap_err()
    .to_string();

    assert!(error.contains("symbolic link"));
    assert!(!target.exists());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn restarts_go_through_the_service_only_for_the_home_it_runs() {
    let root = test_root("service-serves");
    let other = root.join("other");
    let service = root.join("units/krabb.service");

    std::fs::create_dir_all(&other).unwrap();
    std::fs::create_dir_all(service.parent().unwrap()).unwrap();

    assert!(!super::super::serves(&service, &root));

    let environment = [("KRABB_HOME".to_owned(), root.display().to_string())];

    std::fs::write(
        &service,
        super::super::service_text(Path::new("/usr/local/bin/krabb"), &environment),
    )
    .unwrap();

    assert!(super::super::serves(&service, &root));

    assert!(!super::super::serves(&service, &other));

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn updates_leave_a_service_that_runs_another_home_alone() {
    let root = test_root("service-for");
    let other = root.join("other");
    let service = root.join("units/krabb.service");

    std::fs::create_dir_all(&other).unwrap();
    std::fs::create_dir_all(service.parent().unwrap()).unwrap();

    assert_eq!(super::super::service_for(service.clone(), &root), service);

    let environment = [("KRABB_HOME".to_owned(), root.display().to_string())];

    std::fs::write(
        &service,
        super::super::service_text(Path::new("/usr/local/bin/krabb"), &environment),
    )
    .unwrap();

    assert_eq!(super::super::service_for(service.clone(), &root), service);

    assert!(!super::super::service_for(service.clone(), &other).is_file());

    let _ = std::fs::remove_dir_all(root);
}
