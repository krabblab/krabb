//! `krabb update --check`, and the controls that pause, resume, and snooze scheduled updates.

use std::path::Path;

use serde_json::json;

use super::record::{self, Record};
use crate::{PluginError, VERSION, releases};

/// A change to scheduled updates a person asks for.
pub(crate) enum Control {
    Pause,
    Resume,
    Snooze(String),
}

pub(crate) fn control(root: &Path, control: Control, json: bool) -> Result<(), PluginError> {
    let now = crate::now();

    let snooze = match &control {
        Control::Snooze(text) => Some(
            krabb_date::parse_duration(text)
                .map_err(|error| format!("{error}\nSnooze with a duration such as 3d or 12h."))?,
        ),

        _ => None,
    };

    let record = record::change(root, |record| match control {
        Control::Pause => record.paused = true,

        // A person resuming has seen why updates waited, so a failed or held update tries again.
        Control::Resume => {
            record.paused = false;
            record.snoozed = 0;
            record.held = None;
        }

        Control::Snooze(_) => record.snoozed = now.saturating_add(snooze.unwrap_or_default()),
    })?;

    let text = match record.waiting(now) {
        Some(reason) => format!("Scheduled updates are {reason}."),
        None => "Scheduled updates run in their next window.".to_owned(),
    };

    if json {
        println!("{}", serde_json::to_string_pretty(&summary(&record, now))?);
    } else {
        println!("{text}");
    }

    Ok(())
}

/// Looks for a newer release on the channel without installing it, and saves what it found
/// for status and the daemon.
pub(crate) fn check(root: &Path, json: bool) -> Result<(), PluginError> {
    let channel = crate::channel::current()?.channel;

    if channel.branch().is_some() {
        return Err(format!(
            "Krabb follows the {} branch, which updates from source.\nUpdate it with `krabb \
             update`.",
            channel.as_str()
        )
        .into());
    }

    let config = crate::load_config_at(root)?;
    let found = super::find(channel, config.updates.pin.as_deref())?;
    let available = found.installable;
    let now = crate::now();

    record::change(root, |record| {
        record.available = available.clone();
        record.checked = now;
    })?;

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "current": VERSION,
                "channel": channel.as_str(),
                "available": available,
                "pinned": found.beyond,
                "scope": ["krabb", "krabb-daemon", "plugins"],
                "restart": crate::upgrade::running().unwrap_or(false),
            }))?
        );

        return Ok(());
    }

    match available {
        Some(version) => println!(
            "Krabb {version} is available on the {} channel, and you run {VERSION}.\nIt updates \
             krabb, krabb-daemon, and the plugins it needs, and restarts Krabb.\nPreview and \
             apply it with `{}`.",
            channel.as_str(),
            super::command(&version, config.updates.pin.as_deref())
        ),

        None => {
            println!("Krabb {VERSION} is the newest release on the {} channel.", channel.as_str())
        }
    }

    if let (Some(newest), Some(line)) = (&found.beyond, &config.updates.pin) {
        println!("{}", super::held_back(newest, line));
    }

    Ok(())
}

/// Scheduled updates in `krabb status`: the mode, what they saw, and why they wait.
pub(crate) fn status(root: &Path, config: &crate::Config) -> serde_json::Value {
    let mut value = summary(&record::load(root), crate::now());

    value["mode"] = json!(config.updates.krabb);
    value["window"] = json!(config.updates.window);
    value
}

/// The status line for VALUE, when there is something to say.
pub(crate) fn line(value: &serde_json::Value) -> Option<String> {
    let scheduled = value["mode"] == "auto";
    let window = value["window"].as_str().unwrap_or_default();

    let mut line = match value["available"].as_str() {
        Some(version) if scheduled => format!("Updates: Krabb {version} installs in {window}"),
        Some(version) => format!("Updates: Krabb {version} is available"),
        None if scheduled => format!("Updates: scheduled in {window}"),
        None => return None,
    };

    if let Some(reason) = value["waiting"].as_str().filter(|_| scheduled) {
        line.push_str(&format!(", {reason}"));
    }

    // Why the last window passed without an update, which only the record tells.
    let kind = value["outcome"]["kind"].as_str().unwrap_or_default();
    let missed = ["deferred", "refused", "pinned"].contains(&kind);

    if let Some(text) = value["outcome"]["text"].as_str().filter(|_| scheduled && missed) {
        line.push_str(&format!("\n  {}", text.lines().next().unwrap_or(text)));
    }

    Some(line)
}

/// What scheduled updates saw and why they wait, for status and JSON output.
pub(crate) fn summary(record: &Record, now: u64) -> serde_json::Value {
    // An installation that moved some other way, such as the install script, is not offered
    // what it already runs.
    let available =
        record.available.as_ref().filter(|version| releases::compare(version, VERSION).is_gt());

    json!({
        "available": available,
        "checked": (record.checked > 0).then_some(record.checked),
        "waiting": record.waiting(now),
        "outcome": record.outcome.as_ref().map(|outcome| json!({
            "kind": outcome.kind,
            "version": outcome.version,
            "text": outcome.text,
            "at": outcome.at,
        })),
    })
}
