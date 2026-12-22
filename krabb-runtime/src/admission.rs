//! Decides whether a channel event may reach the agent, use tools, schedule, or run shell.

use super::*;

pub(crate) fn allowed(policy: &ChannelConfig, event: &serde_json::Value, chat: &str) -> bool {
    let private = event["private"] == true;

    if !private && policy.allow.is_empty() {
        return false;
    }

    if !private && !policy.allow.is_empty() && !policy.allow.iter().any(|value| value == chat) {
        return false;
    }

    // Native commands and bot-addressed commands are addressed as explicitly as a mention.
    if let Some(marker) = policy.mention.as_deref()
        && event["addressed"] != true
        && !event["text"].as_str().is_some_and(|text| mentions(text, marker))
    {
        return false;
    }

    if !policy.topic.is_empty() && !policy.topic.iter().any(|value| same_id(&event["topic"], value))
    {
        return false;
    }

    if !policy.thread.is_empty()
        && !policy.thread.iter().any(|value| same_id(&event["thread"], value))
    {
        return false;
    }

    let restricted =
        policy.owner.is_some() || !policy.admin.is_empty() || !policy.member.is_empty();

    !restricted || access::sender(policy, event).is_some()
}

pub(crate) fn tools_allowed(
    policy: &ChannelConfig,
    event: &serde_json::Value,
    chat: &str,
    approvals: bool,
) -> bool {
    approvals && schedule_allowed(policy, event, chat)
}

pub(crate) fn schedule_allowed(
    policy: &ChannelConfig,
    event: &serde_json::Value,
    chat: &str,
) -> bool {
    if policy.tools != Some(true) || !allowed(policy, event, chat) {
        return false;
    }

    event["private"] != true
        || policy.allow.iter().any(|value| value == chat)
        || access::sender(policy, event).is_some()
}

pub(crate) fn channel_shell_allowed(
    policy: &ChannelConfig,
    event: &serde_json::Value,
    chat: &str,
    approvals: bool,
    shell_enabled: bool,
) -> bool {
    shell_enabled || (policy.shell == Some(true) && tools_allowed(policy, event, chat, approvals))
}

/// Whether TEXT names MARKER as a word of its own, in any script and either case.
pub(crate) fn mentions(text: &str, marker: &str) -> bool {
    let marker = marker.trim().trim_start_matches('@').to_lowercase();

    let (Some(first), Some(last)) = (marker.chars().next(), marker.chars().next_back()) else {
        return true;
    };

    let text = text.to_lowercase();

    text.match_indices(&marker).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + marker.len()..].chars().next();

        !before.is_some_and(|before| joined(before, first))
            && !after.is_some_and(|after| joined(last, after))
    })
}

/// Whether two neighboring characters belong to one word.
fn joined(left: char, right: char) -> bool {
    let word =
        |value: char| value.is_alphanumeric() || matches!(value, '_' | '-' | '\u{300}'..='\u{36f}');

    word(left) && word(right) && !unspaced(left) && !unspaced(right)
}

/// Whether VALUE is from a script that puts no space between words, or that attaches particles to
/// a name, so what stands beside a name there says nothing about where it ends.
fn unspaced(value: char) -> bool {
    matches!(value,
        '\u{e00}'..='\u{eff}' // Thai and Lao
        | '\u{1000}'..='\u{109f}' // Myanmar
        | '\u{1780}'..='\u{17ff}' // Khmer
        | '\u{3040}'..='\u{30ff}' // Hiragana and Katakana
        | '\u{3400}'..='\u{9fff}' // Han
        | '\u{ac00}'..='\u{d7af}' // Hangul
        | '\u{f900}'..='\u{faff}' // Compatibility Han
        | '\u{ff66}'..='\u{ff9d}' // Halfwidth Katakana
        | '\u{20000}'..='\u{3ffff}' // Rare Han
    )
}

pub(crate) fn same_id(value: &serde_json::Value, expected: &str) -> bool {
    event_id(value).is_some_and(|value| value == expected)
}
