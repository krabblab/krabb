mod data;

use super::{DB_LIMIT, data_command, migrate, private, store};

use krabb_core::types::Request;
use rusqlite::Connection;
use serde_json::json;
use std::sync::{Arc, Mutex};

pub(super) fn db() -> Arc<Mutex<Connection>> {
    let db = Connection::open_in_memory().unwrap();
    migrate(&db).unwrap();
    Arc::new(Mutex::new(db))
}

#[test]
fn applies_the_actual_page_size_to_the_database_cap() {
    let db = Connection::open_in_memory().unwrap();
    // 65,536 bytes (64 KiB), SQLite's largest supported page size.
    db.execute_batch("PRAGMA page_size = 65536;").unwrap();
    migrate(&db).unwrap();
    let page_size: i64 = db.query_row("PRAGMA page_size;", [], |row| row.get(0)).unwrap();
    let max_pages: i64 = db.query_row("PRAGMA max_page_count;", [], |row| row.get(0)).unwrap();

    assert!(max_pages.saturating_mul(page_size) <= DB_LIMIT);
}

#[test]
fn store_can_put_get_and_delete() {
    let db = db();
    let put = store(&db, Request::call(1, "put", json!({"key": "answer", "value": 42})))
        .unwrap()
        .unwrap();

    assert_eq!(put.result.unwrap()["ok"], true);

    let get = store(&db, Request::call(2, "get", json!({"key": "answer"}))).unwrap().unwrap();

    assert_eq!(get.result.unwrap()["value"], 42);

    let deleted =
        store(&db, Request::call(3, "delete", json!({"key": "answer"}))).unwrap().unwrap();

    assert_eq!(deleted.result.unwrap()["deleted"], true);

    let missing = store(&db, Request::call(4, "get", json!({"key": "answer"}))).unwrap().unwrap();

    assert_eq!(missing.result.unwrap()["found"], false);
}

#[test]
fn store_validates_requests() {
    let db = db();

    for method in ["put", "get", "delete"] {
        assert!(store(&db, Request::call(1, method, json!({}))).is_err());
    }

    assert!(store(&db, Request::call(2, "unknown", json!({}))).unwrap().is_none());
    let note = Request::Note { jsonrpc: "2.0".into(), method: "get".into(), params: json!({}) };

    assert!(store(&db, note).unwrap().is_none());
}

#[test]
fn store_rejects_corrupt_values() {
    let db = db();
    db.lock()
        .unwrap()
        .execute("INSERT INTO item(key, value, updated) VALUES('broken', 'not json', 0)", [])
        .unwrap();

    assert!(store(&db, Request::call(1, "get", json!({"key": "broken"}))).is_err());
    let updated =
        store(&db, Request::call(2, "put", json!({"key": "broken", "value": {"ok": true}})))
            .unwrap()
            .unwrap();

    assert_eq!(updated.result.unwrap()["ok"], true);
    db.lock()
        .unwrap()
        .execute("INSERT INTO outbox(dedupe, value, created) VALUES('broken', 'not json', 0)", [])
        .unwrap();

    assert!(store(&db, Request::call(3, "outbox", json!({}))).is_err());
    let deleted =
        store(&db, Request::call(4, "delete", json!({"key": "missing"}))).unwrap().unwrap();

    assert_eq!(deleted.result.unwrap()["deleted"], false);
}

#[test]
fn store_supports_leases_outbox_and_deduplication() {
    let db = db();
    let acquired =
        store(&db, Request::call(1, "lease", json!({"name": "bridge", "owner": "one", "ttl": 30})))
            .unwrap()
            .unwrap();

    assert_eq!(acquired.result.unwrap()["acquired"], true);
    let contested =
        store(&db, Request::call(2, "lease", json!({"name": "bridge", "owner": "two"})))
            .unwrap()
            .unwrap();

    assert_eq!(contested.result.unwrap()["acquired"], false);
    let renewed = store(&db, Request::call(3, "lease", json!({"name": "bridge", "owner": "one"})))
        .unwrap()
        .unwrap();

    assert_eq!(renewed.result.unwrap()["acquired"], true);
    let released =
        store(&db, Request::call(4, "release", json!({"name": "bridge", "owner": "one"})))
            .unwrap()
            .unwrap();

    assert_eq!(released.result.unwrap()["released"], true);

    let first =
        store(&db, Request::call(5, "enqueue", json!({"key": "event-1", "value": {"ok": true}})))
            .unwrap()
            .unwrap();

    let second =
        store(&db, Request::call(6, "enqueue", json!({"key": "event-1", "value": {"ok": false}})))
            .unwrap()
            .unwrap();

    assert_eq!(first.result.unwrap()["id"], second.result.unwrap()["id"]);
    let listed = store(&db, Request::call(7, "outbox", json!({"limit": 10}))).unwrap().unwrap();

    assert_eq!(listed.result.as_ref().unwrap()["items"].as_array().unwrap().len(), 1);
    let id = listed.result.as_ref().unwrap()["items"][0]["id"].clone();
    let retried = store(&db, Request::call(8, "retry", json!({"id": id}))).unwrap().unwrap();

    assert_eq!(retried.result.unwrap()["retried"], true);
    let retried = store(&db, Request::call(9, "outbox", json!({}))).unwrap().unwrap();

    assert_eq!(retried.result.unwrap()["items"][0]["attempts"], 1);
    let acked = store(&db, Request::call(10, "ack", json!({"id": id}))).unwrap().unwrap();

    assert_eq!(acked.result.unwrap()["acked"], true);
    let seen = store(&db, Request::call(11, "seen", json!({"key": "event-1"}))).unwrap().unwrap();

    assert_eq!(seen.result.unwrap()["new"], true);
    let duplicate =
        store(&db, Request::call(12, "seen", json!({"key": "event-1"}))).unwrap().unwrap();

    assert_eq!(duplicate.result.unwrap()["new"], false);
}

#[test]
fn structured_data_supports_scoped_database_table_and_record_lifecycle() {
    let db = db();
    let invoke = |id, operation: &str, extra: serde_json::Value| {
        let mut params = json!({"scope": "provider:telegram:dm:42", "operation": operation});
        params.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        store(&db, Request::call(id, "data", params)).unwrap().unwrap().result.unwrap()
    };

    assert_eq!(invoke(1, "create_database", json!({"database": "contacts"}))["created"], true);
    invoke(
        2,
        "create_table",
        json!({
            "database": "contacts",
            "table": "person",
            "columns": [
                {"name": "name", "type": "text", "required": true},
                {"name": "age", "type": "integer"},
                {"name": "tags", "type": "json"}
            ]
        }),
    );

    let inserted = invoke(
        3,
        "insert",
        json!({
            "database": "contacts",
            "table": "person",
            "record": {"name": "Ada", "age": 36, "tags": ["math", "computing"]}
        }),
    );

    let id = inserted["id"].as_i64().unwrap();

    assert_eq!(inserted["record"]["name"], "Ada");
    assert_eq!(
        invoke(
            4,
            "query",
            json!({
                "database": "contacts", "table": "person", "filter": {"age": 36}
            })
        )["items"][0]["id"],
        id
    );

    assert_eq!(
        invoke(
            5,
            "update",
            json!({
                "database": "contacts", "table": "person", "id": id, "record": {"age": 37}
            })
        )["record"]["age"],
        37
    );

    invoke(
        6,
        "add_column",
        json!({
            "database": "contacts",
            "table": "person",
            "column": {"name": "active", "type": "boolean"}
        }),
    );

    assert_eq!(
        invoke(
            7,
            "update",
            json!({
                "database": "contacts", "table": "person", "id": id, "record": {"active": true}
            })
        )["record"]["active"],
        true
    );

    assert_eq!(
        invoke(
            8,
            "drop_column",
            json!({"database": "contacts", "table": "person", "column_name": "age"})
        )["records_updated"],
        1
    );

    assert!(
        invoke(9, "describe_table", json!({"database": "contacts", "table": "person"}))["columns"]
            .as_array()
            .unwrap()
            .iter()
            .all(|column| column["name"] != "age")
    );

    assert_eq!(
        invoke(
            10,
            "delete",
            json!({
                "database": "contacts", "table": "person", "id": id
            })
        )["deleted"],
        true
    );

    assert!(
        invoke(11, "query", json!({"database": "contacts", "table": "person"}))["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    invoke(
        12,
        "insert",
        json!({
            "database": "contacts",
            "table": "person",
            "record": {"name": "Grace", "tags": ["compiler"]}
        }),
    );

    assert_eq!(invoke(13, "drop_database", json!({"database": "contacts"}))["deleted"], true);
    assert!(invoke(14, "list_databases", json!({}))["databases"].as_array().unwrap().is_empty());
}

#[test]
fn structured_data_allows_empty_tables_and_human_column_workflow() {
    let db = db();
    let invoke = |id, operation: &str, extra: serde_json::Value| {
        let mut params = json!({"scope": "cli", "operation": operation});
        params.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        store(&db, Request::call(id, "data", params)).unwrap().unwrap().result.unwrap()
    };

    invoke(1, "create_database", json!({"database": "notes"}));
    let created =
        invoke(2, "create_table", json!({"database": "notes", "table": "note", "columns": []}));

    assert_eq!(created["columns"], json!([]));
    assert_eq!(
        invoke(3, "describe_table", json!({"database": "notes", "table": "note"}))["columns"],
        json!([])
    );

    invoke(
        4,
        "add_column",
        json!({
            "database": "notes",
            "table": "note",
            "column": {"name": "title", "type": "text", "required": true}
        }),
    );

    assert_eq!(
        invoke(
            5,
            "insert",
            json!({"database": "notes", "table": "note", "record": {"title": "Draft"}})
        )["record"]["title"],
        "Draft"
    );
}

#[test]
fn structured_data_isolated_by_scope_and_rejects_invalid_records() {
    let db = db();
    let call = |id, scope: &str, operation: &str, extra: serde_json::Value| {
        let mut params = json!({"scope": scope, "operation": operation});
        params.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        store(&db, Request::call(id, "data", params))
    };

    call(
        1,
        "tui:one",
        "create_table",
        json!({
            "table": "notes", "columns": [{"name": "text", "type": "text", "required": true}]
        }),
    )
    .unwrap();

    assert!(call(2, "tui:two", "query", json!({"table": "notes"})).is_err());
    assert!(
        call(3, "tui:one", "insert", json!({"table": "notes", "record": {"text": 42}})).is_err()
    );

    assert!(
        call(
            4,
            "tui:one",
            "create_table",
            json!({
                "table": "notes; DROP TABLE item", "columns": [{"name": "text", "type": "text"}]
            })
        )
        .is_err()
    );
}

#[test]
fn structured_data_queries_are_bounded_and_page_by_id() {
    let db = db();
    store(
        &db,
        Request::call(
            1,
            "data",
            json!({
                "scope": "tui:default",
                "operation": "create_table",
                "table": "numbers",
                "columns": [{"name": "value", "type": "integer", "required": true}]
            }),
        ),
    )
    .unwrap();

    let mut last_id = 0;

    for value in 0..25 {
        let response = store(
            &db,
            Request::call(
                value + 2,
                "data",
                json!({
                    "scope": "tui:default",
                    "operation": "insert",
                    "table": "numbers",
                    "record": {"value": value}
                }),
            ),
        )
        .unwrap()
        .unwrap();

        last_id = response.result.unwrap()["id"].as_i64().unwrap();
    }

    let first = store(
        &db,
        Request::call(
            30,
            "data",
            json!({"scope": "tui:default", "operation": "query", "table": "numbers"}),
        ),
    )
    .unwrap()
    .unwrap()
    .result
    .unwrap();

    assert_eq!(first["items"].as_array().unwrap().len(), 20);
    assert_eq!(first["truncated"], true);

    let second = store(
        &db,
        Request::call(
            31,
            "data",
            json!({
                "scope": "tui:default",
                "operation": "query",
                "table": "numbers",
                "after_id": first["next_after"]
            }),
        ),
    )
    .unwrap()
    .unwrap()
    .result
    .unwrap();

    assert_eq!(second["items"].as_array().unwrap().len(), 5);
    assert_eq!(second["truncated"], false);
    assert!(second["items"].as_array().unwrap().last().unwrap()["id"].as_i64().unwrap() <= last_id);
}

#[test]
fn largest_records_remain_retrievable_across_query_pages() {
    let db = db();
    let invoke = |operation: &str, extra: serde_json::Value| {
        let mut params = json!({"scope": "cli", "operation": operation, "table": "notes"});
        params.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        store(&db, Request::call(1, "data", params))
    };

    invoke(
        "create_table",
        json!({
            "columns": [
                {"name": "a", "type": "text"},
                {"name": "b", "type": "text"},
                {"name": "c", "type": "text"}
            ]
        }),
    )
    .unwrap();

    let first = invoke("insert", json!({"record": {"a": "x".repeat(50 * 1024)}}))
        .unwrap()
        .unwrap()
        .result
        .unwrap()["id"]
        .clone();

    invoke("update", json!({"id": first, "record": {"b": "x".repeat(50 * 1024)}})).unwrap();
    invoke("update", json!({"id": first, "record": {"c": "x".repeat(50 * 1024)}})).unwrap();

    // Fill a second record to the existing accepted limit, including escaped text.
    let overhead = serde_json::to_vec(&json!({"a": ""})).unwrap().len();
    let text = "\"".repeat((super::RECORD_LIMIT - overhead) / 2);
    let second = invoke("insert", json!({"record": {"a": text}})).unwrap().unwrap().result.unwrap()
        ["id"]
        .clone();

    let last = invoke("insert", json!({"record": {"a": "last"}})).unwrap().unwrap().result.unwrap()
        ["id"]
        .clone();

    assert!(invoke("insert", json!({"record": {"a": "x".repeat(super::VALUE_LIMIT)}})).is_err());

    assert!(invoke("update", json!({"id": second, "record": {"b": "overflow"}})).is_err());

    let page = invoke("query", json!({})).unwrap().unwrap();

    assert!(serde_json::to_vec(&page).unwrap().len() < super::QUERY_LIMIT);
    let page = page.result.unwrap();

    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["items"][0]["record"]["c"], "x".repeat(50 * 1024));
    assert_eq!(page["next_after"], first);
    assert_eq!(page["truncated"], true);

    let page = invoke("query", json!({"after_id": page["next_after"]})).unwrap().unwrap();

    assert!(serde_json::to_vec(&page).unwrap().len() < super::QUERY_LIMIT);
    let page = page.result.unwrap();

    assert_eq!(page["items"][0]["id"], second);
    assert_eq!(page["items"][0]["record"]["a"], text);
    assert_eq!(page["items"][1]["id"], last);
    assert_eq!(page["truncated"], false);

    // A record written by an older version must not produce a page without a cursor.
    db.lock()
        .unwrap()
        .execute(
            "UPDATE data_record SET value = ?1 WHERE id = ?2",
            rusqlite::params![
                json!({"a": "x".repeat(super::VALUE_LIMIT)}).to_string(),
                second.as_i64().unwrap()
            ],
        )
        .unwrap();

    let error = invoke("query", json!({"after_id": first})).unwrap_err();

    assert!(error.to_string().contains("reduce it with data update"));
    invoke("update", json!({"id": second, "record": {"a": "repaired"}})).unwrap();

    let page = invoke("query", json!({"after_id": first})).unwrap().unwrap().result.unwrap();

    assert_eq!(page["items"][0]["record"]["a"], "repaired");
}

#[test]
fn structured_data_survives_a_database_reopen() {
    let path = std::env::temp_dir().join(format!("krabb-sqlite-data-{}.db", std::process::id()));

    let _ = std::fs::remove_file(&path);
    let connection = Connection::open(&path).unwrap();
    migrate(&connection).unwrap();
    let db = Arc::new(Mutex::new(connection));
    store(
        &db,
        Request::call(
            1,
            "data",
            json!({
                "scope": "tui:default",
                "operation": "create_table",
                "table": "notes",
                "columns": [{"name": "text", "type": "text", "required": true}]
            }),
        ),
    )
    .unwrap();

    store(
        &db,
        Request::call(
            2,
            "data",
            json!({
                "scope": "tui:default",
                "operation": "insert",
                "table": "notes",
                "record": {"text": "survives restart"}
            }),
        ),
    )
    .unwrap();

    drop(db);

    let connection = Connection::open(&path).unwrap();
    migrate(&connection).unwrap();
    let db = Arc::new(Mutex::new(connection));
    let result = store(
        &db,
        Request::call(
            3,
            "data",
            json!({"scope": "tui:default", "operation": "query", "table": "notes"}),
        ),
    )
    .unwrap()
    .unwrap()
    .result
    .unwrap();

    assert_eq!(result["items"][0]["record"]["text"], "survives restart");

    drop(db);

    for suffix in ["-wal", "-shm", ""] {
        let sidecar = std::path::PathBuf::from(format!("{}{suffix}", path.display()));
        let _ = std::fs::remove_file(sidecar);
    }
}

#[test]
fn a_paused_store_leaves_a_database_file_that_stands_alone() {
    let folder = std::env::temp_dir().join(format!("krabb-sqlite-quiesce-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);

    std::fs::create_dir_all(&folder).unwrap();

    let path = folder.join("krabb.db");
    let connection = Connection::open(&path).unwrap();

    migrate(&connection).unwrap();

    let db = Arc::new(Mutex::new(connection));

    store(&db, Request::call(1, "put", json!({"key": "kept", "value": "before the pause"})))
        .unwrap();

    let paused = store(&db, Request::call(2, "quiesce", json!({}))).unwrap().unwrap();

    assert_eq!(paused.result.unwrap()["ok"], true);

    // A copy of the database file alone, as a backup that misses the WAL would hold.
    let copy = folder.join("copy.db");

    std::fs::copy(&path, &copy).unwrap();

    let copied = Connection::open(&copy).unwrap();
    let check: String = copied.query_row("PRAGMA integrity_check;", [], |row| row.get(0)).unwrap();

    let value: String = copied
        .query_row("SELECT value FROM item WHERE key = 'kept'", [], |row| row.get(0))
        .unwrap();

    assert_eq!(check, "ok");
    assert_eq!(value, "\"before the pause\"");

    let resumed = store(&db, Request::call(3, "resume", json!({}))).unwrap().unwrap();

    assert_eq!(resumed.result.unwrap()["ok"], true);

    drop((copied, db));
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn cli_data_commands_build_the_bounded_store_requests() {
    let empty = data_command(&["table", "create", "contacts", "people"]).unwrap();

    assert_eq!(empty["operation"], "create_table");
    assert_eq!(empty["columns"], json!([]));

    let create = data_command(&[
        "table",
        "create",
        "contacts",
        "people",
        "[{\"name\":\"name\",\"type\":\"text\"}]",
    ])
    .unwrap();

    assert_eq!(create["operation"], "create_table");
    assert_eq!(create["database"], "contacts");
    assert_eq!(create["table"], "people");
    assert_eq!(create["columns"][0]["name"], "name");

    let query = data_command(&["query", "contacts", "people", "{}", "14"]).unwrap();

    assert_eq!(query["operation"], "query");
    assert_eq!(query["filter"], json!({}));
    assert_eq!(query["after_id"], 14);

    let add_column = data_command(&[
        "column",
        "add",
        "contacts",
        "people",
        "{\"name\":\"active\",\"type\":\"boolean\"}",
    ])
    .unwrap();

    assert_eq!(add_column["operation"], "add_column");
    assert_eq!(add_column["database"], "contacts");
    assert_eq!(add_column["table"], "people");
    assert_eq!(add_column["column"]["name"], "active");

    let add_column =
        data_command(&["column", "add", "contacts", "people", "name", "string"]).unwrap();

    assert_eq!(add_column["column"]["name"], "name");
    assert_eq!(add_column["column"]["type"], "text");

    let add_required =
        data_command(&["column", "add", "contacts", "people", "name", "text", "--required"])
            .unwrap();

    assert_eq!(add_required["column"]["required"], true);

    let remove_column = data_command(&["column", "remove", "contacts", "people", "age"]).unwrap();

    assert_eq!(remove_column["operation"], "drop_column");
    assert_eq!(remove_column["column_name"], "age");

    assert!(data_command(&["table", "create", "contacts", "people", "not-json"]).is_err());
    assert!(data_command(&["table", "add-column", "contacts", "people", "{}"]).is_err());
}

#[test]
fn data_command_shows_scheduled_style_help_without_a_subcommand() {
    let db = db();
    let cases: &[&[&str]] = &[
        &[],
        &["help"],
        &["--help"],
        &["--scope", "tui:default"],
        &["--scope", "tui:default", "--help"],
    ];

    for (index, args) in cases.iter().enumerate() {
        let args = args.to_vec();
        let response = store(
            &db,
            Request::call(index as u64 + 1, "command", json!({"name": "data", "args": args})),
        )
        .unwrap()
        .unwrap();

        let help = response.result.unwrap();
        let help = help.as_str().unwrap();

        assert!(help.contains("Usage: krabb data [--scope NAME] <COMMAND>"));
        assert!(help.contains("Commands:"));
        assert!(help.contains("Options:"));
        assert!(help.contains("Notes:"));
        assert!(help.contains("table create <DB> <TABLE>"));
        assert!(help.contains("column add <DB> <TABLE> <NAME> <TYPE>"));
        assert!(help.contains("column remove <DB> <TABLE> <COLUMN>"));
        assert!(help.contains("\n\n  table list <DB>"));
    }
}

#[test]
fn store_rejects_reliability_requests_without_keys() {
    let db = db();

    for (method, params) in [
        ("lease", json!({"owner": "one"})),
        ("release", json!({"name": "bridge"})),
        ("enqueue", json!({"value": true})),
        ("ack", json!({"id": 0})),
        ("retry", json!({"id": 0})),
        ("seen", json!({})),
    ] {
        assert!(store(&db, Request::call(1, method, params)).is_err());
    }

    assert!(store(&db, Request::call(2, "put", json!({"key": ""}))).is_err());

    let missing =
        store(&db, Request::call(3, "release", json!({"name": "missing", "owner": "one"})))
            .unwrap()
            .unwrap();

    assert_eq!(missing.result.unwrap()["released"], false);
    let unacked = store(&db, Request::call(4, "ack", json!({"id": 42}))).unwrap().unwrap();

    assert_eq!(unacked.result.unwrap()["acked"], false);
}

#[test]
fn migration_upgrades_the_original_item_table() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE item (key TEXT PRIMARY KEY, value TEXT NOT NULL);").unwrap();
    migrate(&db).unwrap();
    let db = Arc::new(Mutex::new(db));
    let result =
        store(&db, Request::call(1, "put", json!({"key": "old", "value": true}))).unwrap().unwrap();

    assert_eq!(result.result.unwrap()["ok"], true);
}

#[cfg(unix)]
#[test]
fn database_files_are_private() {
    use std::os::unix::fs::PermissionsExt;

    let path = std::env::temp_dir().join(format!("krabb-sqlite-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&path);
    std::fs::write(&path, b"").unwrap();
    private(&path).unwrap();

    assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    let _ = std::fs::remove_file(path);
}
