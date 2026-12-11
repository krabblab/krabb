//! Stages, acknowledges, and persists the Slack event inbox.

use super::*;

pub(super) fn inbox_version() -> u8 {
    1
}

pub(super) fn first_sequence() -> u64 {
    1
}

pub(super) fn history_pending() -> bool {
    true
}

fn persisted_event(event: &Value) -> Value {
    let mut event = event.clone();

    let Some(text) = event["text"].as_str().filter(|text| !text.is_empty()).map(str::to_owned)
    else {
        return event;
    };

    if let Some(content) = event["content"].as_array_mut() {
        content.retain(|item| !(item["kind"] == "text" && item["text"] == text));
    }

    event
}

fn exposed_event(event: &Value) -> Value {
    let mut event = event.clone();

    let Some(text) = event["text"].as_str().filter(|text| !text.is_empty()).map(str::to_owned)
    else {
        return event;
    };

    let has_text = event["content"].as_array().is_some_and(|content| {
        content.iter().any(|item| item["kind"] == "text" && item["text"] == text)
    });

    if !has_text {
        if let Some(content) = event["content"].as_array_mut() {
            content.insert(0, json!({"kind": "text", "text": text}));
        } else {
            event["content"] = json!([{"kind": "text", "text": text}]);
        }
    }

    event
}

impl Inbox {
    pub(super) fn pending_event(&self) -> Option<Value> {
        let pending = self.pending.first()?;
        let mut event = exposed_event(&pending.event);

        event["gateway_sequence"] = json!(pending.sequence);
        Some(event)
    }

    pub(super) fn stage(
        &mut self,
        events: impl IntoIterator<Item = StagedEvent>,
        attachments: &BTreeMap<String, Attachment>,
        channel: &str,
        scanned: Option<&str>,
        cursor: Option<&str>,
    ) -> krabb_core::Result<()> {
        let events = events.into_iter().collect::<Vec<_>>();
        let staged = self.staged(&events, attachments, channel, scanned, cursor)?;

        save_inbox(&staged)?;
        *self = staged;
        Ok(())
    }

    pub(super) fn stage_socket(
        &mut self,
        events: impl IntoIterator<Item = StagedEvent>,
        attachments: &BTreeMap<String, Attachment>,
        channel: &str,
    ) -> krabb_core::Result<()> {
        let events = events.into_iter().collect::<Vec<_>>();
        let staged = self.staged_with_history(&events, attachments, channel, None, None, false)?;

        save_inbox(&staged)?;
        *self = staged;
        Ok(())
    }

    fn staged(
        &self,
        events: &[StagedEvent],
        attachments: &BTreeMap<String, Attachment>,
        channel: &str,
        scanned: Option<&str>,
        cursor: Option<&str>,
    ) -> krabb_core::Result<Self> {
        self.staged_with_history(events, attachments, channel, scanned, cursor, true)
    }

    fn staged_with_history(
        &self,
        events: &[StagedEvent],
        attachments: &BTreeMap<String, Attachment>,
        channel: &str,
        scanned: Option<&str>,
        cursor: Option<&str>,
        history: bool,
    ) -> krabb_core::Result<Self> {
        if self.pending.len().saturating_add(events.len()) > INBOX_LIMIT {
            return Err(krabb_core::Error::Denied("Slack inbox is full.".into()));
        }

        for (event, _, _, _) in events {
            if serde_json::to_vec(&persisted_event(event))?.len() > EVENT_BYTES_LIMIT {
                return Err(krabb_core::Error::Denied(
                    "Slack normalized event exceeds the size limit.".into(),
                ));
            }
        }

        let mut staged = self.clone();

        staged.attachments = attachments.clone();

        if let Some(timestamp) = scanned {
            staged.stage_scan(channel, timestamp, cursor);
        } else if let Some(cursor) = cursor {
            staged.cursors.insert(channel.to_owned(), cursor.to_owned());
        } else {
            staged.cursors.remove(channel);
        }

        for (event, channel, timestamp, envelope) in events {
            staged.pending.push(Pending {
                sequence: staged.next_sequence,
                event: persisted_event(event),
                history,
                channel: channel.clone(),
                timestamp: timestamp.clone(),
                envelope: envelope.clone(),
            });

            if !history
                && let (Some(channel), Some(timestamp)) = (channel.as_deref(), timestamp.as_deref())
            {
                staged.remember_socket(channel, timestamp);
            }

            staged.next_sequence = staged.next_sequence.saturating_add(1).max(1);
        }

        staged.retain_attachments();
        Ok(staged)
    }

    pub(super) fn fitting_count(
        &self,
        events: &[StagedEvent],
        attachments: &BTreeMap<String, Attachment>,
        channel: &str,
        scanned: Option<&str>,
        cursor: Option<&str>,
    ) -> krabb_core::Result<usize> {
        let mut low = 0;
        let mut high = events.len().min(INBOX_LIMIT.saturating_sub(self.pending.len()));

        while low < high {
            let middle = low + (high - low).div_ceil(2);

            let candidate =
                self.staged(&events[..middle], attachments, channel, scanned, cursor)?;

            if serde_json::to_vec(&candidate)?.len() <= INBOX_BYTES_LIMIT {
                low = middle;
            } else {
                high = middle - 1;
            }
        }

        Ok(low)
    }

    pub(super) fn serialized_size(&self) -> krabb_core::Result<usize> {
        Ok(serde_json::to_vec(self)?.len())
    }

    pub(super) fn acknowledge(&mut self, sequence: u64) -> krabb_core::Result<()> {
        let Some(index) = self.pending.iter().position(|item| item.sequence == sequence) else {
            return (sequence < self.next_sequence).then_some(()).ok_or_else(|| {
                krabb_core::Error::Denied("Slack acknowledgement is stale.".into())
            });
        };

        let previous = self.clone();
        let pending = self.pending.remove(index);

        if pending.history
            && let (Some(channel), Some(timestamp)) =
                (pending.channel.as_deref(), pending.timestamp.as_deref())
            && !self.cursors.contains_key(channel)
        {
            let current = self.channels.entry(channel.to_owned()).or_default();

            if slack_timestamp_after(timestamp, current) {
                *current = timestamp.to_owned();
            }
        }

        self.retain_attachments();

        match save_inbox(self) {
            Ok(()) => Ok(()),

            Err(error) => {
                *self = previous;
                Err(error)
            }
        }
    }

    pub(super) fn watermark(&self, channel: &str) -> Option<String> {
        [self.channels.get(channel), self.scanned.get(channel)]
            .into_iter()
            .flatten()
            .max_by(|left, right| slack_timestamp_cmp(left, right))
            .cloned()
    }

    fn stage_scan(&mut self, channel: &str, timestamp: &str, cursor: Option<&str>) {
        let current = self.scanned.entry(channel.to_owned()).or_default();

        if slack_timestamp_after(timestamp, current) {
            *current = timestamp.to_owned();
        }

        match cursor {
            Some(cursor) => {
                self.cursors.insert(channel.to_owned(), cursor.to_owned());
            }

            None => {
                self.cursors.remove(channel);
            }
        }
    }

    pub(super) fn remember_socket(&mut self, channel: &str, timestamp: &str) {
        self.socket.entry(channel.to_owned()).or_default().insert(timestamp.to_owned());

        while self.socket.values().map(BTreeSet::len).sum::<usize>() > SOCKET_EVENT_LIMIT {
            let Some(channel) = self.socket.keys().next().cloned() else { break };

            let Some(timestamp) =
                self.socket.get(&channel).and_then(|timestamps| timestamps.iter().next().cloned())
            else {
                self.socket.remove(&channel);
                continue;
            };

            let remove_channel = self.socket.get_mut(&channel).is_some_and(|timestamps| {
                timestamps.remove(&timestamp);
                timestamps.is_empty()
            });

            if remove_channel {
                self.socket.remove(&channel);
            }
        }
    }

    fn retain_attachments(&mut self) {
        let referenced = self
            .pending
            .iter()
            .flat_map(|pending| pending.event["content"].as_array().into_iter().flatten())
            .filter_map(|content| content["uri"].as_str())
            .filter_map(|uri| uri.strip_prefix("slack://file/"))
            .filter(|id| safe_id(id))
            .collect::<BTreeSet<_>>();

        self.attachments.retain(|id, _| referenced.contains(id.as_str()));
    }
}

pub(super) fn socket_timestamp_seen(socket_events: &BTreeSet<String>, timestamp: &str) -> bool {
    socket_events.contains(timestamp)
}

pub(super) fn inbox_path() -> Option<PathBuf> {
    std::env::var_os("KRABB_HOME").map(|home| {
        krabb_file::location(
            &PathBuf::from(home),
            "data/plugins/slack/inbox.json",
            "slack-inbox.json",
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
        krabb_core::Error::Denied(format!("Slack inbox could not be loaded: {error}."))
    })?
    else {
        return Ok(Inbox {
            version: inbox_version(),
            next_sequence: first_sequence(),
            ..Inbox::default()
        });
    };

    let mut inbox = serde_json::from_slice::<Inbox>(&bytes)
        .map_err(|error| krabb_core::Error::Denied(format!("Slack inbox is invalid: {error}.")))?;

    if inbox.version != inbox_version() {
        return Err(krabb_core::Error::Denied("Slack inbox version is unsupported.".into()));
    }

    inbox.next_sequence = inbox.next_sequence.max(1);

    Ok(inbox)
}

pub(super) fn save_inbox(inbox: &Inbox) -> krabb_core::Result<()> {
    let bytes = serde_json::to_vec(inbox)?;

    if bytes.len() > INBOX_BYTES_LIMIT {
        return Err(krabb_core::Error::Denied(
            "Slack inbox exceeds the startup load limit.".into(),
        ));
    }

    let Some(path) = inbox_path() else {
        return Ok(());
    };

    krabb_file::save(path, bytes).map_err(|error| {
        krabb_core::Error::Denied(format!("Slack inbox could not be stored: {error}."))
    })
}

pub(super) fn slack_timestamp_after(left: &str, right: &str) -> bool {
    slack_timestamp_cmp(left, right) == Ordering::Greater
}

pub(super) fn slack_timestamp_cmp(left: &str, right: &str) -> Ordering {
    let left = left.split_once('.').unwrap_or((left, ""));

    let right = right.split_once('.').unwrap_or((right, ""));

    left.0
        .len()
        .cmp(&right.0.len())
        .then_with(|| left.0.cmp(right.0))
        .then_with(|| left.1.cmp(right.1))
}
