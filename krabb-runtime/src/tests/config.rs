use super::*;

#[test]
fn default_is_safe() {
    let config = Config::default();

    assert_eq!(config.name, "Krabb");
    assert_eq!(config.updates.plugins, "prompt");
    assert_eq!(config.approval, "prompt");
    assert_eq!(config.approval_mode(), super::super::ApprovalMode::Prompt);
    assert!(config.validate().is_ok());
    assert!(Config { name: "\n".into(), ..Config::default() }.validate().is_err());

    assert!(
        Config {
            updates: crate::UpdatesConfig { plugins: "unsafe".into(), ..Default::default() },
            ..Config::default()
        }
        .validate()
        .is_err()
    );

    for update in ["off", "check", "auto"] {
        assert!(
            Config {
                updates: crate::UpdatesConfig { plugins: update.into(), ..Default::default() },
                ..Config::default()
            }
            .validate()
            .is_ok()
        );
    }

    for approval in ["off", "prompt", "auto"] {
        assert!(Config { approval: approval.into(), ..Config::default() }.validate().is_ok());
    }

    assert!(Config { approval: "unsafe".into(), ..Config::default() }.validate().is_err());

    for id in [krabb_core::client::TUI, krabb_core::client::CLI] {
        let channels = BTreeMap::from([(id.to_owned(), crate::ChannelConfig::default())]);
        let error = Config { channels, ..Config::default() }.validate().unwrap_err();

        assert!(error.contains("reserved for a built-in client"), "{error}");
    }
}

#[test]
fn krabbfile_validation_reports_the_first_error() {
    let mut file = Krabbfile { version: "0.2".into(), config: Config::default(), plugins: vec![] };

    assert_eq!(file.validate().unwrap_err(), "unsupported version 0.2 (expected 0.1)");

    file.version = KRABBFILE_VERSION.into();
    file.config.updates.plugins = "invalid".into();

    assert!(file.validate().unwrap_err().starts_with("configuration:"));

    file.config = Config::default();

    file.plugins.push(KrabbPlugin {
        id: "Bad ID".into(),
        source: "local".into(),
        revision: String::new(),
        version: "0.1.0".into(),
        capabilities: vec![],
    });

    assert!(file.validate().unwrap_err().contains("invalid ID"));
}

#[test]
fn covers_runtime_helpers() {
    assert_eq!(super::super::sentence("hello"), "Hello.");
    assert_eq!(super::super::sentence("Already!"), "Already!");
    assert_eq!(super::super::sentence(""), "Unknown error.");
    assert!(super::super::confirm_action(true, true, "Proceed?").unwrap());
    assert!(super::super::confirm_action(false, true, "Proceed?").is_err());

    assert_eq!(
        super::super::diagnostic("https://user:secret@example.com/path"),
        "https://[redacted]@example.com/path"
    );

    assert_eq!(
        super::super::redact_diagnostic("Authorization: Bearer secret"),
        "Authorization: [redacted]"
    );

    for capability in [
        Capability::Model,
        Capability::Vision,
        Capability::Channel,
        Capability::Store,
        Capability::Memory,
        Capability::Scheduler,
        Capability::Tool,
        Capability::Mcp,
        Capability::Speech,
        Capability::Client,
        Capability::Resource,
        Capability::Agent,
        Capability::Runner,
    ] {
        assert!(!super::super::capability_name(&capability).is_empty());
    }

    for name in [
        "help",
        "init",
        "hatch",
        "doctor",
        "status",
        "version",
        "completion",
        "plugin",
        "session",
        "delivery",
        "service",
        "ask",
        "export",
        "validate",
        "import",
    ] {
        assert!(super::super::native_command(name));
    }

    assert!(!super::super::native_command("custom"));

    assert!(super::super::valid("memory-2"));
    assert!(!super::super::valid("Memory"));
    assert!(!super::super::valid(""));

    for approval in ["off", "prompt", "auto"] {
        let config = Config { approval: approval.into(), ..Config::default() };

        assert_eq!(config.approval_mode().enabled(), approval != "off");
    }

    assert_eq!(super::super::ApprovalMode::Off, super::super::ApprovalMode::Off);
    assert!(super::super::plugin_name("memory").contains("memory"));

    assert_eq!(
        super::super::command_label(&Command::Init(InitArgs {
            steps: Vec::new(),
            provider: None,
            preset: None,
            channel: None,
            force: false,
            yes: false,
        })),
        "init"
    );

    assert_eq!(
        super::super::command_label(&Command::Doctor(DoctorArgs { fix: false, bundle: None })),
        "doctor"
    );

    assert_eq!(super::super::command_label(&Command::Status(Output { json: false })), "status");
    assert_eq!(super::super::command_label(&Command::Version(Output { json: false })), "version");

    assert_eq!(
        super::super::command_label(&Command::Completion { shell: CompletionShell::Bash }),
        "completion"
    );

    assert_eq!(
        super::super::command_label(&Command::Plugin {
            command: super::super::PluginCommand::List(super::super::ListOutput {
                page: 1,
                json: false
            })
        }),
        "plugin"
    );

    assert_eq!(
        super::super::command_label(&Command::Service { command: ServiceCommand::Status }),
        "service"
    );

    assert_eq!(
        super::super::command_label(&Command::Export(super::super::KrabbfileExport {
            destination: None,
            path: None,
            force: false,
        })),
        "export"
    );

    assert_eq!(
        super::super::command_label(&Command::Validate(super::super::KrabbfileValidate {
            path: None
        })),
        "validate"
    );

    assert_eq!(
        super::super::command_label(&Command::Import(super::super::KrabbfileImport {
            path: None,
            yes: false,
            force: false
        })),
        "import"
    );

    assert_eq!(super::super::command_label(&Command::External(vec!["custom".into()])), "external");

    let command = super::super::git_command();

    assert_eq!(command.get_program(), "git");

    assert!(
        super::super::command_output_limited(&mut std::process::Command::new("true"), None, 0)
            .is_ok()
    );

    assert_eq!(super::super::read_output(std::io::Cursor::new(b"output")).unwrap(), b"output");

    assert!(
        super::super::read_output(std::io::Cursor::new(vec![
            b'x';
            super::super::COMMAND_OUTPUT + 1
        ]))
        .is_err()
    );

    let root = test_root("helpers");
    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(root.join("nested")).unwrap();
    fs::write(root.join("file"), b"123").unwrap();

    assert_eq!(super::super::staging_size(&root).unwrap(), 3);

    assert_eq!(super::super::staging_size(&root.join("file")).unwrap(), 3);
    assert_eq!(super::super::staging_size(&root.join("missing")).unwrap(), 0);

    assert!(super::super::read_bounded(&root.join("file"), 3).is_ok());
    assert!(super::super::read_bounded(&root.join("file"), 2).is_err());
    assert!(super::super::read_bounded(&root.join("missing"), 3).is_err());
    assert!(super::super::read_bounded(&root, 3).is_err());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn config_deserializes_with_defaults() {
    let config: Config = toml::from_str(
        "[channels.telegram]\nallow = [\"123\"]\n[clients.tui]\ntools = true\nshell = true\n",
    )
    .unwrap();

    assert_eq!(config.updates.plugins, "prompt");
    assert_eq!(config.approval, "prompt");
    assert_eq!(config.channels["telegram"].allow, Some(vec!["123".to_owned()]));
    assert!(config.channels["telegram"].tools.is_none());
    assert!(config.channels["telegram"].shell.is_none());
    assert!(!config.channels["telegram"].worktree);
    assert!(!super::super::ChannelConfig::default().worktree);

    let explicit: Config = toml::from_str("[channels.discord]\nworktree = true\n").unwrap();

    assert!(explicit.channels["discord"].worktree);
    assert!(config.client_tools("tui"));
    assert_eq!(config.clients["tui"].shell, Some(true));
    assert!(config.clients["tui"].theme);
    assert!(super::super::ClientConfig::default().theme);

    let channel_shell: Config =
        toml::from_str("approval = \"prompt\"\n[channels.telegram]\ntools = true\nshell = true\n")
            .unwrap();

    assert_eq!(channel_shell.channels["telegram"].tools, Some(true));
    assert_eq!(channel_shell.channels["telegram"].shell, Some(true));

    let schedule: Config =
        toml::from_str("timezone = \"Europe/Rome\"\n[schedules]\nmissed = \"coalesce\"\n").unwrap();

    assert!(schedule.validate().is_ok());

    let invalid_schedule: Config =
        toml::from_str("[schedules]\ntimezone = \"Mars/Olympus\"\nmissed = \"replay\"\n").unwrap();

    assert!(invalid_schedule.validate().is_err());

    let legacy: Config = toml::from_str("shell = true\n").unwrap();

    assert!(legacy.tui_shell());
    assert!(toml::to_string(&legacy).unwrap().contains("shell = true"));

    let explicit_disabled: Config =
        toml::from_str("shell = true\n[clients.tui]\nshell = false\n").unwrap();

    assert!(!explicit_disabled.tui_shell());

    let explicit_enabled: Config =
        toml::from_str("shell = false\n[clients.tui]\nshell = true\n").unwrap();

    assert!(explicit_enabled.tui_shell());

    let monochrome: Config = toml::from_str("[clients.tui]\ntheme = false\n").unwrap();

    assert!(!monochrome.clients["tui"].theme);
    assert!(Config::default().client_tools(krabb_core::client::TUI));
    assert!(monochrome.client_tools(krabb_core::client::TUI));
    assert!(!Config::default().client_tools("desktop"));
    assert!(!Config::default().tui_shell());

    let declined: Config =
        toml::from_str("approval = \"off\"\n[clients.tui]\ntools = false\n").unwrap();

    assert_eq!(declined.approval_mode(), super::super::ApprovalMode::Off);
    assert!(!declined.client_tools(krabb_core::client::TUI));
    assert!(!toml::to_string(&Config::default()).unwrap().contains("tools = true"));
    assert_eq!(super::super::ClientConfig::default().shell, None);
    assert!(toml::from_str::<Config>("unknown = true\n").is_err());
}

#[tokio::test]
async fn config_set_preserves_comments_validates_and_saves_the_tui_alias() {
    let root = test_root("config-set");

    std::fs::create_dir_all(&root).unwrap();

    let config_path = root.join("config.toml");

    std::fs::write(&config_path, "# keep this note\n[clients.tui]\nshell = false\n").unwrap();

    super::super::config_command(
        super::super::ConfigCommand::Set(super::super::ConfigSet {
            assignment: "clients.tui=true".into(),
            force: false,
        }),
        &root,
        true,
    )
    .await
    .unwrap();

    let saved = std::fs::read_to_string(&config_path).unwrap();
    let config: super::super::Config = toml::from_str(&saved).unwrap();

    assert!(saved.contains("# keep this note"));
    assert_eq!(config.clients["tui"].tools, Some(true));

    assert!(
        super::super::config_command(
            super::super::ConfigCommand::Set(super::super::ConfigSet {
                assignment: "clients.tui.shell=\"not a boolean\"".into(),
                force: false,
            }),
            &root,
            true,
        )
        .await
        .is_err()
    );

    assert_eq!(std::fs::read_to_string(&config_path).unwrap(), saved);

    std::fs::write(&config_path, "# legacy setting\nshell = true\n").unwrap();

    super::super::config_command(
        super::super::ConfigCommand::Set(super::super::ConfigSet {
            assignment: "clients.tui.shell=false".into(),
            force: false,
        }),
        &root,
        true,
    )
    .await
    .unwrap();

    let migrated = std::fs::read_to_string(&config_path).unwrap();
    let config: super::super::Config = toml::from_str(&migrated).unwrap();

    assert!(!migrated.starts_with("shell = true"));
    assert!(!config.tui_shell());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn parses_native_config_get_and_set_commands() {
    assert!(Cli::try_parse_from(["krabb", "config", "get", "clients.tui.tools"]).is_ok());
    assert!(Cli::try_parse_from(["krabb", "config", "set", "clients.tui=true"]).is_ok());

    assert!(Cli::try_parse_from(["krabb", "config", "set", "approval=prompt", "--force"]).is_ok());
}

#[test]
fn keeps_every_folder_of_this_home_from_the_tools_shell() {
    let manifest = Manifest {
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
    };

    let layout = krabb_file::Layout::current();
    let values = env_for(&manifest, &Config::default(), layout.data()).unwrap();

    let hidden = values
        .iter()
        .find(|(key, _)| key == "KRABB_HIDDEN")
        .map(|(_, value)| serde_json::from_str::<Vec<PathBuf>>(value).unwrap())
        .unwrap();

    for kind in krabb_file::Kind::ALL {
        assert!(hidden.iter().any(|path| path == layout.path(kind)), "{}", kind.name());
    }

    let provider = Manifest { id: "openai".into(), capabilities: vec!["model".into()], ..manifest };

    let mut config = Config::default();

    config.limits.reply_tokens = 9_000;

    let values = env_for(&provider, &config, layout.data()).unwrap();

    assert!(values.contains(&("KRABB_REPLY_TOKENS".into(), "9000".into())));
}

#[test]
fn config_values_accept_plain_words_as_text() {
    assert_eq!(super::super::setting_value("prompt").unwrap().as_str(), Some("prompt"));
    assert_eq!(super::super::setting_value("\"auto\"").unwrap().as_str(), Some("auto"));
    assert_eq!(super::super::setting_value("true").unwrap().as_bool(), Some(true));
    assert_eq!(super::super::setting_value("42").unwrap().as_integer(), Some(42));
    assert!(super::super::setting_value("two words").is_err());
}

#[test]
fn a_krabbfile_exported_before_keys_moved_still_reads() {
    let path =
        std::env::temp_dir().join(format!("krabb-old-krabbfile-{}.toml", std::process::id()));

    fs::write(
        &path,
        "version = \"0.1\"\nplugins = []\n\n[config]\nupdate = \"off\"\nupdates = \"frequent\"\n",
    )
    .unwrap();

    let file = super::super::read_krabbfile(&path).unwrap();
    let _ = fs::remove_file(&path);

    assert_eq!(file.config.updates.plugins, "off");
    assert_eq!(file.config.progress, crate::progress::Updates::Frequent);
}

#[test]
fn a_home_not_yet_migrated_still_loads_and_saves_with_moved_keys() {
    let root = super::test_root("unmigrated-config");

    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("config.toml"), "update = \"off\"\nhatch = \"member\"\n").unwrap();

    let config = super::super::load_config_at(&root).unwrap();

    assert_eq!(config.updates.plugins, "off");
    assert_eq!(config.personality.role, Some(crate::access::Role::Member));

    super::super::config::save_setting(&root, "approval", "auto".into()).unwrap();

    let saved = fs::read_to_string(root.join("config.toml")).unwrap();
    let _ = fs::remove_dir_all(&root);

    assert!(saved.contains("[updates]") && saved.contains("[personality]"), "{saved}");
    assert!(!saved.contains("hatch"), "{saved}");
}
