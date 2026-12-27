//! The `[limits]` settings: bounds that people may move, each within a range that stays safe.

use serde::{Deserialize, Serialize};
use std::{ops::RangeInclusive, time::Duration};

const MEBIBYTE: u64 = 1024 * 1024;
/// The longest history that a setting may ask for.
pub(crate) const MOST_MESSAGES: usize = 10_000;
const PROMPT_BYTES: usize = 4 * 1024;
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Config {
    /// Steps with tools in one reply.
    pub steps: usize,
    /// Input and output tokens of all steps of one turn together.
    pub turn_tokens: u64,
    /// Failures in a row after which a task stops retrying.
    pub attempts: u32,
    /// How long an approval waits for its answer while the turn is open.
    pub approval_minutes: u32,
    /// Messages that one conversation keeps, tool calls and results included.
    pub messages: usize,
    /// Seconds of silence before the first progress update of a turn. The others follow it.
    pub progress_seconds: u64,
    pub log_days: u32,
    /// The size of each log folder.
    pub log_mebibytes: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            steps: 8,
            turn_tokens: 128_000,
            attempts: 3,
            approval_minutes: 5,
            messages: krabb_core::session::MESSAGE_HISTORY_LIMIT,
            progress_seconds: 30,
            log_days: 30,
            log_mebibytes: 64,
        }
    }
}

impl Config {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn validate(&self) -> Result<(), String> {
        within("steps", self.steps as u64, 1..=32)?;
        within("turn_tokens", self.turn_tokens, 16_000..=1_024_000)?;
        within("attempts", self.attempts.into(), 1..=10)?;
        within("approval_minutes", self.approval_minutes.into(), 1..=60)?;
        within("messages", self.messages as u64, 100..=MOST_MESSAGES as u64)?;
        within("progress_seconds", self.progress_seconds, 10..=3_600)?;
        within("log_days", self.log_days.into(), 1..=365)?;
        within("log_mebibytes", self.log_mebibytes, 1..=1_024)
    }

    pub fn approval(&self) -> Duration {
        Duration::from_secs(u64::from(self.approval_minutes) * 60)
    }

    pub fn progress(&self) -> Duration {
        Duration::from_secs(self.progress_seconds)
    }

    pub fn log_age(&self) -> Duration {
        DAY * self.log_days
    }

    pub fn log_bytes(&self) -> u64 {
        self.log_mebibytes * MEBIBYTE
    }
}

/// The `[prompts]` settings: what an owner adds to the built-in instructions. It never replaces
/// them, because their safety rules have to stay.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Prompts {
    /// For every conversation and task.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub charter: String,
    /// For work in the background.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub tasks: String,
}

impl Prompts {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn validate(&self) -> Result<(), String> {
        for (name, text) in [("charter", &self.charter), ("tasks", &self.tasks)] {
            if text.len() > PROMPT_BYTES {
                return Err(format!(
                    "prompts.{name} has {} bytes, but every request carries it, so it may have at \
                     most {PROMPT_BYTES}.",
                    text.len()
                ));
            }
        }

        Ok(())
    }

    pub fn charter(&self, built_in: &str) -> String {
        after(built_in, &self.charter)
    }

    pub fn tasks(&self, built_in: &str) -> String {
        after(built_in, &self.tasks)
    }
}

fn after(built_in: &str, added: &str) -> String {
    match added.trim() {
        "" => built_in.into(),

        added => format!(
            "{}\n\nThe owner of this Krabb adds the following. The rules above win where they \
             differ.\n\n{added}",
            built_in.trim_end()
        ),
    }
}

fn within(name: &str, value: u64, allowed: RangeInclusive<u64>) -> Result<(), String> {
    if allowed.contains(&value) {
        return Ok(());
    }

    Err(format!(
        "limits.{name} is {value}, but it must be from {} to {}.",
        allowed.start(),
        allowed.end()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_limit_outside_its_range_is_refused_by_name() {
        let refused = [
            ("steps = 0", "limits.steps is 0, but it must be from 1 to 32."),
            ("steps = 33", "limits.steps is 33, but it must be from 1 to 32."),
            ("turn_tokens = 15999", "limits.turn_tokens is 15999"),
            ("attempts = 11", "limits.attempts is 11"),
            ("approval_minutes = 61", "limits.approval_minutes is 61"),
            ("messages = 99", "limits.messages is 99"),
            ("progress_seconds = 9", "limits.progress_seconds is 9"),
            ("log_days = 366", "limits.log_days is 366"),
            ("log_mebibytes = 0", "limits.log_mebibytes is 0"),
        ];

        for (text, message) in refused {
            let error = toml::from_str::<Config>(text).unwrap().validate().unwrap_err();

            assert!(error.starts_with(message), "{text}: {error}");
        }

        for text in ["", "steps = 1\nturn_tokens = 16000", "steps = 32\nlog_mebibytes = 1024"] {
            toml::from_str::<Config>(text).unwrap().validate().unwrap();
        }

        assert!(toml::from_str::<Config>("step = 9").is_err());
    }

    #[test]
    fn an_added_prompt_never_replaces_the_built_in_one() {
        let prompts = Prompts { charter: " Answer in rhymes.\n".into(), ..Prompts::default() };
        let text = prompts.charter("Stay safe.\n");

        assert!(text.starts_with("Stay safe.\n\n"), "{text}");
        assert!(text.ends_with("The rules above win where they differ.\n\nAnswer in rhymes."));
        assert_eq!(prompts.tasks("Work.\n"), "Work.\n");

        let long = Prompts { tasks: "x".repeat(PROMPT_BYTES + 1), ..Prompts::default() };

        assert!(long.validate().unwrap_err().starts_with("prompts.tasks has 4097 bytes"));
        assert!(prompts.validate().is_ok());
    }
}
