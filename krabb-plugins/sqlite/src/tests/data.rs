use crate::*;
use serde_json::{Value, json};

fn invoke(
    db: &Arc<Mutex<Connection>>,
    scope: &str,
    operation: &str,
    extra: Value,
) -> krabb_core::Result<Value> {
    let mut params = json!({
        "scope": scope, "operation": operation, "database": "contacts", "table": "person"
    });

    params.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    Ok(store(db, Request::call(1, "data", params))?.unwrap().result.unwrap())
}

fn populate(db: &Arc<Mutex<Connection>>, scope: &str, person: &str) -> Value {
    invoke(
        db,
        scope,
        "create_table",
        json!({"columns": [
            {"name": "name", "type": "text", "required": true},
            {"name": "age", "type": "integer"}
        ]}),
    )
    .unwrap();

    invoke(db, scope, "insert", json!({"record": {"name": person, "age": 36}})).unwrap()
}

#[test]
fn colliding_namespaces_reject_foreign_record_ids() {
    let db = tests::db();
    let one = populate(&db, "tui:one", "Ada");
    let two = populate(&db, "tui:two", "Grace");

    for (scope, own, foreign) in [("tui:one", &one, &two), ("tui:two", &two, &one)] {
        assert_eq!(invoke(&db, scope, "query", json!({})).unwrap()["items"], json!([own]));

        let error =
            invoke(&db, scope, "update", json!({"id": foreign["id"], "record": {"age": 99}}))
                .unwrap_err();

        assert!(error.to_string().contains("data record was not found"), "{error}");

        assert_eq!(
            invoke(&db, scope, "delete", json!({"id": foreign["id"]})).unwrap(),
            json!({"deleted": false})
        );
    }

    assert_eq!(invoke(&db, "tui:two", "query", json!({})).unwrap()["items"], json!([two]));

    assert_eq!(
        invoke(&db, "tui:one", "update", json!({"id": one["id"], "record": {"age": 37}})).unwrap()
            ["record"],
        json!({"name": "Ada", "age": 37})
    );

    assert_eq!(
        invoke(&db, "tui:one", "delete", json!({"id": one["id"]})).unwrap(),
        json!({"deleted": true})
    );

    assert_eq!(invoke(&db, "tui:one", "query", json!({})).unwrap()["items"], json!([]));
    assert_eq!(invoke(&db, "tui:two", "query", json!({})).unwrap()["items"], json!([two]));
}

#[test]
fn namespace_mutations_preserve_the_competing_scope() {
    for operation in ["drop_column", "drop_table", "drop_database"] {
        let db = tests::db();
        let one = populate(&db, "tui:one", "Ada");
        let two = populate(&db, "tui:two", "Grace");
        let schema = invoke(&db, "tui:two", "describe_table", json!({})).unwrap();
        let result = invoke(&db, "tui:one", operation, json!({"column_name": "age"})).unwrap();

        if operation == "drop_column" {
            assert_eq!(result["records_updated"], 1);

            assert_eq!(
                invoke(&db, "tui:one", "query", json!({})).unwrap()["items"],
                json!([{"id": one["id"], "record": {"name": "Ada"}}])
            );

            assert_eq!(
                invoke(&db, "tui:one", "describe_table", json!({})).unwrap()["columns"],
                json!([{"name": "name", "type": "text", "required": true}])
            );
        } else {
            assert_eq!(result, json!({"deleted": true}));

            assert_eq!(
                invoke(&db, "tui:one", "list_tables", json!({})).unwrap()["tables"],
                json!([])
            );

            let remaining: i64 = db
                .lock()
                .unwrap()
                .query_row("SELECT COUNT(*) FROM data_record WHERE scope = 'tui:one'", [], |row| {
                    row.get(0)
                })
                .unwrap();

            assert_eq!(remaining, 0, "{operation} must cascade to its own records");
        }

        assert_eq!(
            invoke(&db, "tui:one", "list_databases", json!({})).unwrap()["databases"],
            if operation == "drop_database" { json!([]) } else { json!(["contacts"]) }
        );

        assert_eq!(invoke(&db, "tui:two", "describe_table", json!({})).unwrap(), schema);
        assert_eq!(invoke(&db, "tui:two", "query", json!({})).unwrap()["items"], json!([two]));

        assert_eq!(
            invoke(&db, "tui:two", "list_databases", json!({})).unwrap()["databases"],
            json!(["contacts"])
        );

        assert_eq!(
            invoke(&db, "tui:two", "list_tables", json!({})).unwrap()["tables"],
            json!(["person"])
        );
    }
}

fn records(db: &Arc<Mutex<Connection>>) -> Vec<(i64, String, i64, i64)> {
    db.lock()
        .unwrap()
        .prepare("SELECT id, value, created, updated FROM data_record ORDER BY id")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[test]
fn column_removal_rolls_back_records_and_schema_then_retries() {
    let db = tests::db();

    let one = populate(&db, "tui:one", "Ada");

    let two =
        invoke(&db, "tui:one", "insert", json!({"record": {"name": "Grace", "age": 85}})).unwrap();

    let three = invoke(&db, "tui:one", "insert", json!({"record": {"name": "Lin"}})).unwrap();

    db.lock()
        .unwrap()
        .execute_batch(
            "UPDATE data_record SET created = 6, updated = 7;

             CREATE TRIGGER reject_schema BEFORE UPDATE OF columns ON data_table BEGIN
                 SELECT CASE WHEN EXISTS (
                     SELECT 1 FROM data_record WHERE json_extract(value, '$.age') IS NOT NULL
                 ) THEN RAISE(ABORT, 'records were not rewritten') END;

                 SELECT RAISE(ABORT, 'injected schema failure');
             END;",
        )
        .unwrap();
    let before = records(&db);

    let schema = invoke(&db, "tui:one", "describe_table", json!({})).unwrap();
    let error = invoke(&db, "tui:one", "drop_column", json!({"column_name": "age"})).unwrap_err();

    assert!(error.to_string().contains("injected schema failure"), "{error}");
    assert_eq!(records(&db), before, "values and timestamps must roll back together");
    assert_eq!(invoke(&db, "tui:one", "describe_table", json!({})).unwrap(), schema);

    db.lock().unwrap().execute_batch("DROP TRIGGER reject_schema;").unwrap();

    let result = invoke(&db, "tui:one", "drop_column", json!({"column_name": "age"})).unwrap();

    assert_eq!(result["records_updated"], 3);

    assert_eq!(
        invoke(&db, "tui:one", "query", json!({})).unwrap()["items"],
        json!([
            {"id": one["id"], "record": {"name": "Ada"}},
            {"id": two["id"], "record": {"name": "Grace"}},
            {"id": three["id"], "record": {"name": "Lin"}}
        ])
    );

    assert_eq!(
        invoke(&db, "tui:one", "describe_table", json!({})).unwrap()["columns"],
        json!([{"name": "name", "type": "text", "required": true}])
    );
}

fn refusal(result: krabb_core::Result<Value>) -> String {
    result.unwrap_err().to_string()
}

#[test]
fn table_definitions_reject_malformed_duplicate_and_untyped_columns() {
    let db = tests::db();

    let cases = [
        (json!({"columns": {"name": "text"}}), "must be an array"),
        (json!({"columns": [{"name": "name"}]}), "needs name, type"),
        (
            json!({"columns": [{"name": "name", "type": "text"}, {"name": "name", "type": "text"}]}),
            "must be unique identifiers",
        ),
        (json!({"columns": [{"name": "full name", "type": "text"}]}), "must be unique identifiers"),
        (json!({"columns": [{"name": "photo", "type": "blob"}]}), "text, integer, real, boolean"),
        (
            json!({"columns": (0..65).map(|index| json!({"name": format!("c{index}"), "type": "text"})).collect::<Vec<_>>()}),
            "at most 64 columns",
        ),
    ];

    for (extra, expected) in cases {
        let error = refusal(invoke(&db, "tui:one", "create_table", extra));

        assert!(error.contains(expected), "{expected}: {error}");
    }

    assert!(invoke(&db, "tui:one", "describe_table", json!({})).is_err());
}

#[test]
fn columns_cannot_be_duplicated_or_made_required_once_records_exist() {
    let db = tests::db();

    populate(&db, "tui:one", "Ada");

    let duplicate = refusal(invoke(
        &db,
        "tui:one",
        "add_column",
        json!({"column": {"name": "age", "type": "integer"}}),
    ));

    assert!(duplicate.contains("already exists"), "{duplicate}");

    let required = refusal(invoke(
        &db,
        "tui:one",
        "add_column",
        json!({"column": {"name": "email", "type": "text", "required": true}}),
    ));

    assert!(required.contains("before records exist"), "{required}");

    let optional =
        invoke(&db, "tui:one", "add_column", json!({"column": {"name": "email", "type": "text"}}));

    assert!(optional.is_ok());
}

#[test]
fn query_filters_match_each_column_type_and_reject_mismatched_values() {
    let db = tests::db();

    invoke(
        &db,
        "tui:one",
        "create_table",
        json!({"columns": [
            {"name": "score", "type": "real"},
            {"name": "active", "type": "boolean"},
            {"name": "extra", "type": "json"}
        ]}),
    )
    .unwrap();

    invoke(
        &db,
        "tui:one",
        "insert",
        json!({"record": {"score": 1.5, "active": true, "extra": {"tag": "a"}}}),
    )
    .unwrap();

    invoke(
        &db,
        "tui:one",
        "insert",
        json!({"record": {"score": 2.5, "active": false, "extra": [1]}}),
    )
    .unwrap();

    let matched = invoke(
        &db,
        "tui:one",
        "query",
        json!({"filter": {"score": 1.5, "active": true, "extra": {"tag": "a"}}}),
    )
    .unwrap();

    assert_eq!(matched["items"].as_array().unwrap().len(), 1);
    assert_eq!(matched["items"][0]["record"]["score"], 1.5);

    for (filter, expected) in [
        (json!({"score": "high"}), "data.filter.score must have type real"),
        (json!({"active": 1}), "data.filter.active must have type boolean"),
        (json!({"missing": 1}), "not declared by the table"),
    ] {
        let error = refusal(invoke(&db, "tui:one", "query", json!({"filter": filter})));

        assert!(error.contains(expected), "{expected}: {error}");
    }

    let error = refusal(invoke(&db, "tui:one", "query", json!({"filter": []})));

    assert!(error.contains("must be an object"), "{error}");
}

#[test]
fn a_scope_holds_at_most_one_hundred_databases_but_can_recreate_existing_ones() {
    let db = tests::db();

    for index in 0..100 {
        let created =
            invoke(&db, "tui:one", "create_database", json!({"database": format!("db{index}")}))
                .unwrap();

        assert_eq!(created["created"], true);
    }

    let full = refusal(invoke(&db, "tui:one", "create_database", json!({"database": "db100"})));

    assert!(full.contains("at most 100 databases"), "{full}");

    let existing = invoke(&db, "tui:one", "create_database", json!({"database": "db7"})).unwrap();

    assert_eq!(existing["created"], false);

    let other = invoke(&db, "tui:two", "create_database", json!({"database": "db100"})).unwrap();

    assert_eq!(other["created"], true);
}
