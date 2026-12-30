//! The `[limits]` settings: bounds that people may move, each within a range that stays safe.

use serde::{Deserialize, Serialize};
use std::{ops::RangeInclusive, time::Duration};

const MEBIBYTE: u64 = 1024 * 1024;
/// The longest history that a setting may ask for.
pub(crate) const MOST_MESSAGES: usize = 10_000;
/// What a turn may use of a model that reports a small window, or none.
const USUAL_TURN_TOKENS: u64 = 128_000;
/// Twice the largest windows of today, so that a setting can also raise what they give.
const MOST_TURN_TOKENS: u64 = 4_096_000;
const PROMPT_BYTES: usize = 4 * 1024;
/// The longest a shell command may run in a reply, and in a step of a task. Both stay
/// below the time that a tool has there, 300 and 600 seconds.
const REPLY_SHELL: u64 = 240;
const TASK_SHELL: u64 = 540;
/// The longest that most providers wait for one request without a setting.
const USUAL_REPLY: Duration = Duration::from_secs(120);
/// What the plugin gets to stop a command and answer, before the host gives up on it.
pub(crate) const SHELL_GRACE: Duration = Duration::from_secs(10);
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Config {
    /// Steps with tools in one reply.
    pub steps: usize,
    /// Input and output tokens of all steps of one turn together. Without it, the turn follows
    /// the window of its model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn_tokens: Option<u64>,
    /// Tokens that the model may write in one step.
    pub reply_tokens: u64,
    /// How long one request to a model may take. Without it, each provider has its own time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_seconds: Option<u64>,
    pub shell_seconds: u64,
    /// Browsers that stay open at once.
    pub browser_sessions: u32,
    /// Minutes after which an unused browser or computer session closes.
    pub idle_minutes: u32,
    /// The size of one attachment.
    pub attachment_mebibytes: u64,
    /// Downloaded media that each channel keeps.
    pub cache_mebibytes: u64,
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
            turn_tokens: None,
            reply_tokens: 4_096,
            reply_seconds: None,
            shell_seconds: krabb_core::limits::SHELL_USUAL.as_secs(),
            browser_sessions: 2,
            idle_minutes: 10,
            attachment_mebibytes: 4,
            cache_mebibytes: 64,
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
        within("reply_tokens", self.reply_tokens, 256..=32_768)?;

        if let Some(tokens) = self.turn_tokens {
            within("turn_tokens", tokens, 16_000..=MOST_TURN_TOKENS)?;
        }

        if let Some(seconds) = self.reply_seconds {
            within("reply_seconds", seconds, 30..=3_600)?;
        }

        within("shell_seconds", self.shell_seconds, 5..=TASK_SHELL)?;
        within("browser_sessions", self.browser_sessions.into(), 1..=8)?;
        within("idle_minutes", self.idle_minutes.into(), 1..=60)?;
        // Above this, an encoded file would no longer fit a protocol frame.
        within(
            "attachment_mebibytes",
            self.attachment_mebibytes,
            1..=crate::MEDIA_LIMIT / MEBIBYTE,
        )?;
        within("cache_mebibytes", self.cache_mebibytes, 16..=1_024)?;
        within("attempts", self.attempts.into(), 1..=10)?;
        within("approval_minutes", self.approval_minutes.into(), 1..=60)?;
        within("messages", self.messages as u64, 100..=MOST_MESSAGES as u64)?;
        within("progress_seconds", self.progress_seconds, 10..=3_600)?;
        within("log_days", self.log_days.into(), 1..=365)?;
        within("log_mebibytes", self.log_mebibytes, 1..=1_024)
    }

    /// Tokens that one turn may use with a model of WINDOW tokens. Every call sends the turn
    /// again, so without a setting a request that fills the window still leaves room for another.
    pub fn budget(&self, window: Option<u64>) -> u64 {
        self.turn_tokens
            .unwrap_or_else(|| window.unwrap_or(0).saturating_mul(2).max(USUAL_TURN_TOKENS))
    }

    /// The time of a turn or a part of it, which is USUAL long. Where one request to the model may
    /// take longer than providers usually allow, a whole request comes on top, so that the tools
    /// it asks for still have their time.
    pub fn turn(&self, usual: Duration) -> Duration {
        let request = Duration::from_secs(self.reply_seconds.unwrap_or(0));

        if request > USUAL_REPLY { usual + request } else { usual }
    }

    /// Seconds that a shell command may run in a step of a TASK or in a reply that has LEFT to go.
    /// It ends early enough for the plugin to stop it and to say so.
    pub fn shell(&self, task: bool, left: Duration) -> u64 {
        self.shell_seconds
            .min(if task { TASK_SHELL } else { REPLY_SHELL })
            .min(left.saturating_sub(SHELL_GRACE).as_secs())
    }

    /// The limits that the plugin ID keeps, as its environment.
    pub fn environment(&self, id: &str, provides: &[String]) -> Vec<(String, String)> {
        use krabb_core::limits::{
            ATTACHMENT_MEBIBYTES, BROWSER_SESSIONS, CACHE_MEBIBYTES, IDLE_MINUTES, REPLY_SECONDS,
            REPLY_TOKENS,
        };

        let mut values = Vec::new();

        let has = |capability: &str| provides.iter().any(|name| name == capability);

        if has("model") {
            values.push((REPLY_TOKENS, self.reply_tokens));
            values.extend(self.reply_seconds.map(|seconds| (REPLY_SECONDS, seconds)));
        }

        if has("channel") {
            values.push((ATTACHMENT_MEBIBYTES, self.attachment_mebibytes));
            values.push((CACHE_MEBIBYTES, self.cache_mebibytes));
        }

        if id == "browser" {
            values.push((BROWSER_SESSIONS, self.browser_sessions.into()));
        }

        if matches!(id, "browser" | "computer") {
            values.push((IDLE_MINUTES, self.idle_minutes.into()));
        }

        values.into_iter().map(|(name, value)| (name.into(), value.to_string())).collect()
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
            ("reply_tokens = 255", "limits.reply_tokens is 255"),
            ("reply_seconds = 29", "limits.reply_seconds is 29"),
            ("shell_seconds = 541", "limits.shell_seconds is 541"),
            ("browser_sessions = 9", "limits.browser_sessions is 9"),
            ("idle_minutes = 0", "limits.idle_minutes is 0"),
            ("attachment_mebibytes = 6", "limits.attachment_mebibytes is 6"),
            ("cache_mebibytes = 15", "limits.cache_mebibytes is 15"),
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
    fn a_turn_follows_the_window_of_its_model_unless_a_setting_decides() {
        let usual = Config::default();

        assert_eq!(usual.budget(None), 128_000);
        assert_eq!(usual.budget(Some(32_768)), 128_000);
        assert_eq!(usual.budget(Some(200_000)), 400_000);
        assert_eq!(usual.budget(Some(u64::MAX)), u64::MAX);

        let set = Config { turn_tokens: Some(64_000), ..Config::default() };

        assert_eq!(set.budget(Some(200_000)), 64_000);
    }

    #[test]
    fn each_plugin_gets_only_the_limits_it_keeps() {
        let limits = Config { reply_seconds: Some(900), ..Config::default() };
        let names = |id, capability: &str| {
            limits
                .environment(id, &[capability.to_owned()])
                .into_iter()
                .map(|(name, _)| name)
                .collect::<Vec<_>>()
        };

        assert_eq!(names("openai", "model"), ["KRABB_REPLY_TOKENS", "KRABB_REPLY_SECONDS"]);
        assert_eq!(names("browser", "tool"), ["KRABB_BROWSER_SESSIONS", "KRABB_IDLE_MINUTES"]);
        assert_eq!(names("computer", "tool"), ["KRABB_IDLE_MINUTES"]);
        assert_eq!(
            names("telegram", "channel"),
            ["KRABB_ATTACHMENT_MEBIBYTES", "KRABB_CACHE_MEBIBYTES"]
        );

        assert!(names("tools", "tool").is_empty());
        assert_eq!(Config::default().environment("openai", &["model".into()]).len(), 1);
    }

    #[test]
    fn a_long_command_needs_a_task_and_a_long_reply_a_longer_wait() {
        let limits = Config { shell_seconds: 500, reply_seconds: Some(900), ..Config::default() };
        let usual = Duration::from_secs(300);

        let step = Duration::from_secs(600);

        assert_eq!((limits.shell(false, usual), limits.shell(true, step)), (240, 500));
        assert_eq!(limits.shell(false, Duration::from_secs(70)), 60);
        assert_eq!(limits.shell(false, Duration::from_secs(9)), 0);
        assert_eq!(limits.turn(usual), Duration::from_secs(1_200));
        assert_eq!(Config { reply_seconds: Some(120), ..limits }.turn(usual), usual);
        assert_eq!(Config::default().turn(usual), usual);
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
