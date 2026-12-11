//! Stages, acknowledges, and persists the WhatsApp event inbox.

use super::*;

pub(super) fn inbox_version() -> u8 {
    1
}

pub(super) fn first_sequence() -> u64 {
    1
}

#[derive(Debug)]
pub(super) enum InboxStageError {
    Full,
    TooLarge,
    Store(krabb_core::Error),
}

impl Inbox {
    #[cfg(test)]
    pub(super) fn with_events(events: impl IntoIterator<Item = Value>) -> Self {
        let mut inbox =
            Self { version: inbox_version(), next_sequence: first_sequence(), ..Self::default() };

        inbox.pending = events
            .into_iter()
            .map(|event| {
                let sequence = inbox.next_sequence;

                inbox.next_sequence = inbox.next_sequence.saturating_add(1).max(1);
                Pending { sequence, event }
            })
            .collect();
        let ids = inbox
            .pending
            .iter()
            .filter_map(|pending| pending.event["id"].as_str().map(str::to_owned))
            .collect::<Vec<_>>();

        for id in ids {
            inbox.remember_message_id(&id);
        }

        inbox
    }

    pub(super) fn events(&mut self, id: u64) -> krabb_core::Result<Vec<Value>> {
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
                    "WhatsApp pending event exceeds the JSONL frame limit.".into(),
                ));
            }

            break;
        }

        Ok(events)
    }

    pub(super) fn stage(
        &mut self,
        events: impl IntoIterator<Item = Value>,
    ) -> Result<(), InboxStageError> {
        let mut seen = self.message_ids.clone();

        seen.extend(
            self.pending
                .iter()
                .filter_map(|pending| pending.event["id"].as_str().map(str::to_owned)),
        );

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
            return Err(InboxStageError::Full);
        }

        let mut sequence = self.next_sequence;

        for event in &events {
            let mut candidate = event.clone();

            candidate["gateway_sequence"] = json!(sequence);

            if !response_fits(u64::MAX, &[candidate]).map_err(InboxStageError::Store)? {
                return Err(InboxStageError::TooLarge);
            }

            sequence = sequence.saturating_add(1).max(1);
        }

        let previous = self.clone();

        for event in events {
            if let Some(id) = event["id"].as_str() {
                self.remember_message_id(id);
            }

            self.pending.push(Pending { sequence: self.next_sequence, event });
            self.next_sequence = self.next_sequence.saturating_add(1).max(1);
        }

        match save_inbox(self) {
            Ok(()) => Ok(()),

            Err(error) => {
                *self = previous;
                Err(InboxStageError::Store(error))
            }
        }
    }

    fn remember_message_id(&mut self, id: &str) {
        if self.message_ids.iter().any(|value| value == id) {
            return;
        }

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

    pub(super) fn acknowledge(&mut self, sequence: u64) -> krabb_core::Result<()> {
        let Some(index) = self.pending.iter().position(|pending| pending.sequence == sequence)
        else {
            return (sequence < self.next_sequence).then_some(()).ok_or_else(|| {
                krabb_core::Error::Denied("WhatsApp acknowledgement is stale.".into())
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
            "data/plugins/whatsapp/inbox.json",
            "whatsapp-inbox.json",
        )
    })
}

#[cfg_attr(test, allow(dead_code))]
pub(super) fn load_inbox() -> krabb_core::Result<Inbox> {
    let Some(path) = inbox_path() else {
        return Ok(Inbox {
            version: inbox_version(),
            next_sequence: first_sequence(),
            ..Inbox::default()
        });
    };

    let Some(bytes) = krabb_file::load(&path, INBOX_BYTES_LIMIT as u64).map_err(|error| {
        krabb_core::Error::Denied(format!("WhatsApp inbox could not be loaded: {error}."))
    })?
    else {
        return Ok(Inbox {
            version: inbox_version(),
            next_sequence: first_sequence(),
            ..Inbox::default()
        });
    };

    let mut inbox = serde_json::from_slice::<Inbox>(&bytes).map_err(|error| {
        krabb_core::Error::Denied(format!("WhatsApp inbox is invalid: {error}."))
    })?;

    if inbox.version != inbox_version() {
        return Err(krabb_core::Error::Denied("WhatsApp inbox version is unsupported.".into()));
    }

    if inbox.message_ids.len() > MESSAGE_ID_LIMIT {
        return Err(krabb_core::Error::Denied("WhatsApp message ID ledger is too large.".into()));
    }

    let pending_ids = inbox
        .pending
        .iter()
        .filter_map(|pending| pending.event["id"].as_str().map(str::to_owned))
        .collect::<Vec<_>>();

    for id in pending_ids {
        inbox.remember_message_id(&id);
    }

    inbox.next_sequence = inbox.next_sequence.max(1);
    Ok(inbox)
}

fn save_inbox(inbox: &Inbox) -> krabb_core::Result<()> {
    let bytes = serde_json::to_vec(inbox)?;

    if bytes.len() > INBOX_BYTES_LIMIT {
        return Err(krabb_core::Error::Denied(
            "WhatsApp inbox exceeds the startup load limit.".into(),
        ));
    }

    let Some(path) = inbox_path() else {
        return Ok(());
    };

    krabb_file::save(path, bytes).map_err(|error| {
        krabb_core::Error::Denied(format!("WhatsApp inbox could not be stored: {error}."))
    })
}
