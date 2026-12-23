//! Decides whether a channel event may reach the agent, use tools, schedule, or run shell.

use super::*;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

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
    let marker = folded(marker.trim().trim_start_matches('@'));

    let (Some(first), Some(last)) = (marker.chars().next(), marker.chars().next_back()) else {
        return true;
    };

    let text = folded(text);

    text.match_indices(&marker).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + marker.len()..].chars().next();

        // Korean attaches particles after a name but puts a space before it.
        let begins =
            before.is_none_or(|before| !joined(before, first) || hangul(before) != hangul(first));

        let ends = after.is_none_or(|after| !joined(last, after) || hangul(after));

        begins && ends
    })
}

/// TEXT in one form for every way to write it: composed or not, and in either case, also where
/// the two cases differ in length or by position, such as the German sharp s, the Greek final
/// sigma, and the Turkish dotted and dotless i.
fn folded(text: &str) -> String {
    const DOT_ABOVE: char = '\u{307}';

    let mut folded = String::with_capacity(text.len());

    let characters = text.nfd().flat_map(char::to_uppercase).flat_map(char::to_lowercase);

    for value in characters {
        if value != DOT_ABOVE || !folded.ends_with('i') {
            folded.push(value);
        }
    }

    folded.nfc().collect()
}

/// Whether two neighboring characters belong to one word.
fn joined(left: char, right: char) -> bool {
    // Marks and the invisible joiners continue a word, as in the scripts of India.
    let word = |value: char| {
        value.is_alphanumeric()
            || matches!(value, '_' | '-' | '\u{200c}' | '\u{200d}')
            || (is_combining_mark(value) && !symbol(value))
    };

    word(left) && word(right) && !unspaced(left) && !unspaced(right)
}

/// Whether VALUE only changes how the symbol before it is drawn, such as an emoji.
fn symbol(value: char) -> bool {
    matches!(value, '\u{fe00}'..='\u{fe0f}' | '\u{20d0}'..='\u{20ff}' | '\u{e0100}'..='\u{e01ef}')
}

fn hangul(value: char) -> bool {
    matches!(value, '\u{1100}'..='\u{11ff}' | '\u{3130}'..='\u{318f}' | '\u{ac00}'..='\u{d7af}')
}

/// Whether VALUE is from a script that puts no space between words, so what stands beside a name
/// there says nothing about where it ends.
fn unspaced(value: char) -> bool {
    matches!(value,
        '\u{e00}'..='\u{eff}' // Thai and Lao
        | '\u{1000}'..='\u{109f}' // Myanmar
        | '\u{1780}'..='\u{17ff}' // Khmer
        | '\u{3040}'..='\u{30ff}' // Hiragana and Katakana
        | '\u{3400}'..='\u{9fff}' // Han
        | '\u{f900}'..='\u{faff}' // Compatibility Han
        | '\u{ff66}'..='\u{ff9d}' // Halfwidth Katakana
        | '\u{20000}'..='\u{3ffff}' // Rare Han
    )
}

pub(crate) fn same_id(value: &serde_json::Value, expected: &str) -> bool {
    event_id(value).is_some_and(|value| value == expected)
}
