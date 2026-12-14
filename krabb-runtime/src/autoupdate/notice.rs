//! Sends a scheduled update's outcome to the one target the owner names: a channel, where it
//! goes to the owner's private conversation, or the TUI.

use std::sync::Mutex;

use tracing::warn;

use super::record::Outcome;
use crate::{Config, state};

pub(super) fn send(
    config: &Config,
    sessions: &Mutex<state::Store>,
    target: &str,
    outcome: &Outcome,
) {
    let Ok(mut store) = sessions.lock() else {
        return;
    };

    let Some(session) = conversation(config, &store, target) else {
        warn!(target, "The update notice has no conversation to go to, so it stays in the logs.");
        return;
    };

    let id = format!("update-{:?}-{}-{}", outcome.kind, outcome.version, outcome.at).to_lowercase();

    if let Err(error) = store.host_notice(&session, &id, &outcome.text) {
        warn!(%error, target, "The update notice could not be sent.");
    }
}

/// The owner's most recent conversation at TARGET: their private chat in a channel, or the
/// latest TUI conversation.
fn conversation(config: &Config, store: &state::Store, target: &str) -> Option<String> {
    let tui = krabb_core::scope::Principal::Client(target.to_owned());
    let owner = config.channels.get(target).and_then(|channel| channel.owner.as_deref());

    store
        .sessions
        .values()
        .filter(|session| session.kind == state::SessionKind::Conversation && !session.archived)
        .filter(|session| match owner {
            Some(owner) => {
                session.channel.as_deref() == Some(target)
                    && session.private
                    && (session.chat.as_deref() == Some(owner)
                        || session.origin.as_ref().and_then(|origin| origin.sender.as_deref())
                            == Some(owner))
            }

            None => {
                target == "tui" && crate::sharing::session_principal(session) == Some(tui.clone())
            }
        })
        .max_by_key(|session| session.updated)
        .map(|session| session.id.clone())
}
