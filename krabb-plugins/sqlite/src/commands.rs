//! Parses the data command line into a data request and holds its help text.

use super::*;

pub(super) fn data_command(args: &[&str]) -> krabb_core::Result<serde_json::Value> {
    let operation = match args {
        ["database", "list"] => "list_databases",
        ["database", "create", _] => "create_database",
        ["database", "drop", _] => "drop_database",
        ["table", "list", _] => "list_tables",
        ["table", "create", _, _] | ["table", "create", _, _, _] => "create_table",
        ["table", "describe", _, _] => "describe_table",
        ["column", "add", _, _, ..] => "add_column",
        ["column", "remove", _, _, _] => "drop_column",
        ["table", "drop", _, _] => "drop_table",
        ["insert", _, _, _] => "insert",
        ["query", _, _] | ["query", _, _, _] | ["query", _, _, _, _] => "query",
        ["update", _, _, _, _] => "update",
        ["delete", _, _, _] => "delete",
        _ => return Err(denied("Run `krabb data help` for structured data commands.")),
    };

    let mut request = serde_json::json!({"operation": operation});

    match args {
        ["database", "list"] => {}
        ["database", _, database] => request["database"] = serde_json::json!(database),
        ["table", "list", database] => request["database"] = serde_json::json!(database),

        ["table", "create", database, table] => {
            request["database"] = serde_json::json!(database);
            request["table"] = serde_json::json!(table);
            request["columns"] = serde_json::json!([]);
        }

        ["table", "create", database, table, columns] => {
            request["database"] = serde_json::json!(database);
            request["table"] = serde_json::json!(table);
            request["columns"] = parse_json_arg(columns, "columns")?;
        }

        ["column", "add", database, table, column] => {
            request["database"] = serde_json::json!(database);
            request["table"] = serde_json::json!(table);
            request["column"] = parse_json_arg(column, "column")?;
        }

        ["column", "add", database, table, name, kind] => {
            request["database"] = serde_json::json!(database);
            request["table"] = serde_json::json!(table);
            request["column"] = serde_json::json!({"name": name, "type": column_type(kind)});
        }

        ["column", "add", database, table, name, kind, "--required"] => {
            request["database"] = serde_json::json!(database);
            request["table"] = serde_json::json!(table);

            request["column"] = serde_json::json!({
                "name": name, "type": column_type(kind), "required": true
            });
        }

        ["column", "remove", database, table, column] => {
            request["database"] = serde_json::json!(database);
            request["table"] = serde_json::json!(table);
            request["column_name"] = serde_json::json!(column);
        }

        ["table", _, database, table] => {
            request["database"] = serde_json::json!(database);
            request["table"] = serde_json::json!(table);
        }

        ["insert", database, table, record] => {
            request["database"] = serde_json::json!(database);
            request["table"] = serde_json::json!(table);
            request["record"] = parse_json_arg(record, "record")?;
        }

        ["query", database, table] => {
            request["database"] = serde_json::json!(database);
            request["table"] = serde_json::json!(table);
        }

        ["query", database, table, filter] => {
            request["database"] = serde_json::json!(database);
            request["table"] = serde_json::json!(table);
            request["filter"] = parse_json_arg(filter, "filter")?;
        }

        ["query", database, table, filter, after_id] => {
            request["database"] = serde_json::json!(database);
            request["table"] = serde_json::json!(table);
            request["filter"] = parse_json_arg(filter, "filter")?;

            request["after_id"] = serde_json::json!(
                after_id
                    .parse::<i64>()
                    .map_err(|_| denied("after ID must be a positive integer."))?
            );
        }

        ["update", database, table, id, record] => {
            request["database"] = serde_json::json!(database);
            request["table"] = serde_json::json!(table);

            request["id"] = serde_json::json!(
                id.parse::<i64>().map_err(|_| denied("record ID must be a positive integer."))?
            );

            request["record"] = parse_json_arg(record, "record")?;
        }

        ["delete", database, table, id] => {
            request["database"] = serde_json::json!(database);
            request["table"] = serde_json::json!(table);

            request["id"] = serde_json::json!(
                id.parse::<i64>().map_err(|_| denied("record ID must be a positive integer."))?
            );
        }

        _ => return Err(denied("Run `krabb data help` for structured data commands.")),
    }

    Ok(request)
}

pub(super) fn parse_json_arg(value: &str, label: &str) -> krabb_core::Result<serde_json::Value> {
    serde_json::from_str(value).map_err(|_| denied(format!("{label} must be valid JSON.")))
}

pub(super) fn column_type(kind: &str) -> &str {
    if kind == "string" { "text" } else { kind }
}

pub(super) fn data_help() -> &'static str {
    r#"Manage structured data through Krabb's SQLite store.

Usage: krabb data [--scope NAME] <COMMAND>

Commands:
  database list                                  List databases.
  database create <DB>                           Create a database.
  database drop <DB>                             Delete a database and its tables.

  table list <DB>                                List tables in a database.
  table create <DB> <TABLE>                      Create an empty table.
  table describe <DB> <TABLE>                    Show table columns.
  table drop <DB> <TABLE>                        Delete a table and its records.

  column add <DB> <TABLE> <NAME> <TYPE>          Add a column.
  column remove <DB> <TABLE> <COLUMN>            Remove a column.

  insert <DB> <TABLE> <RECORD_JSON>              Insert a record.
  query <DB> <TABLE> [FILTER_JSON] [AFTER_ID]    Query records.
  update <DB> <TABLE> <ID> <CHANGES_JSON>        Update a record.
  delete <DB> <TABLE> <ID>                       Delete a record.

  help                                           Show this help.

Options:
  --scope <NAME>  Use a data scope (default: cli).
  -h, --help      Print help.

Notes:
  Use table create without a schema, then add columns one at a time. You can
  also pass a JSON column definition to column add or a JSON array to table
  create. Column types are text (also accepted as string), integer, real,
  boolean, and json. Quote JSON arguments for your shell. Use --required with
  column add to require a value on insert. Required columns can only be added
  before records exist.
  Databases are logical collections inside the configured SQLite file. Each
  scope supports 100 databases, each database supports 100 tables, and each
  table supports 64 columns and 10,000 records.
  Queries match exact field values and return at most 20 records/128 KiB. To
  continue a truncated query, pass its next_after ID as AFTER_ID after the
  filter. Use '{}' as FILTER_JSON when paging without a filter.
  CLI data uses the local cli scope by default. Agent and TUI data use the
  current conversation scope; pass --scope NAME to inspect another scope."#
}
