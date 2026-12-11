#![forbid(unsafe_code)]

mod commands;
mod delivery;
mod scoped;
mod tables;

#[cfg(test)]
use krabb_log as _;

#[cfg(not(test))]
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use krabb_core::types::{Request, Response};
#[cfg(not(test))]
use krabb_core::{
    plugin::serve_with,
    types::{Capability, CommandSpec, Hello, Protocol},
};

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use commands::*;
use delivery::*;
use tables::*;

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

const LIMIT: i64 = 1_000;
const KEY_LIMIT: usize = 4 * 1024;
const VALUE_LIMIT: usize = 256 * 1024;
// Query JSON must fit the host's 256 KiB tool and model-message text budgets.
const QUERY_LIMIT: usize = 256 * 1024;
const RECORD_LIMIT: usize = QUERY_LIMIT - 1024;
const FRAME_HEADROOM: usize = 64 * 1024;
const DB_LIMIT: i64 = 32 * 1024 * 1024;

#[cfg(not(test))]
#[tokio::main]
async fn main() -> std::process::ExitCode {
    krabb_log::run_plugin("sqlite", plugin_main()).await
}

#[cfg(not(test))]
async fn plugin_main() -> krabb_core::Result<()> {
    let path = std::env::var_os("KRABB_DB")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("KRABB_HOME")
                .map(PathBuf::from)
                .map(|home| krabb_file::location(&home, "data/plugins/sqlite/krabb.db", "krabb.db"))
        })
        .ok_or_else(|| krabb_core::Error::Denied("KRABB_DB or KRABB_HOME is required.".into()))?;

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let db = Connection::open(&path)
        .map_err(|error| krabb_core::Error::Denied(format!("SQLite open failed: {error}.")))?;

    db.busy_timeout(std::time::Duration::from_secs(5)).map_err(|error| {
        krabb_core::Error::Denied(format!("SQLite busy timeout failed: {error}."))
    })?;

    private(&path)?;
    migrate(&db)?;
    private_sidecars(&path)?;

    let db = Arc::new(Mutex::new(db));

    serve_with(
        Hello {
            formats: vec![],
            protocol: Protocol::CURRENT,
            id: "sqlite".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            capabilities: vec![Capability::Store],
            commands: vec![CommandSpec {
                name: "data".into(),
                description: "Explore and manage structured SQLite data.".into(),
                interactive: false,
            }],
        },
        move |request| {
            let db = Arc::clone(&db);
            async move { store(&db, request) }
        },
    )
    .await
}

fn private(path: &std::path::Path) -> krabb_core::Result<()> {
    #[cfg(unix)]
    {
        let mut permissions = std::fs::metadata(path)?.permissions();
        permissions.set_mode(0o600);
        std::fs::set_permissions(path, permissions)?;
    }

    #[cfg(not(unix))]
    let _ = path;

    Ok(())
}

fn private_sidecars(path: &std::path::Path) -> krabb_core::Result<()> {
    for suffix in ["-wal", "-shm"] {
        let sidecar = std::path::PathBuf::from(format!("{}{}", path.display(), suffix));

        if sidecar.exists() {
            private(&sidecar)?;
        }
    }

    Ok(())
}

fn store(db: &Arc<Mutex<Connection>>, request: Request) -> krabb_core::Result<Option<Response>> {
    let (id, method, params) = match request {
        Request::Call { id, method, params, .. } => (id, method, params),
        Request::Note { .. } => return Ok(None),
    };

    if method == "scoped" {
        let workspace = params["workspace"]
            .as_str()
            .ok_or_else(|| denied("Scoped data requires a workspace."))?;

        if params["method"] != "data" {
            return Err(denied("Unsupported scoped data operation."));
        }

        let root = std::env::var_os("KRABB_HOME")
            .map(std::path::PathBuf::from)
            .ok_or_else(|| denied("KRABB_HOME is required for scoped data."))?;

        let directory = krabb_file::directory(
            &krabb_file::workspace_state(&root, std::path::Path::new(workspace))?,
            std::path::Path::new("records"),
        )?;

        let path = directory.join("data.db");

        for name in ["data.db", "data.db-wal", "data.db-shm", "data.db-journal"] {
            match std::fs::symlink_metadata(directory.join(name)) {
                Ok(metadata) if !metadata.is_file() || metadata.file_type().is_symlink() => {
                    return Err(denied("Scoped database paths must be regular files."));
                }

                Ok(_) => {}

                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }

        let mut connection = Connection::open(&path).map_err(|error| denied(error.to_string()))?;

        connection
            .busy_timeout(std::time::Duration::from_secs(5))
            .map_err(|error| denied(error.to_string()))?;

        private(&path)?;
        migrate(&connection)?;

        let scope = params["params"]["scope"]
            .as_str()
            .ok_or_else(|| denied("Scoped data requires a conversation scope."))?;

        scoped::inherit(
            &*db.lock().map_err(|_| denied("SQLite lock is poisoned."))?,
            &mut connection,
            scope,
        )?;

        let connection = Arc::new(Mutex::new(connection));
        let result = store(&connection, Request::call(id, "data", params["params"].clone()));

        private_sidecars(&path)?;
        return result;
    }

    let mut db =
        db.lock().map_err(|_| krabb_core::Error::Denied("SQLite lock is poisoned.".into()))?;

    let result = match method.as_str() {
        "command" if params["name"] == "data" => {
            let args = params["args"].as_array().cloned().unwrap_or_default();
            let mut args = args.iter().filter_map(serde_json::Value::as_str).collect::<Vec<_>>();
            let scope = if args.first() == Some(&"--scope") {
                if args.len() < 2 {
                    return Err(denied("`--scope` requires a scope name."));
                }

                let scope = args[1].to_owned();
                args.drain(..2);
                scope
            } else {
                "cli".to_owned()
            };

            if args.is_empty() || matches!(args.as_slice(), ["help"] | ["--help"] | ["-h"]) {
                return Ok(Some(Response::ok(id, serde_json::Value::String(data_help().into()))));
            }

            let request = data_command(&args)?;
            let mut request = request;
            request["scope"] = serde_json::json!(scope);
            data(&mut db, &request)?
        }

        "put" => {
            let key = key(&params, "put.key")?;
            let value = value(&params["value"], "put.value")?;
            db.execute(
                "INSERT INTO item(key, value, updated) VALUES(?1, ?2, ?3) ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated = excluded.updated",
                params![key, value, now()],
            )
            .map_err(|error| krabb_core::Error::Denied(format!("SQLite put failed: {error}.")))?;
            serde_json::json!({"ok": true})
        }

        "get" => {
            let key = key(&params, "get.key")?;
            let value = db
                .query_row("SELECT value FROM item WHERE key = ?1", params![key], |row| {
                    row.get::<_, String>(0)
                })
                .optional()
                .map_err(|error| {
                    krabb_core::Error::Denied(format!("SQLite get failed: {error}."))
                })?;

            match value {
                Some(value) => {
                    serde_json::json!({"found": true, "value": serde_json::from_str::<serde_json::Value>(&value)?})
                }

                None => serde_json::json!({"found": false}),
            }
        }

        "delete" => {
            let key = key(&params, "delete.key")?;
            let count =
                db.execute("DELETE FROM item WHERE key = ?1", params![key]).map_err(|error| {
                    krabb_core::Error::Denied(format!("SQLite delete failed: {error}."))
                })?;

            serde_json::json!({"deleted": count == 1})
        }

        "lease" => lease(&db, &params)?,
        "release" => release(&db, &params)?,
        "enqueue" => enqueue(&db, &params)?,
        "outbox" => outbox(&db, &params)?,
        "ack" => ack(&db, &params)?,
        "retry" => retry(&db, &params)?,
        "seen" => seen(&db, &params)?,
        "data" => data(&mut db, &params)?,

        // A backup copies the database file; folding the WAL into it first lets the file
        // stand alone. The host holds later calls until `resume`, so nothing writes meanwhile.
        "quiesce" => {
            let busy: i64 = db
                .query_row("PRAGMA wal_checkpoint(TRUNCATE);", [], |row| row.get(0))
                .map_err(|error| {
                    krabb_core::Error::Denied(format!("SQLite checkpoint failed: {error}."))
                })?;

            // A reader that kept the WAL busy leaves it partly folded, so the backup copies
            // this store while it runs instead.
            if busy != 0 {
                return Err(denied("SQLite is busy, so it could not pause for the backup."));
            }

            serde_json::json!({"ok": true})
        }

        "resume" => serde_json::json!({"ok": true}),
        _ => return Ok(None),
    };

    let response = Response::ok(id, result);

    if serde_json::to_vec(&response)?.len().saturating_add(1 + FRAME_HEADROOM)
        > krabb_core::jsonl::MAX
    {
        return Err(krabb_core::Error::Denied(
            "SQLite response exceeds the protocol frame limit.".into(),
        ));
    }

    Ok(Some(response))
}

fn migrate(db: &Connection) -> krabb_core::Result<()> {
    db.execute_batch(
        "PRAGMA journal_mode = WAL;
         CREATE TABLE IF NOT EXISTS schema_version (version INTEGER PRIMARY KEY, applied INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS item (key TEXT PRIMARY KEY, value TEXT NOT NULL, updated INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS lease (name TEXT PRIMARY KEY, owner TEXT NOT NULL, expires INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS outbox (id INTEGER PRIMARY KEY AUTOINCREMENT, dedupe TEXT NOT NULL UNIQUE, value TEXT NOT NULL, created INTEGER NOT NULL, attempts INTEGER NOT NULL DEFAULT 0);
         CREATE TABLE IF NOT EXISTS seen (key TEXT PRIMARY KEY, expires INTEGER NOT NULL);
         PRAGMA foreign_keys = ON;
         CREATE TABLE IF NOT EXISTS data_database (scope TEXT NOT NULL, name TEXT NOT NULL, created INTEGER NOT NULL, PRIMARY KEY(scope, name));
         CREATE TABLE IF NOT EXISTS data_table (scope TEXT NOT NULL, database_name TEXT NOT NULL, name TEXT NOT NULL, columns TEXT NOT NULL, created INTEGER NOT NULL, PRIMARY KEY(scope, database_name, name), FOREIGN KEY(scope, database_name) REFERENCES data_database(scope, name) ON DELETE CASCADE);
         CREATE TABLE IF NOT EXISTS data_record (id INTEGER PRIMARY KEY AUTOINCREMENT, scope TEXT NOT NULL, database_name TEXT NOT NULL, table_name TEXT NOT NULL, value TEXT NOT NULL, created INTEGER NOT NULL, updated INTEGER NOT NULL, FOREIGN KEY(scope, database_name, table_name) REFERENCES data_table(scope, database_name, name) ON DELETE CASCADE);
         CREATE INDEX IF NOT EXISTS data_record_scope_table ON data_record(scope, database_name, table_name, id);
         INSERT OR IGNORE INTO schema_version(version, applied) VALUES(1, strftime('%s', 'now'));
         INSERT OR IGNORE INTO schema_version(version, applied) VALUES(2, strftime('%s', 'now'));",
    )
        .map_err(|error| krabb_core::Error::Denied(format!("SQLite migration failed: {error}.")))?;

    let page_size =
        db.query_row("PRAGMA page_size;", [], |row| row.get::<_, i64>(0)).map_err(|error| {
            krabb_core::Error::Denied(format!("SQLite size limit failed: {error}."))
        })?;

    let page_count =
        db.query_row("PRAGMA page_count;", [], |row| row.get::<_, i64>(0)).map_err(|error| {
            krabb_core::Error::Denied(format!("SQLite size limit failed: {error}."))
        })?;

    let max_pages = DB_LIMIT / page_size.max(1);

    if page_count > max_pages {
        return Err(krabb_core::Error::Denied("SQLite database exceeds the size limit.".into()));
    }

    db.query_row(&format!("PRAGMA max_page_count = {max_pages};"), [], |row| row.get::<_, i64>(0))
        .map_err(|error| {
            krabb_core::Error::Denied(format!("SQLite size limit failed: {error}."))
        })?;

    let mut columns = db
        .prepare("PRAGMA table_info(item)")
        .map_err(|error| krabb_core::Error::Denied(format!("SQLite migration failed: {error}.")))?;

    let has_updated = columns
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|error| krabb_core::Error::Denied(format!("SQLite migration failed: {error}.")))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|error| krabb_core::Error::Denied(format!("SQLite migration failed: {error}.")))?
        .iter()
        .any(|name| name == "updated");

    if !has_updated {
        db.execute_batch("ALTER TABLE item ADD COLUMN updated INTEGER NOT NULL DEFAULT 0;")
            .map_err(|error| {
                krabb_core::Error::Denied(format!("SQLite migration failed: {error}."))
            })?;
    }

    Ok(())
}

fn record_visible(params: &serde_json::Value, scope: &str) -> bool {
    let matches = |key: &str| {
        params[key].as_array().into_iter().flatten().filter_map(serde_json::Value::as_str).any(
            |value| {
                value.strip_suffix('*').map_or(value == scope, |prefix| scope.starts_with(prefix))
            },
        )
    };

    (params["scope"] == scope || matches("visibility")) && !matches("excluded")
}

fn denied(message: impl Into<String>) -> krabb_core::Error {
    krabb_core::Error::Denied(message.into())
}

fn key<'a>(params: &'a serde_json::Value, label: &str) -> krabb_core::Result<&'a str> {
    let key = params["key"]
        .as_str()
        .ok_or_else(|| krabb_core::Error::Denied(format!("{label} is required.")))?;

    if key.trim().is_empty() {
        return Err(krabb_core::Error::Denied(format!("{label} cannot be empty.")));
    }

    if key.len() > KEY_LIMIT {
        return Err(krabb_core::Error::Denied(format!("{label} exceeds the size limit.")));
    }

    Ok(key)
}

fn value(value: &serde_json::Value, label: &str) -> krabb_core::Result<String> {
    let value = serde_json::to_string(value)?;

    if value.len() > VALUE_LIMIT {
        return Err(krabb_core::Error::Denied(format!("{label} exceeds the size limit.")));
    }

    Ok(value)
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |value| value.as_secs() as i64)
}

#[cfg(test)]
// Some fixtures here serve only Unix tests.
#[cfg_attr(not(unix), allow(unused_imports, dead_code))]
mod tests;

#[cfg(test)]
mod isolation;
