#![forbid(unsafe_code)]

mod commands;
mod conflicts;
mod listing;
mod records;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use krabb_core::{
    plugin::serve_with,
    types::{Capability, Hello, Protocol, Request, Response},
};

use krabb_file::{load as load_file, save as save_file};
use serde_json::json;
use sha2::{Digest, Sha256};

use commands::*;
use conflicts::*;
use listing::*;
use records::*;

const LIMIT: usize = 1_000;
const VALUE_LIMIT: usize = 256 * 1024;
const BYTE_LIMIT: usize = 32 * 1024 * 1024;
const FRAME_HEADROOM: usize = 64 * 1024;
const INDEX_LIMIT: usize = 32;
const GLOBAL_INDEX_RESERVE: usize = INDEX_LIMIT / 2;
const CONFLICT_LIMIT: usize = 32;
const LIST_PAGE_SIZE: usize = 5;

fn hex_digest(bytes: impl AsRef<[u8]>) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";

    let bytes = bytes.as_ref();
    let mut encoded = String::with_capacity(bytes.len() * 2);

    for byte in bytes {
        encoded.push(HEX[(byte >> 4) as usize] as char);
        encoded.push(HEX[(byte & 0x0f) as usize] as char);
    }

    encoded
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
struct Entry {
    #[serde(default)]
    key: String,
    value: String,
    scope: String,
    created: u64,
    updated: u64,
    #[serde(default)]
    record: String,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
struct Audit {
    action: String,
    key: String,
    scope: String,
    at: u64,
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
struct State {
    items: BTreeMap<String, Entry>,
    audit: Vec<Audit>,
    #[serde(default = "guided")]
    learning: String,
}

fn guided() -> String {
    "guided".into()
}

impl Default for State {
    fn default() -> Self {
        Self { items: BTreeMap::new(), audit: Vec::new(), learning: guided() }
    }
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    krabb_log::run_plugin("memory", plugin_main()).await
}

async fn plugin_main() -> krabb_core::Result<()> {
    let items = Arc::new(Mutex::new(State::default()));

    serve_with(
        Hello {
            formats: vec![],
            protocol: Protocol::CURRENT,
            id: "memory".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            capabilities: vec![Capability::Memory],
            commands: vec![krabb_core::types::CommandSpec {
                name: "memory".into(),
                description: "Search and manage scoped agent memories.".into(),
                interactive: false,
            }],
        },
        move |request| {
            let items = Arc::clone(&items);
            async move {
                tokio::task::spawn_blocking(move || call(&items, request))
                    .await
                    .map_err(|error| krabb_core::Error::Denied(error.to_string()))?
            }
        },
    )
    .await
}

fn validate_visibility(params: &serde_json::Value) -> krabb_core::Result<()> {
    for key in ["visibility", "excluded"] {
        if let Some(value) = params.get(key) {
            let values = value.as_array().ok_or_else(|| {
                krabb_core::Error::Denied("Memory visibility must be a list.".into())
            })?;

            if values.len() > 128
                || values.iter().any(|value| {
                    value.as_str().is_none_or(|value| value.is_empty() || value.len() > 4096)
                })
            {
                return Err(krabb_core::Error::Denied("Invalid memory visibility.".into()));
            }
        }
    }

    Ok(())
}

fn visible(scope: &str, params: &serde_json::Value) -> bool {
    let matches = |key: &str| {
        params[key].as_array().into_iter().flatten().filter_map(serde_json::Value::as_str).any(
            |value| {
                value.strip_suffix('*').map_or(value == scope, |prefix| scope.starts_with(prefix))
            },
        )
    };

    matches("visibility") && !matches("excluded")
}

fn call(items: &Arc<Mutex<State>>, request: Request) -> krabb_core::Result<Option<Response>> {
    // Every write is saved before its call answers, and the host holds later calls until
    // `resume`, so a backup finds the memories complete with nothing more to do here.
    if let Request::Call { id, method, .. } = &request
        && matches!(method.as_str(), "quiesce" | "resume")
    {
        return Ok(Some(Response::ok(*id, serde_json::json!({"ok": true}))));
    }

    if let Request::Call { id, method, params, .. } = &request
        && method == "scoped"
    {
        let workspace = params["workspace"].as_str().ok_or_else(|| {
            krabb_core::Error::Denied("Scoped memory requires a workspace.".into())
        })?;
        let operation = params["method"]
            .as_str()
            .filter(|method| matches!(*method, "index" | "search" | "remember"))
            .ok_or_else(|| {
                krabb_core::Error::Denied("Unsupported scoped memory operation.".into())
            })?;
        let root = std::env::var_os("KRABB_HOME").map(PathBuf::from).ok_or_else(|| {
            krabb_core::Error::Denied("KRABB_HOME is required for scoped memory.".into())
        })?;
        let directory = krabb_file::directory(
            &krabb_file::workspace_state(&root, Path::new(workspace))?,
            Path::new("memory"),
        )?;
        let location = directory.join("index.json");

        seed(&location, &params["params"])?;

        return call_at(
            &Arc::new(Mutex::new(State::default())),
            Request::call(*id, operation, params["params"].clone()),
            Some(&location),
        );
    }

    call_at(items, request, path()?.as_deref())
}

/// Copies the conversation's global memories into a new scoped index, under its lock.
fn seed(location: &Path, params: &serde_json::Value) -> krabb_core::Result<()> {
    let _lock = lock(location)?;

    if location.exists() {
        return Ok(());
    }

    let scope = params["scope"].as_str().ok_or_else(|| {
        krabb_core::Error::Denied("Scoped memory requires a conversation scope.".into())
    })?;

    let mut inherited = load_at(path()?.as_deref())?.lock().unwrap().clone();

    inherited.items.retain(|_, entry| entry.scope == scope);
    inherited.audit.retain(|entry| entry.scope == scope);
    persist_at(Some(location), &inherited)
}

fn call_at(
    items: &Arc<Mutex<State>>,
    request: Request,
    location: Option<&Path>,
) -> krabb_core::Result<Option<Response>> {
    let operation = interaction_name(&request);

    let _lock = location.map(lock).transpose()?;

    if let Some(location) = location {
        *items
            .lock()
            .map_err(|_| krabb_core::Error::Denied("Memory lock is poisoned.".into()))? =
            load_at(Some(location))?.lock().unwrap().clone();
    }

    let result = call_inner_at(items, request, location);

    match &result {
        Ok(Some(response)) if response.error.is_none() => {
            tracing::info!(operation, "Memory interaction completed.");
        }

        Ok(None) => {}

        Ok(Some(_)) | Err(_) => {
            tracing::warn!(operation, "Memory interaction failed.");
        }
    }

    result
}

fn lock(path: &Path) -> std::io::Result<std::fs::File> {
    let lock = path.with_extension("lock");

    if let Some(parent) = lock.parent()
        && !parent.is_dir()
    {
        std::fs::create_dir_all(parent)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
        }
    }

    if std::fs::symlink_metadata(&lock).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "Memory lock cannot be a symbolic link.",
        ));
    }

    let mut options = std::fs::OpenOptions::new();

    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;

        options.mode(0o600);
    }

    let file = options.open(&lock)?;

    krabb_file::private(&lock)?;

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);

    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),

            Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }

            Err(error) => return Err(error.into()),
        }
    }
}

#[cfg(test)]
fn command_at(
    items: &Arc<Mutex<State>>,
    id: u64,
    params: &serde_json::Value,
    location: Option<&Path>,
) -> krabb_core::Result<Option<Response>> {
    call_at(items, Request::call(id, "command", params.clone()), location)
}

fn interaction_name(request: &Request) -> &'static str {
    let Request::Call { method, params, .. } = request else {
        return "notification";
    };

    let operation = if method == "command" {
        params["args"].as_array().and_then(|args| args.first()).and_then(|value| value.as_str())
    } else {
        Some(method.as_str())
    };

    match operation {
        Some("status") => "status",
        Some("search") => "search",
        Some("list") => "list",
        Some("show" | "recall") => "show",
        Some("remember") => "remember",
        Some("edit") => "edit",
        Some("forget") => "forget",
        Some("audit") => "audit",
        Some("converge") => "converge",
        Some("learning") => "learning",
        Some("help") | None if method == "command" => "help",
        Some("index") => "index",
        _ => "unknown",
    }
}

fn call_inner_at(
    items: &Arc<Mutex<State>>,
    request: Request,
    location: Option<&Path>,
) -> krabb_core::Result<Option<Response>> {
    let (id, method, params) = match request {
        Request::Call { id, method, params, .. } => (id, method, params),
        Request::Note { .. } => return Ok(None),
    };

    if method == "command" {
        return command_inner_at(items, id, &params, location);
    }

    let mut state =
        items.lock().map_err(|_| krabb_core::Error::Denied("Memory lock is poisoned.".into()))?;

    let result = match method.as_str() {
        "remember" => {
            let key = params["key"]
                .as_str()
                .ok_or_else(|| krabb_core::Error::Denied("remember.key is required.".into()))?;
            let value = params["value"]
                .as_str()
                .ok_or_else(|| krabb_core::Error::Denied("remember.value is required.".into()))?;

            if key.trim().is_empty() {
                return Err(krabb_core::Error::Denied("remember.key cannot be empty.".into()));
            }

            if key.contains('\0') {
                return Err(krabb_core::Error::Denied("remember.key cannot contain NUL.".into()));
            }

            if key.len() > VALUE_LIMIT || value.len() > VALUE_LIMIT {
                return Err(krabb_core::Error::Denied(
                    "Memory keys and values must be smaller than 256 KiB.".into(),
                ));
            }

            let mode = params["mode"].as_str().unwrap_or(&state.learning);
            let mode = match mode {
                "suggest" => "guided",
                "auto" => "autonomous",
                value => value,
            }
            .to_owned();

            if mode == "off" {
                return Err(krabb_core::Error::Denied("Memory is disabled.".into()));
            }

            if !matches!(mode.as_str(), "guided" | "autonomous") {
                return Err(krabb_core::Error::Denied("Memory mode is invalid.".into()));
            }

            if mode == "guided" && params["approved"] != true {
                return Err(krabb_core::Error::Denied("Memory approval is required.".into()));
            }

            let scope = params["scope"].as_str().unwrap_or("global");

            if scope.trim().is_empty() {
                return Err(krabb_core::Error::Denied("remember.scope cannot be empty.".into()));
            }

            if scope.contains('\0') {
                return Err(krabb_core::Error::Denied("remember.scope cannot contain NUL.".into()));
            }

            let at = next_timestamp(&state);
            let previous = state.clone();
            let storage = storage(scope, key);
            let created = state.items.get(&storage).map_or(at, |entry| entry.created);
            state.items.insert(
                storage.clone(),
                Entry {
                    key: key.into(),
                    value: value.into(),
                    scope: scope.into(),
                    created,
                    updated: at,
                    record: record_revision(scope, key, value),
                },
            );

            // A full store makes room in the scope that writes, so one chat's memories never
            // push out another chat's or the global ones. A scope with nothing to give up takes
            // from the largest one, or the scope that filled the store would lock out the rest.
            while state.items.len() > LIMIT {
                let evicted = oldest(&state.items, scope, &storage)
                    .or_else(|| oldest(&state.items, &largest(&state.items), &storage));

                let Some(evicted) = evicted else {
                    *state = previous;

                    return Err(krabb_core::Error::Denied(
                        "Memory is full, so forget something first.".into(),
                    ));
                };

                state.items.remove(&evicted);
            }

            state.audit.push(Audit {
                action: "remember".into(),
                key: key.into(),
                scope: scope.into(),
                at,
            });

            if state.audit.len() > LIMIT {
                let excess = state.audit.len() - LIMIT;
                state.audit.drain(..excess);
            }

            if let Err(error) = persist_at(location, &state) {
                *state = previous;
                return Err(error);
            }

            remove_orphan_records(location, &previous, &state);

            json!({"ok": true, "scope": scope, "mode": mode})
        }

        "list" => list_memories(&state, &params)?,

        "index" => {
            let scope = params["scope"].as_str();
            let mut entries = if params.get("visibility").is_some() {
                validate_visibility(&params)?;
                let mut entries = state
                    .items
                    .values()
                    .filter(|entry| visible(&entry.scope, &params))
                    .collect::<Vec<_>>();
                entries.sort_by_key(|entry| std::cmp::Reverse(entry.updated));
                entries.truncate(INDEX_LIMIT);
                entries
            } else if let Some(scope) = scope.filter(|scope| *scope != "global") {
                let mut scoped =
                    state.items.values().filter(|entry| entry.scope == scope).collect::<Vec<_>>();

                scoped.sort_by_key(|entry| std::cmp::Reverse(entry.updated));

                let mut global = state
                    .items
                    .values()
                    .filter(|entry| entry.scope == "global")
                    .collect::<Vec<_>>();
                global.sort_by_key(|entry| std::cmp::Reverse(entry.updated));

                let reserved_globals = global.len().min(GLOBAL_INDEX_RESERVE);
                let scoped_limit = INDEX_LIMIT - reserved_globals;
                scoped.truncate(scoped_limit);

                let mut entries = global.iter().take(reserved_globals).copied().collect::<Vec<_>>();

                entries.extend(scoped);
                entries.extend(
                    global.iter().skip(reserved_globals).take(INDEX_LIMIT - entries.len()).copied(),
                );

                entries
            } else if scope == Some("global") {
                let mut entries = state
                    .items
                    .values()
                    .filter(|entry| entry.scope == "global")
                    .collect::<Vec<_>>();

                entries.sort_by_key(|entry| std::cmp::Reverse(entry.updated));
                entries.truncate(INDEX_LIMIT);
                entries
            } else {
                let mut entries = state.items.values().collect::<Vec<_>>();
                entries.sort_by_key(|entry| std::cmp::Reverse(entry.updated));
                entries.truncate(INDEX_LIMIT);
                entries
            };

            entries.sort_by_key(|entry| std::cmp::Reverse(entry.updated));

            json!({
                "learning": state.learning,
                "items": entries
                    .into_iter()
                    .map(|entry| json!({
                        "key": summary(&entry.key),
                        "summary": summary(&entry.value),
                        "scope": entry.scope,
                        "updated": entry.updated,
                        "record": entry.record,
                    }))
                    .collect::<Vec<_>>()
            })
        }

        "search" => {
            let query = params["query"]
                .as_str()
                .filter(|query| !query.trim().is_empty())
                .ok_or_else(|| krabb_core::Error::Denied("search.query is required.".into()))?;
            let query = query.to_lowercase();
            validate_visibility(&params)?;
            let scope = params["scope"].as_str();
            let mut entries = state
                .items
                .values()
                .filter(|entry| {
                    if params.get("visibility").is_some() {
                        visible(&entry.scope, &params)
                    } else {
                        scope.is_none_or(|value| {
                            value == entry.scope || (value != "global" && entry.scope == "global")
                        })
                    }
                })
                .filter(|entry| {
                    entry.key.to_lowercase().contains(&query)
                        || entry.value.to_lowercase().contains(&query)
                })
                .collect::<Vec<_>>();
            entries.sort_by_key(|entry| std::cmp::Reverse(entry.updated));
            entries.truncate(20);

            json!({
                "items": entries
                    .into_iter()
                    .map(|entry| json!({
                        "key": summary(&entry.key),
                        "value": summary(&entry.value),
                        "scope": entry.scope,
                    }))
                    .collect::<Vec<_>>()
            })
        }

        "recall" => {
            let key = params["key"]
                .as_str()
                .ok_or_else(|| krabb_core::Error::Denied("recall.key is required.".into()))?;
            let scope = params["scope"].as_str().unwrap_or("global");
            let item = state.items.get(&storage(scope, key));

            json!({
                "item": item.map(|entry| json!({"key": entry.key, "value": entry.value, "scope": entry.scope}))
            })
        }

        "learning" => {
            let mode = params["mode"]
                .as_str()
                .ok_or_else(|| krabb_core::Error::Denied("learning.mode is required.".into()))?;

            if !matches!(mode, "guided" | "autonomous") {
                return Err(krabb_core::Error::Denied(
                    "Learning mode must be guided or autonomous.".into(),
                ));
            }

            let previous = state.clone();
            state.learning = mode.into();

            if let Err(error) = persist_at(location, &state) {
                *state = previous;
                return Err(error);
            }

            json!({"learning": state.learning})
        }

        "audit" => {
            let key = params["key"].as_str();
            json!({
                "items": state
                    .audit
                    .iter()
                    .filter(|entry| key.is_none_or(|value| value == entry.key))
                    .map(|entry| json!({"action": entry.action, "key": entry.key, "scope": entry.scope, "at": entry.at}))
                    .collect::<Vec<_>>()
            })
        }

        "forget" => {
            let key = params["key"]
                .as_str()
                .ok_or_else(|| krabb_core::Error::Denied("forget.key is required.".into()))?;
            let scope = params["scope"].as_str().unwrap_or("global");

            if key.contains('\0') {
                return Err(krabb_core::Error::Denied("forget.key cannot contain NUL.".into()));
            }

            if scope.contains('\0') {
                return Err(krabb_core::Error::Denied("forget.scope cannot contain NUL.".into()));
            }

            let previous = state.clone();
            let storage = storage(scope, key);
            let deleted = state.items.contains_key(&storage);

            if deleted && let Some(entry) = state.items.remove(&storage) {
                state.audit.push(Audit {
                    action: "forget".into(),
                    key: key.into(),
                    scope: entry.scope,
                    at: now(),
                });

                if state.audit.len() > LIMIT {
                    let excess = state.audit.len() - LIMIT;
                    state.audit.drain(..excess);
                }
            }

            if let Err(error) = persist_at(location, &state) {
                *state = previous;
                return Err(error);
            }

            remove_orphan_records(location, &previous, &state);

            json!({"deleted": deleted})
        }

        _ => return Ok(None),
    };

    let response = Response::ok(id, result);

    ensure_response_fits(&response)?;

    Ok(Some(response))
}

/// The storage key of the entry in SCOPE changed longest ago, other than KEPT.
fn oldest(items: &BTreeMap<String, Entry>, scope: &str, kept: &str) -> Option<String> {
    items
        .iter()
        .filter(|(saved, entry)| entry.scope == scope && saved.as_str() != kept)
        .min_by_key(|(_, entry)| entry.updated)
        .map(|(saved, _)| saved.clone())
}

/// The scope holding the most entries.
fn largest(items: &BTreeMap<String, Entry>) -> String {
    let mut sizes = BTreeMap::<&str, usize>::new();

    for entry in items.values() {
        *sizes.entry(&entry.scope).or_default() += 1;
    }

    sizes
        .into_iter()
        .max_by_key(|(_, size)| *size)
        .map(|(scope, _)| scope.to_owned())
        .unwrap_or_default()
}

fn ensure_response_fits(response: &Response) -> krabb_core::Result<()> {
    if serde_json::to_vec(response)?.len().saturating_add(1 + FRAME_HEADROOM)
        > krabb_core::jsonl::MAX
    {
        return Err(krabb_core::Error::Denied(
            "Memory response exceeds the protocol frame limit.".into(),
        ));
    }

    Ok(())
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |value| value.as_millis().min(u64::MAX as u128) as u64)
}

fn next_timestamp(state: &State) -> u64 {
    let latest = state.items.values().map(|entry| entry.updated).max().unwrap_or(0);

    now().max(latest.saturating_add(1))
}

fn nonce() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |value| value.as_nanos())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod isolation;
