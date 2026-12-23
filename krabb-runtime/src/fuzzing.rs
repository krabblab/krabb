//! What the fuzz targets in `krabb-fuzz` check, for input nobody wrote with care: a plugin's
//! output, a configuration or a Krabbfile, and a damaged home.
//!
//! Each function takes any bytes and panics only on a defect. The seeds, with every input that
//! once found one, also run as ordinary tests, so a fixed defect stays fixed.

use std::{
    fs,
    io::Write as _,
    path::{Path, PathBuf},
};

use krabb_core::{
    jsonl,
    types::{Hello, IpcRequest, IpcResponse, Request, Response},
};

use serde::{Serialize, de::DeserializeOwned};

/// Small enough that inputs also cross the limit on a frame.
const FRAME: usize = 4096;

/// Separates the files of a damaged home. No UTF-8 text holds this byte, and other bytes that
/// are not text still damage the files.
const SEPARATOR: u8 = 0xff;

/// The files a migration reads, in the order an input gives them.
const FILES: [&str; 4] =
    ["config.toml", krabb_migrations::MARKER, krabb_migrations::JOURNAL, "recovery"];

/// Reads DATA as the lines a plugin or a client sends, each as every message it could be, and
/// says whether one was accepted.
pub fn frames(data: &[u8]) -> bool {
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let mut accepted = false;

    runtime.block_on(async {
        let mut input = data;

        // A line that is not JSON ends the connection, as a plugin's does.
        while let Ok(Some(value)) = jsonl::read::<serde_json::Value>(&mut input, FRAME).await {
            accepted |= message::<Hello>(&value);
            accepted |= message::<Request>(&value);
            accepted |= message::<Response>(&value);
            accepted |= message::<IpcRequest>(&value);
            accepted |= message::<IpcResponse>(&value);
        }
    });

    accepted
}

/// What Krabb sends on from an accepted message matches what it received. Fields it does not
/// know are dropped, and missing ones may gain their default.
fn message<T: DeserializeOwned + Serialize>(value: &serde_json::Value) -> bool {
    let Ok(accepted) = serde_json::from_value::<T>(value.clone()) else {
        return false;
    };

    let sent = serde_json::to_value(&accepted).unwrap();

    assert!(within(&sent, value), "{value} was sent on as {sent}");

    let again = serde_json::from_value::<T>(sent.clone()).unwrap();

    assert_eq!(serde_json::to_value(&again).unwrap(), sent);

    true
}

/// Whether every value in SENT that RECEIVED also names is the same there.
fn within(sent: &serde_json::Value, received: &serde_json::Value) -> bool {
    use serde_json::Value::{Array, Null, Object};

    match (sent, received) {
        (Object(sent), Object(received)) => sent
            .iter()
            .all(|(key, value)| received.get(key).is_none_or(|received| within(value, received))),

        (Array(sent), Array(received)) => {
            sent.len() == received.len()
                && sent.iter().zip(received).all(|(sent, received)| within(sent, received))
        }

        // A field may be left out by naming it null.
        (_, Null) => true,
        _ => sent == received,
    }
}

/// Reads DATA as a configuration, and says whether it was accepted.
pub fn settings(data: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(data) else {
        return false;
    };

    let moved = crate::config::moves::normalized(text.to_owned());

    assert_eq!(crate::config::moves::normalized(moved.clone()), moved);

    match crate::config::parse(text) {
        Ok(config) => {
            let written = toml::to_string_pretty(&config).unwrap();
            let read = crate::config::parse(&written).unwrap();

            assert_eq!(toml::to_string_pretty(&read).unwrap(), written);

            true
        }

        Err(error) => explained(&error.to_string()),
    }
}

/// Reads DATA as a Krabbfile, and says whether it was accepted.
pub fn krabbfile(data: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(data) else {
        return false;
    };

    let path = Path::new("Krabbfile");

    let checked = crate::krabbfile::parse_krabbfile(text.to_owned(), path)
        .and_then(|file| crate::krabbfile::validate_krabbfile_spec(&file, path).map(|()| file));

    match checked {
        Ok(file) => {
            let written = toml::to_string_pretty(&file).unwrap();

            crate::krabbfile::parse_krabbfile(written, path).unwrap();

            true
        }

        Err(error) => explained(&error.to_string()),
    }
}

/// Migrates a home whose files hold DATA, one after another, and says whether it could.
pub fn migration(data: &[u8]) -> bool {
    let home = Home::new(data);
    let before = home.read("config.toml");
    let recovery = home.read(&format!("{}/config.toml", krabb_migrations::BACKUP));
    let journal = home.read(krabb_migrations::JOURNAL);

    match crate::schema::migrate(&home.0) {
        Ok(()) => {
            let after = home.read("config.toml");

            assert_eq!(krabb_migrations::version(&home.0).unwrap(), crate::schema::latest());

            // A second start changes nothing more.
            crate::schema::migrate(&home.0).unwrap();

            assert_eq!(home.read("config.toml"), after);

            true
        }

        Err(error) => {
            let after = home.read("config.toml");

            // An interrupted migration may also have put back its saved copy, or removed a file
            // its journal says was not there.
            let restored = recovery.is_some() && after == recovery;
            let removed = after.is_none() && journal.is_some_and(|journal| absent(&journal));

            assert!(
                after == before || restored || removed,
                "a failed migration left a changed config.toml: {error}"
            );

            explained(&error.to_string())
        }
    }
}

/// Whether JOURNAL says the home had no `config.toml` before the migration.
fn absent(journal: &[u8]) -> bool {
    let Ok(journal) = serde_json::from_slice::<serde_json::Value>(journal) else {
        return false;
    };

    journal["paths"].as_array().is_some_and(|paths| {
        paths.iter().any(|entry| entry["path"] == "config.toml" && entry["present"] == false)
    })
}

/// Every refusal says why; it is always false, since nothing was accepted.
fn explained(error: &str) -> bool {
    assert!(!error.trim().is_empty(), "an error says nothing");

    false
}

/// A throwaway home, removed when it goes out of scope.
struct Home(PathBuf);

impl Home {
    fn new(data: &[u8]) -> Self {
        let thread = format!("{:?}", std::thread::current().id());
        let thread = thread.chars().filter(char::is_ascii_digit).collect::<String>();

        let root = std::env::temp_dir().join(format!("krabb-fuzz-{}-{thread}", std::process::id()));

        let _ = fs::remove_dir_all(&root);

        fs::create_dir_all(root.join(krabb_migrations::BACKUP)).unwrap();

        for (name, content) in FILES.iter().zip(data.split(|byte| *byte == SEPARATOR)) {
            // An empty part leaves its file out.
            if content.is_empty() {
                continue;
            }

            let path = match *name {
                "recovery" => root.join(krabb_migrations::BACKUP).join("config.toml"),
                name => root.join(name),
            };

            write(&path, content);
        }

        Self(root)
    }

    fn read(&self, name: &str) -> Option<Vec<u8>> {
        fs::read(self.0.join(name)).ok()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Writes a file only its owner may read, since Krabb refuses any other.
fn write(path: &Path, content: &[u8]) {
    let mut options = fs::OpenOptions::new();

    options.write(true).create_new(true);

    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);

    options.open(path).unwrap().write_all(content).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs every seed of TARGET through CHECK. The ones in ACCEPTED must be valid input, since a
    /// seed that is refused early checks almost nothing.
    fn replay(target: &str, check: fn(&[u8]) -> bool, accepted: &[&str]) {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../krabb-fuzz/seeds").join(target);
        let mut valid = Vec::new();

        for entry in fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();

            println!("{}", path.display());

            if check(&fs::read(&path).unwrap()) {
                valid.push(path.file_name().unwrap().to_string_lossy().into_owned());
            }
        }

        let refused = accepted
            .iter()
            .filter(|name| !valid.iter().any(|valid| valid == *name))
            .collect::<Vec<_>>();

        assert!(refused.is_empty(), "these seeds of {target} must be valid: {refused:?}");
    }

    #[test]
    fn every_frame_seed_passes() {
        replay("frames", frames, &["answers", "call", "control", "hello"]);
    }

    #[test]
    fn every_settings_seed_passes() {
        replay("settings", settings, &["current", "inline", "moved"]);
    }

    #[test]
    fn every_krabbfile_seed_passes() {
        replay("krabbfile", krabbfile, &["empty", "plugins"]);
    }

    #[test]
    fn every_migration_seed_passes() {
        replay("migration", migration, &["current", "interrupted", "old"]);
    }
}
