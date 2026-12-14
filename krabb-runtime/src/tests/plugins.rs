use super::*;

#[test]
fn plugin_discovery_supports_channel_client_and_legacy_layouts() {
    let root = test_root("plugin-layouts");
    let plugins = root.join("krabb-plugins");

    for (id, relative) in [
        ("codex", "intelligence/codex"),
        ("telegram", "channels/telegram"),
        ("tui", "clients/tui"),
        ("slack", "messaging/slack"),
        ("memory", "memory"),
    ] {
        let source = plugins.join(relative);
        let binary = root.join("target/debug").join(super::super::plugin_name(id));

        fs::create_dir_all(&source).unwrap();
        fs::create_dir_all(binary.parent().unwrap()).unwrap();
        fs::write(&binary, "fixture").unwrap();

        assert_eq!(super::super::default_plugin_source(&plugins, id).unwrap(), source);
        assert_eq!(plugin_binary(&source, id, true), Some(binary));

        let sources = [super::super::Source {
            id: id.into(),
            source: None,
            revision: None,
            version: None,
            yes: true,
        }];

        super::super::ensure_linkable_sources(true, &sources, &root).unwrap();
    }

    fs::create_dir_all(plugins.join("messaging/telegram")).unwrap();

    assert_eq!(
        super::super::default_plugin_source(&plugins, "telegram").unwrap(),
        plugins.join("channels/telegram")
    );

    fs::create_dir_all(plugins.join("tui")).unwrap();

    assert_eq!(super::super::default_plugin_source(&plugins, "tui").unwrap(), plugins.join("tui"));
    assert!(super::super::default_plugin_source(&plugins, "missing").is_err());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn legacy_local_plugin_sources_follow_relocations_only_when_missing() {
    let root =
        PathBuf::from(format!(".krabb-relocation-{}-{}", std::process::id(), super::super::now()));

    for (legacy, current) in [
        ("krabb-plugins/messaging/telegram", "krabb-plugins/channels/telegram"),
        ("krabb-plugins/tui", "krabb-plugins/clients/tui"),
    ] {
        let old = root.join(legacy);
        let new = root.join(current);

        fs::create_dir_all(&new).unwrap();

        let expected = fs::canonicalize(&new).unwrap();
        let absolute = std::env::current_dir().unwrap().join(&old);

        for source in [
            old.display().to_string(),
            format!("./{}", old.display()),
            absolute.display().to_string(),
            format!("file://{}", absolute.display()),
        ] {
            let resolved = resolve(&source, Some("local")).unwrap();

            assert_eq!(resolved.path, expected);
            assert!(resolved.temp.is_none());

            let canonical = if source.starts_with("file://") {
                format!("file://{}", expected.display())
            } else {
                expected.display().to_string()
            };

            assert_eq!(super::super::canonical_source(&source), canonical);
            assert!(resolve(&source, Some("wrong-revision")).is_err());
        }

        fs::create_dir_all(&old).unwrap();

        assert_eq!(
            resolve(&old.display().to_string(), None).unwrap().path,
            fs::canonicalize(&old).unwrap()
        );

        assert!(super::super::relocated_plugin_source(&old).is_none());
    }

    assert!(
        super::super::relocated_plugin_source(&root.join("krabb-plugins/messaging/missing"))
            .is_none()
    );

    assert!(super::super::relocated_plugin_source(&root.join("krabb-plugins/missing")).is_none());

    assert!(
        super::super::relocated_plugin_source(&root.join("other/messaging/telegram")).is_none()
    );

    assert!(super::super::relocated_plugin_source(Path::new("missing")).is_none());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn discovers_plugins_and_detects_source_changes() {
    let root = std::env::temp_dir().join(format!("krabb-discovery-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);

    init_at(&root).unwrap();

    let plugin = root.join("plugins/echo");

    fs::create_dir_all(plugin.join("bin")).unwrap();

    fs::write(
            plugin.join("krabb-plugin.toml"),
            "id = 'echo'\nversion = '0.1.0'\nprotocol = { major = 0, minor = 1 }\ncapabilities = ['model']\n",
        )
        .unwrap();

    let binary = plugin.join("bin").join(super::super::plugin_name("echo"));

    fs::write(&binary, "binary").unwrap();

    assert_eq!(installed_at(&root), vec!["echo"]);
    assert_eq!(binary_at("echo", &root), Some(binary.clone()));
    assert!(binary_at("../escape", &root).is_none());

    let default_source = root.join("repo/krabb-plugins/echo");
    let default_binary = root.join("repo/target/debug").join(super::super::plugin_name("echo"));

    fs::create_dir_all(&default_source).unwrap();
    fs::create_dir_all(default_binary.parent().unwrap()).unwrap();
    fs::write(&default_binary, "default binary").unwrap();

    assert_eq!(plugin_binary(&default_source, "echo", true), Some(default_binary));

    let categorized_source = root.join("repo/krabb-plugins/intelligence/codex");

    let categorized_binary =
        root.join("repo/target/debug").join(super::super::plugin_name("codex"));

    fs::create_dir_all(&categorized_source).unwrap();

    fs::write(
        categorized_source.join("krabb-plugin.toml"),
        "id = 'codex'\nversion = '0.1.0'\nprotocol = { major = 0, minor = 1 }\n",
    )
    .unwrap();

    fs::write(&categorized_binary, "categorized binary").unwrap();

    assert_eq!(
        super::super::default_plugin_source(&root.join("repo/krabb-plugins"), "codex").unwrap(),
        categorized_source
    );

    assert_eq!(
        plugin_binary(&root.join("repo/krabb-plugins/intelligence/codex"), "codex", true),
        Some(categorized_binary)
    );

    let entry = super::super::Entry {
        source: plugin.display().to_string(),
        revision: String::new(),
        pinned: false,
        default: false,
        hash: String::new(),
        version: "0.1.0".into(),
        protocol: Protocol::CURRENT,
        capabilities: vec!["model".into()],
        permissions: Vec::new(),
        variables: Vec::new(),
        settings: Vec::new(),
        commands: Vec::new(),
        linked: false,
        state: None,
    };

    assert!(changed(&root, "echo", &entry).unwrap());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn update_modes_are_explicit() {
    let root = std::env::temp_dir().join(format!("krabb-updates-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();

    assert!(super::super::updates(&root, "off").is_ok());
    assert!(super::super::updates(&root, "check").is_ok());
    assert!(super::super::updates(&root, "prompt").is_ok());
    assert!(super::super::updates(&root, "auto").is_ok());
    assert!(super::super::updates(&root, "invalid").is_err());

    assert!(
        super::super::changed(
            &root,
            "missing",
            &super::super::Entry {
                source: root.join("missing").display().to_string(),
                revision: String::new(),
                pinned: false,
                default: false,
                hash: String::new(),
                version: "0.1.0".into(),
                protocol: Protocol::CURRENT,
                capabilities: Vec::new(),
                permissions: Vec::new(),
                variables: Vec::new(),
                settings: Vec::new(),
                commands: Vec::new(),
                linked: false,
                state: None,
            }
        )
        .is_err()
    );

    let _ = fs::remove_dir_all(root);
}

#[test]
fn manifests_declare_typing_indicators_compatibly() {
    let older: Manifest = toml::from_str(
        "id = \"telegram\"\nversion = \"0.1.0\"\ncapabilities = [\"channel\"]\n\
         [protocol]\nmajor = 0\nminor = 2\n",
    )
    .unwrap();

    assert_eq!(older.typing, None);
    assert!(older.validate().is_ok());
    assert!(!toml::to_string(&older).unwrap().contains("typing"));

    let declared: Manifest = toml::from_str(
        "id = \"slack\"\nversion = \"0.1.0\"\ncapabilities = [\"channel\"]\n\
         [protocol]\nmajor = 0\nminor = 2\n[typing]\nlifetime = 120\nstop = true\n",
    )
    .unwrap();

    assert_eq!(declared.typing, Some(crate::typing::Indicator { lifetime: 120, stop: true }));
    assert!(declared.validate().is_ok());

    let parsed: Manifest = toml::from_str(&toml::to_string(&declared).unwrap()).unwrap();

    assert_eq!(parsed.typing, declared.typing);

    let mut invalid = declared.clone();

    invalid.typing = Some(crate::typing::Indicator { lifetime: 0, stop: false });

    assert!(invalid.validate().unwrap_err().contains("typing lifetime"));

    invalid.typing = declared.typing;
    invalid.capabilities = vec!["model".into()];

    assert!(invalid.validate().unwrap_err().contains("Only channel plugins"));

    assert!(
        toml::from_str::<Manifest>(
            "id = \"slack\"\nversion = \"0.1.0\"\ncapabilities = [\"channel\"]\n\
             [protocol]\nmajor = 0\nminor = 2\n[typing]\nlifetime = 120\nstops = true\n",
        )
        .is_err()
    );

    let channels = Path::new(env!("CARGO_MANIFEST_DIR")).join("../krabb-plugins/channels");

    for (id, lifetime, stop) in [
        ("telegram", 5, false),
        ("discord", 10, false),
        ("slack", 120, true),
        ("signal", 15, true),
        ("whatsapp", 25, false),
        ("line", 20, false),
    ] {
        let text = fs::read_to_string(channels.join(id).join("krabb-plugin.toml")).unwrap();
        let manifest: Manifest = toml::from_str(&text).unwrap();

        assert_eq!(manifest.typing, Some(crate::typing::Indicator { lifetime, stop }), "{id}");
        assert!(manifest.validate().is_ok(), "{id}");
    }
}

#[test]
fn manifest_round_trips() {
    let value = Manifest {
        id: "echo".into(),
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
    };

    let text = toml::to_string(&value).unwrap();
    let parsed: Manifest = toml::from_str(&text).unwrap();

    assert_eq!(parsed.id, "echo");
    assert!(value.validate().is_ok());

    let mut escaped = value.clone();

    escaped.version = "0.1.0\u{1b}[2J".into();

    assert!(escaped.validate().unwrap_err().contains("visible text"));

    let mut needy = value.clone();

    needy.krabb = Some("99.0.0".into());

    assert!(needy.validate().is_ok());

    assert_eq!(
        needy.needs_newer_krabb().unwrap(),
        "Plugin echo 0.1.0 needs Krabb 99.0.0 or newer.\nUpdate Krabb with `krabb update`."
    );

    needy.krabb = Some("0.0.1".into());

    assert!(needy.needs_newer_krabb().is_none());

    needy.krabb = Some("soon".into());

    assert!(needy.validate().unwrap_err().contains("must name a Krabb version"));

    let mut described = value;

    described.commands.push(CommandSpec {
        name: "echo".into(),
        description: "Echo\u{1b}]52;c;eA==\u{7}".into(),
        interactive: false,
    });

    assert!(described.validate().is_err());
}

#[test]
fn plugin_commands_reserve_native_names_and_detect_duplicates() {
    assert!(super::super::native_command("status"));
    assert!(super::super::native_command("schedule"));
    assert!(super::super::native_command("memory"));
    assert!(super::super::native_command("tui"));
    assert!(super::super::native_command("data"));

    let root = test_root("commands");
    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();

    let mut lock = super::super::Lock::default();

    lock.plugins.insert(
        "first".into(),
        super::super::Entry {
            source: "first".into(),
            revision: String::new(),
            pinned: false,
            default: false,
            hash: String::new(),
            version: "0.1.0".into(),
            protocol: Protocol::CURRENT,
            capabilities: Vec::new(),
            permissions: Vec::new(),
            variables: Vec::new(),
            settings: Vec::new(),
            commands: vec![CommandSpec {
                name: "login".into(),
                description: "Log in.".into(),
                interactive: false,
            }],

            linked: false,
            state: None,
        },
    );

    super::super::save_lock_at(&root, &lock).unwrap();

    let help = super::super::help_text_with_plugins(&root).unwrap();

    assert!(help.contains("Plugin Commands:"));
    assert!(help.contains("login"));
    assert!(help.find("Plugin Commands:") < help.find("Options:"));

    assert!(
        super::super::validate_commands(
            &root,
            "second",
            &[],
            &[CommandSpec {
                name: "login".into(),
                description: "Log in.".into(),
                interactive: false,
            }]
        )
        .is_err()
    );

    assert!(
        super::super::validate_commands(
            &root,
            "third-party",
            &[],
            &[CommandSpec {
                name: "memory".into(),
                description: "Shadow Krabb memory.".into(),
                interactive: false,
            }]
        )
        .is_err()
    );

    assert!(
        super::super::validate_commands(
            &root,
            "sqlite",
            &["store".to_owned()],
            &[CommandSpec {
                name: "data".into(),
                description: "Manage structured SQLite data.".into(),
                interactive: false,
            }]
        )
        .is_ok()
    );

    assert!(
        super::super::validate_commands(
            &root,
            "zep",
            &["memory".to_owned()],
            &[CommandSpec {
                name: "memory".into(),
                description: "Search and manage memories.".into(),
                interactive: false,
            }]
        )
        .is_ok()
    );

    assert!(
        super::super::validate_commands(
            &root,
            "memory",
            &["memory".to_owned()],
            &[CommandSpec {
                name: "memory".into(),
                description: "Search and manage memories.".into(),
                interactive: false,
            }]
        )
        .is_ok()
    );

    assert!(
        super::super::validate_commands(
            &root,
            "tui",
            &["client".to_owned()],
            &[CommandSpec {
                name: "tui".into(),
                description: "Open the terminal interface.".into(),
                interactive: true,
            }]
        )
        .is_ok()
    );

    assert!(
        super::super::validate_commands(
            &root,
            "second",
            &[],
            &[CommandSpec {
                name: "status".into(),
                description: "Shadow status.".into(),
                interactive: false,
            }]
        )
        .is_err()
    );

    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn conditional_native_commands_follow_installed_capabilities() {
    let root = test_root("ask-command");
    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(root.join("plugins/fake/bin")).unwrap();

    let mut lock = super::super::Lock::default();

    lock.plugins.insert(
        "fake".into(),
        super::super::Entry {
            source: "local".into(),
            revision: "local".into(),
            pinned: false,
            default: false,
            hash: String::new(),
            version: "0.1.0".into(),
            protocol: Protocol::CURRENT,
            capabilities: vec!["model".into()],
            permissions: Vec::new(),
            variables: Vec::new(),
            settings: Vec::new(),
            linked: false,
            commands: vec![CommandSpec {
                name: "model-console".into(),
                description: "Open the model console.".into(),
                interactive: false,
            }],
            state: None,
        },
    );

    super::super::save_lock_at(&root, &lock).unwrap();

    assert!(!super::super::available_commands(&root).unwrap().contains_key("ask"));
    assert!(!super::super::available_commands(&root).unwrap().contains_key("session"));
    assert!(!super::super::available_commands(&root).unwrap().contains_key("delivery"));
    assert!(!super::super::available_commands(&root).unwrap().contains_key("data"));

    let help = super::super::help_text_with_plugins(&root).unwrap();

    let native = help
        .split("Commands:")
        .nth(1)
        .and_then(|section| section.split("Conditional Commands:").next())
        .unwrap();

    let conditional = help
        .split("Conditional Commands:")
        .nth(1)
        .and_then(|section| section.split("Plugin Commands:").next())
        .unwrap();

    assert!(native.lines().any(|line| line.trim_start().starts_with("ask ")));
    assert!(!conditional.contains("ask"));
    assert!(!conditional.contains("session"));
    assert!(!conditional.contains("delivery"));
    assert!(!native.lines().any(|line| line.trim_start().starts_with("schedule ")));

    let binary = root.join("plugins/fake/bin").join(super::super::plugin_name("fake"));

    fs::write(binary, b"plugin").unwrap();

    let mut commands = super::super::available_commands(&root).unwrap();

    assert!(!commands.contains_key("ask"));
    assert_eq!(commands["session"][0].0, "__runtime.session");
    assert!(!commands.contains_key("delivery"));
    assert_eq!(super::super::model_plugin_at(&root, "fake").unwrap(), "fake");

    let session_args = ["list", "--json"].map(str::to_owned);

    super::super::session_command(&session_args, &root, false).await.unwrap();

    lock.plugins.insert(
        "channel".into(),
        super::super::Entry {
            source: "local".into(),
            revision: "local".into(),
            pinned: false,
            default: false,
            hash: String::new(),
            version: "0.1.0".into(),
            protocol: Protocol::CURRENT,
            capabilities: vec!["channel".into()],
            permissions: Vec::new(),
            variables: Vec::new(),
            settings: Vec::new(),
            linked: false,
            commands: Vec::new(),
            state: None,
        },
    );

    super::super::save_lock_at(&root, &lock).unwrap();

    let binary = root.join("plugins/channel/bin").join(super::super::plugin_name("channel"));

    fs::create_dir_all(binary.parent().unwrap()).unwrap();
    fs::write(binary, b"plugin").unwrap();
    commands = super::super::available_commands(&root).unwrap();

    assert_eq!(commands["delivery"][0].0, "__runtime.delivery");

    let delivery_args = ["list", "--json"].map(str::to_owned);

    super::super::delivery_command(&delivery_args, &root, false).await.unwrap();

    let help = super::super::help_text_with_plugins(&root).unwrap();

    let conditional = help
        .split("Conditional Commands:")
        .nth(1)
        .and_then(|section| section.split("Plugin Commands:").next())
        .unwrap();

    let plugin = help.split("Plugin Commands:").nth(1).unwrap();

    assert!(native.lines().any(|line| line.trim_start().starts_with("ask ")));
    assert!(!conditional.contains("ask"));
    assert!(conditional.contains("session"));
    assert!(conditional.contains("delivery"));
    assert!(!conditional.contains("model-console"));
    assert!(plugin.contains("model-console"));

    lock.plugins.insert(
        "scheduler".into(),
        super::super::Entry {
            source: "local".into(),
            revision: "local".into(),
            pinned: false,
            default: false,
            hash: String::new(),
            version: "0.1.0".into(),
            protocol: Protocol::CURRENT,
            capabilities: vec!["scheduler".into()],
            permissions: Vec::new(),
            variables: Vec::new(),
            settings: Vec::new(),
            linked: false,
            commands: Vec::new(),
            state: None,
        },
    );

    super::super::save_lock_at(&root, &lock).unwrap();

    assert!(!super::super::available_commands(&root).unwrap().contains_key("schedule"));

    let binary = root.join("plugins/scheduler/bin").join(super::super::plugin_name("scheduler"));

    fs::create_dir_all(binary.parent().unwrap()).unwrap();
    fs::write(binary, b"plugin").unwrap();

    let help = super::super::help_text_with_plugins(&root).unwrap();

    let native = help
        .split("Commands:")
        .nth(1)
        .and_then(|section| section.split("Conditional Commands:").next())
        .unwrap();

    let conditional = help
        .split("Conditional Commands:")
        .nth(1)
        .and_then(|section| section.split("Plugin Commands:").next())
        .unwrap();

    let plugin = help.split("Plugin Commands:").nth(1).unwrap();

    assert!(!native.lines().any(|line| line.trim_start().starts_with("schedule ")));

    assert_eq!(
        conditional.lines().filter(|line| line.trim_start().starts_with("schedule ")).count(),
        1
    );

    assert!(!plugin.contains("schedule"));

    let _ = fs::remove_dir_all(root);
}

#[test]
fn krabb_owned_plugin_commands_are_conditional_native_commands() {
    let root = test_root("first-party-commands");
    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();

    let entry = |id: &str, capability: &str, name: &str, interactive: bool| super::super::Entry {
        source: "local".into(),
        revision: "local".into(),
        pinned: false,
        default: false,
        hash: String::new(),
        version: "0.1.0".into(),
        protocol: Protocol::CURRENT,
        capabilities: vec![capability.into()],
        permissions: Vec::new(),
        variables: Vec::new(),
        settings: Vec::new(),
        linked: false,
        commands: vec![CommandSpec {
            name: name.into(),
            description: format!("Run the {id} command."),
            interactive,
        }],
        state: None,
    };

    let mut lock = super::super::Lock::default();

    lock.plugins.insert("memory".into(), entry("memory", "memory", "memory", false));
    lock.plugins.insert("tui".into(), entry("tui", "client", "tui", true));
    lock.plugins.insert("sqlite".into(), entry("sqlite", "store", "data", false));
    lock.plugins.insert("codex".into(), entry("codex", "model", "codex", false));
    super::super::save_lock_at(&root, &lock).unwrap();

    let unavailable = super::super::available_commands(&root).unwrap();

    for name in ["memory", "tui", "data"] {
        assert!(!unavailable.contains_key(name));
    }

    for id in ["memory", "tui", "sqlite"] {
        let binary = root.join("plugins").join(id).join("bin").join(super::super::plugin_name(id));

        fs::create_dir_all(binary.parent().unwrap()).unwrap();
        fs::write(binary, b"plugin").unwrap();
    }

    let commands = super::super::available_commands(&root).unwrap();

    assert_eq!(commands["memory"][0].0, "__runtime.memory");
    assert_eq!(commands["tui"][0].0, "__runtime.tui");
    assert_eq!(commands["data"][0].0, "__runtime.data");
    assert_eq!(commands["codex"][0].0, "codex");

    let help = super::super::help_text_with_plugins(&root).unwrap();

    let native = help
        .split("Commands:")
        .nth(1)
        .and_then(|section| section.split("Conditional Commands:").next())
        .unwrap();

    let conditional = help
        .split("Conditional Commands:")
        .nth(1)
        .and_then(|section| section.split("Plugin Commands:").next())
        .unwrap();

    let plugin = help.split("Plugin Commands:").nth(1).unwrap();

    for name in ["memory", "tui", "data"] {
        assert!(!native.lines().any(|line| line.trim_start().starts_with(&format!("{name} "))));

        assert!(conditional.lines().any(|line| line.trim_start().starts_with(&format!("{name} "))));

        assert!(!plugin.lines().any(|line| line.trim_start().starts_with(&format!("{name} "))));
    }

    assert!(plugin.lines().any(|line| line.trim_start().starts_with("codex ")));

    assert!(
        super::super::validate_commands(
            &root,
            "third-party",
            &[],
            &[CommandSpec {
                name: "memory".into(),
                description: "Shadow memory.".into(),
                interactive: false,
            }]
        )
        .is_err()
    );

    assert!(
        super::super::validate_commands(
            &root,
            "third-party",
            &[],
            &[CommandSpec {
                name: "data".into(),
                description: "Shadow SQLite data.".into(),
                interactive: false,
            }]
        )
        .is_err()
    );

    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn plugin_removal_preserves_state_owned_by_conditional_commands() {
    let root = test_root("plugin-removal-state");
    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();

    let entry = |capability: &str| super::super::Entry {
        source: "local".into(),
        revision: "local".into(),
        pinned: false,
        default: false,
        hash: String::new(),
        version: "0.1.0".into(),
        protocol: Protocol::CURRENT,
        capabilities: vec![capability.into()],
        permissions: Vec::new(),
        variables: Vec::new(),
        settings: Vec::new(),
        linked: false,
        commands: Vec::new(),
        state: None,
    };

    let catalog = root.join("data/sessions/index.json");
    let mut store = super::super::state::Store::load(&catalog).unwrap();

    store.create("kept", "test").unwrap();
    store.save().unwrap();

    let mut lock = super::super::Lock::default();

    lock.plugins.insert("model-one".into(), entry("model"));

    assert_eq!(super::super::last_plugin_state(&lock, "model-one", &root), (true, false));

    assert!(
        super::super::ensure_no_orphaned_plugin_state(&lock, "model-one", &root)
            .unwrap_err()
            .to_string()
            .contains("krabb session delete")
    );

    let second_model = "second";

    fs::create_dir_all(root.join("plugins").join(second_model).join("bin")).unwrap();

    fs::write(
        root.join("plugins")
            .join(second_model)
            .join("bin")
            .join(super::super::plugin_name(second_model)),
        "plugin",
    )
    .unwrap();

    lock.plugins.insert(second_model.into(), entry("model"));

    assert_eq!(super::super::last_plugin_state(&lock, "model-one", &root), (false, false));
    assert!(super::super::ensure_no_orphaned_plugin_state(&lock, "model-one", &root).is_ok());

    let mut store = super::super::state::Store::load(&catalog).unwrap();

    store
        .reply(
            "kept",
            Message {
                id: "delivery-user".into(),
                session: "kept".into(),
                role: Role::User,
                sender: None,
                content: vec![Content::Text { text: "pending".into() }],
            },
            "delivery-1",
            "test",
            "chat",
            None,
            "pending",
        )
        .unwrap();

    store.save().unwrap();

    lock.plugins.clear();
    lock.plugins.insert("channel-one".into(), entry("channel"));

    assert_eq!(super::super::last_plugin_state(&lock, "channel-one", &root), (false, true));

    super::super::save_lock_at(&root, &lock).unwrap();

    let error = super::super::remove_at(
        super::super::PluginRemove { id: "channel-one".into(), yes: true },
        &root,
    )
    .unwrap_err();

    assert!(error.to_string().contains("krabb delivery"), "{error}");
    assert!(super::super::load_lock_at(&root).unwrap().plugins.contains_key("channel-one"));

    let purged = super::super::purge_state_at(&root, false, true).await.unwrap();

    assert_eq!(purged["deliveries"], 1);
    assert!(super::super::sessions_at(&root).unwrap().outbox.is_empty());

    let purged = super::super::purge_state_at(&root, true, false).await.unwrap();

    assert_eq!(purged["sessions"], 1);

    let _ = fs::remove_dir_all(root);
}
