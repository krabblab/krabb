//! Approval notices, the approval list, and approval actions.

use super::*;
use krabb_text::prompt::{fence, has_code, outline, prose};

pub(super) fn format_approval_notice(
    id: &str,
    tool: &str,
    arguments: &str,
    command: Option<&str>,
    details: &str,
) -> String {
    let details = details.trim();

    if details.is_empty() || details.starts_with(LEGACY_APPROVAL) {
        return format_legacy_approval_notice(id, tool, arguments, command, details);
    }

    // A daemon from before code blocks sends plain text, which Markdown could change.
    let mut message = if has_code(details) {
        format!("Approval needed.\n{}", outline(details))
    } else {
        format!("Approval needed.\n{details}")
    };

    let labelled = details
        .lines()
        .any(|line| line.starts_with("Command: ") || line.starts_with("Arguments: "));

    if !has_code(details) && !labelled {
        message.push_str(&format!("\n\n{}", outline(&fence(&single_line(arguments)))));
    }

    message.push_str(&format!("\n\nApprove: /approve {id}\nDeny: /deny {id}"));

    message
}

/// Formats an approval from a daemon that predates fact lines, whose text repeats the action.
fn format_legacy_approval_notice(
    id: &str,
    tool: &str,
    arguments: &str,
    command: Option<&str>,
    details: &str,
) -> String {
    let mut message = String::from("Approval needed.");

    message.push_str(&format!("\nTool: {}", single_line(tool)));

    if matches!(tool, "shell_run" | "shell") {
        message.push_str("\nCommand: ");
        message.push_str(&single_line(command.unwrap_or("(command unavailable)")));
    } else {
        message.push_str(&format!("\nArguments: {}", single_line(arguments)));
        message.push_str("\nAction: ");

        let details = details.split("\nArguments:").next().unwrap_or(details);

        let action = details
            .trim()
            .strip_prefix(LEGACY_APPROVAL)
            .unwrap_or(details.trim())
            .trim_end_matches('.');

        message.push_str(&single_line(action));
    }

    message.push_str(&format!("\nApprove: /approve {id}\nDeny: /deny {id}"));
    message
}

pub(super) fn format_approval(value: &Value) -> String {
    let mode = value["approval"].as_str().unwrap_or("off");

    format!("Approvals: {mode}.\n> ")
}

/// Who asked for an approval, in words: the requester's role and the channel or client it came
/// from, such as "asked by the member in telegram".
fn asker(target: &Value) -> Option<String> {
    let source = target["source"].as_str()?;

    let place = source
        .strip_prefix("channels.")
        .or_else(|| source.strip_prefix("clients."))
        .or_else(|| source.strip_prefix("agents."))
        .unwrap_or(source);

    Some(match target["requester"].as_str() {
        Some(role) => format!("asked by the {role} in {place}"),
        None => format!("asked in {place}"),
    })
}

pub(super) fn format_approvals(value: &Value) -> String {
    let Some(items) = value["items"].as_array() else {
        return "Pending approvals: none.\n> ".into();
    };

    if items.is_empty() {
        return "Pending approvals: none.\n> ".into();
    }

    let rows = items
        .iter()
        .filter_map(|item| {
            let id = item["id"].as_str()?;
            let target = &item["target"];
            let tool = target["tool"].as_str().unwrap_or("tool");
            let session = target["session"].as_str().unwrap_or("unknown session");
            let session = match asker(target) {
                Some(asker) => format!("{session}, {asker}"),
                None => session.to_owned(),
            };

            let mut args = target["args"].clone();

            let text = args
                .as_object_mut()
                .filter(|_| matches!(tool, "file_write" | "file_patch"))
                .filter(|values| values["text"].is_string())
                .and_then(|values| values.remove("text"))
                .and_then(|text| text.as_str().map(str::to_owned));

            let request = outline(&fence(&request(&args)));

            let heading = match item["summary"].as_str().filter(|summary| !summary.is_empty()) {
                Some(summary) => {
                    let summary = summary.lines().map(prose).collect::<Vec<_>>().join("\n");

                    format!("{id}: {tool} for {session}\n{summary}\n{request}")
                }

                None => format!("{id}: {tool} for {session}\n{request}"),
            };

            Some(match text {
                Some(text) => format!(
                    "{heading}\n--- text of {id}: {} bytes, {} lines ---\n{}\n--- end of {id} ---",
                    text.len(),
                    text.lines().count(),
                    reviewable(&text)
                ),

                None => heading,
            })
        })
        .collect::<Vec<_>>();

    if rows.is_empty() {
        return "Pending approvals: none.\n> ".into();
    }

    format!("Pending approvals:\n{}\nUse /approve <id> or /deny <id>.\n> ", rows.join("\n"))
}

/// ARGS as they run: a command alone as itself, with its own lines, and anything else as JSON.
fn request(args: &Value) -> String {
    match (args["command"].as_str(), args.as_object()) {
        (Some(command), Some(values)) if values.len() == 1 => {
            command.split('\n').map(single_line).collect::<Vec<_>>().join("\n")
        }

        _ => single_line(&args.to_string()),
    }
}

/// TEXT on one line, with line breaks, control characters, and invisible reordering marks
/// escaped, so a value cannot start a line of its own in a notice.
pub(super) fn single_line(text: &str) -> String {
    text.chars()
        .map(|character| {
            let hidden = matches!(
                character,
                '\u{00ad}' | '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}'
            );

            if character.is_control() || hidden {
                character.escape_unicode().to_string()
            } else {
                character.to_string()
            }
        })
        .collect()
}

/// Indents TEXT and escapes control characters, so it cannot restyle the terminal or end the
/// listing early with a prompt line.
fn reviewable(text: &str) -> String {
    text.lines()
        .map(|line| {
            let line = line
                .chars()
                .map(|character| {
                    // Bidirectional and zero-width marks could reorder or hide text.
                    let hidden = matches!(
                        character,
                        '\u{00ad}' | '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}'
                    );

                    if (character.is_control() && character != '\t') || hidden {
                        character.escape_unicode().to_string()
                    } else {
                        character.to_string()
                    }
                })
                .collect::<String>();

            format!("    {line}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) async fn approval_action<C, F>(
    home: &str,
    id: &str,
    approved: bool,
    always: bool,
    host: C,
) -> String
where
    C: Fn(String, String, Value) -> F + Copy,
    F: Future<Output = krabb_core::Result<Value>>,
{
    let id = id.trim();

    if id.len() != 24 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return "Approval ID is invalid.".into();
    }

    match host(
        home.into(),
        "approval.resolve".into(),
        serde_json::json!({"id": id, "approved": approved, "always": always}),
    )
    .await
    {
        Ok(value) if value["saved"] == true => {
            "Approval accepted. Krabb will not ask for this again here.".into()
        }

        Ok(value) if value["resolved"] == true && always => {
            "Approval accepted once; this action cannot become a lasting rule.".into()
        }

        Ok(value) if value["resolved"] == true => {
            if approved { "Approval accepted." } else { "Approval denied." }.into()
        }

        Ok(_) => "Approval is no longer pending.".into(),
        Err(error) => format!("{}.", sentence(error.to_string())),
    }
}
