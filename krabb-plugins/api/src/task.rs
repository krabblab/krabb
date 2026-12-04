//! Following the task Krabb runs for a message: until it has a reply, waits on an approval,
//! ends, or the caller's wait runs out.

use super::*;

use crate::http::Fault;

use tokio::time::Instant;

const POLL: Duration = Duration::from_millis(500);

/// How often a stream with nothing new says it is still waiting, so proxies and clients keep
/// the connection open.
pub(crate) const HEARTBEAT: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stage {
    Working,
    Replied,
    Approval,
    Ended,
}

/// Where a task read stands. A reporting task already has its reply, so it counts as replied.
/// A task blocked without an approval waits on the owner, not the caller, so waiting longer
/// cannot change it.
pub(crate) fn stage(read: &Value) -> Stage {
    if !read["approval"].is_null() {
        return Stage::Approval;
    }

    match read["state"].as_str() {
        Some("completed" | "reporting") if read["text"].is_string() => Stage::Replied,
        Some("completed" | "failed" | "cancelled" | "blocked") => Stage::Ended,
        _ => Stage::Working,
    }
}

pub(crate) async fn read(emitter: &Emitter, token: &str, task: &str) -> Result<Value, Fault> {
    host::operation(emitter, token, "task_read", json!({"task": task}), None).await
}

/// The task's next read that differs from SEEN in state or approval, or None once UNTIL
/// passes first.
pub(crate) async fn next(
    emitter: &Emitter,
    token: &str,
    task: &str,
    seen: &Value,
    until: Instant,
) -> Result<Option<Value>, Fault> {
    loop {
        let current = read(emitter, token, task).await?;

        if current["state"] != seen["state"] || current["approval"] != seen["approval"] {
            return Ok(Some(current));
        }

        if Instant::now() >= until {
            return Ok(None);
        }

        tokio::time::sleep(POLL).await;
    }
}

/// The task's first read that is no longer working, or None once DEADLINE passes.
pub(crate) async fn settle(
    emitter: &Emitter,
    token: &str,
    task: &str,
    deadline: Instant,
) -> Result<Option<Value>, Fault> {
    let mut seen = Value::Null;

    while let Some(current) = next(emitter, token, task, &seen, deadline).await? {
        if stage(&current) != Stage::Working {
            return Ok(Some(current));
        }

        seen = current;
    }

    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_read_shows_whether_the_task_replied_waits_or_ended() {
        let read = |state: &str, text: Value, approval: Value| {
            stage(&json!({"state": state, "text": text, "approval": approval}))
        };

        assert_eq!(read("running", Value::Null, Value::Null), Stage::Working);
        assert_eq!(read("reporting", json!("Done."), Value::Null), Stage::Replied);
        assert_eq!(read("reporting", Value::Null, Value::Null), Stage::Working);
        assert_eq!(read("completed", json!("Done."), Value::Null), Stage::Replied);
        assert_eq!(read("completed", Value::Null, Value::Null), Stage::Ended);
        assert_eq!(read("failed", Value::Null, Value::Null), Stage::Ended);
        assert_eq!(read("blocked", Value::Null, Value::Null), Stage::Ended);
        assert_eq!(read("blocked", Value::Null, json!({"text": "Write a.md."})), Stage::Approval);
    }
}
