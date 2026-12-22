use super::*;

#[tokio::test]
async fn a_retried_append_saves_the_message_once() {
    let state = state();

    dispatch(&IpcRequest::call(1, "secret", "session.new", json!({"id": "one"})), &state).unwrap();

    let message = Message {
        id: "one-user-1".into(),
        session: "one".into(),
        role: Role::User,
        sender: Some("tui".into()),
        content: vec![Content::Text { text: "hello".into() }],
    };

    for id in [2, 3] {
        let request = IpcRequest::call(
            id,
            "secret",
            "session.append",
            json!({"id": "one", "message": message}),
        );

        assert_eq!(dispatch(&request, &state).unwrap().result.unwrap()["saved"], true);
    }

    let saved = state.sessions.lock().unwrap().sessions["one"].messages.len();

    assert_eq!(saved, 1);
}

#[tokio::test]
async fn appends_report_history_others_added_and_refuse_a_reused_identity() {
    let state = state();

    dispatch(&IpcRequest::call(1, "secret", "session.new", json!({"id": "one"})), &state).unwrap();

    let message = |id: &str, text: &str| Message {
        id: id.into(),
        session: "one".into(),
        role: Role::User,
        sender: Some("tui".into()),
        content: vec![Content::Text { text: text.into() }],
    };

    let append = |message: Message, after: Option<&str>| {
        let params = json!({"id": "one", "message": message, "after": after});

        dispatch(&IpcRequest::call(2, "secret", "session.append", params), &state)
    };

    append(message("seen", "from the tui"), None).unwrap();
    append(message("telegram-1", "from a channel"), None).unwrap();
    append(message("telegram-2", "from a channel again"), None).unwrap();

    let saved = append(message("late", "back from a disconnect"), Some("seen")).unwrap();

    assert_eq!(saved.result.unwrap()["concurrent"], 2);

    // A retry of the same message is still idempotent, while another one under its
    // identity is refused instead of answered with the saved copy.

    assert!(append(message("late", "back from a disconnect"), Some("seen")).is_ok());

    let error = append(message("late", "something else"), None).unwrap_err();

    assert_eq!(error.to_string(), krabb_core::types::MESSAGE_CONFLICT);
    assert_eq!(state.sessions.lock().unwrap().sessions["one"].messages.len(), 4);
}

#[tokio::test]
async fn dispatches_authenticated_session_calls() {
    let state = state();
    let status = dispatch(&IpcRequest::call(0, "secret", "status", json!({})), &state).unwrap();
    let status = status.result.unwrap();

    assert_eq!(status["sessions"], 0);
    assert!(status["plugins"].is_array());
    assert_eq!(status["approval"], "off");

    let new = dispatch(&IpcRequest::call(1, "secret", "session.new", json!({"id": "one"})), &state)
        .unwrap();

    assert_eq!(new.result.unwrap()["id"], "one");

    let ensured = dispatch(
        &IpcRequest::call(
            21,
            "secret",
            "session.ensure",
            json!({"id": "terminal", "model": "test-model"}),
        ),
        &state,
    )
    .unwrap();

    assert_eq!(ensured.result.unwrap()["id"], "terminal");

    let ensured = dispatch(
        &IpcRequest::call(
            22,
            "secret",
            "session.ensure",
            json!({"id": "terminal", "model": "ignored-model"}),
        ),
        &state,
    )
    .unwrap();

    assert_eq!(ensured.result.unwrap()["id"], "terminal");

    let reserved = dispatch(
        &IpcRequest::call(25, "secret", "session.reserve", json!({"id": "terminal"})),
        &state,
    )
    .unwrap();

    let owner = reserved.result.unwrap()["owner"].as_str().unwrap().to_owned();

    let renewed = dispatch(
        &IpcRequest::call(29, "secret", "session.renew", json!({"id": "terminal", "owner": owner})),
        &state,
    )
    .unwrap();

    assert_eq!(renewed.result.unwrap()["renewed"], true);

    assert!(
        dispatch(
            &IpcRequest::call(26, "secret", "session.reserve", json!({"id": "terminal"})),
            &state,
        )
        .is_err()
    );

    let message = Message {
        id: "terminal-user-1".into(),
        session: "terminal".into(),
        role: Role::User,
        sender: Some("tui".into()),
        content: vec![Content::Text { text: "hello".into() }],
    };

    let appended = dispatch(
        &IpcRequest::call(
            23,
            "secret",
            "session.append_reserved",
            json!({"id": "terminal", "owner": owner, "message": message}),
        ),
        &state,
    )
    .unwrap();

    assert_eq!(appended.result.unwrap()["saved"], true);

    let terminal =
        dispatch(&IpcRequest::call(24, "secret", "session.get", json!({"id": "terminal"})), &state)
            .unwrap()
            .result
            .unwrap();

    assert_eq!(terminal["messages"][0]["content"][0]["text"], "hello");
    assert_eq!(terminal["status"], "working");

    assert!(
        dispatch(
            &IpcRequest::call(
                27,
                "secret",
                "session.append",
                json!({
                    "id": "terminal",
                    "message": {
                        "id": "terminal-user-2",
                        "session": "terminal",
                        "role": "user",
                        "sender": "tui",
                        "content": [{"type": "text", "text": "second"}]
                    }
                })
            ),
            &state,
        )
        .is_err()
    );

    let released = dispatch(
        &IpcRequest::call(
            28,
            "secret",
            "session.release",
            json!({"id": "terminal", "owner": owner}),
        ),
        &state,
    )
    .unwrap();

    assert_eq!(released.result.unwrap()["released"], true);

    let invalid_message = Message {
        id: "terminal-tool-1".into(),
        session: "terminal".into(),
        role: Role::Tool,
        sender: None,
        content: vec![Content::Text { text: "untrusted".into() }],
    };

    assert!(
        dispatch(
            &IpcRequest::call(
                25,
                "secret",
                "session.append",
                json!({"id": "terminal", "message": invalid_message}),
            ),
            &state,
        )
        .is_err()
    );

    state.sessions.lock().unwrap().set_status("terminal", "working").unwrap();

    assert!(
        dispatch(
            &IpcRequest::call(26, "secret", "session.clear", json!({"id": "terminal"}),),
            &state,
        )
        .is_err()
    );

    state.sessions.lock().unwrap().set_status("terminal", "idle").unwrap();

    let cleared = dispatch(
        &IpcRequest::call(27, "secret", "session.clear", json!({"id": "terminal"})),
        &state,
    )
    .unwrap();

    assert_eq!(cleared.result.unwrap()["cleared"], true);

    let terminal =
        dispatch(&IpcRequest::call(28, "secret", "session.get", json!({"id": "terminal"})), &state)
            .unwrap()
            .result
            .unwrap();

    assert!(terminal["messages"].as_array().unwrap().is_empty());

    let list = dispatch(&IpcRequest::call(2, "secret", "session.list", json!({})), &state).unwrap();

    assert_eq!(list.result.unwrap()["items"][0]["id"], "one");

    let get = dispatch(&IpcRequest::call(3, "secret", "session.get", json!({"id": "one"})), &state)
        .unwrap();

    assert_eq!(get.result.unwrap()["model"], "unset");

    let model = dispatch(
        &IpcRequest::call(
            4,
            "secret",
            "session.model",
            json!({"id": "one", "model": "test-model"}),
        ),
        &state,
    )
    .unwrap();

    assert_eq!(model.result.unwrap()["model"], "test-model");

    let get = |id, params| {
        dispatch(&IpcRequest::call(id, "secret", "session.get", params), &state)
            .unwrap()
            .result
            .unwrap()
    };

    let full = get(40, json!({"id": "one"}));
    let revision = full["revision"].as_str().unwrap().to_owned();

    assert_eq!(full["model"], "test-model");

    let unchanged = get(41, json!({"id": "one", "revision": revision}));

    assert_eq!(unchanged["unchanged"], true);
    assert!(unchanged.get("messages").is_none());

    let stale = get(42, json!({"id": "one", "revision": "0000000000000000"}));

    assert!(stale["messages"].is_array());
    assert_eq!(stale["revision"], full["revision"]);

    state.sessions.lock().unwrap().set_status("one", "working").unwrap();

    let changed = get(43, json!({"id": "one", "revision": revision}));

    assert!(changed["messages"].is_array());
    assert_ne!(changed["revision"], full["revision"]);

    state.sessions.lock().unwrap().set_status("one", "idle").unwrap();

    let fork = dispatch(
        &IpcRequest::call(5, "secret", "session.fork", json!({"source": "one", "target": "copy"})),
        &state,
    )
    .unwrap();

    assert_eq!(fork.result.unwrap()["id"], "copy");

    state.sessions.lock().unwrap().set_status("one", "working").unwrap();

    assert!(
        dispatch(&IpcRequest::call(6, "secret", "session.delete", json!({"id": "one"})), &state,)
            .is_err()
    );

    state.sessions.lock().unwrap().set_status("one", "idle").unwrap();

    let cancelled = cancel_request(
        &IpcRequest::call(6, "secret", "session.cancel", json!({"id": "copy"})),
        &state,
    )
    .await;

    assert_eq!(cancelled.result.unwrap()["status"], "cancelled");

    let deleted =
        dispatch(&IpcRequest::call(6, "secret", "session.delete", json!({"id": "copy"})), &state)
            .unwrap();

    assert_eq!(deleted.result.unwrap()["id"], "copy");

    assert_eq!(
        dispatch(&IpcRequest::call(7, "secret", "unknown", json!({})), &state)
            .unwrap()
            .error
            .unwrap()
            .code,
        -32601
    );

    assert!(dispatch(&IpcRequest::call(8, "secret", "session.get", json!({})), &state).is_err());

    assert!(
        dispatch(&IpcRequest::call(9, "secret", "session.get", json!({"id": "missing"})), &state)
            .is_err()
    );

    assert!(dispatch(&IpcRequest::call(10, "secret", "session.new", json!({})), &state).is_err());

    assert!(
        dispatch(&IpcRequest::call(11, "secret", "session.new", json!({"id": "bad_id"})), &state)
            .is_err()
    );

    assert!(
        dispatch(&IpcRequest::call(12, "secret", "session.new", json!({"id": "one"})), &state)
            .is_err()
    );

    assert!(
        dispatch(
            &IpcRequest::call(
                13,
                "secret",
                "session.fork",
                json!({"source": "missing", "target": "new"})
            ),
            &state
        )
        .is_err()
    );

    assert!(
        cancel_request(
            &IpcRequest::call(14, "secret", "session.cancel", json!({"id": "missing"})),
            &state,
        )
        .await
        .error
        .is_some()
    );

    assert!(
        dispatch(
            &IpcRequest::call(16, "secret", "session.fork", json!({"target": "new"})),
            &state,
        )
        .is_err()
    );

    assert!(
        dispatch(
            &IpcRequest::call(17, "secret", "session.fork", json!({"source": "one"})),
            &state,
        )
        .is_err()
    );

    assert!(
        cancel_request(&IpcRequest::call(18, "secret", "session.cancel", json!({})), &state,)
            .await
            .error
            .is_some()
    );

    assert!(
        dispatch(&IpcRequest::call(19, "secret", "session.model", json!({})), &state,).is_err()
    );

    assert!(
        dispatch(&IpcRequest::call(20, "secret", "session.model", json!({"id": "one"})), &state,)
            .is_err()
    );

    assert!(
        dispatch(
            &IpcRequest::call(21, "secret", "session.model", json!({"id": "one", "model": ""}),),
            &state,
        )
        .is_err()
    );

    let shutdown =
        dispatch(&IpcRequest::call(15, "secret", "shutdown", json!({})), &state).unwrap();

    assert_eq!(shutdown.result.unwrap()["ok"], true);
}

#[test]
fn daemon_reservations_end_on_drop_and_do_not_survive_reload() {
    let state = state_at("owned-reservation");

    {
        let mut sessions = state.sessions.lock().unwrap();
        sessions.create("terminal", "fixture").unwrap();
        sessions.reserve("terminal", "owner".into()).unwrap();
    }

    assert!(super::super::Reservation::acquire(&state, "terminal", "other").is_err());

    let reservation = super::super::Reservation::acquire(&state, "terminal", "owner").unwrap();

    assert!(super::super::Reservation::acquire(&state, "terminal", "owner").is_err());

    {
        let mut sessions = state.sessions.lock().unwrap();
        sessions.sessions.get_mut("terminal").unwrap().reservation_until = Some(0);
        sessions.recover_reservations().unwrap();
        sessions.phase("terminal", "unsafe").unwrap();

        assert!(sessions.reserve("terminal", "other".into()).is_err());
        assert_eq!(sessions.sessions["terminal"].status, "working");
    }

    let mut reloaded = Store::load(test_store_path("owned-reservation")).unwrap();

    reloaded.recover_reservations().unwrap();

    assert_eq!(reloaded.sessions["terminal"].status, "idle");

    {
        let mut sessions = state.sessions.lock().unwrap();
        sessions.cancel("terminal").unwrap();

        assert!(sessions.reserve("terminal", "other".into()).is_err());
        assert!(sessions.rename_session("terminal", "renamed").is_err());
    }

    drop(reservation);

    let mut sessions = state.sessions.lock().unwrap();

    sessions.recover_reservations().unwrap();

    assert!(!sessions.sessions["terminal"].reservation_active);
    assert!(sessions.phase("terminal", "unsafe").is_err());

    sessions.reserve("terminal", "other".into()).unwrap();

    let _ = std::fs::remove_file(test_store_path("owned-reservation"));
}

#[test]
fn standalone_compaction_keeps_the_client_lease_until_its_explicit_release() {
    let state = state_at("compaction-client-lease");

    {
        let mut store = state.sessions.lock().unwrap();
        store.create("terminal", "fixture").unwrap();
        store.reserve("terminal", "owner".into()).unwrap();
    }

    let guard = super::super::Reservation::acquire(&state, "terminal", "owner").unwrap();

    drop(guard);

    {
        let store = state.sessions.lock().unwrap();

        assert!(!store.sessions["terminal"].reservation_active);
        assert_eq!(store.sessions["terminal"].reservation_owner.as_deref(), Some("owner"));
        assert_eq!(store.sessions["terminal"].status, "working");
    }

    assert_eq!(
        dispatch(
            &IpcRequest::call(
                7,
                "secret",
                "session.release",
                json!({"id":"terminal","owner":"owner"})
            ),
            &state
        )
        .unwrap()
        .result
        .unwrap()["released"],
        true
    );
}

#[test]
fn recovers_expired_tui_reservations_before_new_work() {
    let state = state();

    dispatch(&IpcRequest::call(1, "secret", "session.new", json!({"id": "terminal"})), &state)
        .unwrap();

    let previous = dispatch(
        &IpcRequest::call(2, "secret", "session.reserve", json!({"id": "terminal"})),
        &state,
    )
    .unwrap()
    .result
    .unwrap()["owner"]
        .as_str()
        .unwrap()
        .to_owned();

    state.sessions.lock().unwrap().sessions.get_mut("terminal").unwrap().reservation_until =
        Some(0);

    let response = dispatch(
        &IpcRequest::call(3, "secret", "session.reserve", json!({"id": "terminal"})),
        &state,
    )
    .unwrap();

    let current = response.result.unwrap()["owner"].as_str().unwrap().to_owned();

    assert_eq!(state.sessions.lock().unwrap().sessions["terminal"].status, "working");

    assert!(
        dispatch(
            &IpcRequest::call(
                5,
                "secret",
                "session.release",
                json!({"id": "terminal", "owner": previous}),
            ),
            &state,
        )
        .is_err()
    );

    assert!(
        dispatch(
            &IpcRequest::call(
                6,
                "secret",
                "session.renew",
                json!({"id": "terminal", "owner": previous}),
            ),
            &state,
        )
        .is_err()
    );

    let stale_message = Message {
        id: "stale-user-1".into(),
        session: "terminal".into(),
        role: Role::User,
        sender: Some("tui".into()),
        content: vec![Content::Text { text: "stale".into() }],
    };

    assert!(
        dispatch(
            &IpcRequest::call(
                7,
                "secret",
                "session.append_reserved",
                json!({"id": "terminal", "owner": previous, "message": stale_message}),
            ),
            &state,
        )
        .is_err()
    );

    {
        let sessions = state.sessions.lock().unwrap();
        let session = &sessions.sessions["terminal"];

        assert_eq!(session.reservation_owner.as_deref(), Some(current.as_str()));
        assert_eq!(session.status, "working");
    }

    state.sessions.lock().unwrap().create("legacy", "model").unwrap();

    state.sessions.lock().unwrap().set_status("legacy", "working").unwrap();
    state.sessions.lock().unwrap().sessions.get_mut("legacy").unwrap().updated = 0;

    let response = dispatch(
        &IpcRequest::call(4, "secret", "session.reserve", json!({"id": "legacy"})),
        &state,
    )
    .unwrap();

    assert!(response.result.unwrap()["owner"].as_str().is_some());
}

#[test]
fn applies_tui_tools_configuration_live() {
    let state = state_at("config-client-set");

    let tools = || {
        state
            .client(krabb_core::client::TUI)
            .unwrap()
            .tools
            .load(std::sync::atomic::Ordering::Acquire)
    };

    assert!(tools());

    let response = dispatch(
        &IpcRequest::call(
            1,
            "secret",
            "config.client.set",
            json!({"client": "tui", "tools": false}),
        ),
        &state,
    )
    .unwrap();

    assert_eq!(response.result.unwrap()["tools"], false);
    assert!(!tools());
}

#[test]
fn archives_and_restores_sessions_through_ipc() {
    let state = state_at("session-archive");

    state.sessions.lock().unwrap().create("saved", "model").unwrap();

    let renamed = dispatch(
        &IpcRequest::call(
            1,
            "secret",
            "session.rename",
            json!({"id": "saved", "target": "renamed"}),
        ),
        &state,
    )
    .unwrap()
    .result
    .unwrap();

    assert_eq!(renamed["renamed_from"], "saved");

    let archived = dispatch(
        &IpcRequest::call(2, "secret", "session.archive", json!({"id": "renamed"})),
        &state,
    )
    .unwrap()
    .result
    .unwrap();

    assert_eq!(archived["archived"], true);
    assert_eq!(archived["changed"], true);

    let unchanged = dispatch(
        &IpcRequest::call(22, "secret", "session.archive", json!({"id": "renamed"})),
        &state,
    )
    .unwrap()
    .result
    .unwrap();

    assert_eq!(unchanged["archived"], true);
    assert_eq!(unchanged["changed"], false);

    let listed = dispatch(&IpcRequest::call(3, "secret", "session.list", json!({})), &state)
        .unwrap()
        .result
        .unwrap();

    assert_eq!(listed["items"][0]["archived"], true);
    assert!(listed["items"][0]["created"].as_u64().is_some());
    assert_eq!(listed["items"][0]["messages"], 0);

    let restored = dispatch(
        &IpcRequest::call(4, "secret", "session.unarchive", json!({"id": "renamed"})),
        &state,
    )
    .unwrap()
    .result
    .unwrap();

    assert_eq!(restored["archived"], false);
    assert_eq!(restored["changed"], true);

    let unchanged = dispatch(
        &IpcRequest::call(23, "secret", "session.unarchive", json!({"id": "renamed"})),
        &state,
    )
    .unwrap()
    .result
    .unwrap();

    assert_eq!(unchanged["archived"], false);
    assert_eq!(unchanged["changed"], false);
}

#[test]
fn lists_safe_plugins_only() {
    let root = std::env::temp_dir().join(format!("krabb-ipc-plugins-{}", std::process::id()));
    let plugin_root = root.join("plugins");
    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(&plugin_root).unwrap();
    std::fs::create_dir(plugin_root.join("codex")).unwrap();
    std::fs::create_dir(plugin_root.join("telegram-1")).unwrap();

    std::fs::write(
        plugin_root.join("codex/krabb-plugin.toml"),
        "id = 'codex'\nversion = '1.2.3'\nprotocol = { major = 0, minor = 1 }\ncapabilities = ['model', 'vision']\npermissions = ['network']\n[[commands]]\nname = 'codex'\ndescription = 'Run Codex.'\ninteractive = true\n",
    )
    .unwrap();

    std::fs::write(plugin_root.join("file"), "not a plugin").unwrap();

    std::fs::create_dir(plugin_root.join("Bad")).unwrap();

    assert_eq!(
        plugins(&root),
        vec![
            json!({
                "id": "codex",
                "status": "installed",
                "health": "missing"
            }),
            json!({"id": "telegram-1", "status": "installed", "health": "missing"}),
        ]
    );

    let inventory = super::super::plugin_items(&root, true, &[]);

    assert_eq!(inventory[0]["version"], "1.2.3");
    assert_eq!(inventory[0]["capabilities"], json!(["model", "vision"]));
    assert_eq!(inventory[0]["commands"][0]["name"], "codex");
    assert_eq!(inventory[0]["health"], "missing");

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn dispatches_delivery_controls_with_confirmation() {
    let state = state_at("delivery");
    let mut store = state.sessions.lock().unwrap();

    store.create("one", "model").unwrap();
    store
        .reply(
            "one",
            Message {
                id: "reply".into(),
                session: "one".into(),
                role: Role::Assistant,
                sender: None,
                content: vec![Content::Text { text: "hello".into() }],
            },
            "delivery",
            "telegram",
            "7",
            None,
            "hello",
        )
        .unwrap();

    store.uncertain("delivery", "timeout").unwrap();
    drop(store);

    let list =
        dispatch(&IpcRequest::call(1, "secret", "delivery.list", json!({})), &state).unwrap();

    assert_eq!(list.result.unwrap()["items"][0]["status"], "uncertain");

    assert!(
        dispatch(
            &IpcRequest::call(2, "secret", "delivery.retry", json!({"id": "delivery"})),
            &state
        )
        .unwrap()
        .error
        .is_some()
    );

    dispatch(
        &IpcRequest::call(3, "secret", "delivery.retry", json!({"id": "delivery", "yes": true})),
        &state,
    )
    .unwrap();

    dispatch(
        &IpcRequest::call(4, "secret", "delivery.drop", json!({"id": "delivery", "yes": true})),
        &state,
    )
    .unwrap();

    assert!(state.sessions.lock().unwrap().outbox.is_empty());
}

#[test]
fn stores_only_canonical_session_workspaces() {
    let state = state_at("workspace");

    let root = std::env::temp_dir().join(format!("krabb-ipc-workspace-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(&root).unwrap();
    dispatch(&IpcRequest::call(1, "secret", "session.new", json!({"id": "one"})), &state).unwrap();

    let selected = dispatch(
        &IpcRequest::call(
            2,
            "secret",
            "session.workspace",
            json!({"id": "one", "workspace": root.display().to_string()}),
        ),
        &state,
    )
    .unwrap()
    .result
    .unwrap();

    assert_eq!(selected["workspace"], std::fs::canonicalize(&root).unwrap().display().to_string());

    let session =
        dispatch(&IpcRequest::call(3, "secret", "session.get", json!({"id": "one"})), &state)
            .unwrap()
            .result
            .unwrap();

    assert_eq!(session["workspace"], selected["workspace"]);

    assert!(
        dispatch(
            &IpcRequest::call(
                4,
                "secret",
                "session.workspace",
                json!({"id": "one", "workspace": root.join("missing").display().to_string()}),
            ),
            &state,
        )
        .is_err()
    );

    let reset = dispatch(
        &IpcRequest::call(
            5,
            "secret",
            "session.workspace",
            json!({"id": "one", "workspace": null}),
        ),
        &state,
    )
    .unwrap()
    .result
    .unwrap();

    assert!(reset["workspace"].is_null());

    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn cancellation_waits_for_turn_acknowledgement() {
    let state = Arc::new(state());

    #[cfg(unix)]
    let browser = {
        let script = r#"
import json, os, sys
for line in sys.stdin:
    request = json.loads(line)
    if request['method'] == 'hello':
        result = {'protocol': {'major': 0, 'minor': 1}, 'id': 'browser',
                  'version': '0.1.0', 'capabilities': ['tool']}
    elif request['method'] == 'shutdown':
        break
    else:
        result = {'pid': os.getpid()}
    print(json.dumps({'jsonrpc': '2.0', 'id': request['id'], 'result': result}), flush=True)
"#;

        let process =
            krabb_core::plugin::Process::start_with("python3", ["-u", "-c", script]).await.unwrap();

        state.plugins.insert(crate::Live::new(process)).await;

        let browser = state.plugins.get("browser").await.unwrap();

        let identity = browser
            .call(krabb_core::types::Request::call(80, "identity", json!({})))
            .await
            .unwrap()
            .result;

        state.sessions.lock().unwrap().create("idle", "model").unwrap();

        let idle = cancel_request(
            &IpcRequest::call(81, "secret", "session.cancel", json!({"id": "idle"})),
            &state,
        )
        .await;

        assert!(idle.error.is_none());

        assert_eq!(
            browser
                .call(krabb_core::types::Request::call(82, "identity", json!({})))
                .await
                .unwrap()
                .result,
            identity
        );

        (browser, identity)
    };

    state.sessions.lock().unwrap().create("active", "model").unwrap();
    state
        .sessions
        .lock()
        .unwrap()
        .begin(
            "active",
            Message {
                id: "message".into(),
                session: "active".into(),
                role: Role::User,
                sender: None,
                content: vec![Content::Text { text: "cancel me".into() }],
            },
        )
        .unwrap();

    let request = IpcRequest::call(1, "secret", "session.cancel", json!({"id": "active"}));
    let cancel_state = Arc::clone(&state);

    let cancel_request = tokio::spawn(async move { cancel_request(&request, &cancel_state).await });

    let token = tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if let Some(token) = state.cancels.lock().unwrap().get("active").cloned() {
                break token;
            }

            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();

    tokio::time::timeout(Duration::from_secs(1), token.cancelled()).await.unwrap();

    assert!(!cancel_request.is_finished());

    token.acknowledge();

    let response = cancel_request.await.unwrap();

    assert_eq!(response.result.unwrap()["status"], "cancelled");
    assert!(state.cancels.lock().unwrap().get("active").is_none());

    #[cfg(unix)]
    {
        assert_eq!(
            browser
                .0
                .call(krabb_core::types::Request::call(83, "identity", json!({})))
                .await
                .unwrap()
                .result,
            browser.1
        );
        browser.0.stop().await.unwrap();
    }
}

#[test]
fn session_lists_show_conversations_but_not_work_sessions() {
    let state = state_at("-work");

    {
        let mut sessions = state.sessions.lock().unwrap();

        sessions.create("chat", "model").unwrap();
        sessions.create("background", "model").unwrap();
        sessions.sessions.get_mut("background").unwrap().kind =
            crate::state::SessionKind::Foreground;
    }

    let listed = dispatch(&IpcRequest::call(1, "secret", "session.list", json!({})), &state)
        .unwrap()
        .result
        .unwrap();

    let ids = listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();

    assert_eq!(ids, ["chat"]);
}

#[test]
fn a_search_stays_in_its_prefix_and_opens_each_message_it_finds() {
    let state = state_at("-search");

    {
        let mut sessions = state.sessions.lock().unwrap();

        for id in ["tui-main", "telegram-7"] {
            sessions.create(id, "model").unwrap();

            for index in 0..9 {
                let message = Message {
                    id: format!("m{index}"),
                    session: id.into(),
                    role: Role::User,
                    sender: None,
                    content: vec![Content::Text { text: format!("note {index}") }],
                };

                sessions.append(id, message).unwrap();
            }
        }
    }

    let call = |method: &str, params: serde_json::Value| {
        dispatch(&IpcRequest::call(1, "secret", method, params), &state)
    };

    let result =
        |method: &str, params: serde_json::Value| call(method, params).unwrap().result.unwrap();

    let own = result("session.search", json!({"query": "note 4", "prefix": "tui-"}));
    let every = result("session.search", json!({"query": "note 4"}));

    assert_eq!(own["items"].as_array().unwrap().len(), 1);
    assert_eq!(own["items"][0]["session"], "tui-main");
    assert_eq!(every["items"].as_array().unwrap().len(), 2);

    let shown = result("session.get", json!({"id": "tui-main", "message": "m4"}));

    let ids = shown["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["id"].as_str().unwrap())
        .collect::<Vec<_>>();

    assert_eq!(ids, ["m1", "m2", "m3", "m4", "m5", "m6", "m7"]);

    assert!(call("session.search", json!({"query": " "})).is_err());
    assert!(call("session.get", json!({"id": "tui-main", "message": "gone"})).is_err());
}

#[test]
fn bounds_session_list_payloads() {
    let state = state_at("-large");

    {
        let mut sessions = state.sessions.lock().unwrap();
        sessions.create("large", "model").unwrap();

        for index in 0..100 {
            sessions.sessions.get_mut("large").unwrap().messages.push(Message {
                id: index.to_string(),
                session: "large".into(),
                role: Role::User,
                sender: None,
                content: vec![Content::Text { text: "x".repeat(256 * 1024) }],
            });
        }
    }

    let response =
        dispatch(&IpcRequest::call(1, "secret", "session.list", json!({})), &state).unwrap();

    let encoded = serde_json::to_vec(&response).unwrap();

    assert!(encoded.len().saturating_add(1) <= FRAME);
    assert_eq!(response.result.unwrap()["items"][0]["messages"], 100);

    let detail =
        dispatch(&IpcRequest::call(2, "secret", "session.get", json!({"id": "large"})), &state)
            .unwrap();

    assert!(serde_json::to_vec(&detail).unwrap().len().saturating_add(1) <= FRAME);
}

#[test]
fn reports_pending_worktree_cleanup() {
    let root = std::env::temp_dir().join(format!("krabb-ipc-cleanup-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(root.join("worktrees/copy")).unwrap();

    let state = State {
        token: "secret".into(),
        sessions: Arc::new(Mutex::new(Store::load(root.join("sessions.json")).unwrap())),
        stop: Arc::new(Stop::new()),
        slots: Arc::new(Semaphore::new(super::super::CLIENTS)),
        cancels: Arc::new(Mutex::new(BTreeMap::new())),
        root: root.clone(),
        home: root.clone(),
        approval_mode: "off".into(),
        pending: Arc::new(tokio::sync::Mutex::new(crate::approval::Gate::new().unwrap())),
        plugins: crate::Plugins::default(),
        config: crate::Config::default(),
        channel: "telegram".into(),
        model: "codex".into(),
    };

    state.sessions.lock().unwrap().create("copy", "model").unwrap();

    let response =
        dispatch(&IpcRequest::call(1, "secret", "session.delete", json!({"id": "copy"})), &state)
            .unwrap();

    let result = response.result.unwrap();

    assert_eq!(result["worktree"]["status"], "pending");
    assert!(result["worktree"]["error"].as_str().is_some());
    assert!(!state.sessions.lock().unwrap().sessions.contains_key("copy"));

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn deep_session_delete_removes_its_shared_record() {
    let root = std::env::temp_dir().join(format!("krabb-ipc-deep-delete-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);
    let path = root.join("data/sessions/index.json");
    let mut sessions = Store::load(&path).unwrap();

    sessions.create("copy", "model").unwrap();

    let state = State {
        token: "secret".into(),
        sessions: Arc::new(Mutex::new(sessions)),
        stop: Arc::new(Stop::new()),
        slots: Arc::new(Semaphore::new(super::super::CLIENTS)),
        cancels: Arc::new(Mutex::new(BTreeMap::new())),
        root: root.clone(),
        home: root.clone(),
        approval_mode: "off".into(),
        pending: Arc::new(tokio::sync::Mutex::new(crate::approval::Gate::new().unwrap())),
        plugins: crate::Plugins::default(),
        config: crate::Config::default(),
        channel: "telegram".into(),
        model: "codex".into(),
    };

    let response = dispatch(
        &IpcRequest::call(1, "secret", "session.delete", json!({"id": "copy", "deep": true})),
        &state,
    )
    .unwrap();

    assert_eq!(response.result.unwrap()["id"], "copy");
    assert_eq!(std::fs::read_dir(root.join("data/sessions/records")).unwrap().count(), 0);
    assert!(!state.sessions.lock().unwrap().sessions.contains_key("copy"));

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn purges_requested_session_and_delivery_state_atomically() {
    let state = state_at("state-purge");

    {
        let mut store = state.sessions.lock().unwrap();
        store.create("saved", "test-model").unwrap();
        store.sessions.get_mut("saved").unwrap().status = "working".into();

        store.outbox.push(crate::state::Delivery {
            id: "pending".into(),
            channel: "telegram".into(),
            chat: "chat".into(),
            private: true,
            thread: None,
            text: "pending message".into(),
            attempts: 0,
            created: 1,
            status: crate::state::DeliveryStatus::Pending,
            last_error: None,
            message_id: None,
            updated: 1,
        });

        let dead = store.outbox[0].clone();
        store.dead.push(dead);

        store.save().unwrap();
    }

    let unconfirmed = dispatch(
        &IpcRequest::call(
            1,
            "secret",
            "state.purge",
            json!({"sessions": true, "deliveries": true}),
        ),
        &state,
    )
    .unwrap();

    assert!(unconfirmed.error.is_some());

    let active_session = dispatch(
        &IpcRequest::call(
            2,
            "secret",
            "state.purge",
            json!({"sessions": true, "deliveries": true, "yes": true}),
        ),
        &state,
    )
    .unwrap_err();

    assert_eq!(active_session.kind(), std::io::ErrorKind::WouldBlock);

    {
        let mut store = state.sessions.lock().unwrap();

        assert_eq!(store.sessions.len(), 1);
        store.sessions.get_mut("saved").unwrap().status = "idle".into();
    }

    let purged = dispatch(
        &IpcRequest::call(
            3,
            "secret",
            "state.purge",
            json!({"sessions": true, "deliveries": true, "yes": true}),
        ),
        &state,
    )
    .unwrap()
    .result
    .unwrap();

    assert_eq!(purged["sessions"], 1);
    assert_eq!(purged["deliveries"], 2);
    assert!(purged["pending_worktrees"].as_array().unwrap().is_empty());

    let store = state.sessions.lock().unwrap();

    assert!(store.sessions.is_empty());
    assert!(store.outbox.is_empty());
    assert!(store.dead.is_empty());
}
