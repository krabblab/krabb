//! Limits from `config.toml` that the daemon passes to the plugins that keep them.

use std::time::Duration;

/// Tokens that a model may write in one reply.
pub const REPLY_TOKENS: &str = "KRABB_REPLY_TOKENS";
/// Seconds that a provider may take for one request.
pub const REPLY_SECONDS: &str = "KRABB_REPLY_SECONDS";
/// Browsers that stay open at once.
pub const BROWSER_SESSIONS: &str = "KRABB_BROWSER_SESSIONS";
/// Minutes after which an unused browser or computer session closes.
pub const IDLE_MINUTES: &str = "KRABB_IDLE_MINUTES";
/// Mebibytes that one attachment may have.
pub const ATTACHMENT_MEBIBYTES: &str = "KRABB_ATTACHMENT_MEBIBYTES";
/// Mebibytes of downloaded media that a channel keeps.
pub const CACHE_MEBIBYTES: &str = "KRABB_CACHE_MEBIBYTES";

/// The argument of a shell command that says how long it may run. Only the host sets it.
pub const SHELL_SECONDS: &str = "seconds";
/// What a shell command gets when the host says nothing. It is shorter than the two minutes that
/// the host waits for any other call.
pub const SHELL_USUAL: Duration = Duration::from_secs(110);

const REPLY_USUAL: u64 = 4_096;
const MEBIBYTE: u64 = 1024 * 1024;

/// The most tokens that a reply asks for, which a small model may lower further.
pub fn reply_tokens() -> u64 {
    set(REPLY_TOKENS).unwrap_or(REPLY_USUAL)
}

/// How long one request to a provider may take, USUAL unless a setting says otherwise.
pub fn reply_time(usual: Duration) -> Duration {
    set(REPLY_SECONDS).map_or(usual, Duration::from_secs)
}

/// The most bytes that a channel takes as one attachment.
pub fn attachment() -> usize {
    (set(ATTACHMENT_MEBIBYTES).unwrap_or(4) * MEBIBYTE) as usize
}

/// The bytes of downloaded media that a channel keeps.
pub fn cache() -> u64 {
    set(CACHE_MEBIBYTES).unwrap_or(64) * MEBIBYTE
}

/// The value of the limit NAME, when the daemon passed one. It has checked the range already.
pub fn set(name: &str) -> Option<u64> {
    std::env::var(name).ok()?.parse().ok().filter(|value| *value > 0)
}
