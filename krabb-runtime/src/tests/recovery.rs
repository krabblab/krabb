use super::*;

fn interrupted_metadata(root: &Path, name: &str, previous: &[u8], next: &[u8], phase: &str) {
    fs::create_dir_all(root).unwrap();

    let _ = fs::remove_file(root.join(name));

    fs::write(root.join(format!(".{name}.backup-test")), previous).unwrap();
    fs::write(root.join(format!(".{name}.tmp-test")), next).unwrap();

    fs::write(
        root.join(format!(".{name}.txn-test")),
        serde_json::to_vec(&serde_json::json!({
            "path": name,
            "temporary": format!(".{name}.tmp-test"),
            "backup": format!(".{name}.backup-test"),
            "phase": phase,
        }))
        .unwrap(),
    )
    .unwrap();
}

#[test]
fn command_discovery_waits_for_metadata_recovery() {
    let root = test_root("command-metadata-contention");

    let registry = serde_json::to_vec(&serde_json::json!({
        "plugins": {
            "echo": {
                "source": "local",
                "version": "0.1.0",
                "protocol": Protocol::CURRENT,
                "capabilities": [],
                "commands": [{
                    "name": "echo",
                    "description": "Echo input.",
                    "interactive": false
                }]
            }
        }
    }))
    .unwrap();

    interrupted_metadata(&root, "plugins.lock", &registry, b"invalid", "prepared");

    let guard = super::super::metadata_lock(&root).unwrap();
    let (sender, receiver) = std::sync::mpsc::channel();
    let reader_root = root.clone();

    let reader = std::thread::spawn(move || {
        sender.send(super::super::available_commands(&reader_root)).unwrap();
    });

    assert!(matches!(
        receiver.recv_timeout(std::time::Duration::from_millis(50)),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout)
    ));

    assert!(!root.join("plugins.lock").exists());

    drop(guard);

    let commands = receiver.recv_timeout(PATIENCE).unwrap().unwrap();

    reader.join().unwrap();

    assert_eq!(commands["echo"][0].0, "echo");
    assert!(!root.join(".plugins.lock.txn-test").exists());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn metadata_lock_wait_is_bounded() {
    let root = test_root("metadata-timeout");
    let guard = super::super::metadata_lock(&root).unwrap();
    let timeout = std::time::Duration::from_millis(20);
    let start = std::time::Instant::now();
    let error = super::super::lock_at_timeout(&root, ".metadata.lock", timeout).err().unwrap();

    assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
    assert!(start.elapsed() >= timeout);

    drop(guard);

    assert!(super::super::metadata_lock(&root).is_ok());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn command_discovery_propagates_metadata_errors() {
    let root = test_root("command-metadata-error");

    assert!(super::super::available_commands(&root).unwrap().is_empty());

    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("plugins.lock"), b"invalid").unwrap();

    assert!(super::super::available_commands(&root).is_err());
    assert!(super::super::help_text_with_plugins(&root).is_err());

    fs::remove_file(root.join("plugins.lock")).unwrap();
    fs::remove_file(root.join(".metadata.lock")).unwrap();
    fs::create_dir(root.join(".metadata.lock")).unwrap();

    assert!(super::super::available_commands(&root).is_err());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn metadata_recovers_before_reading_or_initializing() {
    let root = test_root("metadata-recovery");
    let previous = b"update = 'auto'\n";
    let next = b"update = 'off'\n";

    for phase in ["prepared", "backed_up", "installed"] {
        interrupted_metadata(&root, "config.toml", previous, next, phase);
        super::super::init_at(&root).unwrap();

        let expected = if phase == "backed_up" { next.as_slice() } else { previous.as_slice() };

        assert_eq!(super::super::load_config_text(&root).unwrap().unwrap().as_bytes(), expected);
        assert_eq!(fs::read(root.join("config.toml")).unwrap(), expected);
    }

    interrupted_metadata(&root, "config.toml", previous, next, "prepared");

    assert_eq!(super::super::load_config_text(&root).unwrap().unwrap().as_bytes(), previous);

    interrupted_metadata(&root, "plugins.lock", b"{\"plugins\":{}}", b"invalid", "prepared");

    assert!(super::super::load_lock_at(&root).unwrap().plugins.is_empty());
    assert!(!root.join(".plugins.lock.txn-test").exists());

    interrupted_metadata(&root, "plugins.lock", b"invalid", b"{\"plugins\":{}}", "backed_up");

    assert!(super::super::load_lock_at(&root).unwrap().plugins.is_empty());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn command_tool_progress_preserves_machine_readable_output() {
    let event = Request::Note {
        jsonrpc: "2.0".into(),
        method: "event".into(),
        params: serde_json::json!({"event": {"kind":"tool", "name":"read", "args":{}}}),
    };

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();

    super::super::write_command_event(&event, true, &mut stdout, &mut stderr);

    assert!(stdout.is_empty());
    assert!(stderr.is_empty());
}

#[test]
fn json_commands_route_streamed_instructions_to_stderr() {
    let event = Request::Note {
        jsonrpc: "2.0".into(),
        method: "event".into(),
        params: serde_json::json!({"event": {"text": "streamed"}}),
    };

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();

    super::super::write_command_event(&event, true, &mut stdout, &mut stderr);

    assert!(stdout.is_empty());
    assert_eq!(stderr, b"streamed");

    super::super::write_command_event(&event, false, &mut stdout, &mut stderr);

    assert_eq!(stdout, b"streamed");
    assert_eq!(stderr, b"streamed");

    assert_eq!(
        super::super::command_event_text(&Request::Note {
            jsonrpc: "2.0".into(),
            method: "other".into(),
            params: serde_json::json!({}),
        },),
        None
    );

    assert_eq!(
        super::super::command_event_text(&Request::call(1, "event", serde_json::json!({}))),
        None
    );
}

#[test]
fn recovers_locks_and_plugin_staging() {
    let root = std::env::temp_dir().join(format!("krabb-lock-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(root.join("plugins")).unwrap();

    let lock = daemon_lock(&root).unwrap();

    assert!(daemon_lock(&root).is_err());

    drop(lock);

    let stale = root.join("stale.lock");

    fs::write(&stale, "not-a-pid").unwrap();

    let lock = super::super::lock_at(&root, "stale.lock").unwrap();

    drop(lock);
    fs::create_dir_all(root.join("plugins/.echo.backup-test")).unwrap();
    fs::create_dir_all(root.join("plugins/.echo.stage-test")).unwrap();

    let active = super::super::lock_at(&root, ".plugins.lock").unwrap();
    let error = recover_plugins(&root).unwrap_err();

    assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
    assert!(root.join("plugins/.echo.stage-test").exists());

    drop(active);

    let backup = root.join("plugins/.echo.backup-test");

    fs::create_dir_all(backup.join("bin")).unwrap();
    fs::write(backup.join("bin").join(super::super::plugin_name("echo")), "old binary").unwrap();

    fs::write(
        backup.join("krabb-plugin.toml"),
        "id = 'echo'\nversion = '0.1.0'\ncapabilities = []\n[protocol]\nmajor = 0\nminor = 1\n",
    )
    .unwrap();

    let hash = super::super::digest(
        &backup.join("krabb-plugin.toml"),
        &backup.join("bin").join(super::super::plugin_name("echo")),
    )
    .unwrap();

    let mut plugins = BTreeMap::new();

    plugins.insert(
        "echo".into(),
        super::super::Entry {
            source: "echo".into(),
            revision: "local".into(),
            pinned: false,
            default: false,
            hash,
            version: "0.1.0".into(),
            protocol: Protocol { major: 0, minor: 1 },
            capabilities: Vec::new(),
            permissions: Vec::new(),
            variables: Vec::new(),
            settings: Vec::new(),
            commands: Vec::new(),
            linked: false,
            state: None,
        },
    );

    interrupted_metadata(
        &root,
        "plugins.lock",
        &serde_json::to_vec(&super::super::Lock { plugins }).unwrap(),
        b"uncommitted lock",
        "prepared",
    );

    recover_plugins(&root).unwrap();

    assert!(root.join("plugins/echo").is_dir());
    assert!(!root.join("plugins/.echo.stage-test").exists());

    fs::create_dir_all(root.join("plugins/.gone.backup-remove-test")).unwrap();
    fs::create_dir_all(root.join("plugins/.echo.check-killed-test/data")).unwrap();
    recover_plugins(&root).unwrap();

    assert!(!root.join("plugins/.gone.backup-remove-test").exists());
    assert!(!root.join("plugins/.echo.check-killed-test").exists());

    let destination = root.join("plugins/echo");

    fs::rename(&destination, &backup).unwrap();
    fs::create_dir_all(destination.join("bin")).unwrap();
    fs::copy(backup.join("krabb-plugin.toml"), destination.join("krabb-plugin.toml")).unwrap();

    fs::write(
        destination.join("bin").join(super::super::plugin_name("echo")),
        "uncommitted binary",
    )
    .unwrap();

    recover_plugins(&root).unwrap();

    assert_eq!(
        fs::read_to_string(destination.join("bin").join(super::super::plugin_name("echo")))
            .unwrap(),
        "old binary"
    );

    assert!(!backup.exists());

    fs::create_dir_all(&backup).unwrap();
    recover_plugins(&root).unwrap();

    assert!(!backup.exists());

    fs::rename(&destination, &backup).unwrap();
    fs::write(backup.join("bin").join(super::super::plugin_name("echo")), "corrupt binary")
        .unwrap();

    assert!(recover_plugins(&root).is_err());

    assert!(backup.exists());

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn recovery_obeys_stop_signal() {
    let script = "while IFS= read -r line; do case \"$line\" in *hello*) printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocol\":{\"major\":0,\"minor\":1},\"id\":\"test\",\"version\":\"0.1.0\",\"capabilities\":[]}}' ;; esac; done";
    let process = Process::start_with("sh", ["-c", script]).await.unwrap();
    let plugins = registry([process]).await;
    let process = plugins.get("test").await.unwrap();
    let stop = Stop::new();

    stop.signal();

    let mut failures = 0;

    assert!(
        !super::super::recovery::plugin(&plugins, "test", &process, &mut failures, &stop).await
    );

    process.stop().await.unwrap();
}

#[tokio::test]
async fn shutdown_signal_remains_visible_to_later_waiters() {
    let stop = Stop::new();

    stop.signal();
    tokio::time::timeout(PATIENCE, stop.notified()).await.unwrap();
}

#[test]
fn covers_routing_helpers() {
    assert!(super::super::mentions("hello", ""));
    assert!(super::super::mentions("Hi @Krabb", "@krabb"));
    assert!(!super::super::mentions("Hi there", "krabb"));
    assert!(!super::super::mentions("krabby krabb-bot", "krabb"));

    for (text, marker) in [
        ("\u{c9}LODIE, are you there?", "@\u{e9}lodie"),
        (
            "\u{41f}\u{440}\u{438}\u{432}\u{435}\u{442}, \u{41a}\u{420}\u{410}\u{411}!",
            "\u{43a}\u{440}\u{430}\u{431}",
        ),
        (
            "\u{30af}\u{30e9}\u{30d6}\u{3055}\u{3093}\u{3001}\u{304a}\u{9858}\u{3044}",
            "\u{30af}\u{30e9}\u{30d6}",
        ),
        ("krabb\u{3055}\u{3093}", "@krabb"),
        (
            "\u{939}\u{93f}\u{928}\u{94d}\u{926}\u{940} \u{938}\u{941}\u{928}\u{94b}",
            "\u{939}\u{93f}\u{928}\u{94d}\u{926}\u{940}",
        ),
        ("ok mr crab!", "Mr Crab"),
        ("\u{2764}\u{fe0f}Krabb hi", "krabb"),
        ("STRAUSS?", "Strau\u{df}"),
        ("\u{130}STANBUL!", "istanbul"),
        ("I\u{15e}IK", "\u{131}\u{15f}\u{131}k"),
        ("\u{39d}\u{399}\u{39a}\u{39f}\u{3a3}:", "\u{39d}\u{3b9}\u{3ba}\u{3bf}\u{3c2}"),
        ("jose\u{301}, hi", "jos\u{e9}"),
        ("jos\u{e9}, hi", "jose\u{301}"),
        ("\u{bbfc}\u{c544}", "\u{bbfc}"),
        ("\u{c548}\u{b155} krabb\u{b2d8}", "krabb"),
    ] {
        assert!(super::super::mentions(text, marker), "{marker} in {text}");
    }

    assert!(!super::super::mentions("\u{e9}lodies", "\u{e9}lodie"));

    assert!(!super::super::mentions("jose\u{301}", "jose"));

    // The marker is only the start of a longer Hindi word, and the end of a longer Korean one.

    assert!(!super::super::mentions(
        "\u{938}\u{941}\u{928}\u{94d}\u{926}\u{930}",
        "\u{938}\u{941}\u{928}"
    ));

    assert!(!super::super::mentions("\u{ad6d}\u{bbfc}", "\u{bbfc}"));

    assert!(super::super::same_id(&serde_json::json!(7), "7"));
    assert!(!super::super::same_id(&serde_json::Value::Null, "7"));

    let cancels = Arc::new(Mutex::new(BTreeMap::new()));
    let first = super::super::cancellation(&cancels, "session");
    let second = super::super::cancellation(&cancels, "session");

    assert!(Arc::ptr_eq(&first, &second));

    assert_eq!(
        send_params("matrix", "delivery", "room", "hello", Some("topic")).unwrap(),
        serde_json::json!({"delivery": "delivery", "chat": "room", "format": "markdown", "text": "hello", "thread": "topic"})
    );

    let store = super::super::state::Store::default();
    let missing = std::env::temp_dir().join(format!("krabb-worktrees-{}", std::process::id()));

    reclaim_worktrees(&missing, &store);
}
