//! Keeps each chat's newest reply token, so an answer uses LINE's free reply while it can.

use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

/// How long a token is trusted. LINE asks for a reply within about a minute; a margin keeps a
/// reply sent near the end from failing over to a push it could have avoided.
pub(crate) const FRESH: Duration = Duration::from_secs(50);

/// The most chats remembered at once, so a busy bot's memory stays bounded.
const CHATS: usize = 1024;

/// How long a delivery that went out as a reply is remembered, so the host's retry of the same
/// delivery does not push the replied part again.
const REPLIED: Duration = Duration::from_secs(60 * 60);

/// The most replied deliveries remembered at once.
const DELIVERIES: usize = 1024;

#[derive(Default)]
pub(crate) struct Tokens {
    chats: Mutex<HashMap<String, (String, Instant)>>,
    replied: Mutex<HashMap<String, Instant>>,
}

impl Tokens {
    /// Remembers TOKEN as CHAT's newest, received at RECEIVED.
    pub(crate) fn remember(&self, chat: &str, token: &str, received: Instant) {
        let mut chats = self.chats.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

        chats.retain(|_, (_, at)| at.elapsed() < FRESH);

        if chats.len() >= CHATS && !chats.contains_key(chat) {
            return;
        }

        chats.insert(chat.into(), (token.into(), received));
    }

    /// Takes CHAT's token when it is still fresh. A token answers once, so it is removed.
    pub(crate) fn take(&self, chat: &str) -> Option<String> {
        let mut chats = self.chats.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let (token, received) = chats.remove(chat)?;

        (received.elapsed() < FRESH).then_some(token)
    }

    /// Records that DELIVERY's first batch went out as a reply.
    pub(crate) fn replied(&self, delivery: &str) {
        let mut replied = self.replied.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

        replied.retain(|_, at| at.elapsed() < REPLIED);

        // A full map forgets its oldest delivery, whose retry is the least likely to come.
        if replied.len() >= DELIVERIES
            && let Some(oldest) =
                replied.iter().min_by_key(|(_, at)| **at).map(|(id, _)| id.clone())
        {
            replied.remove(&oldest);
        }

        replied.insert(delivery.into(), Instant::now());
    }

    /// Whether DELIVERY's first batch already went out as a reply.
    pub(crate) fn was_replied(&self, delivery: &str) -> bool {
        let replied = self.replied.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

        replied.get(delivery).is_some_and(|at| at.elapsed() < REPLIED)
    }
}
