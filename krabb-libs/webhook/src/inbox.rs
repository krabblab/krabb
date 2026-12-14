//! Verified events, saved before the provider hears they arrived, until the host acknowledges
//! them; message IDs already seen are remembered so a replayed delivery is dropped.

use std::path::PathBuf;

use krabb_core::types::Response;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The most events waiting for the host.
pub const QUEUE_LIMIT: usize = 256;

/// The most message IDs remembered against replays.
pub const MESSAGE_ID_LIMIT: usize = 1024;

/// The largest inbox file, so loading it at start stays bounded.
pub const BYTES_LIMIT: usize = 16 * 1024 * 1024;

/// The most events one poll returns.
const BATCH: usize = 32;

const VERSION: u8 = 1;

#[derive(Debug)]
pub enum StageError {
    Full,
    TooLarge,
    Store(krabb_core::Error),
}

#[derive(Clone, Deserialize, Serialize)]
struct Pending {
    sequence: u64,
    event: Value,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Inbox {
    #[serde(default = "version")]
    version: u8,
    #[serde(default = "first")]
    next_sequence: u64,
    #[serde(default)]
    pending: Vec<Pending>,
    #[serde(default)]
    message_ids: Vec<String>,
    /// The channel's name, as messages show it, such as `WhatsApp`.
    #[serde(skip)]
    label: String,
    #[serde(skip)]
    path: Option<PathBuf>,
}

fn version() -> u8 {
    VERSION
}

fn first() -> u64 {
    1
}

impl Default for Inbox {
    fn default() -> Self {
        Self {
            version: VERSION,
            next_sequence: first(),
            pending: Vec::new(),
            message_ids: Vec::new(),
            label: "Webhook".into(),
            path: None,
        }
    }
}

impl Inbox {
    /// The inbox LABEL keeps at PATH, or an empty one in memory without a path.
    pub fn load(label: &str, path: Option<PathBuf>) -> krabb_core::Result<Self> {
        let empty = Self { label: label.into(), path: path.clone(), ..Self::default() };

        let Some(location) = &path else {
            return Ok(empty);
        };

        let Some(bytes) = krabb_file::load(location, BYTES_LIMIT as u64).map_err(|error| {
            krabb_core::Error::Denied(format!("{label} inbox could not be loaded: {error}."))
        })?
        else {
            return Ok(empty);
        };

        let mut inbox = serde_json::from_slice::<Self>(&bytes).map_err(|error| {
            krabb_core::Error::Denied(format!("{label} inbox is invalid: {error}."))
        })?;

        if inbox.version != VERSION {
            return Err(krabb_core::Error::Denied(format!(
                "{label} inbox version is unsupported."
            )));
        }

        if inbox.message_ids.len() > MESSAGE_ID_LIMIT {
            return Err(krabb_core::Error::Denied(format!(
                "{label} message ID ledger is too large."
            )));
        }

        inbox.label = label.into();
        inbox.path = path;

        for id in inbox.pending_ids() {
            inbox.remember(&id);
        }

        inbox.next_sequence = inbox.next_sequence.max(1);
        Ok(inbox)
    }

    /// An in-memory inbox already holding EVENTS, as if each had been staged.
    #[doc(hidden)]
    pub fn with_events(events: impl IntoIterator<Item = Value>) -> Self {
        let mut inbox = Self::default();

        for event in events {
            let sequence = inbox.next_sequence;

            inbox.next_sequence = inbox.next_sequence.saturating_add(1).max(1);
            inbox.pending.push(Pending { sequence, event });
        }

        for id in inbox.pending_ids() {
            inbox.remember(&id);
        }

        inbox
    }

    /// The waiting events that fit one response to call ID, each with its `gateway_sequence`.
    pub fn events(&mut self, id: u64) -> krabb_core::Result<Vec<Value>> {
        let mut events = Vec::new();

        while events.len() < BATCH {
            let Some(pending) = self.pending.get(events.len()) else { break };

            let mut event = pending.event.clone();

            event["gateway_sequence"] = json!(pending.sequence);

            let mut candidate = events.clone();

            candidate.push(event.clone());

            if fits(id, &candidate)? {
                events.push(event);
                continue;
            }

            if events.is_empty() {
                return Err(krabb_core::Error::Denied(format!(
                    "{} pending event exceeds the JSONL frame limit.",
                    self.label
                )));
            }

            break;
        }

        Ok(events)
    }

    /// Saves EVENTS not seen before, so a replayed delivery is acknowledged but not repeated.
    pub fn stage(&mut self, events: impl IntoIterator<Item = Value>) -> Result<(), StageError> {
        let mut seen = self.message_ids.clone();

        seen.extend(self.pending_ids());

        let events = events
            .into_iter()
            .filter(|event| {
                let Some(id) = event["id"].as_str() else { return true };

                if seen.iter().any(|value| value == id) {
                    return false;
                }

                seen.push(id.to_owned());
                true
            })
            .collect::<Vec<_>>();

        if events.is_empty() {
            return Ok(());
        }

        if self.pending.len().saturating_add(events.len()) > QUEUE_LIMIT {
            return Err(StageError::Full);
        }

        let mut sequence = self.next_sequence;

        for event in &events {
            let mut candidate = event.clone();

            candidate["gateway_sequence"] = json!(sequence);

            if !fits(u64::MAX, &[candidate]).map_err(StageError::Store)? {
                return Err(StageError::TooLarge);
            }

            sequence = sequence.saturating_add(1).max(1);
        }

        let previous = self.clone();

        for event in events {
            if let Some(id) = event["id"].as_str() {
                self.remember(id);
            }

            self.pending.push(Pending { sequence: self.next_sequence, event });
            self.next_sequence = self.next_sequence.saturating_add(1).max(1);
        }

        self.save().map_err(|error| {
            *self = previous;
            StageError::Store(error)
        })
    }

    /// Drops the event SEQUENCE names once the host has it. Acknowledging it again is fine.
    pub fn acknowledge(&mut self, sequence: u64) -> krabb_core::Result<()> {
        let Some(index) = self.pending.iter().position(|pending| pending.sequence == sequence)
        else {
            return (sequence < self.next_sequence).then_some(()).ok_or_else(|| {
                krabb_core::Error::Denied(format!("{} acknowledgement is stale.", self.label))
            });
        };

        let previous = self.clone();

        self.pending.remove(index);

        self.save().inspect_err(|_| *self = previous)
    }

    /// How many events wait for the host.
    pub fn waiting(&self) -> usize {
        self.pending.len()
    }

    fn pending_ids(&self) -> Vec<String> {
        self.pending
            .iter()
            .filter_map(|pending| pending.event["id"].as_str().map(str::to_owned))
            .collect()
    }

    fn remember(&mut self, id: &str) {
        if self.message_ids.iter().any(|value| value == id) {
            return;
        }

        // A full ledger forgets the oldest ID no waiting event still needs.
        if self.message_ids.len() >= MESSAGE_ID_LIMIT
            && let Some(index) = self.message_ids.iter().position(|value| {
                !self.pending.iter().any(|pending| pending.event["id"].as_str() == Some(value))
            })
        {
            self.message_ids.remove(index);
        }

        if self.message_ids.len() < MESSAGE_ID_LIMIT {
            self.message_ids.push(id.into());
        }
    }

    fn save(&self) -> krabb_core::Result<()> {
        let bytes = serde_json::to_vec(self)?;

        if bytes.len() > BYTES_LIMIT {
            return Err(krabb_core::Error::Denied(format!(
                "{} inbox exceeds the startup load limit.",
                self.label
            )));
        }

        let Some(path) = &self.path else {
            return Ok(());
        };

        krabb_file::save(path, bytes).map_err(|error| {
            krabb_core::Error::Denied(format!("{} inbox could not be stored: {error}.", self.label))
        })
    }
}

fn fits(id: u64, events: &[Value]) -> krabb_core::Result<bool> {
    let response = Response::ok(id, json!({"events": events}));

    Ok(serde_json::to_vec(&response)?.len().saturating_add(1) <= krabb_core::jsonl::MAX)
}
