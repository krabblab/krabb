//! Classifies tool calls as mutating or vision-bound, and counts output tokens.

use super::*;

pub(crate) fn mutating(name: &str, args: &serde_json::Value) -> bool {
    match name {
        tasks::CHECKPOINT | tasks::input::NAME | progress::NAME => false,
        name if tasks::action(name).is_some() => tasks::action(name) != Some("list"),
        routing::NAME => matches!(args["kind"].as_str(), Some("background")),
        "file_write"
        | "file_patch"
        | "shell_run"
        | "memory_remember"
        | "schedule_propose"
        | "schedule_cancel"
        | "schedule_pause"
        | "schedule_resume"
        | "schedule_run"
        | "schedule_retry"
        | "schedule_update"
        | "message_send"
        | settings::TOOL
        | personality::TOOL => true,
        "file_read"
        | "file_list"
        | "file_search"
        | "web_fetch"
        | "memory_search"
        | "schedule_list"
        | "browser_open"
        | "browser_close"
        | "browser_tabs"
        | "browser_snapshot"
        | "browser_screenshot"
        | "computer_close"
        | "computer_displays"
        | "computer_screenshot"
        | "computer_windows" => false,

        "data_query" => !matches!(
            args["operation"].as_str(),
            Some("list_databases" | "list_tables" | "describe_table" | "query")
        ),

        "git_run" => true,

        name if name.starts_with("browser_") => {
            !matches!(name, "browser_tabs" | "browser_snapshot" | "browser_screenshot")
        }

        // Opening a display is approved like acting on it: on a real desktop, the screenshots
        // that follow show whatever the owner has open.
        name if name.starts_with("computer_") => {
            !matches!(name, "computer_displays" | "computer_screenshot" | "computer_windows")
        }

        _ => true,
    }
}

pub(crate) fn requires_vision_tool(name: &str) -> bool {
    matches!(name, "browser_screenshot" | "computer_screenshot")
}

pub(crate) fn output_tokens(event: &Event) -> u64 {
    match event {
        Event::Text { text } | Event::Done { text } => krabb_core::context::text_tokens(text),

        Event::Tool { name, args, .. } => krabb_core::context::text_tokens(name)
            .saturating_add(krabb_core::context::value_tokens(args))
            .saturating_add(krabb_core::context::OVERHEAD),

        Event::Context { .. } | Event::Error { .. } => 0,
    }
}

pub(crate) fn keep_one_mutation(events: &mut Vec<Event>) {
    let Some(index) = events
        .iter()
        .position(|event| matches!(event, Event::Tool { name, args, .. } if mutating(name, args)))
    else {
        return;
    };

    if let Some(next) = events.iter().enumerate().skip(index + 1).find_map(|(index, event)| {
        matches!(event, Event::Tool { name, args, .. } if mutating(name, args)).then_some(index)
    }) {
        events.truncate(next);
    }
}
