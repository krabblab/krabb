//! Decides whether a channel event may reach the agent, use tools, schedule, or run shell.

use super::*;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

/// The policy channel ID takes messages under, or none when it is closed: the configuration has
/// no section for it, or one that says nothing about who may write. A plugin that is only
/// installed, or that only got a model, must not open Krabb to whoever finds its bot.
pub(crate) fn policy<'a>(
    channels: &'a BTreeMap<String, ChannelConfig>,
    id: &str,
) -> Option<&'a ChannelConfig> {
    channels.get(id).filter(|channel| {
        channel.allow.is_some()
            || channel.owner.is_some()
            || !channel.admin.is_empty()
            || !channel.member.is_empty()
    })
}

/// The installed channels that are closed under CONFIG.
pub(crate) fn closed(config: &Config, lock: &Lock) -> Vec<String> {
    lock.plugins
        .iter()
        .filter(|(_, entry)| entry.capabilities.iter().any(|name| name == "channel"))
        .map(|(id, _)| id)
        .filter(|id| !client::known(id) && policy(&config.channels, id).is_none())
        .cloned()
        .collect()
}

/// The installed channels that a running daemon treats otherwise than CONFIG says, because it
/// read the configuration before the change. A daemon that does not tell has none.
pub(crate) fn pending(config: &Config, lock: &Lock, runtime: &Runtime) -> Vec<String> {
    let Some(shut) = &runtime.closed else {
        return Vec::new();
    };

    let saved = closed(config, lock);

    lock.plugins
        .iter()
        .filter(|(_, entry)| entry.capabilities.iter().any(|name| name == "channel"))
        .map(|(id, _)| id)
        .filter(|id| runtime.active.contains(id) && saved.contains(id) != shut.contains(id))
        .cloned()
        .collect()
}

/// The command that opens channel ID to its owner. It has no quotes, which shells treat
/// differently.
pub(crate) fn opening(id: &str) -> String {
    format!("krabb config set channels.{id}.owner=<your ID>")
}

/// What an update says about the channels in CLOSED, or nothing when there are none.
pub(crate) fn summary(closed: &[String]) -> Option<String> {
    let first = closed.first()?;

    Some(format!(
        "Channels accept no messages until the configuration says who may write: {}.\nOpen one to \
         yourself with `{}`, then restart Krabb.",
        closed.join(", "),
        opening(first)
    ))
}

/// What to tell the owner about the closed channel ID, with the setting that opens it.
pub(crate) fn notice(id: &str) -> String {
    format!(
        "The {id} channel is closed, since the configuration does not say who may write \
         there.\nOpen it to yourself with `{}`, then restart Krabb.",
        opening(id)
    )
}

/// Whether POLICY lists the group CHAT.
fn listed(policy: &ChannelConfig, chat: &str) -> bool {
    policy.allow.iter().flatten().any(|value| value == chat)
}

pub(crate) fn allowed(policy: &ChannelConfig, event: &serde_json::Value, chat: &str) -> bool {
    let private = event["private"] == true;

    if !private && !listed(policy, chat) {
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

    event["private"] != true || listed(policy, chat) || access::sender(policy, event).is_some()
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

#[cfg(test)]
mod tests {
    use super::*;

    fn installed(capability: &str) -> Entry {
        serde_json::from_value(serde_json::json!({
            "source": "fixture", "revision": "", "hash": "", "version": "0.1.0",
            "protocol": Protocol::CURRENT, "capabilities": [capability], "permissions": [],
        }))
        .unwrap()
    }

    #[test]
    fn installed_channels_are_closed_until_the_named_setting_opens_them() {
        let root = crate::tests::test_root("closed-setting");

        init_at(&root).unwrap();

        let lock = Lock {
            plugins: BTreeMap::from([
                ("telegram".to_owned(), installed("channel")),
                ("openai".to_owned(), installed("model")),
                (client::TUI.to_owned(), installed("client")),
            ]),
        };

        assert_eq!(closed(&load_config_at(&root).unwrap(), &lock), ["telegram"]);

        // The assignment is what a shell passes on from the printed command.
        let command = opening("telegram").replace("<your ID>", "42");
        let assignment = command.strip_prefix("krabb config set ").unwrap();
        let (key, value) = assignment.split_once('=').unwrap();
        let config =
            save_setting(&root, key, crate::config::typed_value(key, value).unwrap()).unwrap();

        assert_eq!(config.channels["telegram"].owner.as_deref(), Some("42"));
        assert!(closed(&config, &lock).is_empty());

        // What the changelog gives whoever wants the open channel back.
        let config =
            save_setting(&root, "channels.discord.allow", setting_value("[]").unwrap()).unwrap();

        let event = serde_json::json!({"private": true, "sender": "8", "text": "hello"});

        assert!(allowed(policy(&config.channels, "discord").unwrap(), &event, "7"));
        assert!(!allowed(policy(&config.channels, "telegram").unwrap(), &event, "7"));

        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn only_who_may_write_opens_a_channel() {
        let root = crate::tests::test_root("closed-section");

        let set = async |assignment: &str| {
            let set = ConfigSet { assignment: assignment.into(), force: false };

            config_command(ConfigCommand::Set(set), &root, true).await.unwrap();
            load_config_at(&root).unwrap()
        };

        init_at(&root).unwrap();

        for assignment in [
            "channels.telegram.provider=ollama",
            "channels.telegram.worktree=true",
            "channels.telegram.mention=@krabb",
            "channels.telegram.member=[]",
        ] {
            let value = assignment.replace("=@krabb", "=\"@krabb\"");

            assert!(policy(&set(&value).await.channels, "telegram").is_none(), "{assignment}");
        }

        // The section came from a home that said nothing, so a copy of it says nothing either.
        let copy = toml::to_string(&load_config_at(&root).unwrap()).unwrap();
        let copy: Config = toml::from_str(&copy).unwrap();

        assert!(policy(&copy.channels, "telegram").is_none(), "an export keeps it closed");

        for (id, assignment) in [
            // Without the quotes a shell may drop, and IDs that TOML would not read as text.
            ("telegram", "channels.telegram.owner=42"),
            ("signal", "channels.signal.owner=+15551234567"),
            ("line", "channels.line.member=[\"U7\"]"),
            ("slack", "channels.slack.admin=[\"U7\"]"),
            ("discord", "channels.discord.allow=[]"),
        ] {
            assert!(policy(&set(assignment).await.channels, id).is_some(), "{assignment}");
        }

        let config = load_config_at(&root).unwrap();

        assert_eq!(config.channels["telegram"].owner.as_deref(), Some("42"));
        assert_eq!(config.channels["signal"].owner.as_deref(), Some("+15551234567"));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_channel_waits_for_a_restart_while_the_daemon_goes_by_another_configuration() {
        let lock =
            Lock { plugins: BTreeMap::from([("telegram".to_owned(), installed("channel"))]) };
        let open: Config = toml::from_str("[channels.telegram]\nowner = \"42\"\n").unwrap();
        let shut = Config::default();

        let running = |closed: Option<Vec<String>>| Runtime {
            active: vec!["telegram".into()],
            closed,
            ..Runtime::default()
        };

        let closed = running(Some(vec!["telegram".into()]));
        let accepting = running(Some(Vec::new()));

        assert_eq!(pending(&open, &lock, &closed), ["telegram"]);
        assert_eq!(pending(&shut, &lock, &accepting), ["telegram"]);
        assert!(pending(&open, &lock, &accepting).is_empty());
        assert!(pending(&shut, &lock, &closed).is_empty());
        assert!(pending(&shut, &lock, &running(None)).is_empty(), "an older daemon does not tell");
    }
}
