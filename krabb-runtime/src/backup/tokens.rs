//! Keeps the access tokens of connected MCP servers out of backups.
//!
//! The MCP plugin saves its servers in one readable file, tokens included. A backup copies that file
//! with a mark in place of each token. This machine's own tokens win over a backup's, and what a
//! restore would lose is set aside, since no backup has a copy of it.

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

/// Whether RELATIVE is named after that file and lies beside it: what an interrupted save, an editor,
/// or a restore left there, which can hold the same tokens.
pub(super) fn copies(relative: &Path) -> bool {
    let servers = Path::new(SERVERS);
    let name = |path: &Path| path.file_name().map(|name| name.to_string_lossy().to_lowercase());

    let beside = servers.parent().is_some_and(|folder| under(relative, folder));
    let named = name(relative).zip(name(servers)).is_some_and(|(name, own)| name.contains(&own));

    beside && named && !holds(relative)
}

/// Copies the servers at SOURCE without their tokens, as `copy_file` copies any other file. A file
/// that cannot be read as servers may still hold a token, so it stays out, which this tells.
pub(super) fn copy(
    source: &Path,
    destination: &Path,
    relative: &str,
    files: &mut Vec<Entry>,
) -> Result<bool, Error> {
    let mut saved = match load(source) {
        Current::Missing => return Ok(true),
        Current::Unreadable => return Ok(false),
        Current::Servers(saved) => saved,
    };

    for server in servers(&mut saved) {
        if server.remove("token").is_some_and(|token| !token.is_null()) {
            server.insert(MARK.into(), true.into());
        }
    }

    let bytes = serde_json::to_vec_pretty(&saved)?;

    krabb_file::save(destination.join(relative), &bytes)
        .map_err(|error| format!("Could not copy {}: {error}", source.display()))?;

    files.push(Entry {
        path: relative.into(),
        size: bytes.len() as u64,
        sha256: crate::digest::hex(&Sha256::digest(&bytes)),
        executable: false,
    });

    Ok(true)
}

/// Brings the servers in DATA to what the backup at SOURCE holds, and returns where the current ones
/// were set aside when something in them would be lost.
pub(super) fn restore(
    data: &Path,
    source: &Path,
    manifest: &Manifest,
) -> Result<Option<PathBuf>, Error> {
    let inside = |path: &str| holds(Path::new(&path.replace('\\', "/")));

    // The backup says that it could not hold the servers, so there is nothing to replace them with.
    if manifest.left_out.iter().any(|path| inside(path)) {
        return Ok(None);
    }

    let brought = manifest
        .files
        .iter()
        .find(|entry| entry.path.strip_prefix("data/").is_some_and(inside))
        .map(|entry| read_entry(source, entry))
        .transpose()?;

    // A folder on the way that is a link belongs to somebody else.
    let target = match unlinked(data, SERVERS) {
        Ok(target) => target,
        Err(error) if brought.is_some() => return Err(error),
        Err(_) => return Ok(None),
    };

    // What an interrupted save left would otherwise replace the restored servers later.
    if !fs::symlink_metadata(&target).is_ok_and(|metadata| metadata.is_symlink()) {
        krabb_file::recover(&target)?;
    }

    let (mut own, readable) = match load(&target) {
        Current::Missing => (Vec::new(), true),
        Current::Unreadable => (Vec::new(), false),

        Current::Servers(mut saved) => {
            let known = servers(&mut saved).filter(|server| token(server).is_some());

            (known.map(|server| server.clone()).collect(), true)
        }
    };

    let carried = brought.map(|bytes| carry(bytes, &mut own)).transpose()?;

    // Only the servers that found no place in the restored ones are left here.
    let aside = if readable && own.is_empty() { None } else { Some(set_aside(&target)?) };

    match carried {
        Some(bytes) => krabb_file::save(&target, bytes)?,
        None if target.exists() => fs::remove_file(&target)?,

        None => {}
    }

    Ok(aside)
}

/// The verified bytes of ENTRY in the backup at SOURCE. `krabb_file::load` would clean up beside the
/// file, and so change the backup.
fn read_entry(source: &Path, entry: &Entry) -> Result<Vec<u8>, Error> {
    let bytes = fs::read(source.join(&entry.path))?;

    let same = bytes.len() as u64 == entry.size
        && crate::digest::hex(&Sha256::digest(&bytes)) == entry.sha256;

    if !same {
        return Err(format!("{} changed since the backup was verified.", entry.path).into());
    }

    Ok(bytes)
}

/// The servers in BYTES with the tokens of OWN that belong to the same name and address, which leave
/// OWN. A token never goes to another address, which a crafted backup could name.
fn carry(bytes: Vec<u8>, own: &mut Vec<Server>) -> Result<Vec<u8>, Error> {
    let Some(mut saved) = read(&bytes) else { return Ok(bytes) };

    for server in servers(&mut saved) {
        let same = |known: &Server| {
            ["name", "url"].iter().all(|field| known.get(*field) == server.get(*field))
        };

        let Some(index) = own.iter().position(same) else { continue };

        let known = own.remove(index);

        if let Some(token) = token(&known) {
            server.remove(MARK);
            server.insert("token".into(), token.clone());
        }
    }

    Ok(serde_json::to_vec_pretty(&saved)?)
}

/// Keeps the servers at TARGET beside it, under a name no backup copies and no restore removes. A file
/// stays until its replacement is saved, and a link moves, since nothing is written through it.
fn set_aside(target: &Path) -> Result<PathBuf, Error> {
    let stamp = jiff::Timestamp::now().as_millisecond();
    let aside = target.with_file_name(format!("servers.json.before-restore-{stamp}"));

    if fs::symlink_metadata(target)?.is_file() {
        fs::copy(target, &aside)?;
        krabb_file::private(&aside)?;
    } else {
        fs::rename(target, &aside)?;
    }

    Ok(aside)
}

type Server = serde_json::Map<String, Value>;

fn token(server: &Server) -> Option<&Value> {
    server.get("token").filter(|token| !token.is_null())
}

/// The file with the servers, as it is now.
enum Current {
    Missing,
    /// It is a link, too large, or not in the plugin's shape.
    Unreadable,
    Servers(Value),
}

fn load(path: &Path) -> Current {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Current::Missing,
        Err(_) => return Current::Unreadable,
    };

    if !metadata.is_file() || metadata.len() > LIMIT {
        return Current::Unreadable;
    }

    let saved = fs::read(path).ok().and_then(|bytes| read(&bytes));

    saved.map_or(Current::Unreadable, Current::Servers)
}

/// The servers in DATA that wait for a token a backup left out.
pub(super) fn missing(data: &Path) -> Vec<String> {
    let Current::Servers(mut saved) = load(&data.join(SERVERS)) else { return Vec::new() };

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

fn servers(saved: &mut Value) -> impl Iterator<Item = &mut Server> {
    saved
        .get_mut("servers")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object_mut)
}
