use super::*;

#[test]
fn banner_rows_have_consistent_width() {
    let widths = BANNER
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.chars().count())
        .collect::<Vec<_>>();

    assert!(!widths.is_empty());
    assert!(widths.iter().all(|width| *width == widths[0]));
    assert!(BANNER.contains("██╗  ██╗"));
    assert!(BANNER.contains("███████║"));
    assert!(BANNER.contains("╚═════╝"));
    assert!(!BANNER.ends_with('\n'));
}

#[test]
fn narrow_terminals_get_a_banner_that_does_not_wrap() {
    let width = BANNER.lines().map(|line| line.chars().count()).max().unwrap();

    assert!(width < usize::from(BANNER_COLUMNS));
    assert_eq!(banner(BANNER_COLUMNS), BANNER);
    assert_eq!(banner(BANNER_COLUMNS - 1), "\nKrabb");
    assert_eq!(banner(0), "\nKrabb");
}

#[test]
fn cli_exposes_global_modes_and_aliases() {
    let cli = Cli::try_parse_from(["krabb", "--json", "--debug", "--verbose", "status"]).unwrap();

    assert!(cli.json);
    assert!(cli.debug);
    assert!(cli.verbose);

    let cli = Cli::try_parse_from(["krabb", "version", "--json"]).unwrap();

    assert!(matches!(cli.command, Command::Version(Output { json: true })));

    let cli = Cli::try_parse_from(["krabb", "status", "--json"]).unwrap();

    assert!(matches!(cli.command, Command::Status(Output { json: true })));

    let cli = Cli::try_parse_from(["krabb", "--json", "doctor"]).unwrap();

    assert!(cli.json);

    let cli = Cli::try_parse_from(["krabb", "doctor", "--fix"]).unwrap();

    assert!(matches!(cli.command, Command::Doctor(DoctorArgs { fix: true, bundle: None })));

    let cli = Cli::try_parse_from(["krabb", "service", "status", "--json"]).unwrap();

    assert!(cli.json);

    let cli = Cli::try_parse_from(["krabb", "service", "restart"]).unwrap();

    assert!(matches!(cli.command, Command::Service { command: ServiceCommand::Restart }));

    let error = Cli::try_parse_from(["krabb", "service"]).unwrap_err();
    let help = error.to_string();

    assert_eq!(error.kind(), ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand);
    assert!(help.contains("Usage: krabb service"));
    assert!(help.contains("status"));
    assert!(help.contains("start"));
    assert!(help.contains("stop"));
    assert!(help.contains("restart"));
    assert!(help.contains("--json"));
    assert!(help.contains("--debug"));
    assert!(help.contains("--verbose"));
    assert!(help.contains("alias: -H"));

    let cli = Cli::try_parse_from(["krabb", "service", "install", "--force"]).unwrap();

    assert!(matches!(
        cli.command,
        Command::Service {
            command: ServiceCommand::Install(super::super::ServiceInstall {
                force: true,
                system: false
            })
        }
    ));

    let cli = Cli::try_parse_from(["krabb", "service", "uninstall", "-y"]).unwrap();

    assert!(matches!(
        cli.command,
        Command::Service {
            command: ServiceCommand::Remove(super::super::ServiceRemove { yes: true })
        }
    ));

    let cli =
        Cli::try_parse_from(["krabb", "plugin", "uninstall", "tools", "-y", "--force"]).unwrap();

    assert!(matches!(
        cli.command,
        Command::Plugin {
            command: super::super::PluginCommand::Remove(super::super::PluginUninstall {
                ids,
                yes: true,
                force: true,
            })
        } if ids == ["tools"]
    ));

    let cli =
        Cli::try_parse_from(["krabb", "plugin", "uninstall", "codex", "telegram", "-y"]).unwrap();

    assert!(matches!(
        cli.command,
        Command::Plugin {
            command: super::super::PluginCommand::Remove(super::super::PluginUninstall {
                ids,
                yes: true,
                force: false,
            })
        } if ids == ["codex", "telegram"]
    ));

    assert!(matches!(
        Cli::try_parse_from(["krabb", "plugin", "remove", "tools", "-y"]).unwrap().command,
        Command::Plugin { command: super::super::PluginCommand::Remove(super::super::PluginUninstall {
            ids, yes: true, force: false,
        }) } if ids == ["tools"]
    ));

    assert!(Cli::try_parse_from(["krabb", "service", "remove", "-y"]).is_err());

    let cli = Cli::try_parse_from([
        "krabb", "plugin", "install", "tui", "codex", "tools", "--link", "-y",
    ])
    .unwrap();

    assert!(matches!(
        cli.command,
        Command::Plugin {
            command: super::super::PluginCommand::Install(super::super::PluginInstall {
                ids,
                source: None,
                revision: None,
                link: true,
                unstable: false,
                yes: true,
                quiet: false,
            })
        } if ids == ["tui", "codex", "tools"]
    ));

    let cli = Cli::try_parse_from([
        "krabb",
        "plugin",
        "install",
        "custom",
        "--source",
        "./plugin",
        "--revision",
        "abc123",
    ])
    .unwrap();

    assert!(matches!(
        cli.command,
        Command::Plugin {
            command: super::super::PluginCommand::Install(super::super::PluginInstall {
                ids,
                source: Some(source),
                revision: Some(revision),
                link: false,
                unstable: false,
                yes: false,
                quiet: false,
            })
        } if ids == ["custom"] && source == "./plugin" && revision == "abc123"
    ));

    let cli = Cli::try_parse_from(["krabb", "plugin", "update", "-y"]).unwrap();

    assert!(matches!(
        cli.command,
        Command::Plugin {
            command: super::super::PluginCommand::Update(super::super::PluginUpdate {
                yes: true,
                json: false
            })
        }
    ));

    let tui_help = super::super::external_command_help(
        "tui",
        "Open the TUI; the Krabb daemon must be running.",
        false,
    );

    assert!(tui_help.contains("Usage: krabb tui [OPTIONS]"));
    assert!(tui_help.contains("daemon must be running"));
    assert!(tui_help.contains("--once <prompt>"));
    assert!(tui_help.contains("instead of the configured one."));
    assert!(super::super::external_command_help_requested("tui", &["tui".into(), "help".into()]));
    assert!(super::super::external_command_help_requested("tui", &["tui".into(), "--help".into()]));

    assert!(!super::super::external_command_help_requested(
        "codex",
        &["codex".into(), "help".into()]
    ));

    let codex_help = super::super::external_command_help(
        "codex",
        "Manage Codex sign-in and list available models.",
        false,
    );

    assert!(codex_help.contains("login [--device]"));
    assert!(codex_help.contains("  models            List models"));
    assert!(!codex_help.contains("models list"));
    assert!(!codex_help.contains("setup"));

    // Setup joins the command list before `help` and the closing hint, aligned with every row.
    let codex_setup = super::super::external_command_help(
        "codex",
        "Manage Codex sign-in and list available models.",
        true,
    );

    assert!(
        codex_setup
            .contains("Commands:\n  login [--device]       Sign in to your Codex account.\n")
    );

    assert!(codex_setup.contains(
        "  models                 List models available to this Codex account.\n  \
         setup [--no-activate]  Securely configure declared secrets and settings.\n  \
         help                   Show this help.\n\nRun `krabb codex <command> --help`"
    ));

    assert!(codex_setup.ends_with("for command-specific help."));

    let telegram_setup = super::super::external_command_help("telegram", "Talk on Telegram.", true);

    assert_eq!(
        telegram_setup,
        "Talk on Telegram.\n\nUsage: krabb telegram [ARGUMENTS]...\n\nCommands:\n  \
         setup [--no-activate]  Securely configure declared secrets and settings."
    );

    assert!(
        super::super::external_command_output(&serde_json::json!({"text": "Signed in."}), false)
            .unwrap()
            .contains("Signed in.")
    );

    assert!(
        super::super::external_command_output(&serde_json::json!({"text": "Signed in."}), true)
            .unwrap()
            .contains("\"text\"")
    );

    assert!(
        super::super::external_command_help("memory", "Manage memory.", false)
            .starts_with("Manage memory.\n\nUsage: krabb memory [ARGUMENTS]...")
    );

    assert_eq!(super::super::external_command_args("memory", &["--help".into()]), ["help"]);
    assert_eq!(super::super::external_command_args("data", &["--help".into()]), ["help"]);

    assert_eq!(
        super::super::external_command_args(
            "data",
            &["table".into(), "create".into(), "--help".into()]
        ),
        ["help"]
    );

    assert_eq!(
        super::super::external_command_args(
            "data",
            &["--json".into(), "database".into(), "list".into()]
        ),
        ["database", "list"]
    );

    assert_eq!(
        super::super::external_command_args("memory", &["search".into(), "tea".into()]),
        ["search", "tea"]
    );

    assert_eq!(
        super::super::format_data_command_output(
            &["database".into(), "list".into()],
            &serde_json::json!({"databases": []})
        ),
        "No databases found."
    );

    assert_eq!(
        super::super::format_data_command_output(
            &["database".into(), "list".into()],
            &serde_json::json!({"databases": ["foo", "bar"]})
        ),
        "Databases:\n├─ foo\n└─ bar"
    );

    assert_eq!(
        super::super::format_data_command_output(
            &["table".into(), "list".into(), "foo".into()],
            &serde_json::json!({"tables": ["bar", "baz"]})
        ),
        "Tables in foo:\n├─ bar\n└─ baz"
    );

    assert_eq!(
        super::super::format_data_command_output(
            &["table".into(), "create".into(), "notes".into(), "note".into(),],
            &serde_json::json!({"columns": []})
        ),
        "Created empty table notes.note.\n\nAdd a column with:\n  krabb data column add notes note NAME TYPE"
    );

    let structured = serde_json::json!({"databases": ["notes"]});

    assert_eq!(
        super::super::external_command_output(&structured, true).unwrap(),
        "{\n  \"databases\": [\n    \"notes\"\n  ]\n}"
    );

    let session =
        SessionCli::try_parse_from(["session", "new", "main", "--model", "test", "--json"])
            .unwrap();

    assert!(session.json);

    let session = SessionCli::try_parse_from(["session", "new", "main"]).unwrap();

    assert!(matches!(session.command, SessionCommand::New(SessionNew { model: None, .. })));

    let session = SessionCli::try_parse_from(["session", "show", "main", "--json"]).unwrap();

    assert!(session.json);

    let session =
        SessionCli::try_parse_from(["session", "delete", "main", "--yes", "--json"]).unwrap();

    assert!(session.json);

    let delivery =
        DeliveryCli::try_parse_from(["delivery", "retry", "item", "--yes", "--json"]).unwrap();

    assert!(delivery.json);

    let cli = Cli::try_parse_from(["krabb", "export", "--json"]).unwrap();

    assert!(cli.json);

    let cli = Cli::try_parse_from(["krabb", "export", "."]).unwrap();

    assert!(matches!(
        cli.command,
        Command::Export(KrabbfileExport { destination: Some(path), path: None, force: false })
            if path == Path::new(".")
    ));

    let cli = Cli::try_parse_from(["krabb", "export", "--force"]).unwrap();

    assert!(matches!(cli.command, Command::Export(KrabbfileExport { force: true, .. })));

    let cli = Cli::try_parse_from(["krabb", "validate", "--path", "Krabbfile", "--json"]).unwrap();

    assert!(cli.json);

    assert!(
        matches!(cli.command, Command::Validate(KrabbfileValidate { path: Some(path) }) if path == Path::new("Krabbfile"))
    );

    assert_eq!(default_krabbfile_path(), Path::new("./Krabbfile"));

    assert_eq!(
        krabbfile_output_path(None, Some(PathBuf::from("."))).unwrap(),
        Path::new("./Krabbfile")
    );

    assert!(krabbfile_output_path(Some(PathBuf::from("one")), Some(PathBuf::from("two"))).is_err());

    let help = Cli::command().render_help().to_string();

    assert!(help.contains("Set up Krabb step by step, or run single steps."));
    assert!(help.contains("-h, --help"));
    assert!(help.contains("alias: -H"));
    assert!(help.contains("-v, --version"));
    assert!(help.contains("--verbose"));
    assert!(!help.contains("--verbose..."));
    assert!(!help.contains("Plugin Commands:"));
    assert!(!help.lines().any(|line| line.trim_start().starts_with("schedule ")));
    assert!(!help.lines().any(|line| line.trim_start().starts_with("memory ")));
    assert!(!help.lines().any(|line| line.trim_start().starts_with("tui ")));

    for argument in ["-h", "-H", "--help"] {
        let error = Cli::try_parse_from(["krabb", argument]).unwrap_err();

        assert_eq!(error.kind(), ErrorKind::DisplayHelp);
    }

    for argument in ["-v", "-V", "--version"] {
        let error = Cli::try_parse_from(["krabb", argument]).unwrap_err();

        assert_eq!(error.kind(), ErrorKind::DisplayVersion);
    }
}

#[test]
fn plugin_install_accepts_multiple_ids_and_limits_explicit_sources() {
    let (linked, sources) = super::super::plugin_sources(super::super::PluginInstall {
        ids: vec!["tui".into(), "codex".into()],
        source: None,
        revision: None,
        link: true,
        unstable: false,
        yes: true,
        quiet: false,
    })
    .unwrap();

    assert!(linked);

    assert_eq!(
        sources.iter().map(|source| source.id.as_str()).collect::<Vec<_>>(),
        ["tui", "codex"]
    );

    assert!(sources.iter().all(|source| source.yes));

    assert!(install_sources(&["tui", "codex"], Some("./plugin"), false, false).is_err());
    assert!(install_sources(&["tui", "tui"], None, false, false).is_err());
}

#[test]
fn state_commands_check_the_home_schema_first() {
    let gated =
        |args: &[&str]| super::super::schema_gated(&Cli::try_parse_from(args).unwrap().command);

    assert!(gated(&["krabb", "status"]));
    assert!(gated(&["krabb", "init"]));
    assert!(gated(&["krabb", "plugin", "install", "tui"]));
    assert!(!gated(&["krabb", "init", "--force"]));
    assert!(!gated(&["krabb", "version"]));
    assert!(!gated(&["krabb", "completion", "bash"]));
    assert!(!gated(&["krabb", "service", "stop"]));
    assert!(!gated(&["krabb", "backup", "restore", "krabb-old"]));
    assert!(gated(&["krabb", "backup", "list"]));
}

type Sources = Result<(bool, Vec<super::super::Source>), Box<dyn std::error::Error + Send + Sync>>;

fn install_sources(ids: &[&str], source: Option<&str>, link: bool, unstable: bool) -> Sources {
    super::super::plugin_sources(super::super::PluginInstall {
        ids: ids.iter().map(|id| (*id).into()).collect(),
        source: source.map(Into::into),
        revision: None,
        link,
        unstable,
        yes: false,
        quiet: false,
    })
}

#[test]
fn unstable_plugin_installs_resolve_from_the_index_only() {
    let install = |ids: &[&str], source: Option<&str>, link: bool| {
        install_sources(ids, source, link, true)
            .map(|(_, sources)| sources.len())
            .map_err(|error| error.to_string())
    };

    assert_eq!(install(&["tui", "codex"], None, false), Ok(2));

    assert!(install(&["tui@0.1.0"], None, false).unwrap_err().contains("plugin version"));
    assert!(install(&["tui@latest"], None, false).unwrap_err().contains("plugin version"));
    assert!(install(&["tui"], Some("./plugin"), false).unwrap_err().contains("--source"));
    assert!(install(&["tui"], None, true).unwrap_err().contains("--link"));
}

#[test]
fn plugin_install_accepts_pinned_release_versions() {
    let install =
        |ids: &[&str], source: Option<&str>, link: bool| install_sources(ids, source, link, false);

    let (_, sources) = install(&["tui@0.2.0-rc.1", "codex", "slack@latest"], None, false).unwrap();

    assert_eq!(sources[0].id, "tui");
    assert_eq!(sources[0].version.as_deref(), Some("0.2.0-rc.1"));
    assert_eq!(sources[1].version, None);
    assert_eq!(sources[2].version, None);

    assert!(matches!(
        Cli::try_parse_from(["krabb", "plugin", "versions", "tui"]).unwrap().command,
        Command::Plugin { command: crate::cli::PluginCommand::Versions(Id { id }) } if id == "tui"
    ));

    assert!(install(&["tui@main"], None, false).is_err());
    assert!(install(&["tui@0.1.0"], None, true).is_err());
    assert!(install(&["tui@0.1.0"], Some("./tui"), false).is_err());
    assert!(install(&["tui@0.1.0", "tui@0.2.0"], None, false).is_err());
    assert!(install(&["@0.1.0"], None, false).is_err());
}

#[test]
fn linked_plugin_install_requires_a_plugin_source_in_the_working_directory() {
    let root = test_root("linkable-plugin-source");

    let sources = [super::super::Source {
        id: "memory".into(),
        source: None,
        revision: None,
        version: None,
        yes: true,
    }];

    assert_eq!(
        super::super::ensure_linkable_sources(true, &sources, &root).unwrap_err().to_string(),
        concat!(
            "No linkable plugins were found in the current working directory. ",
            "Run this command from the repository root or specify a local plugin with --source PATH."
        )
    );

    let plugin = root.join("krabb-plugins/memory");

    fs::create_dir_all(&plugin).unwrap();
    super::super::ensure_linkable_sources(true, &sources, &root).unwrap();
    super::super::ensure_linkable_sources(false, &sources, &root).unwrap();

    let explicit = [super::super::Source {
        id: "memory".into(),
        source: Some("./memory".into()),
        revision: None,
        version: None,
        yes: true,
    }];

    super::super::ensure_linkable_sources(true, &explicit, &root).unwrap();

    let _ = fs::remove_dir_all(root);
}

#[test]
fn root_help_detection_leaves_subcommand_help_to_clap() {
    assert!(super::super::root_help_requested(&[]));
    assert!(super::super::root_help_requested(&["help".into()]));
    assert!(super::super::root_help_requested(&["--json".into(), "help".into()]));
    assert!(super::super::root_help_requested(&["--help".into()]));
    assert!(!super::super::root_help_requested(&["help".into(), "status".into()]));
    assert!(!super::super::root_help_requested(&["status".into(), "--help".into()]));
}

#[test]
fn cli_parses_completion_shells_and_generates_commands() {
    for (name, expected) in [
        ("bash", "complete -F"),
        ("fish", "complete -c krabb"),
        ("powershell", "Register-ArgumentCompleter"),
        ("zsh", "#compdef krabb"),
    ] {
        let cli = Cli::try_parse_from(["krabb", "completion", name]).unwrap();
        let Command::Completion { shell } = cli.command else {
            panic!("completion command was not parsed");
        };

        let mut output = Vec::new();
        let mut command = super::super::completion_command();
        generate_completion(shell, &mut command, NAME, &mut output);
        let output = String::from_utf8(output).unwrap();

        assert!(output.contains(expected), "completion output for {name} was unexpected");
        assert!(output.contains("schedule"), "schedule missing from {name} completion");
        assert!(output.contains("data"), "data missing from {name} completion");
        assert!(output.contains("retry"), "schedule actions missing from {name} completion");
        assert!(output.contains("setup"), "plugin setup missing from {name} completion");
        assert!(output.contains("worktree"), "worktree missing from {name} completion");
        assert!(output.contains("no-activate"), "setup options missing from {name} completion");
        assert!(output.contains("session"), "session missing from {name} completion");
        assert!(output.contains("delivery"), "delivery missing from {name} completion");
    }

    assert!(Cli::try_parse_from(["krabb", "completion", "nu"]).is_err());

    let schedule = Cli::try_parse_from([
        "krabb",
        "schedule",
        "add",
        "--after",
        "300",
        "--retries",
        "2",
        "check the backup",
    ])
    .unwrap();

    assert!(matches!(
        schedule.command,
        Command::Schedule(super::super::ScheduleArgs {
            command: Some(super::super::ScheduleCommand::Add(super::super::ScheduleValues { values }))
        }) if values == ["--after", "300", "--retries", "2", "check the backup"]
    ));

    let schedule_help = Cli::try_parse_from(["krabb", "schedule", "help"]).unwrap();

    assert!(matches!(
        schedule_help.command,
        Command::Schedule(super::super::ScheduleArgs {
            command: Some(super::super::ScheduleCommand::Help)
        })
    ));

    assert!(super::super::schedule_help().contains("--shell"));
    assert!(super::super::schedule_help().contains("--cron <EXPRESSION>"));
    assert!(super::super::schedule_help().contains("--missed <POLICY>"));
    assert!(super::super::schedule_help().contains("--retries <COUNT>"));
    assert!(super::super::schedule_help().contains("--on-failure <POLICY>"));
    assert!(super::super::schedule_help().contains("--message-channel"));
    assert!(super::super::schedule_help().contains("--message-thread"));
    assert!(super::super::schedule_help().contains("Options:"));

    assert!(
        super::super::schedule_help()
            .contains("  approve <ID> [-y|--yes]   Approve a pending task without prompting")
    );

    assert!(!super::super::schedule_help().contains("For recurring schedules, add"));

    let memory = Cli::try_parse_from(["krabb", "memory", "search", "banana"]).unwrap();

    assert!(matches!(
        memory.command,
        Command::Memory(super::super::NativePluginCommandArgs { args })
            if args == ["search", "banana"]
    ));

    let tui = Cli::try_parse_from(["krabb", "tui", "--once", "ping"]).unwrap();

    assert!(matches!(
        tui.command,
        Command::Tui(super::super::NativePluginCommandArgs { args }) if args == ["--once", "ping"]
    ));

    let data = Cli::try_parse_from(["krabb", "data", "database", "list"]).unwrap();

    assert!(matches!(
        data.command,
        Command::Data(super::super::NativePluginCommandArgs { args })
            if args == ["database", "list"]
    ));

    let data_help = Cli::try_parse_from(["krabb", "data", "help"]).unwrap();

    assert!(matches!(
        data_help.command,
        Command::Data(super::super::NativePluginCommandArgs { args }) if args == ["help"]
    ));

    let memory_help = Cli::try_parse_from(["krabb", "memory", "help"]).unwrap();

    assert!(matches!(
        memory_help.command,
        Command::Memory(super::super::NativePluginCommandArgs { args }) if args == ["help"]
    ));

    assert_eq!(completion_name_from(Some(std::ffi::OsStr::new("/usr/bin/krabb"))), "krabb");
    assert_eq!(completion_name_from(Some(std::ffi::OsStr::new("C:\\bin\\krabb.exe"))), "krabb");
    assert_eq!(completion_name_from(Some(std::ffi::OsStr::new("/usr/bin/krabb"))), NAME);
    assert_eq!(completion_name_from(Some(std::ffi::OsStr::new("other"))), NAME);

    let cli = Cli::try_parse_from(["krabb", "init", "--force", "--yes"]).unwrap();

    assert!(matches!(cli.command, Command::Init(InitArgs { force: true, yes: true, .. })));
    assert!(Cli::try_parse_from(["krabb", "init", "--yes"]).is_ok());
    assert!(super::super::validate_init_flags(false, true).is_err());
    assert!(super::super::validate_init_flags(true, true).is_ok());
}

#[test]
fn init_preserves_existing_state_and_force_resets_the_home() {
    let root = test_root("init-force");
    let _ = fs::remove_dir_all(&root);

    super::super::init_at_with_force(&root, false).unwrap();
    fs::write(root.join("config.toml"), "update = 'auto'\n").unwrap();
    fs::write(root.join("plugins/keep"), "plugin state").unwrap();
    fs::write(root.join("sessions.json"), "session state").unwrap();
    fs::write(root.join("data/system/KRAB.md"), "custom identity").unwrap();
    fs::write(root.join("data/system/KLAW.md"), "custom behavior").unwrap();

    super::super::init_at_with_force(&root, false).unwrap();

    assert_eq!(fs::read_to_string(root.join("config.toml")).unwrap(), "update = 'auto'\n");
    assert!(root.join("plugins/keep").exists());

    assert_eq!(fs::read_to_string(root.join("data/system/KRAB.md")).unwrap(), "custom identity");

    let active = super::super::lock_at(&root, "daemon.lock").unwrap();

    assert!(super::super::reset_home(&root).is_err());
    assert!(root.join("plugins/keep").exists());

    drop(active);

    super::super::init_at_with_force(&root, true).unwrap();

    assert!(fs::read_to_string(root.join("config.toml")).unwrap().contains("plugins = \"prompt\""));

    assert!(!root.join("plugins/keep").exists());
    assert!(!root.join("sessions.json").exists());

    let personality = fs::read_to_string(root.join("data/system/KRAB.md")).unwrap();
    let behavior = fs::read_to_string(root.join("data/system/KLAW.md")).unwrap();

    assert!(personality.contains("Personality Instructions"));
    assert!(personality.contains("You are Krabb"));
    assert!(personality.contains("Plain and direct"));
    assert!(behavior.contains("Behavioral Instructions"));
    assert!(behavior.contains("Verify important claims"));

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn init_refuses_to_reset_a_symlinked_home() {
    use std::os::unix::fs::symlink;

    let parent = test_root("init-symlink");
    let target = parent.join("target");
    let home = parent.join("home");
    let _ = fs::remove_dir_all(&parent);

    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("keep"), "user data").unwrap();
    symlink(&target, &home).unwrap();

    assert!(super::super::reset_home(&home).is_err());
    assert_eq!(fs::read_to_string(target.join("keep")).unwrap(), "user data");

    let _ = fs::remove_dir_all(parent);
}

#[test]
fn doctor_fix_creates_only_missing_safe_state() {
    let root = test_root("doctor-fix");
    let _ = fs::remove_dir_all(&root);

    super::super::doctor_at(&root, false, false, None).unwrap();

    assert!(!root.exists());

    super::super::doctor_at(&root, true, false, None).unwrap();

    assert!(root.join("config.toml").is_file());
    assert!(root.join("plugins").is_dir());
    assert!(root.join("data/system/KRAB.md").is_file());
    assert!(root.join("data/system/KLAW.md").is_file());

    fs::write(root.join("data/system/KRAB.md"), "custom identity").unwrap();
    fs::write(root.join("config.toml"), "[updates]\nplugins = 'auto'\n").unwrap();
    super::super::doctor_at(&root, true, false, None).unwrap();

    assert_eq!(
        fs::read_to_string(root.join("config.toml")).unwrap(),
        "[updates]\nplugins = 'auto'\n"
    );

    assert_eq!(fs::read_to_string(root.join("data/system/KRAB.md")).unwrap(), "custom identity");

    let _ = fs::remove_dir_all(root);
}

#[test]
fn doctor_health_requires_valid_required_state() {
    assert!(super::super::doctor_healthy(true, Some(true), true, true, true, true));
    assert!(!super::super::doctor_healthy(false, None, true, true, true, true));
    assert!(!super::super::doctor_healthy(true, Some(false), true, true, true, true));
    assert!(!super::super::doctor_healthy(true, Some(true), false, true, true, true));
    assert!(!super::super::doctor_healthy(true, Some(true), true, false, true, true));
    assert!(!super::super::doctor_healthy(true, Some(true), true, true, false, true));
    assert!(!super::super::doctor_healthy(true, Some(true), true, true, true, false));
}

#[test]
fn command_parser_keeps_prompt_words() {
    let cli = Cli::try_parse_from([
        "krabb",
        "ask",
        "--provider",
        "local",
        "--model",
        "local",
        "hello",
        "world",
    ])
    .unwrap();

    assert!(matches!(
        cli.command,
        Command::Ask(super::super::Ask { prompt, provider, .. })
            if prompt == ["hello", "world"] && provider.as_deref() == Some("local")
    ));

    assert!(Cli::try_parse_from(["krabb", "ask", "--provider", "local"]).is_err());
    assert!(Cli::try_parse_from(["krabb", "ask", "--provider", "local", "hello"]).is_ok());
    assert!(Cli::try_parse_from(["krabb", "ask", "hello"]).is_ok());
    assert!(Cli::try_parse_from(["krabb", "ask", "--plugin", "local", "hello"]).is_err());

    for args in [
        vec!["krabb", "ask", "hello", "--model", "literal"],
        vec!["krabb", "ask", "--", "--model", "literal"],
    ] {
        let cli = Cli::try_parse_from(args).unwrap();

        assert!(matches!(cli.command, Command::Ask(super::super::Ask { prompt, model: None, .. })
                if prompt.ends_with(&["--model".into(), "literal".into()])));
    }

    let help = Cli::command().find_subcommand("ask").unwrap().clone().render_help().to_string();

    assert!(help.contains("--provider <PROVIDER>"));
    assert!(help.contains("--model <MODEL>"));
    assert!(!help.contains("--plugin"));
    assert!(help.contains("--quote <QUOTE>"));

    let quoted =
        Cli::try_parse_from(["krabb", "ask", "--quote", "earlier answer", "explain"]).unwrap();

    assert!(
        matches!(quoted.command, Command::Ask(super::super::Ask { quote: Some(quote), prompt, .. }) if quote == "earlier answer" && prompt == ["explain"])
    );

    let cli =
        Cli::try_parse_from(["krabb", "ask", "--provider", "local", "--model", "local", "hello"])
            .unwrap();

    assert!(
        matches!(cli.command, Command::Ask(super::super::Ask { prompt, .. }) if prompt == ["hello"])
    );
}

#[test]
fn manifest_reader_rejects_wrong_files() {
    let root = std::env::temp_dir().join(format!("krabb-manifest-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("krabb-plugin.toml"), "id = 'echo'\nversion = '0.1.0'\nprotocol = { major = 0, minor = 1 }\ncapabilities = ['model']\n").unwrap();

    assert_eq!(read_manifest(&root).unwrap().id, "echo");

    fs::write(root.join("krabb-plugin.toml"), "broken = true\n").unwrap();

    assert!(read_manifest(&root).is_none());

    let error = read_manifest_checked(&root).unwrap_err().to_string();

    assert!(error.contains("manifest parse failed at"));
    assert!(error.contains("krabb-plugin.toml"));

    fs::write(
            root.join("krabb-plugin.toml"),
            "id = 'Echo'\nversion = '0.1.0'\nprotocol = { major = 0, minor = 1 }\ncapabilities = ['model']\n",
        )
        .unwrap();

    let error = read_manifest_checked(&root).unwrap_err().to_string();

    assert!(error.contains("manifest validation failed at"));
    assert!(error.contains("Plugin IDs must contain lowercase letters"));

    let _ = fs::remove_dir_all(root);
}

#[test]
fn plugin_list_rejects_invalid_visible_manifests() {
    let root = test_root("plugin-list-invalid");

    fs::create_dir_all(root.join("plugins/broken")).unwrap();
    fs::write(root.join("plugins/broken/krabb-plugin.toml"), "broken = true\n").unwrap();

    assert!(super::super::list_at(&root, None, 1, true).is_err());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn formats_plugin_inventory_as_a_tree() {
    let output = super::super::format_plugin_list(
        &[serde_json::json!({
            "id": "codex",
            "version": "1.2.3",
            "health": "ready",
            "protocol": {"major": 0, "minor": 1},
            "capabilities": ["model", "vision"],
            "commands": [{"name": "codex"}],
            "permissions": ["network", "process"]
        })],
        1,
    )
    .unwrap();

    assert_eq!(
        output,
        "Plugins (1–1 of 1, page 1 of 1)\n└─ codex@v1.2.3\n   ├─ Ready\n   ├─ Capabilities include model, vision\n   ├─ Uses protocol version 0.1\n   ├─ Commands include codex\n   └─ Permissions include network, process"
    );
}

#[test]
fn plugin_inventory_describes_each_runtime_state_with_its_next_step() {
    let manifest: super::super::Manifest = toml::from_str(
            "id = 'telegram'\nversion = '0.1.0'\nprotocol = { major = 0, minor = 1 }\ncapabilities = ['channel']\nsecrets = ['KRABB_TELEGRAM_TOKEN']\n",
        )
        .unwrap();

    let item = super::super::plugin_summary(&manifest, "ready");
    let output = super::super::format_plugin_list(std::slice::from_ref(&item), 1).unwrap();

    assert_eq!(item["setup_command"], "krabb plugin setup telegram");
    assert!(output.contains("Ready"));
    assert!(output.contains("Set up credentials with `krabb plugin setup telegram`"));
    assert!(!output.contains("Health is ready"));
    assert_eq!(item["commands"], serde_json::json!([]));

    let item = super::super::plugin_summary(&manifest, "missing");
    let output = super::super::format_plugin_list(&[item], 1).unwrap();

    assert!(output.contains("Binary is missing, so reinstall the plugin from its source"));

    let line = |health: &str, reason: Option<&str>, next: Option<&str>| {
        let mut item = super::super::plugin_summary(&manifest, health);

        item["reason"] = reason.into();
        item["next"] = next.into();

        let output = super::super::format_plugin_list(&[item], 1).unwrap();

        output.lines().nth(2).unwrap().trim_start_matches("   ├─ ").to_owned()
    };

    assert_eq!(line("installed", None, None), "Installed");
    assert_eq!(line("needs setup", None, Some("krabb plugin setup telegram")), "Needs setup");

    assert_eq!(
        line("configured", None, Some("krabb service start")),
        "Configured, but the runtime is not running, so run `krabb service start`"
    );

    assert_eq!(
        line("failed to start", Some("Rejected."), Some("krabb plugin setup telegram")),
        "Failed to start: Rejected, so run `krabb plugin setup telegram`"
    );

    assert_eq!(line("failed to start", None, None), "Failed to start");
    assert_eq!(line("missing program", None, None), "Missing a program it runs");

    assert_eq!(
        line("missing program", None, Some("Install signal-cli.")),
        "Missing a program it runs: Install signal-cli"
    );
}

#[test]
fn plugin_inventory_uses_tree_rows_and_pages_of_five() {
    let items = (0..7)
        .rev()
        .map(|index| {
            serde_json::json!({
                "id": format!("plugin-{index:02}"),
                "version": "1.0.0",
                "health": "ready",
                "protocol": {"major": 0, "minor": 1},
                "capabilities": ["model"],
                "commands": [],
                "permissions": []
            })
        })
        .collect::<Vec<_>>();

    let first_page = super::super::format_plugin_list(&items, 1).unwrap();

    assert!(first_page.starts_with("Plugins (1–5 of 7, page 1 of 2)\n├─ plugin-00@v1.0.0"));
    assert!(first_page.contains("│  └─ No permissions\n\n├─ plugin-01"));
    assert!(!first_page.contains("plugin-05"));

    let second_page = super::super::format_plugin_list(&items, 2).unwrap();

    assert!(second_page.starts_with("Plugins (6–7 of 7, page 2 of 2)\n├─ plugin-05"));
    assert!(second_page.contains("└─ plugin-06@v1.0.0"));
    assert!(super::super::format_plugin_list(&items, 3).unwrap_err().contains("1 to 2"));
    assert_eq!(super::super::format_plugin_list(&[], 1).unwrap(), super::super::NO_PLUGINS);
    assert!(super::super::NO_PLUGINS.ends_with("Install one with `krabb plugin install <id>`."));
}

#[test]
fn session_inventory_prioritizes_working_sessions_and_paginates() {
    let items = (0..7)
        .map(|index| {
            serde_json::json!({
                "id": format!("session-{index:02}"),
                "model": "provider/model",
                "status": "idle",
                "created": 1735776000,
                "updated": 1735862400 + index,
                "messages": 3
            })
        })
        .collect::<Vec<_>>();

    let mut items = items;

    items[0]["status"] = serde_json::json!("working");
    items[6]["archived"] = serde_json::json!(true);

    let value = serde_json::json!({"items": items});

    let first_page = super::super::format_session_list(&value, 1).unwrap();

    assert!(first_page.starts_with("Sessions (1–5 of 7, page 1 of 2)\n├─ session-00 | working"));

    assert!(first_page.contains("│  ├─ Uses model provider/model"));
    assert!(first_page.contains("Created on 2025-01-02"));
    assert!(first_page.contains("Has 3 messages\n\n"));
    assert!(!first_page.contains("session-06"));

    let second_page = super::super::format_session_list(&value, 2).unwrap();

    assert!(second_page.starts_with("Sessions (6–7 of 7, page 2 of 2)"));
    assert!(second_page.contains("session-06 | archived"));
    assert!(super::super::format_session_list(&value, 3).unwrap_err().contains("sessions"));

    assert_eq!(
        super::super::format_session_list(&serde_json::json!({"items": []}), 1).unwrap(),
        "No sessions yet.\nStart a conversation with `krabb tui`."
    );
}

#[test]
fn delivery_inventory_groups_details_and_pages() {
    let items = (0..6)
        .map(|index| {
            serde_json::json!({
                "id": format!("delivery-{index}"),
                "channel": "telegram",
                "status": if index == 0 { "uncertain" } else { "pending" },
                "attempts": index,
                "error": if index == 0 { "network unavailable" } else { "" }
            })
        })
        .collect::<Vec<_>>();

    let value = serde_json::json!({"items": items});
    let first_page = super::super::format_delivery_list(&value, 1).unwrap();

    assert!(
        first_page.starts_with("Deliveries (1–5 of 6, page 1 of 2)\n├─ delivery-0 | uncertain")
    );

    assert!(first_page.contains("│  ├─ Sent through telegram"));
    assert!(first_page.contains("│  └─ Last attempt failed. Network unavailable."));
    assert!(first_page.contains("\n\n├─ delivery-1 | pending"));
    assert!(!first_page.contains("delivery-5"));
    assert!(super::super::format_delivery_list(&value, 3).unwrap_err().contains("deliveries"));

    assert_eq!(
        super::super::format_delivery_list(&serde_json::json!({"items": []}), 1).unwrap(),
        "No pending deliveries.\nEvery reply has been delivered."
    );
}

#[test]
fn cli_errors_keep_all_message_lines_flush_left() {
    assert_eq!(
        super::super::format_cli_error(
            "Could not update plugins.\n\nThe tools plugin could not be updated.\nBinary missing."
        ),
        "Could not update plugins.\n\nThe tools plugin could not be updated.\nBinary missing."
    );

    assert_eq!(super::super::format_cli_error(""), "The command could not be completed.");
}

#[test]
fn list_commands_accept_page_numbers() {
    let cli = Cli::try_parse_from(["krabb", "plugin", "list", "2", "--json"]).unwrap();

    assert!(matches!(
        cli.command,
        Command::Plugin {
            command: super::super::PluginCommand::List(super::super::ListOutput {
                page: 2,
                json: true
            })
        }
    ));

    let cli = SessionCli::try_parse_from(["session", "list", "3"]).unwrap();

    assert!(matches!(
        cli.command,
        SessionCommand::List(super::super::ListOutput { page: 3, json: false })
    ));

    let cli = DeliveryCli::try_parse_from(["delivery", "list", "4"]).unwrap();

    assert!(matches!(
        cli.command,
        DeliveryCommand::List(super::super::ListOutput { page: 4, json: false })
    ));
}

#[test]
fn plugin_ids_are_single_safe_path_components() {
    assert!(super::super::valid("telegram"));
    assert!(super::super::valid("plugin-2"));
    assert!(!super::super::valid("../escape"));
    assert!(!super::super::valid("Telegram"));
}

#[test]
fn encodes_unsafe_channel_routing_in_session_ids() {
    let session = super::super::session_id("slack", "CABC123", Some("+15551234567"));

    assert!(super::super::valid(&session));
    assert!(session.starts_with("slack-x"));
    assert_ne!(session, "slack-CABC123-thread-+15551234567");
}

#[test]
fn sentence_keeps_terminal_punctuation() {
    assert_eq!(super::super::sentence("ready"), "Ready.");
    assert_eq!(super::super::sentence("Ready"), "Ready.");
    assert_eq!(super::super::sentence("Ready!"), "Ready!");
    assert_eq!(super::super::sentence("Ready?"), "Ready?");
    assert_eq!(super::super::sentence("Ready."), "Ready.");
    assert_eq!(super::super::sentence("  Denied: plugin not found  "), "Plugin not found.");
    assert_eq!(super::super::sentence("  "), "Unknown error.");
}
