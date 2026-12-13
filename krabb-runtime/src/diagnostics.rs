//! Formats failure messages and redacts secrets from diagnostics.

use super::*;

pub(crate) fn sentence(value: impl Into<String>) -> String {
    let mut value = value.into().trim().to_owned();

    while let Some(message) = value.strip_prefix("Denied: ") {
        value = message.trim().to_owned();
    }

    if value.is_empty() {
        return "Unknown error.".into();
    }

    if let Some(first) = value.chars().next() {
        let mut title = first.to_uppercase().collect::<String>();
        title.push_str(&value[first.len_utf8()..]);
        value = title;
    }

    if !matches!(value.chars().last(), Some('.' | '!' | '?')) {
        value.push('.');
    }

    value
}

/// Whether a line of a failure tells the user what to run or where to go next.
pub(crate) fn acts(line: &str) -> bool {
    line.contains('`') || line.contains("https://")
}

/// A failure that names no next action of its own ends with NEXT, the step its kind calls
/// for, or else with the generic one.
pub(crate) fn conclude(message: String, next: Option<&str>) -> String {
    if message.lines().last().is_some_and(acts) {
        return message;
    }

    if let Some(next) = next {
        return format!("{message}\n{next}");
    }

    // Right after `krabb`, the flag works for plugin commands too, which take their own options.
    format!("{message}\nRun the command again as `krabb --debug <command>` for details.")
}

pub(crate) fn format_cli_error(message: &str) -> String {
    if message.trim().is_empty() {
        return "The command could not be completed.".into();
    }

    terminal::printable(&message.lines().map(str::trim_start).collect::<Vec<_>>().join("\n"))
}

pub(crate) fn toml_position(input: &str, offset: usize) -> (usize, usize) {
    let bytes = input.as_bytes();
    let offset = offset.min(bytes.len());
    let line = bytes[..offset].iter().filter(|byte| **byte == b'\n').count() + 1;
    let column = bytes[..offset]
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(offset, |position| offset.saturating_sub(position + 1))
        + 1;

    (line, column)
}

pub(crate) fn diagnostic(value: impl AsRef<str>) -> String {
    redact_diagnostic(value)
}

pub fn redact_diagnostic(value: impl AsRef<str>) -> String {
    krabb_log::redact_diagnostic(value)
}
