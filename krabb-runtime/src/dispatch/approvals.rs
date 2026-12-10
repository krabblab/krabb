//! Builds the approval prompt for a tool call: its view, preview, summary, and channel request.

use super::*;

/// Returns ARGS as a TUI approval shows them, with a long file write replaced by a preview.
///
/// Patches stay exact because a preview could hide the files they change, and chat channels
/// stay exact because only the TUI's `/approvals` shows the full text of a pending approval.
pub(crate) fn approval_view(
    name: &str,
    args: &serde_json::Value,
    channel: &str,
) -> serde_json::Value {
    let Some(text) = args["text"].as_str().filter(|_| name == "file_write" && channel == "tui")
    else {
        return args.clone();
    };

    if serde_json::Value::from(text).to_string().len() <= APPROVAL_PREVIEW_LIMIT {
        return args.clone();
    }

    let mut view = args.clone();
    view["text"] = preview(text).into();
    view
}

fn preview(text: &str) -> String {
    let lines = text.lines().collect::<Vec<_>>();

    let summary = format!(
        "[{} bytes, {} lines; the TUI's /approvals shows all of it]",
        text.len(),
        lines.len()
    );

    let budget = APPROVAL_PREVIEW_LIMIT.saturating_sub(summary.len() + PREVIEW_MARKER_BYTES);
    let head = preview_lines(lines.iter().copied(), budget - budget / PREVIEW_TAIL_SHARE);
    let shown = head.len();
    let mut tail = preview_lines(lines[shown..].iter().rev().copied(), budget / PREVIEW_TAIL_SHARE);

    tail.reverse();

    let omitted = lines.len() - shown - tail.len();
    let mut parts = vec![summary];
    parts.extend(head);

    if omitted > 0 {
        parts.push(format!("[… {omitted} lines omitted …]"));
    }

    parts.extend(tail);
    parts.join("\n")
}

fn preview_lines<'a>(lines: impl Iterator<Item = &'a str>, budget: usize) -> Vec<String> {
    let mut used = 0;
    let mut kept = Vec::new();

    for line in lines {
        let line = clip(line.to_owned(), PREVIEW_LINE_BYTES);
        let cost = serde_json::Value::from(line.as_str()).to_string().len();

        if used + cost > budget {
            // A line too long for the budget still shows its start rather than nothing.
            if kept.is_empty() {
                kept.push(clip(line, budget / PREVIEW_ESCAPE_BYTES));
            }

            break;
        }

        used += cost;
        kept.push(line);
    }

    kept
}

/// Returns the arguments a daemon approval in CHANNEL shows, refusing those too long to review.
pub(crate) fn approval_display(
    name: &str,
    args: &serde_json::Value,
    channel: &str,
) -> Result<String, PluginError> {
    if name == "file_write" && channel == "tui" {
        return Ok(approval_view(name, args, channel).to_string());
    }

    approval_arguments(name, args)
}

pub(crate) fn approval_text(name: &str, args: &serde_json::Value, purpose: Option<&str>) -> String {
    approval_message(name, args, args, purpose)
}

/// The host's fact line for ARGS, then the model's PURPOSE when it gave one.
pub(crate) fn approval_summary(
    name: &str,
    args: &serde_json::Value,
    purpose: Option<&str>,
) -> String {
    approval::facts::summary(approval::facts::fact(name, args), purpose)
}

/// Describes the action ARGS request, then shows SHOWN, the arguments the approver reviews,
/// once: a shell command as itself, anything else as JSON.
pub(crate) fn approval_message(
    name: &str,
    args: &serde_json::Value,
    shown: &serde_json::Value,
    purpose: Option<&str>,
) -> String {
    let summary = approval_summary(name, args, purpose);

    let Some((command, rest)) = shown
        .as_object()
        .filter(|_| name == "shell_run")
        .and_then(|values| Some((values.get("command")?.as_str()?, values)))
    else {
        return format!("{summary}\nArguments: {}", approval::facts::visible(&shown.to_string()));
    };

    let mut rest = rest.clone();
    rest.remove("command");

    let command = approval::facts::visible(command);

    if rest.is_empty() {
        format!("{summary}\nCommand: {command}")
    } else {
        format!("{summary}\nCommand: {command}\nArguments: {}", serde_json::Value::Object(rest))
    }
}

pub(crate) fn approval_params(
    channel: &str,
    chat: &str,
    thread: Option<&str>,
    text: &str,
    approve: &str,
    deny: &str,
    always: Option<&str>,
) -> krabb_core::Result<serde_json::Value> {
    let mut params = match channel {
        "telegram" => serde_json::json!({
            "chat": chat
                .parse::<i64>()
                .map_err(|_| krabb_core::Error::Denied("Telegram chat ID was invalid.".into()))?,
            "text": text,
            "approve": approve,
            "deny": deny,
        }),

        "discord" => serde_json::json!({
            "channel": chat,
            "text": text,
            "approve": approve,
            "deny": deny,
        }),

        _ => {
            return Err(krabb_core::Error::Denied(
                "The channel does not support inline approvals.".into(),
            ));
        }
    };

    if channel == "telegram"
        && let Some(thread) = thread
    {
        params["thread"] = serde_json::Value::String(thread.into());
    }

    if let Some(always) = always {
        params["always"] = serde_json::Value::String(always.into());
    }

    Ok(params)
}
