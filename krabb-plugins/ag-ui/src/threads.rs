//! AG-UI threads kept between runs, so a frontend may send only its new messages and one that
//! reconnects gets the whole thread back. Each thread is one bounded file in the plugin's
//! data folder, and the oldest threads make way once there are too many.

use std::{
    io,
    path::{Path, PathBuf},
};

use serde_json::{Value, json};

/// The largest thread file; older messages make way for newer ones beyond it.
const THREAD_LIMIT: usize = 1024 * 1024;

/// The most threads kept at once.
const THREADS: usize = 256;

/// The longest thread ID, which names its file.
const ID_LIMIT: usize = 128;

/// One thread: its messages in AG-UI's format, and the state the model last left.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Thread {
    pub(crate) messages: Vec<Value>,
    pub(crate) state: Option<Value>,
}

#[derive(Clone)]
pub(crate) struct Threads {
    folder: Option<PathBuf>,
}

impl Threads {
    /// The threads of the Krabb home in `KRABB_HOME`; without one, nothing is kept.
    pub(crate) fn configured() -> Self {
        let folder = std::env::var_os("KRABB_HOME")
            .filter(|home| !home.is_empty())
            .map(|home| Path::new(&home).join("data/plugins/ag-ui/threads"));

        Self { folder }
    }

    #[cfg(test)]
    pub(crate) fn at(folder: PathBuf) -> Self {
        Self { folder: Some(folder) }
    }

    #[cfg(test)]
    pub(crate) fn off() -> Self {
        Self { folder: None }
    }

    pub(crate) fn load(&self, id: &str) -> io::Result<Thread> {
        let Some(path) = self.path(id)? else {
            return Ok(Thread::default());
        };

        let Some(bytes) = krabb_file::load(&path, THREAD_LIMIT as u64)? else {
            return Ok(Thread::default());
        };

        let stored = serde_json::from_slice::<Value>(&bytes)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;

        let messages = stored["messages"].as_array().cloned().unwrap_or_default();
        let state = stored.get("state").filter(|state| !state.is_null()).cloned();

        Ok(Thread { messages, state })
    }

    /// Keeps THREAD under ID, dropping its oldest messages to fit and the oldest threads to
    /// stay within the count.
    pub(crate) fn save(&self, id: &str, thread: &Thread) -> io::Result<()> {
        let Some(path) = self.path(id)? else {
            return Ok(());
        };

        let mut messages = thread.messages.as_slice();

        let bytes = loop {
            let bytes = serde_json::to_vec(&json!({"messages": messages, "state": thread.state}))
                .map_err(io::Error::other)?;

            if bytes.len() <= THREAD_LIMIT || messages.is_empty() {
                break bytes;
            }

            // The thread starts again at a user's message, so no tool result is kept without
            // the call it answers, which models refuse.
            messages = &messages[1..];

            let start = messages
                .iter()
                .position(|message| message["role"] == "user")
                .unwrap_or(messages.len());

            messages = &messages[start..];
        };

        if bytes.len() > THREAD_LIMIT {
            return Err(io::Error::new(io::ErrorKind::FileTooLarge, "The thread is too large."));
        }

        krabb_file::save(&path, bytes)?;
        self.trim()
    }

    /// Forgets the thread ID; whether it was kept.
    pub(crate) fn remove(&self, id: &str) -> io::Result<bool> {
        let Some(path) = self.path(id)? else {
            return Ok(false);
        };

        match std::fs::remove_file(path) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// The file of thread ID, named by its bytes in hex so no ID can reach outside the folder.
    fn path(&self, id: &str) -> io::Result<Option<PathBuf>> {
        let Some(folder) = &self.folder else {
            return Ok(None);
        };

        if id.is_empty() || id.len() > ID_LIMIT {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("An AG-UI thread ID must have 1 to {ID_LIMIT} bytes."),
            ));
        }

        let name = id.bytes().map(|byte| format!("{byte:02x}")).collect::<String>();

        Ok(Some(folder.join(format!("{name}.json"))))
    }

    fn trim(&self) -> io::Result<()> {
        let Some(folder) = &self.folder else {
            return Ok(());
        };

        let mut threads = std::fs::read_dir(folder)?
            .filter_map(Result::ok)
            .filter(|entry| entry.path().extension().is_some_and(|extension| extension == "json"))
            .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
            .collect::<Vec<_>>();

        if threads.len() <= THREADS {
            return Ok(());
        }

        threads.sort();

        for (_, path) in &threads[..threads.len() - THREADS] {
            let _ = std::fs::remove_file(path);
        }

        Ok(())
    }
}

/// The whole thread a run speaks for: INCOMING alone when it repeats the stored history from
/// any of its messages on, and otherwise the STORED history followed by INCOMING.
///
/// Messages without IDs cannot be matched to stored ones, so they are taken as the whole thread.
pub(crate) fn merge(stored: &[Value], incoming: &[Value]) -> Vec<Value> {
    if incoming.is_empty() {
        return stored.to_vec();
    }

    let Some(first) = incoming.first().and_then(|message| message["id"].as_str()) else {
        return incoming.to_vec();
    };

    let repeated = stored.iter().position(|message| message["id"].as_str() == Some(first));

    let kept = repeated.unwrap_or(stored.len());

    stored[..kept].iter().chain(incoming).cloned().collect()
}

/// The thread ID in a request path, without its query and with percent-escapes decoded.
pub(crate) fn id_from_path(value: &str) -> String {
    let value = value.split('?').next().unwrap_or_default();
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;

    while index < bytes.len() {
        let escaped = (bytes[index] == b'%')
            .then(|| bytes.get(index + 1..index + 3))
            .flatten()
            .and_then(|hex| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok());

        match escaped {
            Some(byte) => {
                decoded.push(byte);
                index += 3;
            }

            None => {
                decoded.push(bytes[index]);
                index += 1;
            }
        }
    }

    String::from_utf8_lossy(&decoded).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(id: &str) -> Value {
        json!({"id": id, "role": "user", "content": id})
    }

    fn folder(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("krabb-ag-ui-{name}-{}", std::process::id()));

        let _ = std::fs::remove_dir_all(&folder);
        folder
    }

    #[test]
    fn new_messages_extend_the_thread_and_a_full_history_replaces_it() {
        let stored = [message("a"), message("b")];

        assert_eq!(merge(&stored, &[message("c")]), [message("a"), message("b"), message("c")]);

        let full = [message("a"), message("b"), message("c")];

        assert_eq!(merge(&stored, &full), full);

        let edited = [message("b"), message("d")];

        assert_eq!(merge(&stored, &edited), [message("a"), message("b"), message("d")]);

        assert_eq!(merge(&stored, &[]), stored);

        let unnamed = [json!({"role": "user", "content": "whole history"})];

        assert_eq!(merge(&stored, &unnamed), unnamed);
    }

    #[test]
    fn delete_paths_name_their_thread() {
        assert_eq!(id_from_path("chat%2F1?confirm=1"), "chat/1");
        assert_eq!(id_from_path("plain"), "plain");
        assert_eq!(id_from_path("bad%zz"), "bad%zz");
    }

    #[test]
    fn without_a_home_any_thread_id_runs_unkept() {
        let threads = Threads::off();
        let long = "x".repeat(ID_LIMIT + 1);

        assert_eq!(threads.load(&long).unwrap(), Thread::default());
        threads.save(&long, &Thread::default()).unwrap();
    }

    #[test]
    fn threads_round_trip_and_are_removed() {
        let threads = Threads::at(folder("round"));

        let thread = Thread { messages: vec![message("a")], state: Some(json!({"count": 1})) };

        threads.save("thread/../1", &thread).unwrap();

        assert_eq!(threads.load("thread/../1").unwrap(), thread);
        assert_eq!(threads.load("other").unwrap(), Thread::default());

        assert!(threads.remove("thread/../1").unwrap());
        assert!(!threads.remove("thread/../1").unwrap());

        assert!(threads.load("").is_err());
        assert!(threads.load(&"x".repeat(ID_LIMIT + 1)).is_err());
    }

    #[test]
    fn a_long_thread_drops_its_oldest_messages() {
        let threads = Threads::at(folder("long"));

        // A user's question, the assistant's tool call, and the tool's result, again and again.
        let roles = ["user", "assistant", "tool"];

        let messages = (0..42)
            .map(|index| {
                json!({"id": index.to_string(), "role": roles[index % 3],
                       "content": "x".repeat(64 * 1024)})
            })
            .collect::<Vec<_>>();

        threads.save("long", &Thread { messages, state: None }).unwrap();

        let kept = threads.load("long").unwrap().messages;

        assert!(kept.len() < 42 && !kept.is_empty());
        assert_eq!(kept.first().unwrap()["role"], "user");
        assert_eq!(kept.last().unwrap()["id"], "41");
    }
}
