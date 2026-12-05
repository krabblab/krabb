//! A diagnostic bundle: one bounded, redacted JSON document that describes an installation for
//! troubleshooting, without conversations, workspace or media files, or credentials.

#[cfg(test)]
mod tests;

use std::{
    fs,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

use serde_json::{Value, json};

use crate::{PluginError, state};

type Error = PluginError;

const FORMAT: &str = "krabb.bundle.v1";

/// The largest bundle Krabb writes, so it can be attached to an issue or a message.
pub(crate) const LIMIT: usize = 10 * 1024 * 1024;

/// How much of the end of each log file a bundle starts from, before it trims to `LIMIT`.
const TAIL: u64 = 2 * 1024 * 1024;

/// The configuration values a bundle shows as they are; others show only that they are set,
/// since names, IDs, and addresses can identify people.
const SHOWN: &[&str] = &["provider", "model", "update", "approval", "shell", "tools", "preset"];

/// Writes the bundle for ROOT's home to PATH, and returns what it holds.
pub(crate) async fn write(root: &Path, path: &Path) -> Result<Value, Error> {
    if path.exists() {
        return Err(
            format!("{} already exists, so the bundle did not start.", path.display()).into()
        );
    }

    let runtime = crate::control_at("plugin.active", json!({}), root).await.ok().flatten();
    let mut bundle = collect(root, runtime.as_ref())?;
    let text = fit(&mut bundle)?;

    krabb_file::save(path, text.as_bytes())?;
    krabb_file::private(path)?;

    Ok(json!({"path": path, "bytes": text.len(), "health": bundle["health"]}))
}

/// Everything a bundle holds for ROOT, with RUNTIME as the daemon reports it when it runs.
pub(crate) fn collect(root: &Path, runtime: Option<&Value>) -> Result<Value, Error> {
    let store = crate::sessions_at(root).unwrap_or_default();
    let local = crate::doctor::report(root);

    Ok(json!({
        "format": FORMAT,
        "created": jiff::Timestamp::now().to_string(),
        "version": crate::version_label(),
        "system": {"os": std::env::consts::OS, "arch": std::env::consts::ARCH},
        "folders": private(&crate::home::folders(root)),
        "health": health(local.as_ref().ok(), runtime),
        "doctor": local.as_ref().map_or_else(|error| json!({"error": redact(&error.to_string())}), Clone::clone),
        "config": config(root),
        "plugins": plugins(root),
        "runtime": runtime.map_or_else(|| json!({"running": false}), |runtime| {
            json!({"running": true, "active": runtime["items"], "failures": runtime["failures"],
                "missing": runtime["missing"], "build": runtime["build"]})
        }),
        "tasks": tasks(&store),
        "deliveries": deliveries(&store),
        "logs": logs(root),
    }))
}

/// The overall state: healthy only when the local checks pass and the daemon, when it runs,
/// started every plugin; otherwise each reason that keeps it from being healthy.
fn health(local: Option<&Value>, runtime: Option<&Value>) -> Value {
    let mut reasons = Vec::new();

    match local {
        Some(local) if local["health"]["status"] == "healthy" => {}
        Some(_) => reasons.push("The local installation needs `krabb doctor --fix`.".to_owned()),
        None => reasons.push("The local checks could not run.".to_owned()),
    }

    match runtime {
        None => reasons.push("The daemon is not running, so plugins were not checked.".to_owned()),

        Some(runtime) => {
            for failure in runtime["failures"].as_array().into_iter().flatten() {
                let id = failure["id"].as_str().unwrap_or("A plugin");

                reasons.push(format!("{id} did not start."));
            }

            for id in runtime["missing"].as_array().into_iter().flatten() {
                reasons
                    .push(format!("{} is installed but not running.", id.as_str().unwrap_or("")));
            }
        }
    }

    let status = if reasons.is_empty() { "healthy" } else { "degraded" };

    json!({"status": status, "reasons": reasons})
}

/// The configuration with only harmless values shown.
fn config(root: &Path) -> Value {
    let Ok(Some(text)) = crate::load_config_text(root) else {
        return json!({"present": false});
    };

    match text.parse::<toml::Table>() {
        Ok(table) => json!({"present": true, "values": masked(&toml::Value::Table(table), "")}),
        Err(_) => json!({"present": true, "valid": false}),
    }
}

fn masked(value: &toml::Value, key: &str) -> Value {
    match value {
        toml::Value::Table(table) => Value::Object(
            table
                .iter()
                .map(|(name, value)| {
                    let path = if key.is_empty() { name.clone() } else { format!("{key}.{name}") };

                    (name.clone(), masked(value, &path))
                })
                .collect(),
        ),

        toml::Value::Array(items) => json!(format!("{} entries", items.len())),
        toml::Value::Boolean(value) => json!(value),
        toml::Value::Integer(value) => json!(value),
        toml::Value::Float(value) => json!(value),
        toml::Value::String(value) if SHOWN.contains(&key) => json!(value),
        _ => json!("set"),
    }
}

/// Installed plugins by version, without the paths or URLs they came from.
fn plugins(root: &Path) -> Value {
    let Ok(lock) = crate::load_lock_at(root) else {
        return json!({"readable": false});
    };

    lock.plugins
        .iter()
        .map(|(id, entry)| {
            (
                id.clone(),
                json!({"version": entry.version, "linked": entry.linked,
                "pinned": entry.pinned, "official": crate::index::official(entry).is_some()}),
            )
        })
        .collect::<serde_json::Map<_, _>>()
        .into()
}

/// Each task by its ID, which its log lines carry, without what it was asked or answered.
fn tasks(store: &state::Store) -> Value {
    store
        .tasks
        .values()
        .map(|task| {
            json!({"id": task.id, "status": task.status, "provider": task.provider,
                "model": task.model, "foreground": task.foreground, "uncertain": task.uncertain})
        })
        .collect()
}

/// Each delivery by its ID, which its log lines carry, without its text or chat.
fn deliveries(store: &state::Store) -> Value {
    let entry = |delivery: &state::Delivery, dead: bool| {
        json!({"id": delivery.id, "channel": delivery.channel, "status": delivery.status,
            "attempts": delivery.attempts, "dead": dead, "updated": delivery.updated,
            "error": delivery.last_error.as_deref().map(redact)})
    };

    let outbox = store.outbox.iter().map(|delivery| entry(delivery, false));
    let dead = store.dead.iter().map(|delivery| entry(delivery, true));

    outbox.chain(dead).collect()
}

/// The end of each log file, redacted line by line, newest file last.
fn logs(root: &Path) -> Value {
    let folder = krabb_file::Layout::of(root).state().join("logs");

    let mut files = fs::read_dir(&folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .map(|entry| entry.path())
        .collect::<Vec<_>>();

    files.sort();

    files
        .iter()
        .filter_map(|path| {
            let lines = tail(path).ok()?.lines().map(redact).collect::<Vec<_>>();
            let name = path.file_name()?.to_string_lossy().into_owned();

            Some(json!({"file": name, "lines": lines}))
        })
        .collect()
}

fn tail(path: &Path) -> std::io::Result<String> {
    let mut file = fs::File::open(path)?;
    let size = file.metadata()?.len();

    file.seek(SeekFrom::Start(size.saturating_sub(TAIL)))?;

    let mut bytes = Vec::new();

    file.read_to_end(&mut bytes)?;

    // The cut may land inside a line, which is dropped rather than shown in part.
    let text = String::from_utf8_lossy(&bytes);
    let start = if size > TAIL { text.find('\n').map_or(text.len(), |at| at + 1) } else { 0 };

    Ok(text[start..].to_owned())
}

fn redact(line: &str) -> String {
    private_text(&crate::redact_diagnostic(line))
}

/// VALUE with the person's home folder shown as `~`, since its path names them.
fn private(value: &Value) -> Value {
    match value {
        Value::String(text) => json!(private_text(text)),
        Value::Array(items) => items.iter().map(private).collect(),

        Value::Object(map) => {
            Value::Object(map.iter().map(|(key, value)| (key.clone(), private(value))).collect())
        }

        other => other.clone(),
    }
}

fn private_text(text: &str) -> String {
    match std::env::home_dir().and_then(|home| home.to_str().map(str::to_owned)) {
        Some(home) if home.len() > 1 => text.replace(&home, "~"),
        _ => text.to_owned(),
    }
}

/// BUNDLE as text no larger than `LIMIT`, dropping the oldest log lines first.
fn fit(bundle: &mut Value) -> Result<String, Error> {
    loop {
        let text = serde_json::to_string_pretty(bundle)?;

        if text.len() <= LIMIT {
            return Ok(text);
        }

        let excess = text.len() - LIMIT;

        if !trim(&mut bundle["logs"], excess) {
            return Err("The bundle is too large even without its logs.".into());
        }
    }
}

/// Drops at least EXCESS bytes of the oldest log lines; false when none are left.
fn trim(logs: &mut Value, excess: usize) -> bool {
    let mut removed = 0;

    for file in logs.as_array_mut().into_iter().flatten() {
        let Some(lines) = file["lines"].as_array_mut() else { continue };

        while removed < excess && !lines.is_empty() {
            removed += lines.remove(0).as_str().map_or(0, str::len) + 8;
        }

        if removed >= excess {
            break;
        }
    }

    removed > 0
}
