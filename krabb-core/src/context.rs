//! Provider-neutral context budgets and conversation boundaries.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Content, Error, Message, Result, Role, types::ToolSpec};

/// Opaque continuation data, interpreted only by its originating provider and model.
/// It is stored with the assistant turn and never displayed or treated as instructions.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct State {
    pub provider: String,
    pub model: String,
    pub data: String,
}

impl State {
    pub fn valid(&self) -> bool {
        !self.provider.is_empty()
            && self.provider.len() <= 64
            && !self.model.is_empty()
            && self.model.len() <= 256
            && self.data.len() <= 256 * 1024
    }
}

/// Host-selected generation bounds. Summary turns must not search or execute tools.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Generation {
    pub output: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<crate::execution::Limits>,
    #[serde(default)]
    pub summary: bool,
    #[serde(default)]
    pub search: bool,
}

/// A provider's total context capacity and the space reserved for generation.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Window {
    pub tokens: u64,
    pub output: u64,
}

impl Window {
    pub fn input(self) -> Result<u64> {
        if self.tokens == 0
            || self.tokens > u32::MAX as u64
            || self.output == 0
            || self.output >= self.tokens
        {
            return Err(Error::Protocol("Invalid model context budget.".into()));
        }

        Ok(self.tokens - self.output)
    }
}

/// Optional model metadata returned by `model.info`.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Profile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution: Option<crate::execution::Profile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<Window>,
    /// The larger window of a request that cannot search, for a provider whose own search accepts
    /// less than its models do. `window` always fits, also for a host that does not know this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub without_search: Option<Window>,
    #[serde(default)]
    pub compact: bool,
    #[serde(default)]
    pub search: bool,
}

impl Profile {
    /// Keeps the window that a request has, which depends on whether it may SEARCH.
    pub fn settle(&mut self, search: bool) {
        let larger = self.without_search.take();

        if !search && larger.is_some() {
            self.window = larger;
        }
    }
}

/// A request for provider-native compaction, when advertised by the provider.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CompactRequest {
    pub model: String,
    pub messages: Vec<Message>,
    pub max_tokens: u64,
    /// Total generation allowance, including any provider-internal summarization work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<u64>,
}

/// Portable compacted history; providers normalize their native results here.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct CompactReply {
    pub text: String,
}

/// The message ID of the host's permission summary, which providers may use to detect it.
pub const PERMISSIONS: &str = "krabb-context-permissions";

/// Estimated framing cost of one message, tool, or tool call.
pub const OVERHEAD: u64 = 16;

const IMAGE: u64 = 768;

/// A conservative estimate, not a substitute for a provider's tokenizer.
pub fn text_tokens(text: &str) -> u64 {
    let compact = text
        .bytes()
        .filter(|byte| byte.is_ascii_alphanumeric() || byte.is_ascii_whitespace())
        .count() as u64;

    compact.div_ceil(3).saturating_add(text.len() as u64 - compact)
}

pub fn value_tokens(value: &Value) -> u64 {
    match value {
        Value::Null => 0,
        Value::String(text) => text_tokens(text),
        Value::Array(items) => items
            .iter()
            .fold(0_u64, |sum, item| sum.saturating_add(value_tokens(item)).saturating_add(1)),
        Value::Object(fields) => fields.iter().fold(0_u64, |sum, (key, value)| {
            sum.saturating_add(text_tokens(key))
                .saturating_add(value_tokens(value))
                .saturating_add(4)
        }),
        _ => 4,
    }
}

pub fn estimate(messages: &[Message], tools: &[ToolSpec]) -> u64 {
    let tools = tools.iter().fold(256_u64, |sum, tool| {
        sum.saturating_add(text_tokens(&tool.name))
            .saturating_add(tool.description.as_deref().map_or(0, text_tokens))
            .saturating_add(value_tokens(&tool.schema))
            .saturating_add(OVERHEAD)
    });

    messages.iter().fold(tools, |sum, message| {
        message.content.iter().fold(sum.saturating_add(OVERHEAD), |sum, content| {
            let tokens = match content {
                Content::Text { text } => text_tokens(text),
                Content::Image { .. } => IMAGE,
                Content::Context { state } => text_tokens(&state.data),

                Content::ToolCall { name, args, .. } => {
                    text_tokens(name).saturating_add(value_tokens(args)).saturating_add(OVERHEAD)
                }

                content => text_tokens(&content.render()),
            };

            sum.saturating_add(tokens)
        })
    })
}

/// Retain complete recent user turns; never split an assistant/tool exchange.
pub fn boundary(messages: &[Message], retain: usize) -> Option<usize> {
    let mut users = messages.iter().enumerate().rev().filter(|(_, item)| item.role == Role::User);

    let boundary = users.nth(retain.saturating_sub(1))?.0;

    users.next().map(|_| boundary)
}

/// The ID of the host's note that tells a model whether its provider's own web search is on.
pub const SEARCH_NOTE: &str = "krabb-web-search";

/// What the note says when search is off because of REASON, a sentence that ends in a period.
pub fn search_off(reason: &str) -> String {
    format!(
        "Web search: off, because {reason} When a request needs a web search, say in one sentence \
         that it is off and why, with the fix when there is one, then answer what you can without \
         it. Never present what you already know as searched. Do not use another search service in \
         its place, such as a search engine opened with a fetch tool or the shell, unless the \
         person asks for that one. A search tool listed among your tools is fine, since the owner \
         installed it."
    )
}

/// Turns the host's note in MESSAGES into one that search is off because of REASON, for a
/// provider that finds out only while it builds the request.
pub fn drop_search(messages: &mut Vec<Message>, reason: &str) {
    let content = vec![Content::Text { text: search_off(reason) }];

    if let Some(note) = messages.iter_mut().find(|message| message.id == SEARCH_NOTE) {
        note.content = content;
        return;
    }

    let session = messages.first().map(|message| message.session.clone()).unwrap_or_default();
    let end = messages.iter().take_while(|message| message.role == Role::System).count();

    messages.insert(
        end,
        Message { id: SEARCH_NOTE.into(), session, role: Role::System, sender: None, content },
    );
}

/// Last resort after compaction: remove one complete old turn, retaining system messages.
pub fn truncate(messages: &mut Vec<Message>) -> bool {
    let Some(protected) = messages.iter().rposition(|message| message.role == Role::User) else {
        return false;
    };

    let Some(start) = messages[..protected].iter().position(|message| message.role != Role::System)
    else {
        return false;
    };

    let end = (start + 1..=protected)
        .find(|index| messages[*index].role == Role::User)
        .unwrap_or(protected);

    let mut index = 0;

    messages.retain(|message| {
        let keep = index < start || index >= end || message.role == Role::System;
        index += 1;
        keep
    });

    true
}

#[cfg(test)]
mod tests;
