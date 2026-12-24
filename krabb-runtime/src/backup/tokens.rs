//! Keeps the access tokens of connected MCP servers out of backups.
//!
//! The MCP plugin saves its servers in one readable file, tokens included. A backup copies that file
//! with a mark in place of each token, and restore puts back the ones this machine still has.

use super::*;

/// Where the MCP plugin keeps its servers, inside the data folder.
const SERVERS: &str = "data/plugins/mcp/servers.json";

/// The largest file read, as the plugin itself bounds it.
const LIMIT: u64 = 4 * 1024 * 1024;

/// What stands in a backup for a token. The plugin ignores it.
const MARK: &str = "token_left_out";

/// Whether RELATIVE, inside the data folder, is the file with the servers.
pub(super) fn holds(relative: &Path) -> bool {
    let servers = Path::new(SERVERS);

    relative.components().count() == servers.components().count() && under(relative, servers)
}

/// Copies the servers at SOURCE without their tokens, as `copy_file` copies any other file. A file
/// that cannot be read as servers may still hold a token, so it stays out, which this tells.
pub(super) fn copy(
    source: &Path,
    destination: &Path,
    relative: &str,
    files: &mut Vec<Entry>,
) -> Result<bool, Error> {
    let failed = |error| format!("Could not copy {}: {error}", source.display());

    let Some(bytes) = krabb_file::load(source, LIMIT).map_err(failed)? else { return Ok(true) };

    let Some(mut saved) = read(&bytes) else { return Ok(false) };

    for server in servers(&mut saved) {
        if server.remove("token").is_some_and(|token| !token.is_null()) {
            server.insert(MARK.into(), true.into());
        }
    }

    let bytes = serde_json::to_vec_pretty(&saved)?;

    krabb_file::save(destination.join(relative), &bytes).map_err(failed)?;

    files.push(Entry {
        path: relative.into(),
        size: bytes.len() as u64,
        sha256: crate::digest::hex(&Sha256::digest(&bytes)),
        executable: false,
    });

    Ok(true)
}

/// Writes the servers at SOURCE, which ENTRY describes, to TARGET. A server that TARGET already
/// knows under the same name and address keeps its token.
pub(super) fn restore(source: &Path, target: &Path, entry: &Entry) -> Result<(), Error> {
    let changed = || format!("{} changed since the backup was verified.", entry.path);

    let bytes = krabb_file::load(source, LIMIT)?.ok_or_else(changed)?;
    let same = bytes.len() as u64 == entry.size
        && crate::digest::hex(&Sha256::digest(&bytes)) == entry.sha256;

    if !same {
        return Err(changed().into());
    }

    let current = krabb_file::load(target, LIMIT).ok().flatten().and_then(|bytes| read(&bytes));

    let (Some(mut saved), Some(mut current)) = (read(&bytes), current) else {
        return Ok(krabb_file::save(target, &bytes)?);
    };

    let current = servers(&mut current).map(|server| server.clone()).collect::<Vec<_>>();

    for server in servers(&mut saved).filter(|server| server.contains_key(MARK)) {
        let known = current.iter().find(|known| {
            ["name", "url"].iter().all(|field| known.get(*field) == server.get(*field))
        });

        if let Some(token) = known.and_then(|known| known.get("token")) {
            server.remove(MARK);
            server.insert("token".into(), token.clone());
        }
    }

    Ok(krabb_file::save(target, serde_json::to_vec_pretty(&saved)?)?)
}

/// The servers in DATA that wait for a token a backup left out.
pub(super) fn missing(data: &Path) -> Vec<String> {
    let bytes = krabb_file::load(data.join(SERVERS), LIMIT).ok().flatten();

    let Some(mut saved) = bytes.and_then(|bytes| read(&bytes)) else { return Vec::new() };

    servers(&mut saved)
        .filter(|server| server.contains_key(MARK))
        .filter_map(|server| server.get("name")?.as_str().map(str::to_owned))
        .collect()
}

/// The saved servers in BYTES, or nothing when they do not have the plugin's shape.
fn read(bytes: &[u8]) -> Option<Value> {
    let saved = serde_json::from_slice::<Value>(bytes).ok()?;
    let servers = saved.as_object()?.get("servers");

    let fits = servers.is_none_or(|servers| {
        servers.as_array().is_some_and(|servers| servers.iter().all(Value::is_object))
    });

    fits.then_some(saved)
}

fn servers(saved: &mut Value) -> impl Iterator<Item = &mut serde_json::Map<String, Value>> {
    saved
        .get_mut("servers")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object_mut)
}
