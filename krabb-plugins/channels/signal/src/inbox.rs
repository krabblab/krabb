//! Stages, acknowledges, and persists the Signal event inbox.

use super::*;

pub(super) fn inbox_version() -> u8 {
    1
}

pub(super) fn first_sequence() -> u64 {
    1
}

impl Inbox {
    pub(super) fn events(&self, id: u64) -> krabb_core::Result<Vec<Value>> {
        let mut events = Vec::new();

        while events.len() < 32 {
            let Some(pending) = self.pending.get(events.len()) else { break };

            let mut event = pending.event.clone();

            event["gateway_sequence"] = json!(pending.sequence);

            let mut candidate = events.clone();

            candidate.push(event.clone());

            if response_fits(id, &candidate)? {
                events.push(event);
                continue;
            }

            if events.is_empty() {
                return Err(krabb_core::Error::Denied(
                    "Signal pending event exceeds the JSONL frame limit.".into(),
                ));
            }

            break;
        }

        Ok(events)
    }

    pub(super) fn stage(
        &mut self,
        events: impl IntoIterator<Item = Value>,
    ) -> krabb_core::Result<()> {
        let events = events
            .into_iter()
            .filter(|event| {
                event["id"].as_str().is_none_or(|id| {
                    !self.pending.iter().any(|pending| pending.event["id"].as_str() == Some(id))
                })
            })
            .collect::<Vec<_>>();

        if self.pending.len().saturating_add(events.len()) > QUEUE_LIMIT {
            return Err(krabb_core::Error::Denied("Signal inbox is full.".into()));
        }

        for event in &events {
            let sequence = self.next_sequence;
            let mut candidate = event.clone();

            candidate["gateway_sequence"] = json!(sequence);

            if !response_fits(u64::MAX, &[candidate])? {
                return Err(krabb_core::Error::Denied(
                    "Signal pending event exceeds the JSONL frame limit.".into(),
                ));
            }
        }

        let previous = self.clone();

        for event in events {
            self.pending.push(Pending { sequence: self.next_sequence, event });
            self.next_sequence = self.next_sequence.saturating_add(1).max(1);
        }

        match save_inbox(self) {
            Ok(()) => Ok(()),

            Err(error) => {
                *self = previous;
                Err(error)
            }
        }
    }

    pub(super) fn acknowledge(&mut self, sequence: u64) -> krabb_core::Result<()> {
        let Some(index) = self.pending.iter().position(|pending| pending.sequence == sequence)
        else {
            return (sequence < self.next_sequence).then_some(()).ok_or_else(|| {
                krabb_core::Error::Denied("Signal acknowledgement is stale.".into())
            });
        };

        let previous = self.clone();

        self.pending.remove(index);

        match save_inbox(self) {
            Ok(()) => Ok(()),

            Err(error) => {
                *self = previous;
                Err(error)
            }
        }
    }
}

fn response_fits(id: u64, events: &[Value]) -> krabb_core::Result<bool> {
    let response = Response::ok(id, json!({"events": events}));

    Ok(serde_json::to_vec(&response)?.len().saturating_add(1) <= krabb_core::jsonl::MAX)
}

pub(super) fn inbox_path() -> Option<PathBuf> {
    std::env::var_os("KRABB_HOME").map(|home| {
        krabb_file::location(
            &PathBuf::from(home),
            "data/plugins/signal/inbox.json",
            "signal-inbox.json",
        )
    })
}

#[cfg_attr(test, allow(dead_code))]
pub(super) fn receive_spool_path() -> Option<PathBuf> {
    std::env::var_os("KRABB_HOME").map(|home| {
        krabb_file::location(
            &PathBuf::from(home),
            "data/plugins/signal/receive.jsonl",
            "signal-receive.jsonl",
        )
    })
}

#[cfg_attr(test, allow(dead_code))]
pub(super) fn load_inbox() -> krabb_core::Result<Inbox> {
    let Some(path) = inbox_path() else {
        return Ok(Inbox::default());
    };

    let Some(bytes) = krabb_file::load(&path, INBOX_BYTES_LIMIT as u64).map_err(|error| {
        krabb_core::Error::Denied(format!("Signal inbox could not be loaded: {error}."))
    })?
    else {
        return Ok(Inbox::default());
    };

    let mut inbox = serde_json::from_slice::<Inbox>(&bytes)
        .map_err(|error| krabb_core::Error::Denied(format!("Signal inbox is invalid: {error}.")))?;

    if inbox.version != inbox_version() {
        return Err(krabb_core::Error::Denied("Signal inbox version is unsupported.".into()));
    }

    inbox.next_sequence = inbox.next_sequence.max(1);
    Ok(inbox)
}

pub(super) fn save_inbox(inbox: &Inbox) -> krabb_core::Result<()> {
    let bytes = serde_json::to_vec(inbox)?;

    if bytes.len() > INBOX_BYTES_LIMIT {
        return Err(krabb_core::Error::Denied(
            "Signal inbox exceeds the startup load limit.".into(),
        ));
    }

    let Some(path) = inbox_path() else {
        return Ok(());
    };

    krabb_file::save(path, bytes).map_err(|error| {
        krabb_core::Error::Denied(format!("Signal inbox could not be stored: {error}."))
    })
}
