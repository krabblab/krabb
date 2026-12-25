use super::*;
use crate::tests::PATIENCE;
use crate::{Cli, Command, DeliveryCli, DeliveryCommand, PluginCommand};
use clap::Parser;
use std::os::unix::fs::PermissionsExt;

fn enqueue(store: &mut Store, id: &str, channel: &str) {
    store.ensure("session", "default").unwrap();
    store
        .reply(
            "session",
            Message {
                id: id.into(),
                session: "session".into(),
                role: Role::Assistant,
                sender: None,
                content: vec![Content::Text { text: "reply".into() }],
            },
            id,
            channel,
            "chat",
            None,
            "reply",
        )
        .unwrap();
}

fn install(home: &Path, id: &str, capability: &str) {
    let folder = home.join("plugins").join(id);
    let binary = folder.join("bin").join(crate::plugin_name(id));
    let manifest = folder.join("krabb-plugin.toml");

    std::fs::create_dir_all(binary.parent().unwrap()).unwrap();

    std::fs::write(&manifest, format!(
        "id = '{id}'\nversion = '0.1.0'\nprotocol = {{ major = 0, minor = 1 }}\ncapabilities = ['{capability}']\n"
    )).unwrap();

    std::fs::write(&binary, format!(r#"#!/usr/bin/env python3
import json, sys
for line in sys.stdin:
    r = json.loads(line)
    result = {{'id': '{id}', 'version': '0.1.0', 'protocol': {{'major': 0, 'minor': 1}}, 'capabilities': ['{capability}']}} if r['method'] == 'hello' else {{}}
    print(json.dumps({{'jsonrpc': '2.0', 'id': r['id'], 'result': result}}), flush=True)
    if r['method'] == 'shutdown': break
"#)).unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();

    let mut lock = crate::load_lock_at(home).unwrap();

    lock.plugins.insert(
        id.into(),
        crate::Entry {
            source: "fixture".into(),
            revision: "local".into(),
            pinned: false,
            default: false,
            hash: crate::digest(&manifest, &binary).unwrap(),
            version: "0.1.0".into(),
            protocol: krabb_core::types::Protocol::CURRENT,
            capabilities: vec![capability.into()],
            permissions: vec![],
            variables: vec![],
            settings: Vec::new(),
            linked: false,
            commands: vec![],
            state: None,
        },
    );

    crate::save_lock_at(home, &lock).unwrap();
}

#[test]
fn parses_explicit_cleanup_and_plugin_controls() {
    for action in ["attach", "detach", "start", "stop", "remove", "add"] {
        let cli = Cli::try_parse_from(["krabb", "plugin", action, "telegram"]).unwrap();

        assert!(matches!(cli.command, Command::Plugin { .. }));
    }

    for action in ["install", "add"] {
        assert!(matches!(
            Cli::try_parse_from(["krabb", "plugin", action, "telegram", "--link", "-y"])
                .unwrap().command,
            Command::Plugin { command: PluginCommand::Install(crate::PluginInstall {
                ids, link: true, yes: true, quiet: false, ..
            }) } if ids == ["telegram"]
        ));
    }

    assert!(matches!(
        Cli::try_parse_from(["krabb", "plugin", "remove", "telegram", "--force"]).unwrap().command,
        Command::Plugin {
            command: PluginCommand::Remove(crate::PluginUninstall { force: true, .. })
        }
    ));

    let cli =
        DeliveryCli::try_parse_from(["delivery", "drop", "--all", "--channel", "telegram", "-y"])
            .unwrap();

    assert!(matches!(
        cli.command,
        DeliveryCommand::Drop(crate::delivery::Drop { all: true, channel: Some(_), yes: true, .. })
    ));

    for args in [vec!["drop"], vec!["drop", "id", "--all"], vec!["drop", "--channel", "telegram"]] {
        assert!(DeliveryCli::try_parse_from(std::iter::once("delivery").chain(args)).is_err());
    }
}

#[tokio::test]
async fn bulk_drop_is_confirmed_scoped_durable_and_unblocks_offline_uninstall() {
    let state = super::tests::state_at("bulk-offline");
    let home = &state.home;

    install(home, "telegram", "channel");

    let mut store = crate::sessions_at(home).unwrap();

    for i in 0..13 {
        enqueue(&mut store, &format!("telegram-{i}"), "telegram");
    }

    enqueue(&mut store, "discord-1", "discord");
    store.uncertain("telegram-0", "timeout").unwrap();

    for params in [
        json!({"all": true}),
        json!({"all": true, "id": "telegram-0", "yes": true}),
        json!({"all": "yes", "yes": true}),
        json!({"all": true, "channel": 2, "yes": true}),
        json!({"all": true, "channel": "../bad", "yes": true}),
    ] {
        assert!(crate::delivery::apply(&mut store, &params).is_err());
        assert_eq!(store.outbox.len(), 14);
    }

    assert!(
        crate::delivery::drop(
            crate::delivery::Drop { all: true, ..Default::default() },
            home,
            true
        )
        .await
        .is_err()
    );

    assert!(crate::uninstall_plugin_at(home, "telegram", false).await.is_err());

    crate::delivery::drop(
        crate::delivery::Drop {
            all: true,
            channel: Some("telegram".into()),
            yes: true,
            ..Default::default()
        },
        home,
        true,
    )
    .await
    .unwrap();

    let store = crate::sessions_at(home).unwrap();

    assert_eq!(store.outbox.len(), 1);
    assert_eq!(store.outbox[0].channel, "discord");
    assert_eq!(store.dead.len(), 13);

    crate::delivery::drop(
        crate::delivery::Drop { all: true, yes: true, ..Default::default() },
        home,
        false,
    )
    .await
    .unwrap();

    crate::delivery::drop(
        crate::delivery::Drop { all: true, yes: true, ..Default::default() },
        home,
        true,
    )
    .await
    .unwrap();

    let removed = crate::uninstall_plugin_at(home, "telegram", false).await.unwrap();

    assert_eq!(removed["status"], "uninstalled");

    let store = crate::sessions_at(home).unwrap();

    assert!(store.outbox.is_empty());
    assert_eq!(store.dead.len(), 14);
    assert_eq!(store.sessions.len(), 1);

    std::fs::remove_dir_all(home).unwrap();
}

#[tokio::test]
async fn live_controls_wait_for_work_and_preserve_installation_and_deliveries() {
    let state = Arc::new(super::tests::state_at("live-controls"));

    install(&state.home, "tools", "tool");
    enqueue(&mut state.sessions.lock().unwrap(), "one", "telegram");
    enqueue(&mut state.sessions.lock().unwrap(), "two", "discord");

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();

    std::fs::write(state.home.join("ipc.port"), listener.local_addr().unwrap().port().to_string())
        .unwrap();
    std::fs::write(state.home.join("ipc.token"), "secret").unwrap();

    let server = tokio::spawn(serve(listener, Arc::clone(&state)));

    crate::lifecycle::run(&state.home, "tools", true, true).await.unwrap();

    let original = state.plugins.get("tools").await.unwrap();

    crate::lifecycle::run(&state.home, "tools", true, false).await.unwrap();

    assert!(Arc::ptr_eq(&original, &state.plugins.get("tools").await.unwrap()));

    for (method, params) in [
        ("plugin.detach", json!({"id": "tools"})),
        ("delivery.drop", json!({"all": true, "channel": "telegram", "yes": true})),
    ] {
        let work = state.plugins.lifecycle.read().await;
        let home = state.home.clone();
        let request = tokio::spawn(async move { call(home, method, params).await });

        timeout(PATIENCE, async {
            while state.plugins.lifecycle.try_read().is_ok() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();

        assert!(!request.is_finished());
        assert_eq!(state.sessions.lock().unwrap().outbox.len(), 2);
        drop(work);
        timeout(PATIENCE, request).await.unwrap().unwrap().unwrap();
    }

    assert!(state.plugins.get("tools").await.is_none());

    assert!(crate::binary_at("tools", &state.home).is_some());
    assert_eq!(state.sessions.lock().unwrap().outbox.len(), 1);

    crate::lifecycle::run(&state.home, "tools", true, true).await.unwrap();
    crate::lifecycle::run(&state.home, "tools", false, false).await.unwrap();

    assert!(state.plugins.get("tools").await.is_none());

    crate::delivery::drop(
        crate::delivery::Drop { all: true, yes: true, ..Default::default() },
        &state.home,
        true,
    )
    .await
    .unwrap();

    assert_eq!(call(&state.home, "plugin.guard", json!({})).await.unwrap()["deliveries"], false);
    assert_eq!(state.sessions.lock().unwrap().dead.len(), 2);

    state.stop.signal();
    server.await.unwrap().unwrap();
    std::fs::remove_file(state.home.join("ipc.port")).unwrap();

    let detached = crate::lifecycle::run(&state.home, "tools", false, true).await.unwrap_err();

    assert!(detached.to_string().contains("Start the daemon before detaching a plugin."));
    assert!(crate::lifecycle::change(&state.home, "tools", true).await.is_err());
    assert!(crate::lifecycle::change(&state.home, "missing", false).await.is_err());
    assert!(crate::lifecycle::change(&state.home, "../bad", false).await.is_err());

    std::fs::remove_dir_all(&state.home).unwrap();
}

#[tokio::test]
async fn uninstall_during_failed_channel_restarts_keeps_ipc_available() {
    for mode in ["response", "exit"] {
        let state = Arc::new(super::tests::state_at(&format!("restart-uninstall-{mode}")));

        install(&state.home, "telegram", "channel");
        install(&state.home, "codex", "model");

        let script = r#"import json, pathlib, sys
root, mode = pathlib.Path(sys.argv[1]), sys.argv[2]
if (root / 'started').exists():
    (root / 'restarting').touch()
    sys.exit(1)

(root / 'started').touch()
for line in sys.stdin:
    request = json.loads(line)

    if request['method'] == 'hello':
        response = {'result': {'id': 'telegram', 'version': '0.1.0', 'protocol': {'major': 0, 'minor': 1}, 'capabilities': ['channel']}}
    elif request['method'] == 'poll':
        if mode == 'exit':
            sys.exit(1)
        response = {'error': {'code': -32000, 'message': 'fixture polling failure'}}
    else:
        break

    print(json.dumps({'jsonrpc': '2.0', 'id': request['id'], **response}), flush=True)
"#;

        let process = crate::Process::start_with(
            "python3",
            ["-c", script, state.home.to_str().unwrap(), mode],
        )
        .await
        .unwrap();

        state.plugins.insert(crate::Live::new(process)).await;
        crate::load_plugin(&state.home, "codex", None, false, &state.config, &state.plugins)
            .await
            .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();

        std::fs::write(
            state.home.join("ipc.port"),
            listener.local_addr().unwrap().port().to_string(),
        )
        .unwrap();

        std::fs::write(state.home.join("ipc.token"), "secret").unwrap();

        let server = tokio::spawn(serve(listener, Arc::clone(&state)));
        let bridge_state = Arc::clone(&state);

        let bridge = tokio::spawn(async move {
            crate::bridge(
                &bridge_state.plugins,
                "telegram",
                "codex",
                "test",
                Arc::clone(&bridge_state.sessions),
                Arc::clone(&bridge_state.stop),
                Arc::clone(&bridge_state.cancels),
                crate::tests::configured("telegram"),
                crate::ApprovalMode::Off,
            )
            .await
            .unwrap();
        });

        timeout(PATIENCE, async {
            while !state.home.join("restarting").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        // One restart attempt may hold the lifecycle lock for up to its 4s shutdown bound.
        let removed = timeout(
            Duration::from_secs(8),
            call(&state.home, "plugin.uninstall", json!({"id": "telegram"})),
        )
        .await;

        if matches!(&removed, Ok(Ok(_))) {
            install(&state.home, "tools", "tool");

            let loaded =
                timeout(PATIENCE, call(&state.home, "plugin.load", json!({"id": "tools"})))
                    .await
                    .unwrap()
                    .unwrap();

            let active = timeout(PATIENCE, call(&state.home, "plugin.active", json!({})))
                .await
                .unwrap()
                .unwrap();

            assert_eq!(loaded["loaded"], true);
            assert!(!active["items"].as_array().unwrap().contains(&json!("telegram")));
            assert!(active["items"].as_array().unwrap().contains(&json!("tools")));
            assert_eq!(active["restart"], json!([]), "nobody changed who may write");
        }

        state.stop.signal();
        timeout(PATIENCE, bridge).await.unwrap().unwrap();
        server.await.unwrap().unwrap();

        for (_, plugin) in state.plugins.all().await {
            plugin.stop().await.unwrap();
        }

        let removed = removed.expect("failed channel recovery blocked uninstall").unwrap();

        assert_eq!(removed["status"], "uninstalled");
        assert!(crate::binary_at("telegram", &state.home).is_none());
        assert!(state.plugins.get("codex").await.is_some());

        std::fs::remove_dir_all(&state.home).unwrap();
    }
}

#[tokio::test]
async fn status_reports_all_live_channels_without_cli_credentials() {
    let mut state = super::tests::state_at("status-channels");

    // The daemon starts with an owner on WhatsApp and with nobody on Telegram.
    let owner = "[channels.whatsapp]\nowner = '42'\n";

    state.config.channels = toml::from_str::<crate::Config>(owner).unwrap().channels;

    let state = Arc::new(state);

    for (id, capability) in [("ollama", "model"), ("telegram", "channel"), ("whatsapp", "channel")]
    {
        install(&state.home, id, capability);

        let binary = crate::binary_at(id, &state.home).unwrap();
        let process = krabb_core::plugin::Process::start(&binary).await.unwrap();

        state.plugins.insert(crate::Live::new(process)).await;
    }

    std::fs::write(state.home.join("config.toml"), format!("provider = 'ollama'\n\n{owner}"))
        .unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();

    std::fs::write(state.home.join("ipc.port"), listener.local_addr().unwrap().port().to_string())
        .unwrap();
    std::fs::write(state.home.join("ipc.token"), "secret").unwrap();

    let server = tokio::spawn(serve(listener, Arc::clone(&state)));
    let status = crate::status_at(&state.home).await.unwrap();

    assert_eq!(status["daemon"], "running");
    assert_eq!(status["health"], "healthy");
    assert_eq!(status["channels"]["plugins"], json!(["telegram", "whatsapp"]));
    assert_eq!(status["intelligence"]["plugins"], json!(["ollama"]));
    assert!(status.get("messaging").is_none());

    assert!(
        crate::status_text(&status, 3).contains("├─ Channels: configured (telegram, whatsapp)")
    );

    let states = |status: &Value| {
        let states = status["plugin_states"].as_array().unwrap();

        ["telegram", "whatsapp"].map(|id| {
            let state = states.iter().find(|state| state["id"] == id).unwrap();

            state["state"].as_str().unwrap().to_owned()
        })
    };

    assert_eq!(states(&status), ["closed", "ready"]);

    // The daemon read its configuration before this, so only a restart opens the channel.
    crate::save_setting(&state.home, "channels.telegram.owner", "42".into()).unwrap();

    let status = crate::status_at(&state.home).await.unwrap();

    assert_eq!(states(&status), ["restart needed", "ready"]);

    // Another owner waits too: the daemon still lets the former one write.
    crate::save_setting(&state.home, "channels.whatsapp.owner", "43".into()).unwrap();

    let status = crate::status_at(&state.home).await.unwrap();

    assert_eq!(states(&status), ["restart needed", "restart needed"]);

    for (id, _) in state.plugins.all().await {
        state.plugins.remove(&id).await.unwrap().stop().await.unwrap();
    }

    let status = crate::status_at(&state.home).await.unwrap();

    assert_eq!(status["daemon"], "running");
    assert_eq!(status["health"], "unhealthy");
    assert_eq!(status["channels"]["plugins"], json!([]));
    assert_eq!(status["intelligence"]["plugins"], json!([]));

    state.stop.signal();
    server.await.unwrap().unwrap();
    std::fs::remove_dir_all(&state.home).unwrap();
}

#[tokio::test]
async fn offline_status_accepts_whatsapp_without_default_telegram() {
    let state = super::tests::state_at("status-offline");

    install(&state.home, "ollama", "model");
    std::fs::write(state.home.join("config.toml"), "provider = 'ollama'\n").unwrap();

    let status = crate::status_at(&state.home).await.unwrap();

    assert_eq!(status["daemon"], "stopped");
    assert_eq!(status["health"], "healthy");
    assert_eq!(status["channels"]["status"], "not configured");

    install(&state.home, "whatsapp", "channel");

    crate::save_file(
        state.home.join("credentials.json"),
        serde_json::to_vec(&json!({
            "KRABB_WHATSAPP_TOKEN": "synthetic",
            "KRABB_WHATSAPP_APP_SECRET": "synthetic",
            "KRABB_WHATSAPP_VERIFY": "synthetic",
            "KRABB_WHATSAPP_PHONE": "123",
            "KRABB_WHATSAPP_GRAPH_URL": "http://127.0.0.1:9",
        }))
        .unwrap(),
    )
    .unwrap();

    let status = crate::status_at(&state.home).await.unwrap();

    assert_eq!(status["daemon"], "stopped");
    assert_eq!(status["health"], "healthy");
    assert_eq!(status["channels"]["plugins"], json!(["whatsapp"]));

    std::fs::remove_dir_all(&state.home).unwrap();
}

#[tokio::test(start_paused = true)]
async fn control_timeouts_preserve_state() {
    let state = super::tests::state_at("control-timeouts");

    enqueue(&mut state.sessions.lock().unwrap(), "one", "telegram");

    let _work = state.plugins.lifecycle.read().await;
    let request = IpcRequest::call(1, "secret", "delivery.drop", json!({"all": true, "yes": true}));

    assert!(drop_deliveries(&request, &state).await.error.is_some());

    let request = IpcRequest::call(2, "secret", "plugin.unload", json!({"id": "tools"}));

    assert!(unload(&request, &state).await.error.is_some());
    assert_eq!(state.sessions.lock().unwrap().outbox.len(), 1);
}

#[test]
fn bulk_drop_rolls_back_if_catalog_cannot_be_saved() {
    let state = super::tests::state_at("bulk-rollback");
    let mut store = crate::sessions_at(&state.home).unwrap();

    enqueue(&mut store, "one", "telegram");

    let directory = state.home.join("data/sessions");
    let backup = state.home.join("data/backup");

    std::fs::rename(&directory, &backup).unwrap();
    std::fs::write(&directory, "not a directory").unwrap();

    assert!(store.drop_deliveries(None).is_err());
    assert_eq!(store.outbox.len(), 1);
    assert!(store.dead.is_empty());

    std::fs::remove_file(&directory).unwrap();
    std::fs::rename(&backup, &directory).unwrap();

    assert_eq!(crate::sessions_at(&state.home).unwrap().outbox.len(), 1);

    std::fs::remove_dir_all(&state.home).unwrap();
}

#[tokio::test]
async fn update_command_uses_authenticated_handover_and_reviews_new_declarations() {
    let state = Arc::new(super::tests::state_at("live-update-command"));

    crate::init_at(&state.home).unwrap();

    let source = state.home.join("source");

    std::fs::create_dir_all(source.join("bin")).unwrap();

    let manifest = source.join("krabb-plugin.toml");
    let binary = source.join("bin").join(crate::plugin_name("memory"));

    let write = |version, extra: &str| {
        std::fs::write(&manifest, format!(
            "id='memory'\nversion='{version}'\nprotocol={{major=0,minor=1}}\ncapabilities=['memory']\n{extra}"
        )).unwrap();
        crate::tests::write_test_plugin(&binary, "memory", "memory", version);
    };

    write("0.1.0", "");

    crate::link_at(
        crate::Source {
            id: "memory".into(),
            source: Some(source.display().to_string()),
            revision: None,
            version: None,
            yes: true,
        },
        false,
        &state.home,
    )
    .unwrap();

    crate::load_plugin(&state.home, "memory", None, false, &state.config, &state.plugins)
        .await
        .unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();

    std::fs::write(state.home.join("ipc.port"), listener.local_addr().unwrap().port().to_string())
        .unwrap();
    std::fs::write(state.home.join("ipc.token"), "secret").unwrap();

    let server = tokio::spawn(serve(listener, Arc::clone(&state)));

    assert!(
        call(&state.home, "plugin.update", json!({}))
            .await
            .unwrap_err()
            .to_string()
            .contains("requires")
    );

    for (version, json) in [("0.2.0", false), ("0.3.0", true)] {
        write(version, "permissions=['network']\n");
        crate::preview_updates_at(&state.home, json).unwrap();
        crate::update_plugins_at(&state.home, true, json).await.unwrap();

        assert_eq!(state.plugins.get("memory").await.unwrap().hello.version, version);
    }

    // A changed candidate fails without unloading or replacing the active generation.
    write("0.4.0", "");
    crate::preview_updates_at(&state.home, true).unwrap();

    let snapshot = crate::load_update_preview_snapshot_at(&state.home).unwrap();

    std::fs::write(&snapshot.candidates["memory"].binary, "changed").unwrap();

    assert!(crate::updates::apply(&state.home, true, &snapshot).await.is_err());
    assert_eq!(state.plugins.get("memory").await.unwrap().hello.version, "0.3.0");

    state.stop.signal();
    server.await.unwrap().unwrap();
    crate::tests::stop_registry(&state.plugins).await;
    std::fs::remove_dir_all(&state.home).unwrap();
}
