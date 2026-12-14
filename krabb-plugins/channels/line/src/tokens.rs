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

#[derive(Default)]
pub(crate) struct Tokens {
    chats: Mutex<HashMap<String, (String, Instant)>>,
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
}
