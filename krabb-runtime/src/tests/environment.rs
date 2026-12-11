use super::*;

#[test]
fn validates_manifests_and_environment() {
    let manifest = Manifest {
        id: "tools".into(),
        version: "0.1.0".into(),
        protocol: Protocol::CURRENT,
        capabilities: vec!["tool".into()],
        permissions: vec!["filesystem".into()],
        variables: vec!["KRABB_TOOLS_KEY".into()],
        settings: Vec::new(),
        setup: BTreeMap::new(),
        check: false,
        approvals: false,
        typing: None,
        commands: Vec::new(),
        state: None,
        requires: Vec::new(),
        krabb: None,
        commit: None,
    };

    assert!(manifest.validate().is_ok());

    let mut invalid = manifest;

    invalid.id = "Tools".into();

    assert!(invalid.validate().is_err());

    invalid.id = "tools".into();
    invalid.version.clear();

    assert!(invalid.validate().is_err());

    invalid.version = "0.1.0".into();
    invalid.protocol = Protocol { major: 9, minor: 0 };

    assert!(invalid.validate().is_err());

    invalid.protocol = Protocol::CURRENT;
    invalid.capabilities = vec!["tool".into(), "tool".into()];

    assert!(invalid.validate().is_err());

    invalid.capabilities = vec!["unknown".into()];

    assert!(invalid.validate().is_err());

    invalid.id = "timer".into();
    invalid.capabilities = vec!["timer".into()];

    assert!(invalid.validate().is_ok());

    invalid.id = "other".into();

    assert!(invalid.validate().is_err());

    invalid.id = "tools".into();
    invalid.capabilities = vec!["tool".into()];
    invalid.permissions = vec!["unknown".into()];

    assert!(invalid.validate().is_err());

    invalid.permissions.clear();
    invalid.variables = vec!["bad-name".into()];

    assert!(invalid.validate().is_err());

    invalid.variables = vec!["OPENAI_API_KEY".into()];

    assert!(invalid.validate().is_err());

    invalid.variables = vec!["KRABB_TOOLS_KEY".into(), "KRABB_TOOLS_KEY".into()];

    assert!(invalid.validate().is_err());

    let test_home = Path::new("/tmp/krabb-home");

    let values = env_for(
        &Manifest {
            id: "tools".into(),
            version: "0.1.0".into(),
            protocol: Protocol::CURRENT,
            capabilities: vec!["tool".into()],
            permissions: Vec::new(),
            variables: Vec::new(),
            settings: Vec::new(),
            setup: BTreeMap::new(),
            check: false,
            approvals: false,
            typing: None,
            commands: Vec::new(),
            state: None,
            requires: Vec::new(),
            krabb: None,
            commit: None,
        },
        &Config::default(),
        test_home,
    )
    .unwrap();

    assert_eq!(
        values
            .iter()
            .find(|(key, _)| key == "KRABB_COMPUTER_ALLOW_HOST_CONTROL")
            .map(|(_, value)| value.clone()),
        std::env::var("KRABB_COMPUTER_ALLOW_HOST_CONTROL").ok()
    );

    assert!(values.iter().any(|(key, value)| key == "KRABB_SHELL" && value == "off"));

    let expected_root = std::env::var_os("KRABB_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| test_home.join("workspace"));

    assert!(
        values
            .iter()
            .any(|(key, value)| { key == "KRABB_ROOT" && Path::new(value) == expected_root })
    );

    let mut config = Config::default();

    config.channels.insert(
        "telegram".into(),
        super::super::ChannelConfig {
            tools: Some(true),
            shell: Some(true),
            ..super::super::ChannelConfig::default()
        },
    );

    let values = env_for(
        &Manifest {
            id: "tools".into(),
            version: "0.1.0".into(),
            protocol: Protocol::CURRENT,
            capabilities: vec!["tool".into()],
            permissions: Vec::new(),
            variables: Vec::new(),
            settings: Vec::new(),
            setup: BTreeMap::new(),
            check: false,
            approvals: false,
            typing: None,
            commands: Vec::new(),
            state: None,
            requires: Vec::new(),
            krabb: None,
            commit: None,
        },
        &config,
        test_home,
    )
    .unwrap();

    assert!(values.iter().any(|(key, value)| key == "KRABB_SHELL" && value == "on"));

    let values = env_for(
        &Manifest {
            id: "codex".into(),
            version: "0.1.0".into(),
            protocol: Protocol::CURRENT,
            capabilities: vec!["model".into()],
            permissions: Vec::new(),
            variables: Vec::new(),
            settings: Vec::new(),
            setup: BTreeMap::new(),
            check: false,
            approvals: false,
            typing: None,
            commands: Vec::new(),
            state: None,
            requires: Vec::new(),
            krabb: None,
            commit: None,
        },
        &Config::default(),
        test_home,
    )
    .unwrap();

    if std::env::var_os("KRABB_HOME").is_none() {
        assert!(values.iter().any(|(key, value)| {
            key == "KRABB_HOME" && value == &test_home.display().to_string()
        }));
    }

    // Unix's HOME stays with the plugins that need it; Windows' profile folders are part of the
    // system environment every plugin gets, as Windows programs need them to run.

    assert!(!values.iter().any(|(key, _)| key == "HOME"));
    assert!(!values.iter().any(|(key, _)| key == "KRABB_BROWSER_EGRESS_PROXY"));
}

#[test]
fn plugins_keep_the_windows_system_directories_needed_for_networking() {
    let values = env_for(
        &Manifest {
            id: "runner".into(),
            version: "0.1.0".into(),
            protocol: Protocol::CURRENT,
            capabilities: vec!["runner".into()],
            permissions: vec!["network".into()],
            variables: Vec::new(),
            settings: Vec::new(),
            setup: BTreeMap::new(),
            check: false,
            approvals: false,
            typing: None,
            commands: Vec::new(),
            state: None,
            requires: Vec::new(),
            krabb: None,
            commit: None,
        },
        &Config::default(),
        Path::new("/tmp/krabb-home"),
    )
    .unwrap();

    for name in ["SystemRoot", "WINDIR"] {
        let forwarded = values.iter().find(|(key, _)| key == name).map(|(_, value)| value.clone());

        assert_eq!(forwarded, std::env::var(name).ok(), "{name} was not forwarded.");

        if cfg!(windows) {
            assert!(forwarded.is_some(), "Windows plugins need {name} to load networking.");
        }
    }
}

#[test]
fn propagates_default_home_and_tools_root_with_database_override() {
    let mut values = vec![("KRABB_DB".into(), "/tmp/krabb.db".into())];
    let test_home = Path::new("/tmp/krabb-home");

    ensure_home(&mut values, test_home);
    ensure_root(&mut values, test_home);

    let home_text = test_home.display().to_string();
    let expected_root = test_home.join("workspace");

    assert!(values.iter().any(|(key, value)| key == "KRABB_HOME" && value == &home_text));

    assert!(
        values
            .iter()
            .any(|(key, value)| { key == "KRABB_ROOT" && Path::new(value) == expected_root })
    );

    let mut configured = vec![("KRABB_ROOT".into(), "/work/project".into())];

    ensure_root(&mut configured, test_home);

    assert_eq!(configured, [("KRABB_ROOT".into(), "/work/project".into())]);
}
