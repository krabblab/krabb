//! The statusline and the preferences that shape it.

use super::*;

pub(super) fn render_statusline(app: &App) -> String {
    let options = app.statusline;

    let mut values = Vec::new();

    if options.title {
        values.push(app.name.clone());
    }

    if options.model {
        values.push(format!("model: {}", app.model));
    }

    if options.context {
        values.push(format_context_usage(app.context_usage));
    }

    if options.session {
        values.push(format!("session: {}", session_display_name(&app.session)));
    }

    if options.workspace {
        values.push(workspace_label(&app.workspace));
    }

    if options.status {
        values.push(format!("status: {}", app.status));
    }

    values.join(" | ")
}

pub(super) fn marquee_statusline(text: &str, width: usize, offset: usize) -> String {
    if width == 0 || text.is_empty() {
        return String::new();
    }

    if UnicodeWidthStr::width(text) <= width {
        return text.to_owned();
    }

    let mut cycle = text.to_owned();

    cycle.push_str("   ");

    let graphemes = cycle.graphemes(true).collect::<Vec<_>>();
    let mut result = String::new();
    let mut columns = 0;

    for index in 0..graphemes.len() {
        let grapheme = graphemes[(offset + index) % graphemes.len()];
        let grapheme_width = UnicodeWidthStr::width(grapheme);

        if columns + grapheme_width > width {
            break;
        }

        result.push_str(grapheme);
        columns += grapheme_width;
    }

    result
}

fn format_context_usage(usage: Option<krabb_core::types::ContextUsage>) -> String {
    let Some(usage) = usage.filter(|usage| usage.limit > 0) else {
        return "context: unavailable".into();
    };

    let tenths_percent = (u128::from(usage.used) * 1000 / u128::from(usage.limit)) as u64;
    let used = grouped_count(usage.used);
    let limit = grouped_count(usage.limit);

    format!("context: {used}/{limit} ({}.{:01}%)", tenths_percent / 10, tenths_percent % 10)
}

fn grouped_count(value: u64) -> String {
    let digits = value.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);

    for (index, digit) in digits.chars().rev().enumerate() {
        if index > 0 && index % 3 == 0 {
            grouped.push(',');
        }

        grouped.push(digit);
    }

    grouped.chars().rev().collect()
}

fn workspace_label(path: &str) -> String {
    if path.is_empty() {
        return "workspace: unset".into();
    }

    let workspace_path = PathBuf::from(path);

    let name = workspace_path
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(path);

    format!("workspace: {name}")
}

pub(super) fn save_preferences(
    path: &std::path::Path,
    statusline: StatuslineOptions,
    typewriter: bool,
    checklist_hidden: bool,
) -> krabb_core::Result<()> {
    let preferences = TuiPreferences { statusline, typewriter, checklist_hidden };

    let content = toml::to_string(&preferences)
        .map_err(|error| krabb_core::Error::Denied(error.to_string()))?;

    krabb_file::save(path, content).map_err(krabb_core::Error::from)
}
