use super::*;

#[tokio::test]
async fn stores_values_through_the_session_scoped_sqlite_capability() {
    let calls = std::sync::Mutex::new(Vec::new());

    let host = |_: String, method: String, params: serde_json::Value| {
        let calls = &calls;

        async move {
            assert_eq!(method, "capability.call");
            assert_eq!(params["service"], "sqlite");
            calls.lock().unwrap().push(params.clone());

            match params["method"].as_str().unwrap() {
                "put" => Ok(json!({"ok": true})),
                "get" => Ok(json!({"found": true, "value": "stored text"})),
                "delete" => Ok(json!({"deleted": true})),
                method => panic!("unexpected SQLite method {method}"),
            }
        }
    };

    assert_eq!(
        super::store_command("/tmp/krabb".into(), "default".into(), "put note=stored text", host,)
            .await,
        "Stored session value.\n> "
    );

    assert_eq!(
        super::store_command("/tmp/krabb".into(), "default".into(), "get note", host).await,
        "\"stored text\"\n> "
    );

    assert_eq!(
        super::store_command("/tmp/krabb".into(), "default".into(), "delete note", host,).await,
        "Deleted session value.\n> "
    );

    let calls = calls.lock().unwrap();

    assert_eq!(calls[0]["method"], "put");
    assert_eq!(calls[0]["params"]["key"], "tui:default:note");
    assert_eq!(calls[0]["params"]["value"], "stored text");
    assert_eq!(calls[1]["params"]["key"], "tui:default:note");
    assert_eq!(calls[2]["method"], "delete");
    assert_eq!(calls[2]["params"]["key"], "tui:default:note");
}

#[tokio::test]
async fn manages_structured_data_in_the_active_tui_scope() {
    let calls = std::sync::Mutex::new(Vec::new());

    let host = |_: String, method: String, params: serde_json::Value| {
        let calls = &calls;
        async move {
            assert_eq!(method, "capability.call");
            calls.lock().unwrap().push(params.clone());
            Ok(match params["params"]["operation"].as_str() {
                Some("create_table") => serde_json::json!({"columns": []}),

                Some("add_column") => {
                    serde_json::json!({"column": params["params"]["column"]})
                }

                Some("drop_column") => serde_json::json!({"records_updated": 0}),
                _ => serde_json::json!({"created": true}),
            })
        }
    };

    for command in ["", "help", "--help", "-h"] {
        let help = super::data_command("/tmp/krabb".into(), "default".into(), command, host).await;

        assert!(help.contains("Usage: /data <COMMAND>"));
        assert!(help.contains("Commands:"));
        assert!(help.contains("Options:"));
        assert!(help.contains("Notes:"));
        assert!(help.contains("table create <DB> <TABLE>"));
        assert!(help.contains("column add <DB> <TABLE> <NAME> <TYPE>"));
        assert!(help.contains("column remove <DB> <TABLE> <COLUMN>"));
        assert!(help.contains("\n\n  table list <DB>"));
        assert!(help.contains("value put KEY=VALUE"));
        assert!(!help.contains("/store"));
    }

    let value_help =
        super::data_command("/tmp/krabb".into(), "default".into(), "value help", host).await;

    assert!(value_help.contains("/data value get KEY"));
    assert!(!value_help.contains("/store"));

    assert!(calls.lock().unwrap().is_empty());

    let response = super::data_command(
        "/tmp/krabb".into(),
        "default".into(),
        "table create contacts people",
        host,
    )
    .await;

    assert!(response.contains(
        "Created empty table contacts.people.\n\nAdd a column with:\n  /data column add contacts people NAME TYPE"
    ));

    let response = super::data_command(
        "/tmp/krabb".into(),
        "default".into(),
        "column add contacts people name string --required",
        host,
    )
    .await;

    assert!(response.contains("Added column name (text, required) to contacts.people."));

    let response = super::data_command(
        "/tmp/krabb".into(),
        "default".into(),
        "column add contacts people active boolean",
        host,
    )
    .await;

    assert!(response.contains("Added column active (boolean) to contacts.people."));

    let response = super::data_command(
        "/tmp/krabb".into(),
        "default".into(),
        "column remove contacts people active",
        host,
    )
    .await;

    assert!(response.contains("Removed column active from contacts.people."));

    let response =
        super::data_command("/tmp/krabb".into(), "default".into(), "value put note=stored", host)
            .await;

    assert!(response.contains("Stored session value."));

    let calls = calls.lock().unwrap();

    assert_eq!(calls[0]["service"], "sqlite");
    assert_eq!(calls[0]["method"], "data");
    assert_eq!(calls[0]["params"]["scope"], "tui:default");
    assert_eq!(calls[0]["params"]["operation"], "create_table");
    assert_eq!(calls[0]["params"]["columns"], serde_json::json!([]));
    assert_eq!(calls[1]["params"]["operation"], "add_column");
    assert_eq!(calls[1]["params"]["column"]["name"], "name");
    assert_eq!(calls[1]["params"]["column"]["required"], true);
    assert_eq!(calls[2]["params"]["column"]["name"], "active");
    assert_eq!(calls[3]["params"]["operation"], "drop_column");
    assert_eq!(calls[3]["params"]["column_name"], "active");
    assert_eq!(calls[4]["method"], "put");
}

#[tokio::test]
async fn formats_tui_data_lists_with_tree_branches() {
    let host = |_: String, _: String, params: serde_json::Value| async move {
        Ok(match params["params"]["operation"].as_str() {
            Some("list_databases") => serde_json::json!({"databases": ["foo", "bar"]}),
            Some("list_tables") => serde_json::json!({"tables": ["people", "notes"]}),
            Some("describe_table") => serde_json::json!({
                "columns": [{"name": "name", "type": "text"}]
            }),
            Some("query") => serde_json::json!({
                "items": [{"id": 1, "record": {"name": "Ada"}}],
                "truncated": false
            }),
            _ => serde_json::json!({}),
        })
    };

    let databases =
        super::data_command("/tmp/krabb".into(), "default".into(), "database list", host).await;

    assert!(databases.contains("Databases:\n├─ foo\n└─ bar\n> "));

    let tables =
        super::data_command("/tmp/krabb".into(), "default".into(), "table list foo", host).await;

    assert!(tables.contains("Tables in foo:\n├─ people\n└─ notes\n> "));

    let columns = super::data_command(
        "/tmp/krabb".into(),
        "default".into(),
        "table describe foo people",
        host,
    )
    .await;

    assert!(columns.contains("Columns in foo.people:\n└─ name (text)\n> "));

    let records =
        super::data_command("/tmp/krabb".into(), "default".into(), "query foo people", host).await;

    assert!(
        records.contains("Records in foo.people:\n└─ #1\n   └─ name=Ada\n\nShowing 1 record(s).")
    );
}

#[tokio::test]
async fn forgets_matching_session_memories_from_both_scopes() {
    let legacy_called = std::sync::atomic::AtomicBool::new(false);

    let host = |_: String, method: String, params: serde_json::Value| {
        let legacy_called = &legacy_called;

        async move {
            assert_eq!(method, "capability.call");
            assert_eq!(params["service"], "memory");
            let action = params["method"].as_str().unwrap();
            let scope = params["params"]["scope"].as_str().unwrap();

            assert_eq!(params["params"]["key"], "duplicate");

            match action {
                "recall" => Ok(serde_json::json!({
                    "item": if scope == "tui:default" || scope == "provider:tui:default" {
                        serde_json::json!({"key": "duplicate", "scope": scope})
                    } else {
                        serde_json::Value::Null
                    }
                })),

                "forget" => {
                    if scope == "provider:tui:default" {
                        legacy_called.store(true, std::sync::atomic::Ordering::SeqCst);
                    }

                    Ok(serde_json::json!({"deleted": true}))
                }

                _ => panic!("unexpected memory method {action}"),
            }
        }
    };

    let response =
        super::memory_command("/tmp/krabb".into(), "default".into(), "forget duplicate", host)
            .await;

    assert_eq!(response, "Session memory removed.\n> ");
    assert!(legacy_called.load(std::sync::atomic::Ordering::SeqCst));
}

#[tokio::test]
async fn forgets_a_unique_global_memory_by_its_listed_key() {
    let global_deleted = std::sync::atomic::AtomicBool::new(false);

    let host = |_: String, method: String, params: serde_json::Value| {
        let global_deleted = &global_deleted;

        async move {
            assert_eq!(method, "capability.call");
            assert_eq!(params["service"], "memory");
            let action = params["method"].as_str().unwrap();
            let scope = params["params"]["scope"].as_str().unwrap();

            assert_eq!(params["params"]["key"], "foo");

            match action {
                "recall" => Ok(serde_json::json!({
                    "item": if scope == "global" {
                        serde_json::json!({"key": "foo", "scope": "global"})
                    } else {
                        serde_json::Value::Null
                    }
                })),

                "forget" => {
                    assert_eq!(scope, "global");
                    global_deleted.store(true, std::sync::atomic::Ordering::SeqCst);
                    Ok(serde_json::json!({"deleted": true}))
                }

                _ => panic!("unexpected memory method {action}"),
            }
        }
    };

    let response =
        super::memory_command("/tmp/krabb".into(), "default".into(), "forget foo", host).await;

    assert_eq!(response, "Global memory removed.\n> ");
    assert!(global_deleted.load(std::sync::atomic::Ordering::SeqCst));
}

#[tokio::test]
async fn asks_for_scope_when_a_memory_key_is_ambiguous() {
    let deleted = std::sync::atomic::AtomicBool::new(false);

    let host = |_: String, method: String, params: serde_json::Value| {
        let deleted = &deleted;

        async move {
            assert_eq!(method, "capability.call");
            assert_eq!(params["service"], "memory");
            let action = params["method"].as_str().unwrap();
            let scope = params["params"]["scope"].as_str().unwrap();

            assert_eq!(params["params"]["key"], "foo");

            match action {
                "recall" => Ok(serde_json::json!({
                    "item": if scope == "global" || scope == "tui:default" {
                        serde_json::json!({"key": "foo", "scope": scope})
                    } else {
                        serde_json::Value::Null
                    }
                })),

                "forget" => {
                    deleted.store(true, std::sync::atomic::Ordering::SeqCst);
                    Ok(serde_json::json!({"deleted": true}))
                }

                _ => panic!("unexpected memory method {action}"),
            }
        }
    };

    let response =
        super::memory_command("/tmp/krabb".into(), "default".into(), "forget foo", host).await;

    assert!(response.contains("exists in global and session memory"));
    assert!(!deleted.load(std::sync::atomic::Ordering::SeqCst));
}

#[tokio::test]
async fn saves_session_memories_outside_the_global_scope() {
    let scoped = std::sync::atomic::AtomicBool::new(false);

    let host = |_: String, method: String, params: serde_json::Value| {
        let scoped = &scoped;

        async move {
            assert_eq!(method, "capability.call");
            assert_eq!(params["service"], "memory");
            assert_eq!(params["method"], "remember");
            assert_eq!(params["params"]["scope"], "tui:global");
            scoped.store(true, std::sync::atomic::Ordering::SeqCst);

            Ok(serde_json::json!({"ok": true}))
        }
    };

    let response =
        super::memory_command("/tmp/krabb".into(), "global".into(), "remember favorite=tea", host)
            .await;

    assert_eq!(response, "Memory saved for this session.\n> ");
    assert!(scoped.load(std::sync::atomic::Ordering::SeqCst));
}
