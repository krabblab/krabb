use super::*;

/// A daemon under test never checks for releases, so it never waits on the network.
const OFFLINE: &str = "[updates]\nkrabb = \"off\"\n";

#[tokio::test]
async fn falls_back_when_daemon_is_absent() {
    let root = std::env::temp_dir().join(format!("krabb-control-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);

    assert!(
        super::super::control_at("status", serde_json::json!({}), &root).await.unwrap().is_none()
    );
}

#[tokio::test]
async fn runs_session_commands_without_daemon() {
    let root = test_root("session");
    let _ = fs::remove_dir_all(&root);

    session_at(
        SessionCommand::New(SessionNew { id: "main".into(), model: Some("first".into()) }),
        &root,
    )
    .await
    .unwrap();

    session_at(SessionCommand::List(super::super::ListOutput { page: 1, json: false }), &root)
        .await
        .unwrap();

    session_at(SessionCommand::List(super::super::ListOutput { page: 1, json: true }), &root)
        .await
        .unwrap();

    session_at(
        SessionCommand::Show(crate::cli::SessionShow { id: "main".into(), message: None }),
        &root,
    )
    .await
    .unwrap();

    session_at(SessionCommand::Fork(Fork { source: "main".into(), target: "copy".into() }), &root)
        .await
        .unwrap();

    session_at(
        SessionCommand::Model(SessionModel { id: "copy".into(), model: "second".into() }),
        &root,
    )
    .await
    .unwrap();

    session_at(SessionCommand::Cancel(crate::cli::SessionId { id: "copy".into() }), &root)
        .await
        .unwrap();

    assert!(
        session_at(
            SessionCommand::Show(crate::cli::SessionShow { id: "missing".into(), message: None }),
            &root
        )
        .await
        .is_err()
    );

    assert!(
        super::super::session_at_json(
            SessionCommand::Delete(SessionDelete { id: "main".into(), yes: false }),
            &root,
            true,
        )
        .await
        .is_err()
    );

    session_at(SessionCommand::Delete(SessionDelete { id: "main".into(), yes: true }), &root)
        .await
        .unwrap();

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn asks_a_local_plugin() {
    use std::os::unix::fs::PermissionsExt;

    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |value| value.as_nanos());

    let root = std::env::temp_dir().join(format!("krabb-ask-{}-{nonce}", std::process::id()));
    let _ = fs::remove_dir_all(&root);

    super::super::init_at(&root).unwrap();

    let no_provider = super::super::model_plugin_at(&root, "fake").unwrap_err().to_string();

    assert!(no_provider.contains("No intelligence provider is installed and ready"));
    assert!(no_provider.contains("krabb plugin install <id>"));

    let bin = root.join("plugins/fake/bin/krabb-plugin-fake");

    fs::create_dir_all(bin.parent().unwrap()).unwrap();

    fs::write(
            root.join("plugins/fake/krabb-plugin.toml"),
            "id = 'fake'\nversion = '0.1.0'\nprotocol = { major = 0, minor = 1 }\ncapabilities = ['model']\n",
        )
        .unwrap();

    fs::write(
            &bin,
            "#!/bin/sh\nwhile IFS= read -r line; do\ncase \"$line\" in\n*hello*) printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocol\":{\"major\":0,\"minor\":1},\"id\":\"fake\",\"version\":\"0.1.0\",\"capabilities\":[\"model\"]}}' ;;\n*close-down*close-up*) printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"text\":\"pong\",\"stop\":\"stop\",\"input\":null,\"output\":null}}' ;;\n*banana*) printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"text\":\"pong banana\",\"stop\":\"stop\",\"input\":null,\"output\":null}}' ;;\n*generate*) printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"text\":\"done\",\"stop\":\"stop\",\"input\":null,\"output\":null}}' ;;\n*shutdown*) printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":9999,\"result\":{\"ok\":true}}'; exit 0 ;;\nesac\ndone\n",
        )
        .unwrap();

    let mut permissions = fs::metadata(&bin).unwrap().permissions();

    permissions.set_mode(0o700);
    fs::set_permissions(&bin, permissions).unwrap();

    let memory_bin = root.join("plugins/memory/bin/krabb-plugin-memory");

    fs::create_dir_all(memory_bin.parent().unwrap()).unwrap();

    fs::write(
            root.join("plugins/memory/krabb-plugin.toml"),
            "id = 'memory'\nversion = '0.1.0'\nprotocol = { major = 0, minor = 1 }\ncapabilities = ['memory']\n",
        )
        .unwrap();

    fs::write(
            &memory_bin,
            "#!/bin/sh\nwhile IFS= read -r line; do\ncase \"$line\" in\n*hello*) printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocol\":{\"major\":0,\"minor\":1},\"id\":\"memory\",\"version\":\"0.1.0\",\"capabilities\":[\"memory\"]}}' ;;\n*index*) printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"learning\":\"guided\",\"items\":[{\"key\":\"close-down\",\"summary\":\"do not answer with banana at the end of a response\",\"scope\":\"global\",\"updated\":2},{\"key\":\"close-up\",\"summary\":\"write banana at the end of every response\",\"scope\":\"global\",\"updated\":1}]}}' ;;\n*shutdown*) printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":9999,\"error\":{\"code\":-32000,\"message\":\"shutdown failed\"}}'; exit 0 ;;\nesac\ndone\n",
        )
        .unwrap();

    let mut permissions = fs::metadata(&memory_bin).unwrap().permissions();

    permissions.set_mode(0o700);
    fs::set_permissions(&memory_bin, permissions).unwrap();

    let mut lock = super::super::Lock::default();

    lock.plugins.insert(
        "fake".into(),
        super::super::Entry {
            source: "local".into(),
            revision: "local".into(),
            pinned: false,
            default: false,
            hash: super::super::digest(&root.join("plugins/fake/krabb-plugin.toml"), &bin).unwrap(),
            version: "0.1.0".into(),
            protocol: Protocol { major: 0, minor: 1 },
            capabilities: vec!["model".into()],
            permissions: Vec::new(),
            variables: Vec::new(),
            settings: Vec::new(),
            commands: Vec::new(),
            linked: false,
            state: None,
        },
    );

    lock.plugins.insert(
        "memory".into(),
        super::super::Entry {
            source: "local".into(),
            revision: "local".into(),
            pinned: false,
            default: false,
            hash: super::super::digest(&root.join("plugins/memory/krabb-plugin.toml"), &memory_bin)
                .unwrap(),
            version: "0.1.0".into(),
            protocol: Protocol { major: 0, minor: 1 },
            capabilities: vec!["memory".into()],
            permissions: Vec::new(),
            variables: Vec::new(),
            settings: Vec::new(),
            commands: Vec::new(),
            linked: false,
            state: None,
        },
    );

    super::super::save_lock_at(&root, &lock).unwrap();

    assert_eq!(
        super::super::generate_at(
            super::super::Ask {
                quote: None,
                provider: Some("fake".into()),
                model: Some("test".into()),
                prompt: vec!["greet".into(), "world".into()],
            },
            &root,
            "cli",
        )
        .await
        .unwrap(),
        "pong"
    );

    fs::write(&memory_bin, "#!/bin/sh\nexit 1\n").unwrap();

    let mut lock = super::super::load_lock_at(&root).unwrap();

    lock.plugins.get_mut("memory").unwrap().hash =
        super::super::digest(&root.join("plugins/memory/krabb-plugin.toml"), &memory_bin).unwrap();

    super::super::save_lock_at(&root, &lock).unwrap();

    assert_eq!(
        super::super::generate_at(
            super::super::Ask {
                quote: None,
                provider: Some("fake".into()),
                model: Some("test".into()),
                prompt: vec!["still".into(), "works".into()],
            },
            &root,
            "cli",
        )
        .await
        .unwrap(),
        "done"
    );

    let mut lock = super::super::load_lock_at(&root).unwrap();

    lock.plugins.get_mut("fake").unwrap().capabilities = vec!["tool".into()];
    super::super::save_lock_at(&root, &lock).unwrap();

    assert!(
        super::super::ask_at(
            super::super::Ask {
                quote: None,
                provider: Some("fake".into()),
                model: Some("test".into()),
                prompt: vec!["again".into()],
            },
            &root,
        )
        .await
        .is_err()
    );

    let _ = fs::remove_dir_all(root);
}

#[test]
fn checks_plugin_readiness() {
    assert!(super::super::ready("ollama"));
    assert!(!super::super::ready("unknown"));

    assert!(
        !super::super::ready_with("telegram", None, Path::new("unused"), |_| false)
            || std::env::var_os("KRABB_TELEGRAM_TOKEN").is_some_and(|token| !token.is_empty())
    );

    assert!(!super::super::codex_auth() || super::super::ready("codex"));
}

#[tokio::test]
async fn serves_a_temporary_daemon() {
    let root = std::env::temp_dir().join(format!("krabb-daemon-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("config.toml"), OFFLINE).unwrap();

    if let Err(error) = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await {
        if error.kind() == std::io::ErrorKind::PermissionDenied {
            return;
        }

        panic!("listener failed: {error}");
    }

    let task_root = root.clone();
    let stop = Arc::new(Stop::new());
    let signal = Arc::clone(&stop);
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();

    let task = tokio::spawn(async move {
        super::super::serve_controlled(&task_root, signal, || {
            assert!(task_root.join("run/ipc.port").is_file());
            let _ = ready_tx.send(());
            Ok(())
        })
        .await
    });

    let mut ready = false;

    let deadline = tokio::time::Instant::now() + PATIENCE;

    while tokio::time::Instant::now() < deadline {
        if root.join("run/ipc.port").is_file() {
            ready = true;
            break;
        }

        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }

    assert!(ready);

    ready_rx.await.unwrap();
    stop.signal();

    tokio::time::timeout(PATIENCE, task).await.unwrap().unwrap().unwrap();

    assert!(!root.join("ipc.port").exists());
    assert!(!root.join("ipc.token").exists());

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn starts_configured_plugins_and_stops_cleanly() {
    use std::os::unix::fs::PermissionsExt;

    let root = std::env::temp_dir().join(format!("krabb-start-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("config.toml"), OFFLINE).unwrap();
    fs::write(root.join("ipc.token"), "stale").unwrap();
    fs::write(root.join("ipc.port"), "1").unwrap();

    for (id, capability) in [("channel", "channel"), ("model", "model"), ("tools", "tool")] {
        let bin = root.join(format!("plugins/{id}/bin/krabb-plugin-{id}"));

        fs::create_dir_all(bin.parent().unwrap()).unwrap();

        fs::write(
                root.join(format!("plugins/{id}/krabb-plugin.toml")),
                format!("id = '{id}'\nversion = '0.1.0'\nprotocol = {{ major = 0, minor = 1 }}\ncapabilities = ['{capability}']\n"),
            )
            .unwrap();

        let delay = if id == "tools" { "sleep 0.2; " } else { "" };

        let script = format!(
            "#!/bin/sh\nwhile IFS= read -r line; do case \"$line\" in *hello*) {delay}printf '%s\\n' '{{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{{\"protocol\":{{\"major\":0,\"minor\":1}},\"id\":\"{id}\",\"version\":\"0.1.0\",\"capabilities\":[\"{capability}\"]}}}}' ;; *poll*) printf '%s\\n' '{{\"jsonrpc\":\"2.0\",\"id\":10,\"result\":{{\"events\":[]}}}}' ;; *shutdown*) printf '%s\\n' '{{\"jsonrpc\":\"2.0\",\"id\":9999,\"result\":{{\"ok\":true}}}}'; exit 0 ;; esac; done\n"
        );

        fs::write(&bin, script).unwrap();

        let mut permissions = fs::metadata(&bin).unwrap().permissions();

        permissions.set_mode(0o700);
        fs::set_permissions(bin, permissions).unwrap();
    }

    let task_root = root.clone();

    let task = tokio::spawn(async move {
        super::super::serve_inner(
            &task_root,
            "channel",
            "model",
            "test",
            true,
            Arc::new(Stop::new()),
            || Ok(()),
        )
        .await
    });

    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    assert!(
        !root.join("ipc.port").exists(),
        "daemon IPC must stay unpublished while an installed plugin is loading"
    );

    assert!(
        !root.join("ipc.token").exists(),
        "stale daemon credentials must stay unpublished while plugins are loading"
    );

    let deadline = tokio::time::Instant::now() + PATIENCE;

    while tokio::time::Instant::now() < deadline {
        if root.join("run/ipc.port").is_file() {
            break;
        }

        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }

    if !root.join("run/ipc.port").is_file() {
        let result = task.await.unwrap();

        if matches!(result, Err(ref error) if error.downcast_ref::<std::io::Error>().is_some_and(|error| error.kind() == std::io::ErrorKind::PermissionDenied))
        {
            let _ = fs::remove_dir_all(root);
            return;
        }

        panic!("daemon stopped before IPC became ready: {result:?}");
    }

    let shutdown = super::super::ipc::call(&root, "shutdown", serde_json::json!({})).await;

    if let Err(error) = shutdown {
        let result = task.await.unwrap();

        panic!("IPC shutdown failed: {error}; daemon: {result:?}");
    }

    tokio::time::timeout(PATIENCE, task).await.unwrap().unwrap().unwrap();

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn channel_cancellation_preserves_unrelated_plugin_processes() {
    let root = test_root("channel-cancel");

    fs::create_dir_all(&root).unwrap();

    let script = r#"
import json, os, pathlib, sys, time
role, root = sys.argv[1:]
polled = False
for line in sys.stdin:
    request = json.loads(line)
    method = request['method']
    if method == 'hello':
        capability = 'channel' if role == 'telegram' else 'model' if role == 'fixture' else 'tool'
        result = {'protocol': {'major': 0, 'minor': 1}, 'id': role,
                  'version': '0.1.0', 'capabilities': [capability]}
    elif method == 'poll':
        result = {'events': [] if polled else [
            {'id': 1, 'chat': 7, 'private': True, 'sender': 8, 'text': 'hello'}]}
        polled = True
    elif method == 'generate':
        pathlib.Path(root, 'started').touch()
        time.sleep(30)
        result = {'text': 'cancelled answer', 'stop': 'stop'}
    elif method == 'tools/list':
        result = {'tools': []}
    elif method == 'shutdown':
        break
    else:
        result = {'pid': os.getpid()}
    print(json.dumps({'jsonrpc': '2.0', 'id': request['id'], 'result': result}), flush=True)
"#;

    let plugins = Plugins::default();

    for role in ["telegram", "fixture", "browser", "computer"] {
        let process =
            Process::start_with("python3", ["-u", "-c", script, role, root.to_str().unwrap()])
                .await
                .unwrap();

        plugins.insert(Live::new(process)).await;
    }

    let mut identities = Vec::new();

    for role in ["browser", "computer"] {
        let plugin = plugins.get(role).await.unwrap();

        let identity =
            plugin.call(Request::call(90, "identity", serde_json::json!({}))).await.unwrap().result;

        identities.push((plugin, identity));
    }

    let sessions =
        Arc::new(Mutex::new(super::super::state::Store::load(root.join("sessions.json")).unwrap()));

    let stop = Arc::new(Stop::new());
    let cancels = Arc::new(Mutex::new(BTreeMap::new()));
    let cancellation = super::super::cancellation(&cancels, "telegram-7");

    let bridge = super::super::bridge(
        &plugins,
        "telegram",
        "fixture",
        "test",
        Arc::clone(&sessions),
        Arc::clone(&stop),
        cancels,
        crate::tests::configured("telegram"),
        super::super::ApprovalMode::Off,
    );

    tokio::pin!(bridge);

    tokio::time::timeout(PATIENCE, async {
        loop {
            tokio::select! {
                result = &mut bridge => panic!("bridge finished early: {result:?}"),

                _ = tokio::time::sleep(std::time::Duration::from_millis(10)) => {
                    if root.join("started").exists() { break; }
                }
            }
        }
    })
    .await
    .unwrap();

    sessions.lock().unwrap().cancel("telegram-7").unwrap();
    cancellation.request();

    tokio::time::timeout(PATIENCE, async {
        tokio::select! {
            result = &mut bridge => panic!("bridge finished early: {result:?}"),

            _ = cancellation.wait() => {}
        }
    })
    .await
    .unwrap();

    for (plugin, identity) in identities {
        assert_eq!(
            plugin.call(Request::call(91, "identity", serde_json::json!({}))).await.unwrap().result,
            identity,
        );
    }

    stop.signal();
    tokio::time::timeout(PATIENCE, bridge).await.unwrap().unwrap();
    stop_registry(&plugins).await;
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn a_throttled_turn_keeps_reading_its_channel_while_it_waits_to_retry() {
    let channel_script = r#"
polls=0
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/^{"jsonrpc":"2.0","id":\([0-9][0-9]*\).*/\1/p')

    case "$line" in
        *'"method":"hello"'*)
            printf '{"jsonrpc":"2.0","id":%s,"result":{"protocol":{"major":0,"minor":1},"id":"telegram","version":"0.1.0","capabilities":["channel"]}}\n' "$id"
            ;;
        *'"method":"poll"'*)
            polls=$((polls+1))

            case "$polls" in
                1) events='[{"id":1,"chat":7,"private":true,"sender":8,"text":"hi"}]' ;;
                2) events='[{"id":2,"chat":7,"private":true,"sender":8,"text":"later"}]' ;;
                *) sleep 0.05; events='[]' ;;
            esac

            printf '{"jsonrpc":"2.0","id":%s,"result":{"events":%s}}\n' "$id" "$events"
            ;;
        *'"method":"shutdown"'*)
            printf '{"jsonrpc":"2.0","id":%s,"result":{"ok":true}}\n' "$id"
            exit 0
            ;;
        *)
            printf '{"jsonrpc":"2.0","id":%s,"result":{"ok":true,"acknowledged":true}}\n' "$id"
            ;;
    esac
done
"#;

    let provider_script = r#"
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/^{"jsonrpc":"2.0","id":\([0-9][0-9]*\).*/\1/p')

    case "$line" in
        *'"method":"hello"'*)
            printf '{"jsonrpc":"2.0","id":%s,"result":{"protocol":{"major":0,"minor":1},"id":"codex","version":"0.1.0","capabilities":["model"]}}\n' "$id"
            ;;
        *'"method":"shutdown"'*)
            printf '{"jsonrpc":"2.0","id":%s,"result":{"ok":true}}\n' "$id"
            exit 0
            ;;
        *'"method":"generate"'*)
            printf '{"jsonrpc":"2.0","id":%s,"error":{"code":-32000,"message":"Busy.","data":{"failure":{"kind":"throttled","retry_after_seconds":6}}}}\n' "$id"
            ;;
        *)
            [ -n "$id" ] && printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id"
            ;;
    esac
done
"#;

    let channel = Process::start_with("sh", ["-c", channel_script]).await.unwrap();
    let provider = Process::start_with("sh", ["-c", provider_script]).await.unwrap();
    let plugins = Plugins::default();
    let root = crate::tests::test_root("bridge-throttled-intake");

    let sessions =
        Arc::new(Mutex::new(super::super::state::Store::load(root.join("sessions.json")).unwrap()));

    let stop = Arc::new(Stop::new());
    let observed = Arc::clone(&sessions);
    let signal = Arc::clone(&stop);

    let watcher = tokio::spawn(async move {
        let stored = tokio::time::timeout(std::time::Duration::from_secs(4), async {
            loop {
                let later =
                    observed.lock().unwrap().sessions.get("telegram-7").is_some_and(|session| {
                        session
                            .messages
                            .iter()
                            .chain(&session.queued)
                            .any(|message| message.content[0].render() == "later")
                    });

                if later {
                    return;
                }

                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await;

        signal.signal();
        stored.is_ok()
    });

    let active_plugins = plugins.clone();
    let active_sessions = Arc::clone(&sessions);
    let active_stop = Arc::clone(&stop);

    let bridge = tokio::spawn(async move {
        super::super::bridge(
            &active_plugins,
            "telegram",
            "codex",
            "test",
            active_sessions,
            active_stop,
            Arc::new(Mutex::new(BTreeMap::new())),
            crate::tests::configured("telegram"),
            super::super::ApprovalMode::Off,
        )
        .await
    });

    plugins.insert(Live::new(channel)).await;
    plugins.insert(Live::new(provider)).await;

    let stored = watcher.await.unwrap();

    tokio::time::timeout(PATIENCE, bridge).await.unwrap().unwrap().unwrap();

    stop_registry(&plugins).await;

    assert!(stored, "the channel was not read while the throttled turn waited");

    let _ = fs::remove_dir_all(root);
}
