use super::*;

/// Plugins by ID that pause for a backup, reject the request as older plugins do
/// (`older`), or never answer it (`stuck`), and answer every other call at once.
#[cfg(unix)]
async fn pausing_fixtures(fixtures: &[(&str, &str)]) -> crate::Plugins {
    let plugins = crate::Plugins::default();

    let script = r#"
id="$1"
mode="$2"
while IFS= read -r line; do
    call=$(printf '%s' "$line" | sed -n 's/^{"jsonrpc":"2.0","id":\([0-9][0-9]*\).*/\1/p')

    case "$line" in
        *'"method":"hello"'*)
            printf '{"jsonrpc":"2.0","id":%s,"result":{"protocol":{"major":0,"minor":1},"id":"%s","version":"0.1.0","capabilities":["memory"]}}\n' "$call" "$id"
            ;;
        *'"method":"quiesce"'*)
            if [ "$mode" = stuck ]; then
                continue
            elif [ "$mode" = older ]; then
                printf '{"jsonrpc":"2.0","id":%s,"error":{"code":-32601,"message":"Method not found."}}\n' "$call"
            else
                printf '{"jsonrpc":"2.0","id":%s,"result":{"ok":true}}\n' "$call"
            fi
            ;;
        *'"method":"shutdown"'*) exit 0 ;;
        *) printf '{"jsonrpc":"2.0","id":%s,"result":{"ok":true}}\n' "$call" ;;
    esac
done
"#;

    for (id, mode) in fixtures {
        let process = krabb_core::plugin::Process::start_with("sh", ["-c", script, "sh", id, mode])
            .await
            .unwrap();

        plugins.insert(crate::Live::new(process)).await;
    }

    plugins
}

#[cfg(unix)]
#[tokio::test]
async fn a_backup_holds_calls_to_paused_plugins_and_copies_older_ones_live() {
    let plugins = pausing_fixtures(&[("pausing", "pausing"), ("older", "older")]).await;
    let pausing = plugins.get("pausing").await.unwrap();
    let older = plugins.get("older").await.unwrap();
    let handle = tokio::runtime::Handle::current();

    let ids = vec!["pausing".into(), "older".into(), "absent".into()];

    let (live, waiting, resumed, through) =
        super::super::paused(&plugins, ids, 1, Duration::from_secs(5), move |live, copied| {
            let write = |plugin: Arc<crate::Live>| {
                handle.spawn(async move {
                    plugin.call(krabb_core::types::Request::call(9, "put", json!({}))).await
                })
            };

            let held = write(pausing);
            let through = write(older);

            // The older plugin answers while it is copied; the paused one is still waiting.
            let through = handle.block_on(tokio::time::timeout(Duration::from_secs(5), through));

            let waiting = !held.is_finished();

            // Once the state is copied, the paused plugin answers while the copy goes on.
            copied();

            let resumed = handle.block_on(tokio::time::timeout(Duration::from_secs(5), held));

            (live, waiting, resumed, through.is_ok())
        })
        .await
        .unwrap();

    assert_eq!(live, ["older"]);
    assert!(through, "an older plugin keeps answering while it is copied");
    assert!(waiting, "a paused plugin's call waits until its state is copied");
    assert!(resumed.unwrap().unwrap().unwrap().error.is_none());

    crate::tests::stop_registry(&plugins).await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_plugin_that_cannot_pause_in_time_is_copied_live_without_stalling_the_backup() {
    let plugins = pausing_fixtures(&[("stuck", "stuck"), ("busy", "pausing")]).await;
    let stuck = plugins.get("stuck").await.unwrap();
    let busy = plugins.get("busy").await.unwrap();
    let restarts = stuck.restart_generation();

    // Another caller holds the slot, as a long request would.
    let slot = Arc::clone(&busy.process).lock_owned().await;
    let wait = Duration::from_millis(200);
    let ids = vec!["stuck".into(), "busy".into()];

    let started = std::time::Instant::now();
    let live = super::super::paused(&plugins, ids, 1, wait, |live, _| live).await.unwrap();

    assert_eq!(live, ["stuck", "busy"]);
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    assert_eq!(stuck.restart_generation(), restarts + 1, "a late pause restarts the plugin");

    drop(slot);
    crate::tests::stop_registry(&plugins).await;
}

#[tokio::test]
async fn queued_uninstall_allows_reserved_history_but_blocks_new_work() {
    let state = Arc::new(state_at("reserved-history"));

    std::fs::create_dir_all(&state.home).unwrap();

    {
        let mut sessions = state.sessions.lock().unwrap();
        sessions.create("turn", "fixture").unwrap();
        sessions.reserve("turn", "owner".into()).unwrap();
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();

    std::fs::write(state.home.join("ipc.token"), "secret").unwrap();

    std::fs::write(state.home.join("ipc.port"), listener.local_addr().unwrap().port().to_string())
        .unwrap();

    let server = tokio::spawn(super::super::serve(listener, Arc::clone(&state)));

    let turn = state.plugins.lifecycle.read().await;
    let lifecycle = Arc::clone(&state.plugins.lifecycle);
    let uninstall = tokio::spawn(async move { lifecycle.write_owned().await });

    tokio::time::timeout(Duration::from_secs(1), async {
        while state.plugins.lifecycle.try_read().is_ok() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();

    for owner in ["wrong", "owner"] {
        let result = tokio::time::timeout(
            Duration::from_secs(1),
            super::super::call(
                &state.home,
                "session.append_reserved",
                json!({
                    "id": "turn", "owner": owner,
                    "message": {"id": "approval", "session": "turn", "role": "user",
                                "content": [{"kind": "text", "text": "/approve"}]}
                }),
            ),
        )
        .await
        .unwrap();

        assert_eq!(result.is_ok(), owner == "owner");
    }

    assert!(
        tokio::time::timeout(
            Duration::from_millis(100),
            super::super::call(&state.home, "session.new", json!({"id": "new"})),
        )
        .await
        .is_err()
    );

    assert!(!state.sessions.lock().unwrap().sessions.contains_key("new"));
    assert!(!uninstall.is_finished());

    drop(turn);
    drop(uninstall.await.unwrap());
    state.stop.signal();
    server.await.unwrap().unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn uninstall_settles_channel_turns_before_guarding_and_removing() {
    let state = Arc::new(state_at("uninstall-turn"));

    std::fs::create_dir_all(&state.home).unwrap();

    let script = r#"import json, pathlib, sys, time
name, root = sys.argv[1], pathlib.Path(sys.argv[2])
first = True
for line in sys.stdin:
    request = json.loads(line)
    method = request['method']
    result = {'ok': True}
    error = None
    if method == 'hello':
        result = {'id': name, 'version': '0.1.0', 'protocol': {'major': 0, 'minor': 1}, 'capabilities': ['channel' if name == 'telegram' else 'model']}
    elif method == 'poll':
        result = {'events': [{'id': 1, 'chat': 7, 'private': True, 'sender': 8, 'text': 'hi'}] if first else []}
        first = False
        time.sleep(0.01)
    elif method == 'generate':
        (root / 'ready').touch()
        while not (root / 'release').exists():
            time.sleep(0.01)
        result = {'text': 'reply', 'stop': 'stop'}
    elif method == 'send':
        error = {'code': -32000, 'message': 'delivery uncertain'}
    elif method == 'shutdown':
        break
    response = {'jsonrpc': '2.0', 'id': request['id']}
    response['error' if error else 'result'] = error or result
    print(json.dumps(response), flush=True)
"#;

    for id in ["telegram", "codex"] {
        let process =
            crate::Process::start_with("python3", ["-c", script, id, state.home.to_str().unwrap()])
                .await
                .unwrap();

        state.plugins.insert(crate::Live::new(process)).await;
    }

    let plugin = state.home.join("plugins/telegram");
    let binary = plugin.join("bin").join(crate::plugin_name("telegram"));

    std::fs::create_dir_all(binary.parent().unwrap()).unwrap();
    std::fs::write(&binary, "fixture").unwrap();

    let entry = crate::Entry {
        source: "test".into(),
        revision: "local".into(),
        pinned: false,
        default: false,
        hash: String::new(),
        version: "0.1.0".into(),
        protocol: krabb_core::types::Protocol::CURRENT,
        capabilities: vec!["channel".into()],
        permissions: Vec::new(),
        variables: Vec::new(),
        settings: Vec::new(),
        linked: false,
        commands: Vec::new(),
        state: None,
    };

    crate::save_lock_at(
        &state.home,
        &crate::Lock { plugins: BTreeMap::from([("telegram".into(), entry)]) },
    )
    .unwrap();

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

    tokio::time::timeout(Duration::from_secs(5), async {
        while !state.home.join("ready").exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    assert!(state.sessions.lock().unwrap().outbox.is_empty());

    let removal_state = Arc::clone(&state);

    let removal = tokio::spawn(async move {
        super::super::uninstall(
            &IpcRequest::call(1, "secret", "plugin.uninstall", json!({"id": "telegram"})),
            &removal_state,
        )
        .await
    });

    tokio::time::timeout(Duration::from_secs(2), async {
        while state.plugins.lifecycle.try_read().is_ok() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();

    assert!(!removal.is_finished());
    assert!(binary.exists());

    std::fs::write(state.home.join("release"), "").unwrap();

    let response = tokio::time::timeout(Duration::from_secs(5), removal).await.unwrap().unwrap();

    assert!(response.error.unwrap().message.contains("deliveries are pending or uncertain"));
    assert!(state.plugins.get("telegram").await.is_some());
    assert!(binary.exists());

    let response = super::super::uninstall(
        &IpcRequest::call(
            2,
            "secret",
            "plugin.uninstall",
            json!({"id": "telegram", "force": true}),
        ),
        &state,
    )
    .await;

    assert!(response.error.is_none(), "{:?}", response.error);
    assert_eq!(response.result.unwrap()["status"], "uninstalled");
    assert!(state.plugins.get("telegram").await.is_none());
    assert!(!binary.exists());
    assert!(state.sessions.lock().unwrap().outbox.is_empty());
    assert!(state.sessions.lock().unwrap().dead.is_empty());

    state.stop.signal();
    tokio::time::timeout(Duration::from_secs(2), bridge).await.unwrap().unwrap();

    for (_, plugin) in state.plugins.all().await {
        plugin.stop().await.unwrap();
    }

    let _ = std::fs::remove_dir_all(&state.home);
}

#[cfg(unix)]
#[tokio::test]
async fn loads_a_plugin_into_the_running_registry() {
    use std::os::unix::fs::PermissionsExt;

    let state = state_at("plugin-load");
    let home = state.home.clone();
    let plugin = state.home.join("plugins/tools");
    let binary = plugin.join("bin/krabb-plugin-tools");
    let _ = std::fs::remove_dir_all(&home);

    std::fs::create_dir_all(binary.parent().unwrap()).unwrap();

    std::fs::write(
        plugin.join("krabb-plugin.toml"),
        "id = 'tools'\nversion = '0.1.0'\nprotocol = { major = 0, minor = 1 }\ncapabilities = ['tool']\n",
    )
    .unwrap();

    std::fs::write(
        &binary,
        "#!/bin/sh\nwhile IFS= read -r line; do case \"$line\" in *hello*) printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocol\":{\"major\":0,\"minor\":1},\"id\":\"tools\",\"version\":\"0.1.0\",\"capabilities\":[\"tool\"]}}' ;; *shutdown*) printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"ok\":true}}'; exit 0 ;; esac; done\n",
    )
    .unwrap();

    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();

    let entry = crate::Entry {
        source: "test".into(),
        revision: "local".into(),
        pinned: false,
        default: false,
        hash: crate::digest(&plugin.join("krabb-plugin.toml"), &binary).unwrap(),
        version: "0.1.0".into(),
        protocol: krabb_core::types::Protocol::CURRENT,
        capabilities: vec!["tool".into()],
        permissions: Vec::new(),
        variables: Vec::new(),
        settings: Vec::new(),
        linked: false,
        commands: Vec::new(),
        state: None,
    };

    crate::save_lock_at(
        &state.home,
        &crate::Lock { plugins: BTreeMap::from([("tools".into(), entry)]) },
    )
    .unwrap();

    let request = IpcRequest::call(1, "secret", "plugin.load", json!({"id": "tools"}));

    let response = load(&request, &state).await;

    assert!(response.error.is_none(), "{:?}", response.error);
    assert_eq!(response.result.unwrap()["loaded"], true);

    let loaded = state.plugins.get("tools").await.unwrap();

    assert_eq!(loaded.hello.id, "tools");

    let request = IpcRequest::call(2, "secret", "plugin.active", json!({}));
    let response = active(&request, &state).await;

    assert_eq!(response.result.unwrap()["items"], json!(["tools"]));

    let request = IpcRequest::call(2, "secret", "status.report", json!({}));
    let report = super::super::status_report(&request, &state).await.result.unwrap();
    let text = report["text"].as_str().unwrap();

    assert!(text.starts_with(&format!("Krabb {}", crate::VERSION)), "{text}");
    assert!(text.contains("├─ Runtime: running"), "{text}");
    assert!(text.contains("tools: ready"), "{text}");

    state.plugins.detached.write().await.insert("telegram".into());

    let response = active(&request, &state).await;

    assert_eq!(response.result.unwrap()["detached"], json!(["telegram"]));

    let request = IpcRequest::call(2, "secret", "plugin.setup", json!({"id": "tools"}));

    assert_eq!(super::super::setup(&request, &state).await.error.unwrap().code, -32602);

    let credentials = home.join("credentials.json");

    crate::save_file(&credentials, br#"{"KRABB_SETUP_TEST":"synthetic"}"#).unwrap();

    let request = IpcRequest::call(
        2,
        "secret",
        "plugin.setup",
        json!({"id": "tools", "credentials": home.join("different.json")}),
    );

    assert!(super::super::setup(&request, &state).await.error.is_some());

    let mut manifest = crate::read_manifest_checked(&plugin).unwrap();

    manifest.variables = vec!["KRABB_SETUP_TEST".into()];

    manifest.settings =
        vec![crate::setup::Setting { name: "KRABB_SETUP_TEST_SETTING".into(), default: None }];

    crate::credentials::save(
        &credentials,
        &home.join("credentials.key"),
        BTreeMap::from([("KRABB_SETUP_TEST_SETTING".into(), "saved-setting".into())]),
        Some(false),
    )
    .unwrap();

    let script = std::fs::read_to_string(&binary).unwrap().replacen(
        "#!/bin/sh\n",
        "#!/bin/sh\n[ \"$KRABB_SETUP_TEST_SETTING\" = saved-setting ] || exit 1\n",
        1,
    );

    std::fs::write(&binary, script).unwrap();
    std::fs::write(plugin.join("krabb-plugin.toml"), toml::to_string(&manifest).unwrap()).unwrap();

    let mut lock = crate::load_lock_at(&home).unwrap();

    let entry = lock.plugins.get_mut("tools").unwrap();

    entry.variables = manifest.variables;
    entry.settings = manifest.settings;
    entry.hash = crate::digest(&plugin.join("krabb-plugin.toml"), &binary).unwrap();
    crate::save_lock_at(&home, &lock).unwrap();

    let request = IpcRequest::call(
        2,
        "secret",
        "plugin.setup",
        json!({"id": "tools", "credentials": credentials.canonicalize().unwrap()}),
    );

    let response = super::super::setup(&request, &state).await;

    assert!(response.error.is_none(), "{:?}", response.error);
    assert_eq!(response.result.unwrap()["loaded"], true);

    let request = IpcRequest::call(2, "secret", "plugin.unload", json!({"id": "tools"}));
    let response = unload(&request, &state).await;

    assert_eq!(response.result.unwrap()["unloaded"], true);
    assert!(state.plugins.get("tools").await.is_none());

    let request = IpcRequest::call(3, "secret", "plugin.active", json!({}));
    let response = active(&request, &state).await;

    assert_eq!(response.result.unwrap()["items"], json!([]));

    let _ = std::fs::remove_dir_all(home);
}

#[cfg(unix)]
#[tokio::test]
async fn loads_model_provider_without_prechecking_credentials() {
    use std::os::unix::fs::PermissionsExt;

    let state = state_at("model-load-without-credentials");
    let home = state.home.clone();
    let plugin = state.home.join("plugins/codex");
    let binary = plugin.join("bin/krabb-plugin-codex");
    let _ = std::fs::remove_dir_all(&home);

    std::fs::create_dir_all(binary.parent().unwrap()).unwrap();

    std::fs::write(
        plugin.join("krabb-plugin.toml"),
        "id = 'codex'\nversion = '0.1.0'\nprotocol = { major = 0, minor = 1 }\ncapabilities = ['model']\n",
    )
    .unwrap();

    std::fs::write(
        &binary,
        "#!/bin/sh\nwhile IFS= read -r line; do case \"$line\" in *hello*) printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocol\":{\"major\":0,\"minor\":1},\"id\":\"codex\",\"version\":\"0.1.0\",\"capabilities\":[\"model\"]}}' ;; *shutdown*) printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"ok\":true}}'; exit 0 ;; esac; done\n",
    )
    .unwrap();

    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();

    let entry = crate::Entry {
        source: "test".into(),
        revision: "local".into(),
        pinned: false,
        default: false,
        hash: crate::digest(&plugin.join("krabb-plugin.toml"), &binary).unwrap(),
        version: "0.1.0".into(),
        protocol: krabb_core::types::Protocol::CURRENT,
        capabilities: vec!["model".into()],
        permissions: Vec::new(),
        variables: Vec::new(),
        settings: Vec::new(),
        linked: false,
        commands: Vec::new(),
        state: None,
    };

    crate::save_lock_at(
        &state.home,
        &crate::Lock { plugins: BTreeMap::from([("codex".into(), entry)]) },
    )
    .unwrap();

    let request = IpcRequest::call(1, "secret", "plugin.load", json!({"id": "codex"}));
    let response = load(&request, &state).await;

    assert!(response.error.is_none(), "{:?}", response.error);
    assert_eq!(response.result.unwrap()["loaded"], true);

    let loaded = state.plugins.get("codex").await.unwrap();

    assert!(loaded.supports(super::super::Capability::Model));

    if let Some(plugin) = state.plugins.remove("codex").await {
        plugin.stop().await.unwrap();
    }

    let _ = std::fs::remove_dir_all(home);
}

#[tokio::test]
async fn uninstall_guards_use_live_state_without_recovering_the_catalog() {
    let mut state = state_at("uninstall-guard");
    let root = state.home.clone();

    state.home = root.clone();

    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(&root).unwrap();

    let _owner = crate::daemon_lock(&root).unwrap();
    let catalog = root.join("index.json");
    let mut store = Store::load(&catalog).unwrap();

    store.create("active", "model").unwrap();
    store
        .begin(
            "active",
            Message {
                id: "request".into(),
                session: "active".into(),
                role: Role::User,
                sender: None,
                content: vec![Content::Text { text: "hello".into() }],
            },
        )
        .unwrap();

    state.sessions = Arc::new(Mutex::new(store));

    let before = std::fs::read(&catalog).unwrap();

    let entry = crate::Entry {
        source: "test".into(),
        revision: "local".into(),
        pinned: false,
        default: false,
        hash: String::new(),
        version: "0.1.0".into(),
        protocol: krabb_core::types::Protocol::CURRENT,
        capabilities: vec!["model".into()],
        permissions: Vec::new(),
        variables: Vec::new(),
        settings: Vec::new(),
        linked: false,
        commands: Vec::new(),
        state: None,
    };

    crate::save_lock_at(&root, &crate::Lock { plugins: BTreeMap::from([("model".into(), entry)]) })
        .unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();

    std::fs::write(root.join("ipc.token"), "secret").unwrap();
    std::fs::write(root.join("ipc.port"), listener.local_addr().unwrap().port().to_string())
        .unwrap();
    let state = Arc::new(state);

    let task = tokio::spawn(super::super::serve(listener, state.clone()));

    let error = crate::uninstall_plugin_at(&root, "model", false).await.unwrap_err();

    assert!(error.to_string().contains("sessions exist"));
    assert_eq!(std::fs::read(&catalog).unwrap(), before);
    assert!(state.sessions.lock().unwrap().sessions["active"].inflight.is_some());

    assert!(
        crate::remove_at(crate::PluginRemove { id: "model".into(), yes: true }, &root).is_err()
    );

    assert_eq!(std::fs::read(&catalog).unwrap(), before);

    state.sessions.lock().unwrap().clear("active", "idle").unwrap();
    state.sessions.lock().unwrap().remove("active").unwrap();

    let before = std::fs::read(&catalog).unwrap();

    let result = crate::uninstall_plugin_at(&root, "model", false).await.unwrap();

    assert_eq!(result["status"], "uninstalled");
    assert_eq!(std::fs::read(&catalog).unwrap(), before);
    assert!(!crate::load_lock_at(&root).unwrap().plugins.contains_key("model"));

    state.stop.signal();
    task.await.unwrap().unwrap();
    drop(_owner);

    let _ = std::fs::remove_dir_all(root);
}
