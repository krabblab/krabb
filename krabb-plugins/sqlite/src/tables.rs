//! Runs scoped data-table operations and validates their columns, records, and filters.

use super::*;

pub(super) fn data(
    db: &mut Connection,
    params: &serde_json::Value,
) -> krabb_core::Result<serde_json::Value> {
    if let Some(source) = params.get("source") {
        let source = source.as_str().ok_or_else(|| denied("Invalid record source."))?;
        let operation = params["operation"].as_str().unwrap_or_default();

        if !matches!(operation, "list_databases" | "list_tables" | "describe_table" | "query")
            || !record_visible(params, source)
        {
            return Err(denied("Record source is not authorized for this operation."));
        }

        let mut selected = params.clone();

        selected.as_object_mut().unwrap().remove("source");
        selected["scope"] = serde_json::json!(source);
        return data(db, &selected);
    }

    let scope = params["scope"]
        .as_str()
        .filter(|scope| {
            !scope.trim().is_empty() && scope.len() <= 256 && !scope.chars().any(char::is_control)
        })
        .ok_or_else(|| denied("data.scope is required and must be at most 256 characters."))?;

    let operation =
        params["operation"].as_str().ok_or_else(|| denied("data.operation is required."))?;

    let database = optional_label(params, "database", "default", "data.database", 64)?;

    let table = if matches!(
        operation,
        "create_table"
            | "describe_table"
            | "add_column"
            | "drop_column"
            | "drop_table"
            | "insert"
            | "query"
            | "update"
            | "delete"
    ) {
        optional_label(params, "table", "", "data.table", 64)?
    } else {
        ""
    };

    let transaction = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|error| denied(format!("SQLite data transaction failed: {error}.")))?;

    let result = match operation {
        "create_database" => {
            let count: i64 = transaction
                .query_row(
                    "SELECT COUNT(*) FROM data_database WHERE scope = ?1",
                    params![scope],
                    |row| row.get(0),
                )
                .map_err(|error| denied(format!("SQLite database count failed: {error}.")))?;
            let exists: bool = transaction
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM data_database WHERE scope = ?1 AND name = ?2)",
                    params![scope, database],
                    |row| row.get(0),
                )
                .map_err(|error| denied(format!("SQLite database lookup failed: {error}.")))?;

            if !exists && count >= 100 {
                return Err(denied("A scope can contain at most 100 databases."));
            }

            transaction
                .execute(
                    "INSERT INTO data_database(scope, name, created) VALUES(?1, ?2, ?3) ON CONFLICT(scope, name) DO NOTHING",
                    params![scope, database, now()],
                )
                .map_err(|error| denied(format!("SQLite create database failed: {error}.")))?;
            serde_json::json!({"database": database, "created": !exists})
        }

        "list_databases" => {
            let mut statement = transaction
                .prepare("SELECT name FROM data_database WHERE scope = ?1 ORDER BY name LIMIT 100")
                .map_err(|error| denied(format!("SQLite list databases failed: {error}.")))?;
            let items = statement
                .query_map(params![scope], |row| row.get::<_, String>(0))
                .map_err(|error| denied(format!("SQLite list databases failed: {error}.")))?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|error| denied(format!("SQLite list databases failed: {error}.")))?;
            let mut visible = transaction
                .prepare("SELECT scope, name FROM data_database ORDER BY scope, name LIMIT 1000")
                .map_err(|error| denied(error.to_string()))?;
            let sources = visible
                .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
                .map_err(|error| denied(error.to_string()))?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|error| denied(error.to_string()))?
                .into_iter()
                .filter(|(source, _)| record_visible(params, source))
                .map(|(source, database)| serde_json::json!({"source":source,"database":database}))
                .collect::<Vec<_>>();
            serde_json::json!({"databases": items, "sources":sources})
        }

        "drop_database" => {
            let count = transaction
                .execute(
                    "DELETE FROM data_database WHERE scope = ?1 AND name = ?2",
                    params![scope, database],
                )
                .map_err(|error| denied(format!("SQLite drop database failed: {error}.")))?;
            serde_json::json!({"deleted": count == 1})
        }

        "create_table" => {
            let empty_columns = serde_json::json!([]);
            let columns = validate_columns(params.get("columns").unwrap_or(&empty_columns))?;
            let database_exists: bool = transaction
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM data_database WHERE scope = ?1 AND name = ?2)",
                    params![scope, database],
                    |row| row.get(0),
                )
                .map_err(|error| denied(format!("SQLite database lookup failed: {error}.")))?;

            if !database_exists {
                let count: i64 = transaction
                    .query_row(
                        "SELECT COUNT(*) FROM data_database WHERE scope = ?1",
                        params![scope],
                        |row| row.get(0),
                    )
                    .map_err(|error| denied(format!("SQLite database count failed: {error}.")))?;

                if count >= 100 {
                    return Err(denied("A scope can contain at most 100 databases."));
                }
            }

            let count: i64 = transaction
                .query_row(
                    "SELECT COUNT(*) FROM data_table WHERE scope = ?1 AND database_name = ?2",
                    params![scope, database],
                    |row| row.get(0),
                )
                .map_err(|error| denied(format!("SQLite table count failed: {error}.")))?;

            if count >= 100 {
                return Err(denied("A database can contain at most 100 tables."));
            }

            transaction
                .execute(
                    "INSERT INTO data_database(scope, name, created) VALUES(?1, ?2, ?3) ON CONFLICT(scope, name) DO NOTHING",
                    params![scope, database, now()],
                )
                .map_err(|error| denied(format!("SQLite create database failed: {error}.")))?;
            transaction
                .execute(
                    "INSERT INTO data_table(scope, database_name, name, columns, created) VALUES(?1, ?2, ?3, ?4, ?5)",
                    params![scope, database, table, serde_json::to_string(&columns)?, now()],
                )
                .map_err(|error| denied(format!("SQLite create table failed: {error}.")))?;
            serde_json::json!({"database": database, "table": table, "columns": columns})
        }

        "list_tables" => {
            let mut statement = transaction
                .prepare("SELECT name FROM data_table WHERE scope = ?1 AND database_name = ?2 ORDER BY name LIMIT 100")
                .map_err(|error| denied(format!("SQLite list tables failed: {error}.")))?;
            let items = statement
                .query_map(params![scope, database], |row| row.get::<_, String>(0))
                .map_err(|error| denied(format!("SQLite list tables failed: {error}.")))?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|error| denied(format!("SQLite list tables failed: {error}.")))?;
            serde_json::json!({"database": database, "tables": items})
        }

        "describe_table" => {
            let columns = table_columns(&transaction, scope, database, table)?;
            serde_json::json!({"database": database, "table": table, "columns": columns})
        }

        "add_column" => {
            let mut columns = table_columns(&transaction, scope, database, table)?;
            let new_column = validate_columns(&serde_json::json!([params["column"]]))?
                .pop()
                .ok_or_else(|| denied("data.column is required."))?;

            if new_column.required {
                let records: i64 = transaction
                    .query_row(
                        "SELECT COUNT(*) FROM data_record WHERE scope = ?1 AND database_name = ?2 AND table_name = ?3",
                        params![scope, database, table],
                        |row| row.get(0),
                    )
                    .map_err(|error| denied(format!("SQLite record count failed: {error}.")))?;

                if records > 0 {
                    return Err(denied(
                        "A required column can only be added before records exist.",
                    ));
                }
            }

            if columns.len() >= 64 || columns.iter().any(|column| column.name == new_column.name) {
                return Err(denied(
                    "The column already exists or the table has reached its 64-column limit.",
                ));
            }

            columns.push(new_column.clone());
            transaction
                .execute(
                    "UPDATE data_table SET columns = ?1 WHERE scope = ?2 AND database_name = ?3 AND name = ?4",
                    params![serde_json::to_string(&columns)?, scope, database, table],
                )
                .map_err(|error| denied(format!("SQLite add column failed: {error}.")))?;
            serde_json::json!({"database": database, "table": table, "column": new_column})
        }

        "drop_column" => {
            let column_name = params["column_name"]
                .as_str()
                .filter(|name| valid_identifier(name))
                .ok_or_else(|| denied("data.column_name must be a valid column name."))?;
            let mut columns = table_columns(&transaction, scope, database, table)?;

            let Some(index) = columns.iter().position(|column| column.name == column_name) else {
                return Err(denied("data.column_name was not found."));
            };

            columns.remove(index);
            let mut statement = transaction
                .prepare("SELECT id, value FROM data_record WHERE scope = ?1 AND database_name = ?2 AND table_name = ?3")
                .map_err(|error| denied(format!("SQLite drop column failed: {error}.")))?;
            let rows = statement
                .query_map(params![scope, database, table], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(|error| denied(format!("SQLite drop column failed: {error}.")))?;
            let mut records = Vec::new();

            for row in rows {
                let (id, value) =
                    row.map_err(|error| denied(format!("SQLite drop column failed: {error}.")))?;
                let mut value = serde_json::from_str::<serde_json::Value>(&value)?;

                if let Some(object) = value.as_object_mut() {
                    object.remove(column_name);
                }

                records.push((id, serde_json::to_string(&value)?));
            }

            drop(statement);
            let records_updated = records.len();

            for (id, value) in records {
                transaction
                    .execute(
                        "UPDATE data_record SET value = ?1, updated = ?2 WHERE id = ?3 AND scope = ?4 AND database_name = ?5 AND table_name = ?6",
                        params![value, now(), id, scope, database, table],
                    )
                    .map_err(|error| denied(format!("SQLite drop column failed: {error}.")))?;
            }

            transaction
                .execute(
                    "UPDATE data_table SET columns = ?1 WHERE scope = ?2 AND database_name = ?3 AND name = ?4",
                    params![serde_json::to_string(&columns)?, scope, database, table],
                )
                .map_err(|error| denied(format!("SQLite drop column failed: {error}.")))?;
            serde_json::json!({"database": database, "table": table, "column": column_name, "records_updated": records_updated})
        }

        "drop_table" => {
            let count = transaction
                .execute(
                    "DELETE FROM data_table WHERE scope = ?1 AND database_name = ?2 AND name = ?3",
                    params![scope, database, table],
                )
                .map_err(|error| denied(format!("SQLite drop table failed: {error}.")))?;
            serde_json::json!({"deleted": count == 1})
        }

        "insert" => {
            let columns = table_columns(&transaction, scope, database, table)?;
            let record = validate_record(&params["record"], &columns)?;
            let value = serde_json::to_string(&record)?;

            if value.len() > RECORD_LIMIT {
                return Err(denied("data.record exceeds the size limit."));
            }

            let count: i64 = transaction
                .query_row(
                    "SELECT COUNT(*) FROM data_record WHERE scope = ?1 AND database_name = ?2 AND table_name = ?3",
                    params![scope, database, table],
                    |row| row.get(0),
                )
                .map_err(|error| denied(format!("SQLite record count failed: {error}.")))?;

            if count >= 10_000 {
                return Err(denied("SQLite table is full, and no record was discarded."));
            }

            transaction
                .execute(
                    "INSERT INTO data_record(scope, database_name, table_name, value, created, updated) VALUES(?1, ?2, ?3, ?4, ?5, ?5)",
                    params![scope, database, table, value, now()],
                )
                .map_err(|error| denied(format!("SQLite insert failed: {error}.")))?;
            serde_json::json!({"id": transaction.last_insert_rowid(), "record": record})
        }

        "query" => {
            let columns = table_columns(&transaction, scope, database, table)?;
            let filter = validate_filter(
                &params.get("filter").cloned().unwrap_or_else(|| serde_json::json!({})),
                &columns,
            )?;
            let limit = params["limit"].as_u64().unwrap_or(20).clamp(1, 20) as i64;
            let after_id = match params.get("after_id") {
                Some(value) => Some(
                    value
                        .as_i64()
                        .filter(|id| *id > 0)
                        .ok_or_else(|| denied("data.after_id must be a positive integer."))?,
                ),
                None => None,
            };

            let mut statement = transaction
                .prepare("SELECT id, value FROM data_record WHERE scope = ?1 AND database_name = ?2 AND table_name = ?3 AND (?4 IS NULL OR id > ?4) ORDER BY id LIMIT 10000")
                .map_err(|error| denied(format!("SQLite query failed: {error}.")))?;
            let rows = statement
                .query_map(params![scope, database, table, after_id], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(|error| denied(format!("SQLite query failed: {error}.")))?;
            let mut items = Vec::new();
            let mut result_size = 256;
            let mut truncated = false;
            let mut next_after = None;

            for row in rows {
                let (id, value) =
                    row.map_err(|error| denied(format!("SQLite query failed: {error}.")))?;
                let value = serde_json::from_str::<serde_json::Value>(&value)?;

                if filter.as_object().is_some_and(|filter| {
                    filter.iter().all(|(key, expected)| value[key] == *expected)
                }) {
                    let item = serde_json::json!({"id": id, "record": value});
                    let item_size = serde_json::to_vec(&item)?.len() + 1;

                    if items.len() == limit as usize || result_size + item_size > QUERY_LIMIT {
                        if items.is_empty() {
                            return Err(denied(
                                "Stored record exceeds the query size limit, so reduce it with data update.",
                            ));
                        }

                        truncated = true;
                        break;
                    }

                    result_size += item_size;
                    next_after = Some(id);
                    items.push(item);
                }
            }

            serde_json::json!({
                "items": items,
                "limit": limit,
                "truncated": truncated,
                "next_after": if truncated { next_after } else { None },
            })
        }

        "update" => {
            let id = record_id(params)?;
            let columns = table_columns(&transaction, scope, database, table)?;
            let existing = transaction
                .query_row(
                    "SELECT value FROM data_record WHERE scope = ?1 AND database_name = ?2 AND table_name = ?3 AND id = ?4",
                    params![scope, database, table, id],
                    |row| row.get::<_, String>(0),
                )
                .optional()
                .map_err(|error| denied(format!("SQLite update lookup failed: {error}.")))?
                .ok_or_else(|| denied("data record was not found."))?;
            let mut record = serde_json::from_str::<serde_json::Value>(&existing)?;
            let changes = params["record"]
                .as_object()
                .ok_or_else(|| denied("data.record must be an object."))?;
            let target =
                record.as_object_mut().ok_or_else(|| denied("Stored record is invalid."))?;

            for (key, value) in changes {
                target.insert(key.clone(), value.clone());
            }

            let record = validate_record(&record, &columns)?;
            let value = serde_json::to_string(&record)?;

            if value.len() > RECORD_LIMIT {
                return Err(denied("data.record exceeds the size limit."));
            }

            transaction
                .execute(
                    "UPDATE data_record SET value = ?1, updated = ?2 WHERE scope = ?3 AND database_name = ?4 AND table_name = ?5 AND id = ?6",
                    params![value, now(), scope, database, table, id],
                )
                .map_err(|error| denied(format!("SQLite update failed: {error}.")))?;
            serde_json::json!({"id": id, "record": record})
        }

        "delete" => {
            let id = record_id(params)?;
            let count = transaction
                .execute(
                    "DELETE FROM data_record WHERE scope = ?1 AND database_name = ?2 AND table_name = ?3 AND id = ?4",
                    params![scope, database, table, id],
                )
                .map_err(|error| denied(format!("SQLite delete failed: {error}.")))?;
            serde_json::json!({"deleted": count == 1})
        }

        _ => return Err(denied("Unknown data operation.")),
    };

    transaction.commit().map_err(|error| denied(format!("SQLite data commit failed: {error}.")))?;
    Ok(result)
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DataColumn {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    required: bool,
}

pub(super) fn validate_columns(value: &serde_json::Value) -> krabb_core::Result<Vec<DataColumn>> {
    let columns = value.as_array().ok_or_else(|| denied("data.columns must be an array."))?;

    if columns.len() > 64 {
        return Err(denied("data.columns must contain at most 64 columns."));
    }

    let columns = columns
        .iter()
        .map(|value| {
            serde_json::from_value::<DataColumn>(value.clone()).map_err(|_| {
                denied("Each data column needs name, type, and optional required fields.")
            })
        })
        .collect::<krabb_core::Result<Vec<_>>>()?;

    let mut names = std::collections::BTreeSet::new();

    for column in &columns {
        if !valid_identifier(&column.name) || !names.insert(column.name.clone()) {
            return Err(denied(
                "Column names must be unique identifiers using letters, numbers, and underscores.",
            ));
        }

        if !matches!(column.kind.as_str(), "text" | "integer" | "real" | "boolean" | "json") {
            return Err(denied("Column types must be text, integer, real, boolean, or json."));
        }
    }

    Ok(columns)
}

pub(super) fn validate_record(
    value: &serde_json::Value,
    columns: &[DataColumn],
) -> krabb_core::Result<serde_json::Value> {
    if columns.is_empty() {
        return Err(denied("Add at least one column before inserting records."));
    }

    let record = value.as_object().ok_or_else(|| denied("data.record must be an object."))?;

    for key in record.keys() {
        if !columns.iter().any(|column| column.name == *key) {
            return Err(denied("data.record contains a field not declared by the table."));
        }
    }

    for column in columns {
        let Some(value) = record.get(&column.name) else {
            if column.required {
                return Err(denied(format!("data.record.{} is required.", column.name)));
            }

            continue;
        };

        let valid = match column.kind.as_str() {
            "text" => value.is_string(),
            "integer" => value.as_i64().is_some() || value.as_u64().is_some(),
            "real" => value.as_f64().is_some(),
            "boolean" => value.is_boolean(),
            "json" => true,
            _ => false,
        };

        if !valid {
            return Err(denied(format!(
                "data.record.{} must have type {}.",
                column.name, column.kind
            )));
        }
    }

    Ok(value.clone())
}

pub(super) fn validate_filter(
    value: &serde_json::Value,
    columns: &[DataColumn],
) -> krabb_core::Result<serde_json::Value> {
    let filter = value.as_object().ok_or_else(|| denied("data.filter must be an object."))?;

    for (name, value) in filter {
        let column = columns
            .iter()
            .find(|column| column.name == *name)
            .ok_or_else(|| denied("data.filter contains a field not declared by the table."))?;

        let valid = match column.kind.as_str() {
            "text" => value.is_string(),
            "integer" => value.as_i64().is_some() || value.as_u64().is_some(),
            "real" => value.as_f64().is_some(),
            "boolean" => value.is_boolean(),
            "json" => true,
            _ => false,
        };

        if !valid {
            return Err(denied(format!("data.filter.{name} must have type {}.", column.kind)));
        }
    }

    Ok(value.clone())
}

pub(super) fn table_columns(
    db: &Connection,
    scope: &str,
    database: &str,
    table: &str,
) -> krabb_core::Result<Vec<DataColumn>> {
    db.query_row(
        "SELECT columns FROM data_table WHERE scope = ?1 AND database_name = ?2 AND name = ?3",
        params![scope, database, table],
        |row| row.get::<_, String>(0),
    )
    .optional()
    .map_err(|error| denied(format!("SQLite table lookup failed: {error}.")))?
    .ok_or_else(|| denied("data table was not found."))
    .and_then(|value| serde_json::from_str(&value).map_err(Into::into))
}

pub(super) fn record_id(params: &serde_json::Value) -> krabb_core::Result<i64> {
    params["id"]
        .as_i64()
        .filter(|value| *value > 0)
        .ok_or_else(|| denied("data.id must be a positive integer."))
}

pub(super) fn optional_label<'a>(
    params: &'a serde_json::Value,
    key: &str,
    default: &'a str,
    label: &str,
    limit: usize,
) -> krabb_core::Result<&'a str> {
    match params.get(key).and_then(serde_json::Value::as_str) {
        Some(value)
            if !value.trim().is_empty() && value.len() <= limit && valid_identifier(value) =>
        {
            Ok(value)
        }

        Some(_) => Err(denied(format!("{label} must be a valid identifier."))),
        None if default.is_empty() => Err(denied(format!("{label} is required."))),
        None => Ok(default),
    }
}

pub(super) fn valid_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.as_bytes()[0].is_ascii_alphabetic()
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}
