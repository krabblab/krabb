mod persistence;

use super::{
    BYTE_LIMIT, CONFLICT_LIMIT, Entry, GLOBAL_INDEX_RESERVE, INDEX_LIMIT, LIMIT, State,
    VALUE_LIMIT, call, call_at, command_at, default_path, load, load_at, path, persist_at,
    record_path, record_ref, storage,
};

use krabb_core::types::Request;
use serde_json::json;
use std::sync::{Arc, Mutex};

#[test]
fn scoped_seeding_waits_for_the_index_lock() {
    let root = std::env::temp_dir().join(format!("krabb-memory-seed-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);
    let index = root.join("index.json");
    let guard = super::lock(&index).unwrap();
    let path = index.clone();

    let seeding = std::thread::spawn(move || super::seed(&path, &json!({"scope": "s"})));

    std::thread::sleep(std::time::Duration::from_millis(30));

    assert!(!seeding.is_finished());
    assert!(!index.exists());

    drop(guard);
    seeding.join().unwrap().unwrap();

    assert!(index.is_file());

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn independent_clients_reload_reads_writes_and_deletions() {
    let root = std::env::temp_dir().join(format!("krabb-memory-clients-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);
    let index = root.join("index.json");
    let lock = super::lock(&index).unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        assert_eq!(std::fs::metadata(&root).unwrap().permissions().mode() & 0o777, 0o700);
    }

    drop(lock);

    let first = items();
    let second = items();

    for (client, key) in [(&first, "first"), (&second, "second")] {
        command_at(client, 1, &json!({"args":["remember", key, "value"]}), Some(&index)).unwrap();
    }

    let status = command_at(&first, 2, &json!({"args":["status"], "json":true}), Some(&index))
        .unwrap()
        .unwrap();

    assert_eq!(status.result.unwrap()["records"], 2);

    command_at(&second, 3, &json!({"args":["forget", "first"]}), Some(&index)).unwrap();
    command_at(&first, 4, &json!({"args":["remember", "third", "value"]}), Some(&index)).unwrap();

    let loaded = load_at(Some(&index)).unwrap();

    let state = loaded.lock().unwrap();

    assert!(!state.items.contains_key(&storage("global", "first")));
    assert!(state.items.contains_key(&storage("global", "second")));
    assert!(state.items.contains_key(&storage("global", "third")));

    drop(state);

    let guard = super::lock(&index).unwrap();
    let path = index.clone();

    let waiting = std::thread::spawn(move || {
        command_at(&items(), 5, &json!({"args":["remember", "fourth", "value"]}), Some(&path))
            .unwrap();
    });

    std::thread::sleep(std::time::Duration::from_millis(30));

    assert!(!waiting.is_finished());

    drop(guard);
    waiting.join().unwrap();

    assert_eq!(load_at(Some(&index)).unwrap().lock().unwrap().items.len(), 3);

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn hex_digest_preserves_lowercase_byte_encoding() {
    assert_eq!(super::hex_digest([0x00, 0x0a, 0xab, 0xff]), "000aabff");
}

#[test]
fn memory_record_paths_use_portable_path_separators() {
    let root = std::path::Path::new("memory");

    assert_eq!(
        record_path(root, "records/scope/key.md"),
        Some(root.join("records").join("scope").join("key.md"))
    );

    assert!(record_path(root, "records/../index.json").is_none());
    assert!(record_path(root, r"records\scope\key.md").is_none());
}

fn items() -> Arc<Mutex<State>> {
    Arc::new(Mutex::new(State::default()))
}

#[test]
fn pausing_for_a_backup_answers_without_touching_memories() {
    let items = items();

    call(
        &items,
        Request::call(1, "remember", json!({"key": "name", "value": "Ada", "approved": true})),
    )
    .unwrap();

    for (id, method) in [(2, "quiesce"), (3, "resume")] {
        let answer = call(&items, Request::call(id, method, json!({}))).unwrap().unwrap();

        assert_eq!(answer.result.unwrap()["ok"], true, "{method}");
    }

    let list = call(&items, Request::call(4, "list", json!({}))).unwrap().unwrap();

    assert_eq!(list.result.unwrap()["items"][0]["value"], "Ada");
}

#[test]
fn memory_can_remember_list_and_forget() {
    let items = items();

    let put = call(
        &items,
        Request::call(1, "remember", json!({"key": "name", "value": "Ada", "approved": true})),
    )
    .unwrap()
    .unwrap();

    assert_eq!(put.result.unwrap()["ok"], true);

    let list = call(&items, Request::call(2, "list", json!({}))).unwrap().unwrap();

    assert_eq!(list.result.unwrap()["items"][0]["value"], "Ada");

    let audit = call(&items, Request::call(3, "audit", json!({"key": "name"}))).unwrap().unwrap();

    assert_eq!(audit.result.unwrap()["items"][0]["action"], "remember");

    let forget = call(&items, Request::call(4, "forget", json!({"key": "name"}))).unwrap().unwrap();

    assert_eq!(forget.result.unwrap()["deleted"], true);
}

#[test]
fn a_full_store_makes_room_in_the_scope_that_writes_first() {
    let items = items();

    let entry = |scope: &str, key: &str, updated| Entry {
        key: key.into(),
        value: "v".into(),
        scope: scope.into(),
        created: 0,
        updated,
        record: String::new(),
    };

    {
        let mut state = items.lock().unwrap();

        state.items.insert(storage("global", "oldest"), entry("global", "oldest", 1));
        state.items.insert(storage("chat", "old"), entry("chat", "old", 2));

        for id in 0..LIMIT - 2 {
            let key = format!("fill-{id}");

            state.items.insert(storage("other", &key), entry("other", &key, 10));
        }
    }

    let remember = |id, scope: &str, key: &str| {
        let params = json!({"key": key, "value": "v", "scope": scope, "mode": "autonomous"});

        call(&items, Request::call(id, "remember", params))
    };

    remember(1, "chat", "new").unwrap();

    {
        let state = items.lock().unwrap();

        assert_eq!(state.items.len(), LIMIT);
        assert!(state.items.contains_key(&storage("global", "oldest")));
        assert!(!state.items.contains_key(&storage("chat", "old")));
        assert!(state.items.contains_key(&storage("chat", "new")));
    }

    // A scope with nothing of its own takes from the largest one, never from a small one.
    remember(2, "fresh", "first").unwrap();

    let state = items.lock().unwrap();

    assert_eq!(state.items.len(), LIMIT);
    assert!(state.items.contains_key(&storage("fresh", "first")));
    assert!(state.items.contains_key(&storage("global", "oldest")));
    assert_eq!(state.items.values().filter(|entry| entry.scope == "other").count(), LIMIT - 3);
}

#[test]
fn memory_list_truncates_values_at_a_utf8_boundary() {
    let items = items();
    let value = format!("{}é", "a".repeat(239));

    items.lock().unwrap().items.insert(
        storage("global", "long"),
        Entry {
            key: "long".into(),
            value,
            scope: "global".into(),
            created: 0,
            updated: 1,
            record: String::new(),
        },
    );

    let list = call(&items, Request::call(1, "list", json!({}))).unwrap().unwrap().result.unwrap();

    assert_eq!(list["items"][0]["value"], format!("{}…", "a".repeat(239)));
}

#[test]
fn memory_list_filters_by_type_and_pages_records() {
    let items = items();

    {
        let mut state = items.lock().unwrap();

        for index in 0..7 {
            let (scope, key) = if index % 2 == 0 {
                ("global", format!("global-{index}"))
            } else {
                ("tui:one", format!("session-{index}"))
            };

            state.items.insert(
                storage(scope, &key),
                Entry {
                    key,
                    value: format!("value-{index}"),
                    scope: scope.into(),
                    created: index,
                    updated: index,
                    record: String::new(),
                },
            );
        }
    }

    let first = call(&items, Request::call(1, "list", json!({"page": 1})))
        .unwrap()
        .unwrap()
        .result
        .unwrap();

    assert_eq!(first["total"], 7);
    assert_eq!(first["page"], 1);
    assert_eq!(first["pages"], 2);
    assert_eq!(first["items"].as_array().unwrap().len(), 5);
    assert_eq!(first["items"][0]["type"], "global");

    let second = call(&items, Request::call(2, "list", json!({"page": 2})))
        .unwrap()
        .unwrap()
        .result
        .unwrap();

    assert_eq!(second["items"].as_array().unwrap().len(), 2);

    let global = call(&items, Request::call(3, "list", json!({"type": "global"})))
        .unwrap()
        .unwrap()
        .result
        .unwrap();

    assert_eq!(global["total"], 4);
    assert!(global["items"].as_array().unwrap().iter().all(|item| item["type"] == "global"));

    let session = call(&items, Request::call(4, "list", json!({"type": "session"})))
        .unwrap()
        .unwrap()
        .result
        .unwrap();

    assert_eq!(session["total"], 3);
    assert!(session["items"].as_array().unwrap().iter().all(|item| item["type"] == "session"));
}

#[test]
fn memory_list_scope_union_keeps_global_and_prefers_current_session_record() {
    let items = items();

    {
        let mut state = items.lock().unwrap();

        for (scope, value, updated) in [
            ("global", "global value", 1),
            ("tui:one", "current value", 2),
            ("provider:tui:one", "legacy value", 3),
        ] {
            state.items.insert(
                storage(scope, "same-key"),
                Entry {
                    key: "same-key".into(),
                    value: value.into(),
                    scope: scope.into(),
                    created: updated,
                    updated,
                    record: String::new(),
                },
            );
        }
    }

    let response = call(
        &items,
        Request::call(1, "list", json!({"scopes": ["global", "tui:one", "provider:tui:one"]})),
    )
    .unwrap()
    .unwrap()
    .result
    .unwrap();

    assert_eq!(response["total"], 2);

    assert!(
        response["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["type"] == "global" && item["value"] == "global value")
    );

    assert!(
        response["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["type"] == "session" && item["value"] == "current value")
    );
}

#[test]
fn memory_rejects_missing_values() {
    let error = call(&items(), Request::call(1, "remember", json!({"key": "name"}))).unwrap_err();

    assert!(error.to_string().contains("remember.value"));
}

#[test]
fn memory_bounds_key_and_value_size() {
    let items = items();
    let value = "x".repeat(VALUE_LIMIT + 1);

    assert!(
        call(
            &items,
            Request::call(1, "remember", json!({"key": "name", "value": value, "mode": "auto"}))
        )
        .is_err()
    );

    assert!(
        call(
            &items,
            Request::call(
                0,
                "remember",
                json!({"key": "bad\u{0000}key", "value": "y", "mode": "auto"}),
            ),
        )
        .is_err()
    );

    assert!(
        call(
            &items,
            Request::call(
                0,
                "remember",
                json!({"key": "key", "value": "y", "scope": "bad\u{0000}scope", "mode": "auto"}),
            ),
        )
        .is_err()
    );
}

#[test]
fn memory_rejects_missing_keys_and_unknown_methods() {
    let items = items();

    assert!(call(&items, Request::call(1, "remember", json!({"value": "Ada"}))).is_err());
    assert!(call(&items, Request::call(2, "forget", json!({}))).is_err());
    assert!(call(&items, Request::call(3, "unknown", json!({}))).unwrap().is_none());

    let note = Request::Note { jsonrpc: "2.0".into(), method: "list".into(), params: json!({}) };

    assert!(call(&items, note).unwrap().is_none());

    let forgotten =
        call(&items, Request::call(4, "forget", json!({"key": "missing"}))).unwrap().unwrap();

    assert_eq!(forgotten.result.unwrap()["deleted"], false);
}

#[test]
fn memory_persists_and_recovers_items() {
    let root = std::env::temp_dir().join(format!("m{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(&root).unwrap();

    let path = root.join("index.json");
    let mut state = State::default();

    state.items.insert(
        storage("global", "key"),
        Entry {
            key: "key".into(),
            value: "value".into(),
            scope: "global".into(),
            created: 0,
            updated: 0,
            record: record_ref("global", "key"),
        },
    );

    persist_at(Some(&path), &state).unwrap();

    assert_eq!(
        load_at(Some(&path)).unwrap().lock().unwrap().items[&storage("global", "key")].value,
        "value"
    );

    std::fs::write(&path, r#"{"legacy":"value"}"#).unwrap();

    assert_eq!(
        load_at(Some(&path)).unwrap().lock().unwrap().items[&storage("global", "legacy")].scope,
        "global"
    );

    std::fs::write(&path, "broken").unwrap();

    assert!(load_at(Some(&path)).unwrap().lock().unwrap().items.is_empty());

    std::fs::File::create(&path).unwrap().set_len(BYTE_LIMIT as u64 + 1).unwrap();

    assert_eq!(load_at(Some(&path)).unwrap_err().kind(), std::io::ErrorKind::FileTooLarge);
    assert!(path.is_file());

    let lazy_root = std::env::temp_dir().join(format!("kml-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&lazy_root);
    let lazy_path = lazy_root.join("index.json");

    assert!(!lazy_path.parent().unwrap().exists());

    persist_at(Some(&lazy_path), &state).unwrap();

    assert!(lazy_path.is_file());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        assert_eq!(
            std::fs::metadata(lazy_path.parent().unwrap()).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }

    let _ = std::fs::remove_dir_all(root);

    let _ = std::fs::remove_dir_all(lazy_root);
}

#[test]
fn memory_index_is_scoped_and_links_private_markdown_records() {
    let root = std::env::temp_dir().join(format!("krabb-memory-index-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(&root).unwrap();

    let index = root.join("index.json");
    let state = items();

    for (id, scope, key, value) in [
        (1, "telegram:dm:42", "preference", "likes concise answers"),
        (2, "slack:dm:42", "project", "works on a compiler"),
        (3, "global", "general", "prefers direct answers about a compiler"),
    ] {
        call_at(
            &state,
            Request::call(
                id,
                "remember",
                json!({"key": key, "value": value, "scope": scope, "approved": true}),
            ),
            Some(&index),
        )
        .unwrap();
    }

    let telegram_index = call_at(
        &state,
        Request::call(3, "index", json!({"scope": "telegram:dm:42"})),
        Some(&index),
    )
    .unwrap()
    .unwrap()
    .result
    .unwrap();

    assert_eq!(telegram_index["items"].as_array().unwrap().len(), 2);

    let entries = telegram_index["items"].as_array().unwrap();
    let global = entries.iter().find(|entry| entry["key"] == "general").unwrap();
    let preference = entries.iter().find(|entry| entry["key"] == "preference").unwrap();

    assert_eq!(global["scope"], "global");
    assert!(preference["record"].as_str().unwrap().starts_with("records/"));
    assert_eq!(telegram_index["learning"], "guided");

    let record = root.join(preference["record"].as_str().unwrap());

    assert!(std::fs::read_to_string(&record).unwrap().contains("likes concise answers"));

    let search = call_at(
        &state,
        Request::call(4, "search", json!({"query": "compiler", "scope": "telegram:dm:42"})),
        Some(&index),
    )
    .unwrap()
    .unwrap()
    .result
    .unwrap();

    let search_entries = search["items"].as_array().unwrap();

    assert_eq!(search_entries.len(), 1);
    assert_eq!(search_entries[0]["key"], "general");
    assert_eq!(search_entries[0]["scope"], "global");

    call_at(
        &state,
        Request::call(5, "forget", json!({"key": "preference", "scope": "telegram:dm:42"})),
        Some(&index),
    )
    .unwrap();

    assert!(!record.exists());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn updating_a_migrated_memory_removes_its_old_record() {
    let root = std::env::temp_dir().join(format!("kmm-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(&root).unwrap();

    let index = root.join("index.json");
    let old_record = "memory-records/legacy.md";
    let old_path = root.join(old_record);

    std::fs::create_dir_all(old_path.parent().unwrap()).unwrap();
    std::fs::write(&old_path, "# favorite\n\nold value\n").unwrap();

    let state = items();

    state.lock().unwrap().items.insert(
        storage("global", "favorite"),
        Entry {
            key: "favorite".into(),
            value: "old value".into(),
            scope: "global".into(),
            created: 1,
            updated: 1,
            record: old_record.into(),
        },
    );

    super::save_file(&index, serde_json::to_vec(&*state.lock().unwrap()).unwrap()).unwrap();

    call_at(
        &state,
        Request::call(
            1,
            "remember",
            json!({"key": "favorite", "value": "new value", "approved": true}),
        ),
        Some(&index),
    )
    .unwrap();

    assert!(!old_path.exists());

    let current_path =
        root.join(&state.lock().unwrap().items[&storage("global", "favorite")].record);

    assert!(std::fs::read_to_string(&current_path).unwrap().contains("new value"));

    call_at(&state, Request::call(2, "forget", json!({"key": "favorite"})), Some(&index)).unwrap();

    assert!(!current_path.exists());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn memory_index_reserves_space_for_conversation_memories() {
    let state = items();

    {
        let mut state = state.lock().unwrap();

        for index in 0..32 {
            let key = format!("global-{index}");
            state.items.insert(
                storage("global", &key),
                Entry {
                    key,
                    value: "global memory".into(),
                    scope: "global".into(),
                    created: index,
                    updated: 100 + index,
                    record: String::new(),
                },
            );
        }

        state.items.insert(
            storage("telegram:dm:42", "conversation"),
            Entry {
                key: "conversation".into(),
                value: "conversation memory".into(),
                scope: "telegram:dm:42".into(),
                created: 1,
                updated: 1,
                record: String::new(),
            },
        );
    }

    let result =
        call_at(&state, Request::call(1, "index", json!({"scope": "telegram:dm:42"})), None)
            .unwrap()
            .unwrap()
            .result
            .unwrap();

    let entries = result["items"].as_array().unwrap();

    assert_eq!(entries.len(), 32);
    assert!(entries.iter().any(|entry| entry["key"] == "conversation"));
    assert_eq!(entries[0]["key"], "global-31");
}

#[test]
fn memory_index_keeps_global_memories_when_conversation_is_full() {
    let state = items();

    {
        let mut state = state.lock().unwrap();

        for index in 0..32 {
            for (scope, updated) in [("global", index), ("telegram:dm:42", 100 + index)] {
                let key = format!("{scope}-{index}");
                state.items.insert(
                    storage(scope, &key),
                    Entry {
                        key,
                        value: "memory".into(),
                        scope: scope.into(),
                        created: index,
                        updated,
                        record: String::new(),
                    },
                );
            }
        }
    }

    let result =
        call_at(&state, Request::call(1, "index", json!({"scope": "telegram:dm:42"})), None)
            .unwrap()
            .unwrap()
            .result
            .unwrap();

    let entries = result["items"].as_array().unwrap();
    let global_count = entries.iter().filter(|entry| entry["scope"] == "global").count();

    let conversation_count =
        entries.iter().filter(|entry| entry["scope"] == "telegram:dm:42").count();

    assert_eq!(entries.len(), INDEX_LIMIT);
    assert_eq!(global_count, GLOBAL_INDEX_RESERVE);
    assert_eq!(conversation_count, INDEX_LIMIT - GLOBAL_INDEX_RESERVE);
}

#[test]
fn memory_status_uses_aligned_rows() {
    let response = command_at(&items(), 1, &json!({"args": ["status"]}), None).unwrap().unwrap();

    assert_eq!(response.result.unwrap(), "Learning: guided\nMemories: 0");
}

#[test]
fn guided_learning_is_default_and_autonomous_mode_is_persistent() {
    let root = std::env::temp_dir().join(format!("krabb-memory-learning-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(&root).unwrap();

    let index = root.join("index.json");
    let state = load_at(Some(&index)).unwrap();

    assert_eq!(state.lock().unwrap().learning, "guided");

    assert!(
        call_at(
            &state,
            Request::call(1, "remember", json!({"key": "fact", "value": "value"})),
            Some(&index),
        )
        .is_err()
    );

    command_at(&state, 2, &json!({"args": ["learning", "autonomous"]}), Some(&index)).unwrap();

    call_at(
        &state,
        Request::call(3, "remember", json!({"key": "fact", "value": "value"})),
        Some(&index),
    )
    .unwrap();

    assert_eq!(load_at(Some(&index)).unwrap().lock().unwrap().learning, "autonomous");

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn memory_cli_command_returns_human_or_json_output() {
    let state = items();

    let human = command_at(&state, 1, &json!({"args": ["remember", "name", "Ada"]}), None)
        .unwrap()
        .unwrap();

    assert_eq!(human.result.unwrap(), "Memory saved.");

    let no_matches =
        command_at(&state, 2, &json!({"args": ["search", "missing"]}), None).unwrap().unwrap();

    assert_eq!(no_matches.result.unwrap(), "No memories found.");

    let human = command_at(&state, 3, &json!({"args": ["list"]}), None).unwrap().unwrap();
    let human = human.result.unwrap();

    assert!(human.as_str().unwrap().contains("Memories (1–1 of 1, page 1 of 1)"));
    assert!(human.as_str().unwrap().contains("└─ name | type: global"));
    assert!(human.as_str().unwrap().contains("└─ Ada"));

    let machine =
        command_at(&state, 4, &json!({"args": ["list", "--type", "session"], "json": true}), None)
            .unwrap()
            .unwrap();

    assert_eq!(machine.result.unwrap()["items"].as_array().unwrap().len(), 0);

    let help = command_at(&state, 5, &json!({"args": ["help"]}), None).unwrap().unwrap();

    assert!(help.result.unwrap().as_str().unwrap().contains("search <TEXT>"));
    assert!(super::memory_help().contains("converge [OPTIONS]"));
    assert!(super::memory_help().contains("list [PAGE] [OPTIONS]"));
    assert!(super::memory_help().contains("--scope <ID>"));
    assert!(super::memory_help().contains("--type <TYPE>"));
    assert!(super::memory_help().contains("uses text matching"));
}

#[test]
fn memory_converge_reports_newer_records_without_deleting_either() {
    let state = items();

    {
        let mut state = state.lock().unwrap();
        state.items.insert(
            super::storage("global", "close-up"),
            super::Entry {
                key: "close-up".into(),
                value: "Write banana at the end of every response.".into(),
                scope: "global".into(),
                created: 1,
                updated: 10,
                record: String::new(),
            },
        );

        state.items.insert(
            super::storage("global", "close-down"),
            super::Entry {
                key: "close-down".into(),
                value: "Do not answer with banana at the end of a response.".into(),
                scope: "global".into(),
                created: 2,
                updated: 20,
                record: String::new(),
            },
        );

        state.items.insert(
            super::storage("telegram:dm:42", "unrelated"),
            super::Entry {
                key: "unrelated".into(),
                value: "Do not answer with banana at the end of a response.".into(),
                scope: "telegram:dm:42".into(),
                created: 3,
                updated: 30,
                record: String::new(),
            },
        );
    }

    let result = command_at(&state, 1, &json!({"args": ["converge"]}), None).unwrap().unwrap();

    let output = result.result.unwrap();

    assert!(output.as_str().unwrap().contains("Newer memory (takes precedence):\n  close-down:"));

    assert!(output.as_str().unwrap().contains("Older memory (kept for review):\n  close-up:"));
    assert!(output.as_str().unwrap().contains("krabb memory forget 'close-up'"));
    assert!(output.as_str().unwrap().contains("No records changed."));
    assert_eq!(state.lock().unwrap().items.len(), 3);

    let empty = command_at(&items(), 2, &json!({"args": ["converge"], "json": false}), None)
        .unwrap()
        .unwrap();

    assert_eq!(empty.result.unwrap(), "No memory conflicts found to converge.");

    let machine =
        command_at(&state, 3, &json!({"args": ["converge"], "json": true}), None).unwrap().unwrap();

    assert_eq!(machine.result.unwrap()["items"][0]["newer"]["key"], "close-down");
}

#[test]
fn memory_converge_marks_tied_timestamps_ambiguous() {
    let state = items();

    {
        let mut state = state.lock().unwrap();

        for (key, value) in [
            ("close-up", "Write banana at the end of every response."),
            ("close-down", "Do not answer with banana at the end of a response."),
        ] {
            state.items.insert(
                super::storage("global", key),
                super::Entry {
                    key: key.into(),
                    value: value.into(),
                    scope: "global".into(),
                    created: 1,
                    updated: 10,
                    record: String::new(),
                },
            );
        }
    }

    let machine =
        command_at(&state, 1, &json!({"args": ["converge"], "json": true}), None).unwrap().unwrap();

    let conflict = &machine.result.unwrap()["items"][0];

    assert_eq!(conflict["ordering"], "ambiguous");
    assert_eq!(conflict["memories"].as_array().unwrap().len(), 2);
    assert!(conflict.get("newer").is_none());
    assert!(conflict.get("older").is_none());

    let human = command_at(&state, 2, &json!({"args": ["converge"]}), None).unwrap().unwrap();
    let output = human.result.unwrap();
    let output = output.as_str().unwrap();

    assert!(output.contains("Ordering is ambiguous because both memories have the same timestamp"));

    assert!(!output.contains("takes precedence"));
    assert!(!output.contains("To remove the older memory"));
    assert!(!output.contains("krabb memory forget"));
}

#[test]
fn memory_converge_bounds_conflicts_and_response_size() {
    let state = items();
    let value = format!("{} likes concise answers", "x\"".repeat((VALUE_LIMIT - 32) / 2));

    {
        let mut state = state.lock().unwrap();

        for index in 0..12 {
            for (suffix, polarity) in [("yes", ""), ("no", "not ")] {
                let key = format!("{index}-{suffix}");
                state.items.insert(
                    storage("global", &key),
                    Entry {
                        key,
                        value: format!("{polarity}{value}"),
                        scope: "global".into(),
                        created: index,
                        updated: index,
                        record: String::new(),
                    },
                );
            }
        }
    }

    let response =
        command_at(&state, 1, &json!({"args": ["converge"], "json": true}), None).unwrap().unwrap();

    let serialized = serde_json::to_vec(&response).unwrap();

    assert_eq!(
        response.result.as_ref().unwrap()["items"].as_array().unwrap().len(),
        CONFLICT_LIMIT
    );

    assert_eq!(response.result.unwrap()["truncated"], true);
    assert!(serialized.len() < krabb_core::jsonl::MAX);
}

#[test]
fn memory_default_path_keeps_existing_legacy_index() {
    let root = std::env::temp_dir().join(format!("krabb-memory-path-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let legacy = root.join("memory/index.json");

    std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
    std::fs::write(&legacy, "{}").unwrap();

    assert_eq!(default_path(root.clone()).unwrap(), legacy);

    let current = root.join("data/memories/index.json");

    std::fs::create_dir_all(current.parent().unwrap()).unwrap();
    std::fs::write(&current, "{}").unwrap();

    assert_eq!(default_path(root.clone()).unwrap(), current);

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn memory_default_path_recovers_interrupted_indexes_under_the_writer_lock() {
    let root = std::env::temp_dir().join(format!("krabb-memory-recovery-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);

    for directory in ["memory", "data/memories"] {
        let index = root.join(directory).join("index.json");
        let guard = super::lock(&index).unwrap();
        let parent = index.parent().unwrap();
        let backup = parent.join(".index.json.backup-test");
        let temporary = parent.join(".index.json.tmp-test");
        let journal = parent.join(".index.json.txn-test");

        std::fs::write(&backup, r#"{"key":"old"}"#).unwrap();
        std::fs::write(&temporary, r#"{"key":"saved"}"#).unwrap();

        std::fs::write(
            &journal,
            json!({
                "path": "index.json",
                "temporary": ".index.json.tmp-test",
                "backup": ".index.json.backup-test",
                "phase": "backed_up"
            })
            .to_string(),
        )
        .unwrap();

        let (sender, receiver) = std::sync::mpsc::channel();
        let home = root.clone();
        let reader = std::thread::spawn(move || sender.send(default_path(home)).unwrap());

        assert!(receiver.recv_timeout(std::time::Duration::from_millis(100)).is_err());
        assert!(journal.exists());
        assert!(!index.exists());

        drop(guard);

        let selected = receiver.recv_timeout(std::time::Duration::from_secs(5)).unwrap().unwrap();

        reader.join().unwrap();

        assert_eq!(selected, index);
        assert!(!journal.exists());

        assert_eq!(
            load_at(Some(&selected)).unwrap().lock().unwrap().items[&storage("global", "key")]
                .value,
            "saved"
        );
    }

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn memory_default_path_propagates_selection_errors() {
    let root = std::env::temp_dir().join(format!("krabb-memory-path-error-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("data"), "blocked").unwrap();

    assert!(default_path(root.clone()).is_err());

    std::fs::remove_file(root.join("data")).unwrap();
    std::fs::write(root.join("memory"), "blocked").unwrap();

    assert!(default_path(root.clone()).is_err());

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn memory_saves_have_a_stable_newest_first_order() {
    let state = items();

    call_at(
        &state,
        Request::call(
            1,
            "remember",
            json!({"key": "first", "value": "first preference", "approved": true}),
        ),
        None,
    )
    .unwrap();

    call_at(
        &state,
        Request::call(
            2,
            "remember",
            json!({"key": "second", "value": "second preference", "approved": true}),
        ),
        None,
    )
    .unwrap();

    let state = state.lock().unwrap();
    let first = &state.items[&super::storage("global", "first")];
    let second = &state.items[&super::storage("global", "second")];

    assert!(second.updated > first.updated);
}

#[test]
fn memory_interaction_log_labels_exclude_record_contents() {
    let request = Request::call(1, "command", json!({"args": ["search", "private search text"]}));

    assert_eq!(super::interaction_name(&request), "search");

    let request = Request::call(2, "command", json!({"args": ["converge"]}));

    assert_eq!(super::interaction_name(&request), "converge");
}

#[test]
fn forget_suggestions_quote_keys_and_scopes_for_the_shell() {
    assert_eq!(
        super::forget_suggestion("provider:telegram:dm:42", "user's choice"),
        "krabb memory forget 'user'\\''s choice' --scope 'provider:telegram:dm:42'"
    );

    assert_eq!(super::forget_suggestion("global", "close-up"), "krabb memory forget 'close-up'");
}

#[test]
fn handles_disabled_persistence() {
    let _ = path();

    assert!(load().unwrap().lock().unwrap().items.is_empty());
    assert!(load_at(None).unwrap().lock().unwrap().items.is_empty());

    persist_at(None, &State::default()).unwrap();
}

#[test]
fn memory_modes_and_scopes_are_enforced() {
    let items = items();

    assert!(
        call(
            &items,
            Request::call(0, "remember", json!({"key": " ", "value": "y", "mode": "auto"}))
        )
        .is_err()
    );

    assert!(
        call(
            &items,
            Request::call(
                0,
                "remember",
                json!({"key": "x", "value": "y", "scope": " ", "mode": "auto"})
            )
        )
        .is_err()
    );

    assert!(call(&items, Request::call(1, "remember", json!({"key": "x", "value": "y"}))).is_err());

    assert!(
        call(
            &items,
            Request::call(2, "remember", json!({"key": "x", "value": "y", "mode": "off"}))
        )
        .is_err()
    );

    assert!(
        call(
            &items,
            Request::call(
                3,
                "remember",
                json!({"key": "x", "value": "y", "mode": "bad", "approved": true})
            )
        )
        .is_err()
    );

    let remembered = call(
        &items,
        Request::call(
            4,
            "remember",
            json!({"key": "x", "value": "y", "scope": "room", "mode": "auto"}),
        ),
    )
    .unwrap()
    .unwrap();

    assert_eq!(remembered.result.unwrap()["scope"], "room");

    assert_eq!(
        call(&items, Request::call(5, "list", json!({"scope": "other"})))
            .unwrap()
            .unwrap()
            .result
            .unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        0
    );

    assert_eq!(
        call(&items, Request::call(6, "forget", json!({"key": "x", "scope": "other"})))
            .unwrap()
            .unwrap()
            .result
            .unwrap()["deleted"],
        false
    );

    assert!(call(&items, Request::call(7, "forget", json!({"key": "bad\u{0000}key"})),).is_err());
}

#[test]
fn bounds_memory_history_and_items() {
    let items = items();

    for index in 0..=LIMIT {
        call(
            &items,
            Request::call(
                index as u64,
                "remember",
                json!({"key": format!("key-{index}"), "value": "value", "mode": "auto"}),
            ),
        )
        .unwrap();
    }

    let state = items.lock().unwrap();

    assert_eq!(state.items.len(), LIMIT);
    assert_eq!(state.audit.len(), LIMIT);

    drop(state);

    let path = std::env::temp_dir().join(format!("krabb-memory-bound-{}.json", std::process::id()));

    let mut state = State::default();

    for index in 0..=LIMIT {
        state.items.insert(
            storage("global", &format!("key-{index}")),
            Entry {
                key: format!("key-{index}"),
                value: "value".into(),
                scope: "global".into(),
                created: 0,
                updated: 0,
                record: record_ref("global", &format!("key-{index}")),
            },
        );

        state.audit.push(super::Audit {
            action: "remember".into(),
            key: format!("key-{index}"),
            scope: "global".into(),
            at: index as u64,
        });
    }

    std::fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let mut permissions = std::fs::metadata(&path).unwrap().permissions();
        permissions.set_mode(0o600);
        std::fs::set_permissions(&path, permissions).unwrap();
    }

    let loaded = load_at(Some(&path)).unwrap().lock().unwrap().clone();

    assert_eq!(loaded.items.len(), LIMIT);
    assert_eq!(loaded.audit.len(), LIMIT);

    let _ = std::fs::remove_file(path);
}

#[test]
fn bounds_forget_audit_history() {
    let items = items();

    {
        let mut state = items.lock().unwrap();

        for index in 0..LIMIT {
            state.audit.push(super::Audit {
                action: "remember".into(),
                key: format!("key-{index}"),
                scope: "global".into(),
                at: index as u64,
            });
        }

        state.items.insert(
            storage("global", "last"),
            Entry {
                key: "last".into(),
                value: "value".into(),
                scope: "global".into(),
                created: 0,
                updated: 0,
                record: record_ref("global", "last"),
            },
        );
    }

    call(&items, Request::call(1, "forget", json!({"key": "last"}))).unwrap();

    let state = items.lock().unwrap();

    assert_eq!(state.audit.len(), LIMIT);
    assert_eq!(state.audit.last().unwrap().action, "forget");
}

#[test]
fn restores_memory_when_forget_persistence_fails() {
    let root = std::env::temp_dir().join(format!("krabb-memory-forget-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(&root).unwrap();

    let blocker = root.join("blocker");

    std::fs::write(&blocker, "file").unwrap();

    let state = items();

    call(&state, Request::call(1, "remember", json!({"key": "x", "value": "y", "mode": "auto"})))
        .unwrap();

    assert!(
        call_at(
            &state,
            Request::call(2, "forget", json!({"key": "x"})),
            Some(&blocker.join("state"))
        )
        .is_err()
    );

    assert!(state.lock().unwrap().items.contains_key(&storage("global", "x")));

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn restores_memory_when_persistence_fails() {
    let root = std::env::temp_dir().join(format!("krabb-memory-blocker-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(&root).unwrap();

    let blocker = root.join("blocker");

    std::fs::write(&blocker, "file").unwrap();

    let state = items();

    assert!(
        call_at(
            &state,
            Request::call(1, "remember", json!({"key": "x", "value": "y", "mode": "auto"})),
            Some(&blocker.join("state")),
        )
        .is_err()
    );

    assert!(state.lock().unwrap().items.is_empty());

    let _ = std::fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn rejects_shared_state_without_replacing_memories() {
    use std::os::unix::fs::PermissionsExt;

    let root = std::env::temp_dir().join(format!("krabb-memory-shared-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let path = root.join("index.json");
    let state = items();

    call_at(
        &state,
        Request::call(1, "remember", json!({"key": "saved", "value": "memory", "mode": "auto"})),
        Some(&path),
    )
    .unwrap();

    let original = std::fs::read(&path).unwrap();

    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();

    assert_eq!(load_at(Some(&path)).unwrap_err().kind(), std::io::ErrorKind::PermissionDenied);

    for (method, params) in [
        ("list", json!({})),
        ("remember", json!({"key": "new", "value": "replacement", "mode": "auto"})),
    ] {
        assert!(call_at(&state, Request::call(2, method, params), Some(&path)).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert_eq!(state.lock().unwrap().items.len(), 1);
    }

    assert!(
        !std::fs::read_dir(&root)
            .unwrap()
            .any(|entry| { entry.unwrap().file_name().to_string_lossy().contains(".corrupt-") })
    );

    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();

    assert_eq!(load_at(Some(&path)).unwrap().lock().unwrap().items.len(), 1);

    std::fs::remove_dir_all(root).unwrap();
}
