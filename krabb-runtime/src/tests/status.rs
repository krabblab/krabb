use super::*;

#[test]
fn an_earlier_daemon_is_flagged_and_restarted_first() {
    let current = super::super::plugins::runtime(serde_json::json!({
        "items": [],
        "build": super::super::version_label(),
    }))
    .unwrap();

    let earlier = super::super::plugins::runtime(serde_json::json!({"items": []})).unwrap();

    let odd =
        super::super::plugins::runtime(serde_json::json!({"items": [], "build": "x\u{1b}[2J"}))
            .unwrap();

    assert!(!current.stale());
    assert!(earlier.stale() && earlier.build.is_none());
    assert!(odd.build.is_none());

    let value = serde_json::json!({
        "health": "unhealthy",
        "health_details": ["the running daemon is another build"],
        "plugin_states": [{"id": "codex", "state": "failed to start", "next": "x"}],
    });

    let next = super::super::status::next_action(&value).unwrap();

    assert!(next.contains("`krabb service restart`"), "{next}");
}

#[test]
fn status_reads_as_a_tree_with_one_next_action() {
    let value = serde_json::json!({
        "version": super::super::VERSION,
        "health": "unhealthy",
        "daemon": "stopped",
        "intelligence": {
            "status": "configured",
            "plugins": ["codex", "gemini"]
        },

        "channels": {
            "status": "configured",
            "plugins": ["telegram", "discord"]
        },
    });

    assert_eq!(
        super::super::status_text(&value, 0),
        format!(
            "Krabb {} needs attention\n\
             ├─ Runtime: stopped\n\
             ├─ Intelligence: configured (codex, gemini)\n\
             ├─ Channels: configured (telegram, discord)\n\
             └─ Plugins: 0 installed",
            super::super::VERSION
        )
    );

    let healthy = serde_json::json!({
        "version": "0.1.0",
        "health": "healthy",
        "daemon": "running",
        "intelligence": {"status": "configured", "plugins": ["codex"]},
        "channels": {"status": "not configured", "plugins": []},
        "recovery": {"from": "0.0.9", "accepted": true},
    });

    assert_eq!(
        super::super::status_text(&healthy, 1),
        "Krabb 0.1.0 is healthy\n\
         ├─ Runtime: running\n\
         ├─ Intelligence: configured (codex)\n\
         ├─ Channels: not configured\n\
         ├─ Plugins: 1 installed\n\
         └─ Recovery point: Krabb 0.0.9 (kept)"
    );

    let config: Config = toml::from_str(
        "preset = 'standard'\n[roles.owner]\nelevation = 'packages'\n\
         [channels.telegram.roles]\nadmin = 'loose'\n[channels.discord]\nowner = 'ada'\n",
    )
    .unwrap();

    let roles =
        serde_json::json!({"health": "healthy", "access": super::super::status::access(&config)});

    let text = super::super::status_text(&roles, 0);

    assert!(
        text.contains(
            "└─ Access\n   \
             ├─ global: owner standard (admin packages), admin standard, member hardened, \
             guest restricted\n   \
             └─ channels.telegram: owner standard (admin packages), admin loose (admin \
             packages), member hardened, guest restricted"
        ),
        "{text}"
    );

    let older = serde_json::json!({"access": null});

    assert!(super::super::status_text(&older, 0).contains("Access: no preset"));

    let unfinished = serde_json::json!({"recovery": {"from": "0.0.9", "accepted": false}});

    assert!(
        super::super::status_text(&unfinished, 0)
            .ends_with("\n\nUndo the unfinished update with `krabb update --rollback`.")
    );

    assert_eq!(
        super::super::capability_text(&serde_json::json!({
            "status": "not configured",
            "plugins": [],
        })),
        "not configured"
    );
}

#[test]
fn status_places_each_plugin_on_its_path_with_a_next_action() {
    let entry = |capability: &str| super::super::Entry {
        source: String::new(),
        revision: String::new(),
        pinned: false,
        default: false,
        hash: String::new(),
        version: "0.1.0".into(),
        protocol: Protocol::CURRENT,
        capabilities: vec![capability.into()],
        permissions: Vec::new(),
        variables: Vec::new(),
        settings: Vec::new(),
        commands: Vec::new(),
        linked: false,
        state: None,
    };

    let model = entry("model");
    let active = vec!["openai".to_owned()];

    let state = |id, entry, configured, active: Option<&Vec<String>>, service| {
        let observed = super::super::status::Observed {
            active: active.map(Vec::as_slice),
            ..super::super::status::Observed::default()
        };

        let value = super::super::plugin_state(id, entry, configured, &observed, service);

        (value["state"].as_str().unwrap().to_owned(), value["next"].as_str().map(str::to_owned))
    };

    assert_eq!(state("openai", &model, false, Some(&active), true), ("ready".into(), None));

    assert_eq!(
        state("telegram", &model, false, None, true),
        ("needs setup".into(), Some("krabb plugin setup telegram".into()))
    );

    assert_eq!(
        state("gemini", &model, true, None, false),
        ("configured".into(), Some("krabb service install".into()))
    );

    assert_eq!(state("gemini", &model, true, None, true).1.unwrap(), "krabb service start");

    let failed = state("gemini", &model, true, Some(&active), true);

    assert_eq!(failed.0, "failed to start");
    assert_eq!(failed.1.unwrap(), "krabb service restart");

    let observe = |failure, missing| super::super::status::Observed {
        active: Some(active.as_slice()),
        failure,
        missing,
        closed: false,
        pending: false,
        grouped: false,
    };

    let failure = super::super::StartFailure::new("Gemini rejected the API key (401).");

    let rejected =
        super::super::plugin_state("gemini", &model, true, &observe(Some(&failure), None), true);

    assert_eq!(rejected["state"], "failed to start");
    assert_eq!(rejected["reason"], "Gemini rejected the API key (401).");
    assert_eq!(rejected["next"], "krabb plugin setup gemini");

    let help = "Install signal-cli from https://github.com/AsamK/signal-cli#installation.";
    let signal = entry("channel");

    for (configured, expected) in [(true, "missing program"), (false, "needs setup")] {
        let value = super::super::plugin_state(
            "signal",
            &signal,
            configured,
            &observe(None, Some(help)),
            true,
        );

        assert_eq!(value["state"], expected);
    }

    let loaded = vec!["signal".to_owned()];

    let missing = super::super::status::Observed {
        active: Some(loaded.as_slice()),
        failure: None,
        missing: Some(help),
        closed: false,
        pending: false,
        grouped: false,
    };

    assert_eq!(
        super::super::plugin_state("signal", &signal, false, &missing, true)["next"],
        help,
        "a loaded plugin that cannot find its program is not ready"
    );

    let closed = super::super::status::Observed {
        active: Some(loaded.as_slice()),
        closed: true,
        ..super::super::status::Observed::default()
    };

    let value = super::super::plugin_state("signal", &signal, false, &closed, true);
    let setting = "krabb config set channels.signal.owner=<your ID>";

    assert_eq!(value["state"], "closed");
    assert_eq!(value["next"], setting);

    assert_eq!(
        super::super::status::next_action(&serde_json::json!({"plugin_states": [value]})).unwrap(),
        format!("Open signal to yourself with `{setting}`, then restart Krabb.")
    );

    let next = |state: &str, next: &str| {
        let value =
            serde_json::json!({"plugin_states": [{"id": "codex", "state": state, "next": next}]});
        let text = super::super::status_text(&value, 1);

        text.rsplit("\n\n").next().unwrap().to_owned()
    };

    assert_eq!(
        next("configured", "krabb service start"),
        "Start codex with `krabb service start`."
    );

    assert_eq!(
        next("configured", "krabb service install"),
        "Install the service with `krabb service install`."
    );

    assert!(next("failed to start", "krabb service restart").starts_with("The log at "));

    assert_eq!(
        next("failed to start", "krabb plugin setup codex"),
        "Set up codex again with `krabb plugin setup codex`."
    );

    assert_eq!(next("missing program", help), help);

    let reasoned = super::super::status_text(
        &serde_json::json!({"plugin_states": [{"id": "gemini", "state": "failed to start",
            "reason": "Gemini rejected the API key (401).", "next": "krabb plugin setup gemini"}]}),
        1,
    );

    assert!(reasoned.contains("gemini: failed to start (Gemini rejected the API key (401))"));

    let unready = serde_json::json!({
        "health": "unhealthy",
        "health_details": ["selected intelligence plugin is not ready"],
        "plugin_states": [{"id": "codex", "state": "failed to start", "next": "krabb service restart"}],
    });

    assert!(
        super::super::status_text(&unready, 1)
            .ends_with(" shows why codex failed.\nRestart codex with `krabb service restart`.")
    );

    assert_eq!(state("tui", &entry("client"), true, Some(&active), true).0, "ready");

    let text = super::super::status_text(
        &serde_json::json!({"plugin_states": [
            {"id": "openai", "state": "ready", "next": null},
            {"id": "telegram", "state": "needs setup", "next": "krabb plugin setup telegram"},
        ]}),
        2,
    );

    assert!(text.ends_with(
        "└─ Plugins: 2 installed\n   ├─ openai: ready\n   └─ telegram: needs setup\n\n\
         Set up telegram with `krabb plugin setup telegram`."
    ));
}

#[test]
fn status_health_treats_channels_as_optional_and_explains_unhealthy_state() {
    assert_eq!(super::super::status_health(true, true, false, false, false), ("healthy", vec![]));

    assert_eq!(
        super::super::status_health(true, true, true, false, true),
        (
            "unhealthy",
            vec![
                "no channel is ready or the selected channel is not ready",
                "plugin commands have name conflicts",
            ],
        )
    );

    assert_eq!(
        super::super::status_health(false, false, false, false, false),
        (
            "unhealthy",
            vec!["configuration is invalid", "selected intelligence plugin is not ready"],
        )
    );
}

#[test]
fn status_names_the_next_command_for_an_incomplete_home() {
    let details = vec!["configuration is invalid", "selected intelligence plugin is not ready"];

    assert_eq!(
        super::super::explain(details.clone(), false, false),
        [
            "configuration is missing (run `krabb init`)",
            "no intelligence plugin is installed (run `krabb plugin install <provider>`)",
        ]
    );

    assert_eq!(super::super::explain(details.clone(), true, true), details);
}

#[test]
fn formats_status_health_details_only_when_present() {
    let mut value = serde_json::json!({
        "version": super::super::VERSION,
        "health": "unhealthy",
        "health_details": ["configuration is invalid", "plugin commands have name conflicts"],
        "daemon": "running",
        "intelligence": {"status": "configured", "plugins": ["codex"]},
        "channels": {"status": "not configured", "plugins": []},
    });

    let text = super::super::status_text(&value, 3);

    assert!(text.ends_with(
        "├─ Plugins: 3 installed\n└─ Needs attention\n   ├─ Configuration is invalid\n   \
         └─ Plugin commands have name conflicts\n\nFind the invalid setting with `krabb doctor`."
    ));

    value["health_details"] = serde_json::json!([
        "no intelligence plugin is installed (run `krabb plugin install <provider>`)"
    ]);

    assert!(super::super::status_text(&value, 3).ends_with(
        "   └─ No intelligence plugin is installed\n\n\
         Install a provider with `krabb plugin install <provider>`."
    ));

    value["health_details"] = serde_json::json!([]);

    assert!(!super::super::status_text(&value, 3).contains("Needs attention"));
}

#[tokio::test]
async fn tui_reports_a_human_readable_daemon_requirement() {
    let root = test_root("tui-daemon-required");
    let error = super::super::require_tui_daemon(&root, false, 0).await.unwrap_err();

    assert_eq!(
        error.to_string(),
        concat!(
            "The Krabb daemon is not running.\n",
            "Start it with `krabb service start` or run `krabb-daemon`."
        )
    );

    let starting = super::super::require_tui_daemon(&root, true, 1).await.unwrap_err().to_string();

    assert!(starting.starts_with("The Krabb service is running but not answering yet."));
    assert!(starting.ends_with(&format!("see the log in {}.", root.join("logs").display())));
}

#[test]
fn formats_plugin_install_results_as_compact_tree_rows() {
    assert_eq!(
        super::super::plugin_install_output(
            &[
                serde_json::json!({
                    "id": "codex",
                    "version": "0.1.0",
                    "status": "installed",
                    "activation": "active"
                }),
                serde_json::json!({
                    "id": "telegram",
                    "version": "0.8.2",
                    "status": "failed"
                }),
            ],
            false
        ),
        concat!(
            "Installed 1 of 2 plugins\n",
            "├─ codex@v0.1.0 successfully installed\n",
            "└─ telegram@v0.8.2 installation failed"
        )
    );

    assert_eq!(
        super::super::plugin_install_output(
            &[serde_json::json!({
                "id": "tools",
                "version": "0.2.0",
                "status": "installed",
                "activation": "active"
            })],
            true
        ),
        "Linked 1 plugin\n└─ tools@v0.2.0 successfully linked"
    );
}

#[test]
fn failed_installs_show_each_reason_and_next_command() {
    assert_eq!(
        super::super::plugin_install_output(
            &[
                serde_json::json!({
                    "id": "telegram",
                    "status": "failed",
                    "error": "No stable release of plugin telegram works with this version of Krabb.",
                    "next": "Install the newest pre-release with `krabb plugin install telegram --unstable`.",
                }),
                serde_json::json!({
                    "id": "nosuch",
                    "status": "failed",
                    "error": "Plugin nosuch is not in the official plugin index.\nCheck the \
                              ID\u{1b}[2J.",
                }),
            ],
            false
        ),
        "Installed 0 of 2 plugins\n\
         ├─ telegram installation failed\n\
         │  ├─ No stable release of plugin telegram works with this version of Krabb.\n\
         │  └─ Install the newest pre-release with `krabb plugin install telegram --unstable`.\n\n\
         └─ nosuch installation failed\n   \
         ├─ Plugin nosuch is not in the official plugin index.\n   \
         └─ Check the ID\u{fffd}[2J."
    );
}

#[test]
fn plugin_install_failures_point_to_the_daily_application_log() {
    let log = super::super::logging::application_log_path().display().to_string();

    assert_eq!(super::super::plugin_install_error(), format!("The log at {log} has more detail."));
}

#[test]
fn plugin_install_guidance_uses_the_service_state() {
    use super::super::plugins::Hosting;

    assert_eq!(
        super::super::plugin_service_guidance(Hosting::Nothing),
        "The Krabb service is not installed.\nRun every plugin in the background with `krabb \
         service install`."
    );

    assert_eq!(
        super::super::plugin_service_guidance(Hosting::Service),
        "Activate the new plugins with `krabb service restart`."
    );

    assert_eq!(
        super::super::plugin_service_guidance(Hosting::OtherHome),
        "Activate the new plugins by restarting `krabb-daemon`."
    );

    assert_eq!(
        super::super::plugin_service_guidance(Hosting::Managed("docker compose restart".into())),
        "Activate the new plugins with `docker compose restart`."
    );
}

#[test]
fn plugin_install_defers_activation_when_provider_is_not_ready() {
    assert!(!super::super::plugin_activation_is_deferred("Model credentials are not ready."));
    assert!(super::super::plugin_activation_is_deferred("Channel credentials are not ready."));
    assert!(!super::super::plugin_activation_is_deferred("Plugin protocol is incompatible."));
}

#[test]
fn plugin_update_errors_point_to_the_daily_application_log() {
    assert_eq!(
        super::super::plugin_update_error(&[
            serde_json::json!({
                "id": "tools",
                "status": "failed",
                "error": "binary missing"
            }),
            serde_json::json!({"id": "tui", "status": "updated", "version": "0.1.0"}),
        ]),
        format!(
            "Could not update 1 plugin.\n\nThe tools plugin could not be updated. Binary missing.\n\nFor details about the failed update, check the application logs:\n<{}>",
            super::super::logging::application_log_path().display()
        )
    );
}

#[test]
fn formats_plugin_update_results_with_tree_spacing() {
    assert_eq!(
        super::super::plugin_update_output(&[
            serde_json::json!({
                "id": "codex",
                "version": "0.2.0",
                "status": "updated"
            }),
            serde_json::json!({
                "id": "telegram",
                "version": "0.8.2",
                "status": "failed"
            }),
        ]),
        concat!(
            "Updated 1 of 2 plugins.\n",
            "├─ codex@v0.2.0 successfully updated\n",
            "└─ telegram@v0.8.2 update failed"
        )
    );

    assert_eq!(
        super::super::plugin_update_output(&[
            serde_json::json!({"id": "tools", "version": "0.1.0", "status": "unchanged"}),
        ]),
        "All plugins are up to date.\n└─ tools@v0.1.0 already up to date"
    );
}

#[test]
fn plugin_uninstall_details_follow_the_summary_without_an_empty_line() {
    assert_eq!(
        super::super::plugin_uninstall_output(&serde_json::json!({
            "id": "tools",
            "unloaded": true,
            "purged": {"sessions": 1, "deliveries": 0}
        }),),
        concat!(
            "Uninstalled plugin tools.\n",
            "├─ Plugin unloaded from the background runtime.\n",
            "└─ Removed 1 session and 0 delivery records."
        )
    );

    assert_eq!(
        super::super::plugin_uninstall_output(&serde_json::json!({
            "id": "telegram",
            "revoked": {"secrets": ["KRABB_TELEGRAM_TOKEN"], "keyring": false, "grants": 2}
        })),
        concat!(
            "Uninstalled plugin telegram.\n",
            "├─ Removed 1 saved secret or setting value.\n",
            "└─ Revoked 2 sharing grants."
        )
    );

    assert_eq!(
        super::super::plugin_uninstall_output(&serde_json::json!({
            "id": "telegram",
            "revoked": {"secrets": [], "keyring": false, "grants": 1, "cleanup": "partial",
                "failures": [{"step": "service_credentials",
                    "error": "Could not remove telegram's values from the service credential copy \
                        /home/owner/.config/systemd/user/krabb.service.credentials.json: \
                        Permission denied (os error 13).",
                    "next": "Run `krabb service uninstall` to remove the copy."}]}
        })),
        concat!(
            "Uninstalled plugin telegram.\n",
            "├─ Revoked 1 sharing grant.\n",
            "└─ Could not remove telegram's values from the service credential copy \
                /home/owner/.config/systemd/user/krabb.service.credentials.json: \
                Permission denied (os error 13).\n",
            "   └─ Run `krabb service uninstall` to remove the copy."
        )
    );

    let partial = serde_json::json!({
        "id": "telegram", "version": "0.8.2", "status": "uninstalled", "unloaded": true,
        "purged": null,
        "revoked": {"secrets": [], "keyring": false, "grants": 0, "cleanup": "partial",
            "failures": [{"step": "service_credentials", "error": "Could not remove them.",
                "next": "Run `krabb service uninstall` to remove the copy."}]}
    });

    assert_eq!(
        super::super::plugin_uninstall_json(&partial),
        serde_json::json!({
            "action": "uninstall", "id": "telegram", "status": "uninstalled", "unloaded": true,
            "purged": null, "revoked": partial["revoked"]
        })
    );

    assert_eq!(
        super::super::plugin_uninstall_batch_output(
            &[
                ("codex@v0.1.0 successfully uninstalled".into(), Vec::new()),
                (
                    "telegram@v0.8.2 successfully uninstalled".into(),
                    vec![
                        "Could not remove telegram's values from the service credential copy."
                            .into(),
                        "Run `krabb service uninstall` to remove the copy.".into(),
                    ],
                ),
            ],
            2,
        ),
        concat!(
            "Uninstalled 2 plugins.\n",
            "├─ codex@v0.1.0 successfully uninstalled\n",
            "└─ telegram@v0.8.2 successfully uninstalled\n",
            "   ├─ Could not remove telegram's values from the service credential copy.\n",
            "   └─ Run `krabb service uninstall` to remove the copy."
        )
    );

    assert_eq!(
        super::super::plugin_uninstall_batch_output(
            &[
                ("tools uninstallation failed".into(), Vec::new()),
                ("scheduler uninstallation failed".into(), Vec::new()),
                ("foo uninstallation failed".into(), Vec::new()),
            ],
            3,
        ),
        concat!(
            "Uninstalled 0 of 3 plugins.\n",
            "├─ tools uninstallation failed\n",
            "├─ scheduler uninstallation failed\n",
            "└─ foo uninstallation failed\n"
        )
    );
}

#[test]
fn plugin_uninstall_ids_require_unique_valid_identifiers() {
    assert_eq!(
        super::super::plugin_uninstall_ids(vec!["codex".into(), "telegram".into()]).unwrap(),
        vec!["codex", "telegram"]
    );

    assert!(super::super::plugin_uninstall_ids(vec!["tools".into(), "tools".into()]).is_err());
    assert!(super::super::plugin_uninstall_ids(vec!["bad_id".into()]).is_err());
}

#[test]
fn failures_without_their_own_next_action_point_to_debug_output() {
    assert_eq!(
        super::super::conclude("Session was not found.".into(), None),
        "Session was not found.\nRun the command again as `krabb --debug <command>` for details."
    );

    let own = "Plugin echo is not installed.\nInstall it with `krabb plugin install echo`.";

    assert_eq!(super::super::conclude(own.into(), None), own);

    let link = "The release is broken.\nReport it at https://github.com/krabblab/krabb/issues.";

    assert_eq!(super::super::conclude(link.into(), None), link);

    // A known kind of failure ends with its own step instead of the generic one.

    assert_eq!(
        super::super::conclude("The key is invalid.".into(), Some("Sign in again.")),
        "The key is invalid.\nSign in again."
    );
}

#[test]
fn status_reports_an_interrupted_update_with_one_next_action() {
    let undone = serde_json::json!({
        "health": "healthy",
        "plugin_states": [],
        "recovered": {"from": "0.1.0", "to": "0.2.0", "kept": "0.1.0", "at": 1, "restored": true},
    });

    let text = super::super::status_text(&undone, 0);

    assert!(text.contains("Interrupted update: undone, Krabb 0.1.0 restored"), "{text}");

    let untouched = serde_json::json!({
        "health": "healthy",
        "plugin_states": [],
        "recovered": {"from": "0.1.0", "to": "0.2.0", "kept": "0.1.0", "at": 1},
    });

    let text = super::super::status_text(&untouched, 0);

    assert!(text.contains("Interrupted update: stopped before any change, Krabb 0.1.0 kept"));
    assert!(text.ends_with("\n\nTry the update again with `krabb update`."), "{text}");

    let kept = serde_json::json!({
        "health": "healthy",
        "plugin_states": [],
        "recovered": {"from": "0.1.0", "to": "0.2.0", "kept": "0.2.0", "at": 1},
    });

    let text = super::super::status_text(&kept, 0);

    assert!(text.contains("Interrupted update: finished, Krabb 0.2.0 kept"), "{text}");
    assert!(!text.contains("Try the update again"), "{text}");
}

#[test]
fn start_failures_are_one_clean_line_and_name_setup_only_for_rejected_credentials() {
    let failure = super::super::StartFailure::new(
        "KRABB_GEMINI_API_KEY: abc123 was rejected (401 Unauthorized).\nRun it \u{1b}[2J again.",
    );

    assert!(failure.setup);
    assert!(!failure.reason.contains('\n'));
    assert!(!failure.reason.contains('\u{1b}'));
    assert!(!failure.reason.contains("abc123"), "{}", failure.reason);

    assert!(!super::super::StartFailure::new("Plugin binary was not found: gemini.").setup);
    assert!(!super::super::StartFailure::new("Listening on port 4013 failed.").setup);
    assert!(super::super::StartFailure::new("Telegram answered 403.").setup);
    assert!(super::super::reason(&"x".repeat(1_000)).len() <= 304);
}

#[test]
fn an_older_daemon_reply_still_lists_its_plugins_and_odd_entries_are_dropped() {
    let older = super::super::runtime(serde_json::json!({"items": ["codex"]})).unwrap();

    assert_eq!(older.active, ["codex"]);
    assert!(older.failures.is_empty() && older.missing.is_empty());

    let current = super::super::runtime(serde_json::json!({
        "items": ["codex"],
        "failures": {
            "gemini": {"reason": "Rejected.\nAgain.", "setup": true},
            "../escape": {"reason": "Nope.", "setup": false},
            "telegram": "an older shape",
        },
        "missing": {
            "signal": "Install signal-cli.",
            "tools": "Install \u{1b}[2J it.",
            "slack": 7,
        },
    }))
    .unwrap();

    assert_eq!(current.failures.len(), 1);
    assert_eq!(current.failures["gemini"].reason, "Rejected. Again.");
    assert!(current.failures["gemini"].setup);
    assert_eq!(current.missing, BTreeMap::from([("signal".into(), "Install signal-cli.".into())]));
}

#[test]
fn list_items_take_the_runtime_state_unless_the_binary_is_gone() {
    let states = [serde_json::json!({"id": "gemini", "state": "failed to start",
        "reason": "Rejected.", "next": "krabb plugin setup gemini"})];

    let item = |id: &str| serde_json::json!({"id": id, "health": "installed"});

    let failed = super::super::status::listed(item("gemini"), &states, true);

    assert_eq!(failed["health"], "failed to start");
    assert_eq!(failed["reason"], "Rejected.");
    assert_eq!(failed["next"], "krabb plugin setup gemini");

    let gone = super::super::status::listed(item("gemini"), &states, false);

    assert_eq!(gone["health"], "missing");
    assert!(gone.get("reason").is_none());
    assert_eq!(super::super::status::listed(item("stray"), &states, true)["health"], "installed");
}

#[test]
fn status_names_a_closed_channel_and_one_that_waits_for_a_restart() {
    let root = super::test_root("status-closed");

    let entry: super::super::Entry = serde_json::from_value(serde_json::json!({
        "source": "fixture", "revision": "", "hash": "", "version": "0.1.0",
        "protocol": Protocol::CURRENT, "capabilities": ["channel"], "permissions": [],
    }))
    .unwrap();

    super::super::init_at(&root).unwrap();

    super::super::save_lock_at(
        &root,
        &super::super::Lock { plugins: BTreeMap::from([("telegram".into(), entry)]) },
    )
    .unwrap();

    let current = super::super::version_label();

    let state = |restart: Option<Vec<String>>, build: &str| {
        let runtime = super::super::Runtime {
            active: vec!["telegram".into()],
            build: Some(build.into()),
            restart,
            ..Default::default()
        };

        let value = super::super::status::status_with(&root, Some(runtime)).unwrap();

        value["plugin_states"][0].clone()
    };

    let waiting = || Some(vec!["telegram".to_owned()]);
    let settled = || Some(Vec::new());

    assert_eq!(state(settled(), current)["state"], "closed");
    assert_eq!(state(settled(), current)["next"], super::super::admission::opening("telegram"));
    assert_eq!(state(waiting(), current)["state"], "restart needed", "it still accepts messages");

    assert_eq!(
        state(None, "an earlier build")["state"],
        "restart needed",
        "it takes them from anybody"
    );

    super::super::save_setting(&root, "channels.telegram.owner", "42".into()).unwrap();

    assert_eq!(state(waiting(), current)["state"], "restart needed");
    assert_eq!(state(waiting(), current)["next"], "krabb service restart");
    assert_eq!(state(settled(), current)["state"], "ready");

    std::fs::write(root.join("config.toml"), "[channels.telegram]\nallow = [\"-100\"]\n").unwrap();

    let grouped = state(settled(), current);

    assert_eq!(grouped["state"], "groups only");

    assert_eq!(
        super::super::status::next_action(&serde_json::json!({"plugin_states": [grouped]})),
        Some(super::super::admission::groups_notice("telegram"))
    );

    let _ = std::fs::remove_dir_all(root);
}
