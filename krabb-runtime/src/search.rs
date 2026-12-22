//! Finds past messages across saved conversations, for the person at this machine.
//!
//! It reads the conversations themselves, so nothing is indexed or stored twice. A caller
//! searches exactly the conversations it can already list: the CLI every one, and the terminal
//! client its own. Work sessions belong to tasks and schedules, and are in neither list.

use serde_json::{Value, json};

use krabb_core::types::{Content, Message, Role};

use crate::state::{Session, Store};

/// Messages one search returns, newest conversations first.
const RESULTS: usize = 50;

/// Longest search accepted, in characters.
const QUERY: usize = 256;

/// Characters of a message a result shows, and how many of them come before the match.
const EXCERPT: usize = 160;
const LEAD: usize = 40;

/// Messages shown on each side of the one a person opens.
const AROUND: usize = 3;

/// The messages in STORE that hold every word of QUERY, in conversations whose ID starts with
/// PREFIX.
pub(crate) fn search(store: &Store, query: &str, prefix: &str) -> Result<Value, String> {
    if query.chars().count() > QUERY {
        return Err(format!("Search for at most {QUERY} characters."));
    }

    let words = query.split_whitespace().map(str::to_lowercase).collect::<Vec<_>>();

    if words.is_empty() {
        return Err("Give at least one word to search for.".into());
    }

    let mut sessions = store
        .sessions
        .values()
        .filter(|session| !session.is_work() && session.id.starts_with(prefix))
        .collect::<Vec<_>>();

    sessions.sort_by(|left, right| {
        right.updated.cmp(&left.updated).then_with(|| left.id.cmp(&right.id))
    });

    let mut found = sessions
        .into_iter()
        .flat_map(|session| session.conversation().rev().map(move |message| (session, message)))
        .filter_map(|(session, message)| Some(result(session, message, excerpt(message, &words)?)));

    let items = found.by_ref().take(RESULTS).collect::<Vec<_>>();
    let more = found.next().is_some();

    Ok(json!({"items": items, "more": more}))
}

fn result(session: &Session, message: &Message, text: String) -> Value {
    json!({
        "session": session.id,
        "message": message.id,
        "role": message.role,
        "archived": session.archived,
        "updated": session.updated,
        "text": text,
    })
}

/// The part of MESSAGE around its first match, or nothing when a word is missing. Commands and
/// system replies are left out, or a search would find itself.
fn excerpt(message: &Message, words: &[String]) -> Option<String> {
    let text = spoken(message)?;
    let lower = text.to_lowercase();

    if !words.iter().all(|word| lower.contains(word.as_str())) {
        return None;
    }

    let at = words.iter().filter_map(|word| lower.find(word.as_str())).min()?;

    // Lowercasing can change a character's length in bytes, so the match is placed by counting.
    let start = lower[..at].chars().count().saturating_sub(LEAD);
    let total = text.chars().count();

    // Line breaks and terminal control characters would break the one line a result takes.
    let part = text
        .chars()
        .skip(start)
        .take(EXCERPT)
        .map(|character| if character.is_control() { ' ' } else { character })
        .collect::<String>();

    let part = part.split_whitespace().collect::<Vec<_>>().join(" ");
    let before = if start > 0 { "..." } else { "" };
    let after = if start + EXCERPT < total { "..." } else { "" };

    Some(format!("{before}{part}{after}"))
}

/// What a person or Krabb said in MESSAGE.
fn spoken(message: &Message) -> Option<String> {
    let system = message.id.starts_with("tui-system-")
        || message.sender.as_deref() == Some(krabb_core::types::SYSTEM);

    if system || !matches!(message.role, Role::User | Role::Assistant) {
        return None;
    }

    let text = message
        .content
        .iter()
        .filter_map(|content| match content {
            Content::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");

    let command = message.role == Role::User && text.starts_with(['/', '!']);

    (!command && !text.is_empty()).then_some(text)
}

/// SESSION with only the message ID and the few on each side of it.
pub(crate) fn around(session: &Session, id: &str) -> Option<Session> {
    let at = session.messages.iter().position(|message| message.id == id)?;
    let end = (at + AROUND + 1).min(session.messages.len());

    let mut session = session.clone();

    session.messages.truncate(end);
    session.messages.drain(..at.saturating_sub(AROUND));

    Some(session)
}

/// The search VALUE as the CLI prints it, each result with the command that opens it.
pub(crate) fn text(value: &Value) -> String {
    let items = value["items"].as_array().map(Vec::as_slice).unwrap_or_default();
    let word = |value: &Value| value.as_str().unwrap_or_default().to_owned();

    if items.is_empty() {
        return "No message matches.\nTry fewer words, or part of one.".into();
    }

    let noun = if items.len() == 1 { "Message" } else { "Messages" };
    let mut lines = vec![format!("{} {noun} Found", items.len())];

    for (index, item) in items.iter().enumerate() {
        let session = word(&item["session"]);
        let open = format!("{} --message {}", argument(&session), argument(&word(&item["message"])));

        let speaker = if item["role"] == "user" { "you" } else { "Krabb" };
        let archived = if item["archived"] == true { " | archived" } else { "" };

        lines.push(crate::format_tree_entry(
            &format!("{session} | {speaker}{archived}"),
            &[
                word(&item["text"]),
                format!("Open it with `krabb session show {open}`"),
            ],
            index + 1 == items.len(),
        ));
    }

    if value["more"] == true {
        lines.push(String::new());
        lines.push(format!("Only the newest {RESULTS} are shown, so add a word to narrow it."));
    }

    lines.join("\n")
}

/// VALUE as one shell argument. Message IDs come from chat platforms and other agents, so one
/// must not be able to add a command to the line a person copies.
fn argument(value: &str) -> String {
    let plain = |character: char| character.is_ascii_alphanumeric() || "-_.:/@".contains(character);

    if !value.is_empty() && value.chars().all(plain) {
        return value.to_owned();
    }

    let value = value.replace(char::is_control, "").replace('\'', r"'\''");

    format!("'{value}'")
}

#[cfg(test)]
mod tests;
