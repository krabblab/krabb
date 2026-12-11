//! Store, data, and memory commands and their output.

use super::*;

pub(super) async fn store_command<C, F>(
    home: String,
    session: String,
    command: &str,
    host: C,
) -> String
where
    C: Fn(String, String, Value) -> F + Copy,
    F: Future<Output = krabb_core::Result<Value>>,
{
    if command.is_empty() || command == "help" {
        return store_help().into();
    }

    let result = if let Some(value) = command.strip_prefix("put ") {
        match value.split_once('=') {
            Some((key, value)) if !key.trim().is_empty() => store_value(
                home,
                session,
                "put",
                key.trim(),
                Some(Value::String(value.to_owned())),
                host,
            )
            .await
            .map(|_| "Stored session value.\n> ".into()),

            _ => Ok("Usage: /store put KEY=VALUE\nRun /store help for details.\n> ".into()),
        }
    } else if let Some(key) = command.strip_prefix("get ") {
        store_value(home, session, "get", key.trim(), None, host).await.map(|value| {
            if value["found"] != true {
                return "No value is stored for that key.\n> ".into();
            }

            let rendered =
                serde_json::to_string_pretty(&value["value"]).unwrap_or_else(|_| "null".into());
            let mut shown = rendered.chars().take(4_096).collect::<String>();

            if rendered.chars().count() > 4_096 {
                shown.push_str("\n[value truncated]");
            }

            format!("{shown}\n> ")
        })
    } else if let Some(key) = command.strip_prefix("delete ") {
        store_value(home, session, "delete", key.trim(), None, host).await.map(|value| {
            if value["deleted"] == true {
                "Deleted session value.\n> ".into()
            } else {
                "No value is stored for that key.\n> ".into()
            }
        })
    } else {
        Ok("Unknown store command.\nRun /store help for usage.\n> ".into())
    };

    result.unwrap_or_else(|error| {
        format!("Store action failed: {}.\n> ", sentence(error.to_string()))
    })
}

async fn store_value<C, F>(
    home: String,
    session: String,
    method: &str,
    key: &str,
    value: Option<Value>,
    host: C,
) -> krabb_core::Result<Value>
where
    C: Fn(String, String, Value) -> F,
    F: Future<Output = krabb_core::Result<Value>>,
{
    if key.is_empty() {
        return Err(krabb_core::Error::Denied("A store key is required".into()));
    }

    if key.len() > 2_048 {
        return Err(krabb_core::Error::Denied("The store key exceeds the size limit".into()));
    }

    let mut params = serde_json::json!({"key": format!("tui:{session}:{key}")});

    if let Some(value) = value {
        params["value"] = value;
    }

    capability(home, "sqlite", method, params, host).await
}

fn store_help() -> &'static str {
    r#"`/store` is an alias for `/data value`.

Commands:
  /data value help                  Show this help
  /data value put KEY=VALUE         Save a text value
  /data value get KEY               Show a saved value
  /data value delete KEY            Delete a saved value

Keys are scoped to the active TUI session. Stored values persist in the local
SQLite database. Use `/data` for both simple values and structured records.
> "#
}

pub(super) async fn data_command<C, F>(
    home: String,
    session: String,
    command: &str,
    host: C,
) -> String
where
    C: Fn(String, String, Value) -> F + Copy,
    F: Future<Output = krabb_core::Result<Value>>,
{
    let args = command.split_whitespace().collect::<Vec<_>>();

    if args.first() == Some(&"value") {
        let result = store_command(home, session, &args[1..].join(" "), host).await;

        return result.replace("/store", "/data value");
    }

    let parse = |value: &str| {
        serde_json::from_str::<Value>(value)
            .map_err(|_| krabb_core::Error::Denied("Data arguments must contain valid JSON".into()))
    };

    let mut params = serde_json::json!({"scope": format!("tui:{session}")});

    let operation = match args.as_slice() {
        [] | ["help"] | ["--help"] | ["-h"] => return data_help().into(),
        ["database", "list"] => "list_databases",
        ["database", "create", _] => "create_database",
        ["database", "drop", _] => "drop_database",
        ["table", "list", _] => "list_tables",
        ["table", "create", _, _, ..] => "create_table",
        ["table", "describe", _, _] => "describe_table",
        ["column", "add", _, _, ..] => "add_column",
        ["column", "remove", _, _, _] => "drop_column",
        ["table", "drop", _, _] => "drop_table",
        ["insert", _, _, ..] => "insert",
        ["query", _, _] | ["query", _, _, ..] => "query",
        ["update", _, _, _, ..] => "update",
        ["delete", _, _, _] => "delete",
        _ => return "Unknown data command.\nRun /data help for usage.\n> ".into(),
    };

    params["operation"] = Value::String(operation.into());

    match args.as_slice() {
        ["database", "list"] => {}
        ["database", _, database] => params["database"] = Value::String((*database).into()),
        ["table", "list", database] => params["database"] = Value::String((*database).into()),

        ["table", "create", database, table, ..] => {
            params["database"] = Value::String((*database).into());
            params["table"] = Value::String((*table).into());

            let columns = if args.len() == 4 {
                Ok(Value::Array(Vec::new()))
            } else {
                parse(&args[4..].join(" "))
            };

            match columns {
                Ok(value) => params["columns"] = value,

                Err(error) => {
                    return format!("Data action failed: {}.\n> ", sentence(error.to_string()));
                }
            }
        }

        ["column", "add", database, table, ..] => {
            params["database"] = Value::String((*database).into());
            params["table"] = Value::String((*table).into());

            let column = match args.as_slice() {
                ["column", "add", _, _, name, kind] => {
                    Ok(serde_json::json!({"name": name, "type": column_type(kind)}))
                }

                ["column", "add", _, _, name, kind, "--required"] => Ok(serde_json::json!({
                    "name": name,
                    "type": column_type(kind),
                    "required": true
                })),

                _ => parse(&args[4..].join(" ")),
            };

            match column {
                Ok(value) => params["column"] = value,

                Err(error) => {
                    return format!("Data action failed: {}.\n> ", sentence(error.to_string()));
                }
            }
        }

        ["column", "remove", database, table, column] => {
            params["database"] = Value::String((*database).into());
            params["table"] = Value::String((*table).into());
            params["column_name"] = Value::String((*column).into());
        }

        ["table", _, database, table] => {
            params["database"] = Value::String((*database).into());
            params["table"] = Value::String((*table).into());
        }

        ["insert", database, table, ..] => {
            params["database"] = Value::String((*database).into());
            params["table"] = Value::String((*table).into());

            match parse(&args[3..].join(" ")) {
                Ok(value) => params["record"] = value,

                Err(error) => {
                    return format!("Data action failed: {}.\n> ", sentence(error.to_string()));
                }
            }
        }

        ["query", database, table] => {
            params["database"] = Value::String((*database).into());
            params["table"] = Value::String((*table).into());
        }

        ["query", database, table, ..] => {
            params["database"] = Value::String((*database).into());
            params["table"] = Value::String((*table).into());
            let after_id = args.last().and_then(|value| value.parse::<i64>().ok());
            let filter_end = if after_id.is_some() { args.len() - 1 } else { args.len() };

            match parse(&args[3..filter_end].join(" ")) {
                Ok(value) => params["filter"] = value,

                Err(error) => {
                    return format!("Data action failed: {}.\n> ", sentence(error.to_string()));
                }
            }

            if let Some(after_id) = after_id {
                params["after_id"] = Value::from(after_id);
            }
        }

        ["update", database, table, id, ..] => {
            params["database"] = Value::String((*database).into());
            params["table"] = Value::String((*table).into());
            params["id"] = match id.parse::<i64>() {
                Ok(value) => Value::from(value),
                Err(_) => return "Data record ID must be a positive integer.\n> ".into(),
            };

            match parse(&args[4..].join(" ")) {
                Ok(value) => params["record"] = value,

                Err(error) => {
                    return format!("Data action failed: {}.\n> ", sentence(error.to_string()));
                }
            }
        }

        ["delete", database, table, id] => {
            params["database"] = Value::String((*database).into());
            params["table"] = Value::String((*table).into());
            params["id"] = match id.parse::<i64>() {
                Ok(value) => Value::from(value),
                Err(_) => return "Data record ID must be a positive integer.\n> ".into(),
            };
        }

        _ => return "Unknown data command.\nRun /data help for usage.\n> ".into(),
    }

    match capability(home, "sqlite", "data", params, host).await {
        Ok(value) => {
            let rendered = format_data_output(&args, &value);
            let shown = rendered.chars().take(4_096).collect::<String>();

            if rendered.chars().count() > 4_096 {
                format!("{shown}\n[data output truncated]\n> ")
            } else {
                format!("{shown}\n> ")
            }
        }

        Err(error) => format!("Data action failed: {}.\n> ", sentence(error.to_string())),
    }
}

fn format_data_output(args: &[&str], value: &Value) -> String {
    match args {
        ["database", "list"] => {
            let Some(databases) = value["databases"].as_array() else {
                return value.to_string();
            };

            if databases.is_empty() {
                "No databases found.".into()
            } else {
                format!(
                    "Databases:\n{}",
                    format_data_tree_list(
                        &databases
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect::<Vec<_>>()
                    )
                )
            }
        }

        ["database", "create", database] => {
            if value["created"] == true {
                format!("Created database {database}.")
            } else {
                format!("Database {database} already exists.")
            }
        }

        ["database", "drop", database] => {
            if value["deleted"] == true {
                format!("Deleted database {database}.")
            } else {
                format!("Database {database} was not found.")
            }
        }

        ["table", "list", database] => {
            let Some(tables) = value["tables"].as_array() else {
                return value.to_string();
            };

            if tables.is_empty() {
                format!("No tables found in database {database}.")
            } else {
                format!(
                    "Tables in {database}:\n{}",
                    format_data_tree_list(
                        &tables
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect::<Vec<_>>()
                    )
                )
            }
        }

        ["table", "create", database, table, ..] => {
            let Some(columns) = value["columns"].as_array() else {
                return value.to_string();
            };

            if columns.is_empty() {
                format!(
                    "Created empty table {database}.{table}.\n\nAdd a column with:\n  /data column add {database} {table} NAME TYPE"
                )
            } else {
                format!("Created table {database}.{table}.")
            }
        }

        ["table", "describe", database, table] => {
            let Some(columns) = value["columns"].as_array() else {
                return value.to_string();
            };

            if columns.is_empty() {
                format!("Table {database}.{table} has no columns yet.")
            } else {
                format!(
                    "Columns in {database}.{table}:\n{}",
                    format_data_tree_list(
                        &columns.iter().map(format_data_column).collect::<Vec<_>>()
                    )
                )
            }
        }

        ["column", "add", database, table, ..] => {
            format!("Added column {} to {database}.{table}.", format_data_column(&value["column"]))
        }

        ["column", "remove", database, table, column] => {
            format!("Removed column {column} from {database}.{table}.")
        }

        ["table", "drop", database, table] => {
            if value["deleted"] == true {
                format!("Deleted table {database}.{table}.")
            } else {
                format!("Table {database}.{table} was not found.")
            }
        }

        ["insert", database, table, ..] => {
            format!("Inserted record #{} into {database}.{table}.", value["id"])
        }

        ["query", database, table, ..] => {
            let Some(items) = value["items"].as_array() else {
                return value.to_string();
            };

            if items.is_empty() {
                return format!("No records found in {database}.{table}.");
            }

            let records = items
                .iter()
                .map(|item| {
                    let details = item["record"]
                        .as_object()
                        .into_iter()
                        .flatten()
                        .map(|(name, value)| format!("{name}={}", format_data_value(value)))
                        .collect::<Vec<_>>();

                    (format!("#{}", item["id"]), details)
                })
                .collect::<Vec<_>>();

            let mut output = format!(
                "Records in {database}.{table}:\n{}\n\nShowing {} record(s).",
                format_tree(&records),
                items.len()
            );

            if value["truncated"] == true {
                output.push_str(&format!(" Continue after ID {}.", value["next_after"]));
            }

            output
        }

        ["update", database, table, id, ..] => {
            format!("Updated record #{id} in {database}.{table}.")
        }

        ["delete", database, table, id] => {
            if value["deleted"] == true {
                format!("Deleted record #{id} from {database}.{table}.")
            } else {
                format!("Record #{id} was not found in {database}.{table}.")
            }
        }

        _ => value.to_string(),
    }
}

fn format_data_tree_list(entries: &[String]) -> String {
    entries
        .iter()
        .enumerate()
        .map(|(index, entry)| format_tree_entry(entry, &[], index + 1 == entries.len()))
        .collect::<Vec<_>>()
        .join("\n")
}

fn format_data_column(value: &Value) -> String {
    let name = value["name"].as_str().unwrap_or("column");

    let kind = value["type"].as_str().unwrap_or("json");
    let required = if value["required"] == true { ", required" } else { "" };

    format!("{name} ({kind}{required})")
}

fn format_data_value(value: &Value) -> String {
    if let Some(value) = value.as_str() {
        return value.replace('\n', "\\n");
    }

    value.to_string()
}

fn data_help() -> &'static str {
    r#"Manage SQLite values and structured data for this TUI conversation.

Usage: /data <COMMAND>

Commands:
  database list                                  List databases
  database create <DB>                           Create a database
  database drop <DB>                             Delete a database and its tables

  value put KEY=VALUE                            Save a session-scoped text value
  value get KEY                                  Read a session-scoped value
  value delete KEY                               Delete a session-scoped value

  table list <DB>                                List tables in a database
  table create <DB> <TABLE>                      Create an empty table
  table describe <DB> <TABLE>                    Show table columns
  table drop <DB> <TABLE>                        Delete a table and its records

  column add <DB> <TABLE> <NAME> <TYPE>          Add a column
  column remove <DB> <TABLE> <COLUMN>            Remove a column

  insert <DB> <TABLE> <RECORD_JSON>              Insert a record
  query <DB> <TABLE> [FILTER_JSON] [AFTER_ID]    Query records
  update <DB> <TABLE> <ID> <CHANGES_JSON>        Update a record
  delete <DB> <TABLE> <ID>                       Delete a record

  help                                           Show this help

Options:
  -h, --help  Show this help

Notes:
  Run /data value help for key/value storage. Create a table without a schema,
  then add columns one at a time. JSON column definitions and table schemas are
  also accepted. Column types are text (also accepted as string), integer,
  real, boolean, and json. Use --required with column add to require a value on
  insert. Required columns can only be added before records exist.
  Each database supports 100 tables; each table supports 64 columns and 10,000
  records. Queries match exact values and return at most 20 records/128 KiB.
  Continue a truncated query with its next_after ID; use '{}' as the filter
  when paging without a field filter. Data is scoped to the active TUI session.
> "#
}

fn column_type(kind: &str) -> &str {
    if kind == "string" { "text" } else { kind }
}

pub(super) async fn memory_command<C, F>(
    home: String,
    session: String,
    command: &str,
    host: C,
) -> String
where
    C: Fn(String, String, Value) -> F + Copy,
    F: Future<Output = krabb_core::Result<Value>>,
{
    if command.is_empty() || command == "help" {
        return memory_help().into();
    }

    let local_scope = format!("tui:{session}");

    let result = if command == "list" || command.starts_with("list ") {
        match parse_memory_list(command) {
            Ok((page, record_type)) => {
                let mut params = serde_json::json!({
                    "page": page,
                    "scopes": ["global", local_scope, format!("provider:tui:{session}")]
                });

                if let Some(record_type) = record_type {
                    params["type"] = Value::String(record_type.into());
                }

                capability(home, "memory", "list", params, host)
                    .await
                    .map(|value| format_memories(&value))
            }

            Err(()) => Ok("Usage: /memory list [page] [--type global|session].\n> ".into()),
        }
    } else if let Some(value) = command.strip_prefix("remember ") {
        match value.split_once('=') {
            Some((key, value)) if !key.trim().is_empty() && !value.trim().is_empty() => capability(
                home,
                "memory",
                "remember",
                serde_json::json!({
                    "key": key.trim(),
                    "value": value.trim(),
                    "scope": local_scope,
                    "mode": "suggest",
                    "approved": true
                }),
                host,
            )
            .await
            .map(|_| "Memory saved for this session.\n> ".into()),

            _ => Ok("Usage: /memory remember KEY=VALUE\nRun /memory help for details.\n> ".into()),
        }
    } else if let Some(key) = command.strip_prefix("forget ") {
        if key.trim().is_empty() {
            Ok("Usage: /memory forget [global|session] KEY\nRun /memory help for details.\n> "
                .into())
        } else {
            let (requested_scope, key) = key
                .trim()
                .strip_prefix("global ")
                .map(|key| (Some("global"), key.trim()))
                .or_else(|| {
                    key.trim().strip_prefix("session ").map(|key| (Some("session"), key.trim()))
                })
                .unwrap_or((None, key.trim()));

            async {
                let legacy_scope = format!("provider:tui:{session}");
                let target_scopes = match requested_scope {
                    Some("global") => vec!["global".to_owned()],
                    Some("session") => vec![local_scope.clone(), legacy_scope.clone()],

                    _ => {
                        let mut found_session = false;
                        let mut found_global = false;

                        for scope in
                            [local_scope.clone(), legacy_scope.clone(), "global".to_owned()]
                        {
                            let recalled = capability(
                                home.clone(),
                                "memory",
                                "recall",
                                serde_json::json!({"key": key, "scope": scope}),
                                host,
                            )
                            .await?;

                            if !recalled["item"].is_null() {
                                if scope == "global" {
                                    found_global = true;
                                } else {
                                    found_session = true;
                                }
                            }
                        }

                        match (found_session, found_global) {
                            (true, true) => {
                                return Err(krabb_core::Error::Denied(
                                    "This key exists in global and session memory.\nChoose \
                                    `/memory forget global KEY` or `/memory forget session KEY`."
                                        .into(),
                                ));
                            }

                            (true, false) => vec![local_scope.clone(), legacy_scope.clone()],
                            (false, true) => vec!["global".into()],
                            (false, false) => return Ok(serde_json::json!({"deleted": false})),
                        }
                    }
                };

                let resolved_scope = if target_scopes.iter().any(|scope| scope == "global")
                    && target_scopes.len() == 1
                {
                    "global"
                } else {
                    "session"
                };

                let mut deleted = false;

                for scope in target_scopes {
                    let forgotten = capability(
                        home.clone(),
                        "memory",
                        "forget",
                        serde_json::json!({"key": key, "scope": scope}),
                        host,
                    )
                    .await?;
                    deleted |= forgotten["deleted"] == true;
                }

                Ok(serde_json::json!({"deleted": deleted, "scope": resolved_scope}))
            }
            .await
            .map(|value| {
                if value["deleted"] == true && value["scope"] == "global" {
                    "Global memory removed.\n> ".into()
                } else if value["deleted"] == true {
                    "Session memory removed.\n> ".into()
                } else {
                    "Memory was not found.\n> ".into()
                }
            })
        }
    } else {
        Ok("Unknown memory command.\nRun /memory help for usage.\n> ".into())
    };

    result.unwrap_or_else(|error| {
        format!("Memory action failed: {}.\n> ", sentence(error.to_string()))
    })
}

pub(super) fn memory_help() -> &'static str {
    r#"Manage memories for this session.

Commands:
  /memory help                               Show this help
  /memory list [PAGE] [options]              List memories
  /memory remember KEY=VALUE                 Save a memory for this session
  /memory forget KEY                         Remove a unique matching memory
  /memory forget global KEY                  Remove a global memory
  /memory forget session KEY                 Remove a session memory

Options:
  --type global|session                      Filter the list by memory type

Notes:
  List rows show their type. If a key exists in both scopes, specify global or
  session when forgetting it. Selecting /memory in the command picker shows
  this help.
> "#
}

pub(super) fn parse_memory_list(command: &str) -> Result<(usize, Option<&'static str>), ()> {
    let mut parts = command.split_whitespace();

    if parts.next() != Some("list") {
        return Err(());
    }

    let mut page = 1;
    let mut page_seen = false;
    let mut record_type = None;

    while let Some(part) = parts.next() {
        if part == "--type" {
            if record_type.is_some() {
                return Err(());
            }

            record_type = match parts.next() {
                Some("global") => Some("global"),
                Some("session") => Some("session"),
                _ => return Err(()),
            };
        } else if !page_seen {
            page = part.parse::<usize>().ok().filter(|page| *page > 0).ok_or(())?;
            page_seen = true;
        } else {
            return Err(());
        }
    }

    Ok((page, record_type))
}

pub(super) fn format_memories(value: &Value) -> String {
    let Some(items) = value["items"].as_array() else {
        return "Memory list returned an invalid response.\n> ".into();
    };

    let total = value["total"].as_u64().unwrap_or(items.len() as u64) as usize;

    if total == 0 || items.is_empty() {
        let page = value["page"].as_u64().unwrap_or(1);
        let pages = value["pages"].as_u64().unwrap_or(1);

        return format!("Memories | 0–0 of 0 | page {page}/{pages}:\nNo memories found.\n> ");
    }

    let page = value["page"].as_u64().unwrap_or(1) as usize;
    let pages =
        value["pages"].as_u64().unwrap_or(total.div_ceil(PLUGIN_LIST_PAGE_SIZE) as u64) as usize;

    let start = (page - 1) * PLUGIN_LIST_PAGE_SIZE;
    let end = (start + items.len()).min(total);
    let mut output = format!("Memories | {}–{} of {total} | page {page}/{pages}:", start + 1, end);

    for (index, item) in items.iter().enumerate() {
        let key = short(item["key"].as_str().unwrap_or("unknown"));
        let record_type = item["type"].as_str().unwrap_or("session");
        let value = short(item["value"].as_str().unwrap_or_default());
        let metadata = [format!("type: {record_type}"), value];

        output.push_str(&format!(
            "\n\n{}",
            format_tree_entry(&key, &metadata, index + 1 == items.len())
        ));
    }

    output.push_str("\n> ");
    output
}

pub(super) fn short(value: &str) -> String {
    let mut chars = value.chars();
    let mut short = chars.by_ref().take(120).collect::<String>();

    if chars.next().is_some() {
        short.push('…');
    }

    short
}
