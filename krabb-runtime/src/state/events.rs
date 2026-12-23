//! Channel offsets, seen event IDs, and deferred events.

use super::*;

impl Store {
    pub fn offset(&self, channel: &str) -> i64 {
        self.offsets.get(channel).copied().unwrap_or_default()
    }

    pub fn known(&self, channel: &str, id: &str) -> bool {
        self.seen.contains_key(&seen_key(channel, id))
    }

    /// The oldest deferred event of CHANNEL that can go on. One whose chat finds no room for a
    /// conversation waits, so it never holds up the chats that have one.
    pub fn deferred_event(&self, channel: &str) -> Option<serde_json::Value> {
        self.deferred
            .get(channel)?
            .iter()
            .find(|event| {
                let thread = crate::event_id(&event["thread"]);

                crate::event_id(&event["chat"]).is_none_or(|chat| {
                    !self.crowded(&crate::session_id(channel, &chat, thread.as_deref()))
                })
            })
            .cloned()
    }

    pub fn has_deferred_event(&self, channel: &str, id: &str) -> bool {
        self.deferred.get(channel).is_some_and(|events| {
            events.iter().any(|event| {
                event["id"].as_i64().is_some_and(|value| value.to_string() == id)
                    || event["id"].as_str() == Some(id)
            })
        })
    }

    pub fn deferred_acknowledged(&self, channel: &str, id: &str) -> bool {
        self.deferred_acknowledged.contains(&seen_key(channel, id))
    }

    pub fn mark_deferred_acknowledged(&mut self, channel: &str, id: &str) -> std::io::Result<()> {
        let key = seen_key(channel, id);

        if self.deferred_acknowledged.contains(&key) || !self.has_deferred_event(channel, id) {
            return Ok(());
        }

        self.change(|store| {
            store.deferred_acknowledged.insert(key);
        })
    }

    pub fn defer_event(&mut self, channel: &str, event: serde_json::Value) -> std::io::Result<()> {
        let already_deferred = self
            .deferred
            .get(channel)
            .is_some_and(|events| events.iter().any(|current| current["id"] == event["id"]));

        if already_deferred {
            return Ok(());
        }

        if self.deferred.get(channel).map_or(0, Vec::len) >= LIMIT {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "Deferred channel event limit reached.",
            ));
        }

        let mut candidate = serde_json::to_value(&*self).map_err(std::io::Error::other)?;

        let deferred = candidate
            .get_mut("deferred")
            .and_then(serde_json::Value::as_object_mut)
            .ok_or_else(|| std::io::Error::other("Session state has invalid deferred storage."))?;

        let events = deferred.entry(channel).or_insert_with(|| serde_json::json!([]));

        events
            .as_array_mut()
            .ok_or_else(|| std::io::Error::other("Session state has invalid deferred events."))?
            .push(event.clone());

        let bytes = serde_json::to_vec_pretty(&candidate).map_err(std::io::Error::other)?;

        if bytes.len() as u64 > BYTE_LIMIT {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "Deferred channel event storage limit reached.",
            ));
        }

        self.change(|store| {
            let events = store.deferred.entry(channel.into()).or_default();
            events.push(event);
        })
    }

    pub fn commit(&mut self, channel: &str, id: &str, offset: Option<i64>) -> std::io::Result<()> {
        self.commit_event(channel, id, offset, false)
    }

    pub fn commit_retained(
        &mut self,
        channel: &str,
        id: &str,
        offset: Option<i64>,
    ) -> std::io::Result<()> {
        self.commit_event(channel, id, offset, true)
    }

    fn commit_event(
        &mut self,
        channel: &str,
        id: &str,
        offset: Option<i64>,
        retained: bool,
    ) -> std::io::Result<()> {
        let key = seen_key(channel, id);

        self.change(|store| {
            store.seen.insert(key.clone(), seen_now());

            if !retained && let Some(events) = store.deferred.get_mut(channel) {
                events.retain(|event| {
                    event["id"].as_i64().is_none_or(|value| value.to_string() != id)
                        && event["id"].as_str() != Some(id)
                });

                if events.is_empty() {
                    store.deferred.remove(channel);
                }
            }

            if !retained {
                store.deferred_acknowledged.remove(&key);
            }

            if let Some(offset) = offset {
                store
                    .offsets
                    .entry(channel.into())
                    .and_modify(|current| *current = (*current).max(offset))
                    .or_insert(offset);
            }

            trim_seen(&mut store.seen, Some(&key));
        })
    }
}

pub(super) fn trim_seen(seen: &mut BTreeMap<String, u64>, keep: Option<&str>) {
    if seen.len() <= SEEN_LIMIT {
        return;
    }

    let excess = seen.len() - SEEN_LIMIT;

    let mut entries = seen
        .iter()
        .filter(|(key, _)| Some(key.as_str()) != keep)
        .map(|(key, timestamp)| (key.clone(), *timestamp))
        .collect::<Vec<_>>();

    entries.sort_by(|(left_key, left_time), (right_key, right_time)| {
        left_time.cmp(right_time).then_with(|| left_key.cmp(right_key))
    });

    for (key, _) in entries.into_iter().take(excess) {
        seen.remove(&key);
    }
}

pub(super) fn seen_key(channel: &str, id: &str) -> String {
    let key = format!("{channel}\0{id}");

    if key.len() <= SEEN_KEY_LIMIT {
        return key;
    }

    let mut hash = Sha256::new();

    hash.update(key.as_bytes());
    format!("#oversized:{}", crate::hex_digest(hash.finalize()))
}

fn seen_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |value| value.as_nanos().min(u128::from(u64::MAX)) as u64)
}
