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

/// The largest crash report a bundle takes, far above what a backtrace needs.
const CRASH: u64 = 512 * 1024;

/// The settings, by the last part of their name, a bundle shows as they are; others show only
/// that they are set, since names, IDs, and addresses can identify people.
const SHOWN: &[&str] =
    &["provider", "model", "plugins", "progress", "approval", "shell", "tools", "preset"];

/// Writes the bundle for ROOT's home to PATH, and returns what it holds.
pub(crate) async fn write(root: &Path, path: &Path) -> Result<Value, Error> {
    if path.exists() {
        return Err(
            format!("{} already exists, so the bundle did not start.", path.display()).into()
        );
    }

    let runtime = crate::control_at("plugin.active", json!({}), root).await.ok().flatten();

    // Secrets and the home folder's path can appear anywhere, such as in a start failure.
    let mut bundle = scrub(&collect(root, runtime.as_ref())?);

    // Added after, since redaction would cut function names such as `token::refresh`.
    bundle["crashes"] = crashes(root);

    let text = fit(&mut bundle)?;

    krabb_file::save(path, text.as_bytes())?;
    krabb_file::private(path)?;

    Ok(json!({"path": path, "bytes": text.len(), "health": bundle["health"]}))
}

/// Everything a bundle holds for ROOT, with RUNTIME as the daemon reports it when it runs.
pub(crate) fn collect(root: &Path, runtime: Option<&Value>) -> Result<Value, Error> {
    let store = crate::sessions_at(root);
    let local = crate::doctor::report(root);

    let (tasks, deliveries) = match &store {
        Ok(store) => (tasks(store), deliveries(store)),

        Err(error) => {
            let unreadable = json!({"readable": false, "error": redact(&error.to_string())});

            (unreadable.clone(), unreadable)
        }
    };

    Ok(json!({
        "format": FORMAT,
        "created": jiff::Timestamp::now().to_string(),
        "version": crate::version_label(),
        "system": {"os": std::env::consts::OS, "arch": std::env::consts::ARCH},
        "folders": crate::home::folders(root),
        "health": health(local.as_ref().ok(), runtime, store.is_ok()),
        "doctor": local.as_ref().map_or_else(|error| json!({"error": redact(&error.to_string())}), Clone::clone),
        "config": config(root),
        "plugins": plugins(root),
        "runtime": runtime.map_or_else(|| json!({"running": false}), |runtime| {
            json!({"running": true, "active": runtime["items"], "failures": runtime["failures"],
                "missing": runtime["missing"], "build": runtime["build"]})
        }),
        "tasks": tasks,
        "deliveries": deliveries,
        "logs": logs(root),
    }))
}

/// The overall state: healthy only when the local checks pass and the daemon, when it runs,
/// started every plugin; otherwise each reason that keeps it from being healthy.
fn health(local: Option<&Value>, runtime: Option<&Value>, readable: bool) -> Value {
    let mut reasons = Vec::new();

    if !readable {
        reasons.push("The saved conversations and tasks could not be read.".to_owned());
    }

    match local {
        Some(local) if local["health"]["status"] == "healthy" => {}
        Some(_) => reasons.push("The local installation needs `krabb doctor --fix`.".to_owned()),
        None => reasons.push("The local checks could not run.".to_owned()),
    }

    match runtime {
        None => reasons.push("The daemon is not running, so plugins were not checked.".to_owned()),

        // The daemon reports both by plugin ID.
        Some(runtime) => {
            for (id, failure) in runtime["failures"].as_object().into_iter().flatten() {
                match failure["reason"].as_str() {
                    Some(reason) => reasons.push(format!("{id} did not start: {}", redact(reason))),
                    None => reasons.push(format!("{id} did not start.")),
                }
            }

            for (id, _) in runtime["missing"].as_object().into_iter().flatten() {
                reasons.push(format!("{id} needs a program that is not installed."));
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

    match crate::config::moves::normalized(text).parse::<toml::Table>() {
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

        toml::Value::String(value) if SHOWN.contains(&key.rsplit('.').next().unwrap_or(key)) => {
            json!(value)
        }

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

/// The saved crash reports, oldest first, which hold no data by construction.
fn crashes(root: &Path) -> Value {
    let folder = krabb_log::crash::folder(krabb_file::Layout::of(root).state());

    let mut reports = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "json"))
        .filter_map(|path| {
            let bytes = krabb_file::load(path, CRASH).ok()??;

            serde_json::from_slice::<Value>(&bytes).ok()
        })
        .collect::<Vec<_>>();

    reports.sort_by_key(|report| report["created"].as_str().map(str::to_owned));

    Value::Array(reports)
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
            // Plugin output is relayed as is and can carry message text.
            let lines = tail(path)
                .ok()?
                .lines()
                .filter(|line| !line.contains("Plugin stderr."))
                .map(redact)
                .collect::<Vec<_>>();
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

/// VALUE with every string redacted and the person's home folder shown as `~`.
fn scrub(value: &Value) -> Value {
    match value {
        Value::String(text) => json!(redact(text)),
        Value::Array(items) => items.iter().map(scrub).collect(),

        Value::Object(map) => {
            Value::Object(map.iter().map(|(key, value)| (key.clone(), scrub(value))).collect())
        }

        other => other.clone(),
    }
}

/// TEXT with the home folder shown as `~` where it is a whole path, not the start of a longer
/// name such as `/rooted` for a home of `/root`.
fn private_text(text: &str) -> String {
    let Some(home) = std::env::home_dir().and_then(|home| home.to_str().map(str::to_owned)) else {
        return text.to_owned();
    };

    if home.len() <= 1 {
        return text.to_owned();
    }

    let mut shown = String::with_capacity(text.len());
    let mut rest = text;

    while let Some(at) = rest.find(&home) {
        let after = &rest[at + home.len()..];
        let whole = after.is_empty() || after.starts_with(['/', '\\', '"', ' ', '\'']);

        shown.push_str(&rest[..at]);
        shown.push_str(if whole { "~" } else { &home });

        rest = after;
    }

    shown.push_str(rest);
    shown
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
    let mut dropped = false;

    for file in logs.as_array_mut().into_iter().flatten() {
        let Some(lines) = file["lines"].as_array_mut() else { continue };

        // Indent, quotes, comma, and newline around each line, as pretty JSON writes it.
        let mut count = 0;

        while removed < excess && count < lines.len() {
            removed += lines[count].as_str().map_or(0, str::len) + 16;
            count += 1;
        }

        dropped |= count > 0;
        lines.drain(..count);

        if removed >= excess {
            break;
        }
    }

    dropped
}
