//! Capability checks and the help text for commands.

use super::*;

pub(super) fn has_capability(home: &str, capability: &str) -> bool {
    let plugins = std::path::Path::new(home).join("plugins");

    std::fs::read_dir(plugins).ok().into_iter().flatten().flatten().any(|entry| {
        let Ok(file_type) = entry.file_type() else {
            return false;
        };

        if !file_type.is_dir() {
            return false;
        }

        let id = entry.file_name().to_string_lossy().into_owned();
        let directory = entry.path();

        if !plugin_binary_path(home, &id).is_file() {
            return false;
        }

        std::fs::read_to_string(directory.join("krabb-plugin.toml"))
            .ok()
            .and_then(|manifest| toml::from_str::<Value>(&manifest).ok())
            .and_then(|value| value["capabilities"].as_array().cloned())
            .is_some_and(|capabilities| {
                capabilities.iter().any(|value| value.as_str() == Some(capability))
            })
    })
}

pub(super) fn command_help(home: &str, has_model: bool, daemon: bool) -> String {
    let commands = [
        ("/help", "Show the commands you can use here."),
        ("/reply last <message>", "Answer the last message, quoting it as context."),
        ("/reply <message-id> <message>", "Answer the message with this ID, quoting it."),
        ("/task", "List saved tasks."),
        ("/task pause <id>", "Pause a task."),
        ("/task resume <id>", "Resume a paused task."),
        ("/task cancel <id>", "Cancel a task."),
        ("/task approve <id>", "Approve a task's pending action."),
        ("/task deny <id>", "Deny a task's pending action."),
        ("/task steer <id> <instruction>", "Give a task new instructions."),
        ("/task defer <id> <time> <timezone>", "Run a task later."),
        ("/task extend <id> <minutes>", "Give a task more time."),
        ("/history list", "List your recent inputs."),
        ("/history clear", "Clear your saved inputs."),
        ("/status", "Show the health of Krabb and its plugins."),
        ("/plugin <page>", "List installed plugins, by page."),
        ("/session help", "Show session commands."),
        ("/new <id>", "Create and switch to a session."),
        ("/tab new", "Open a new session, or the one named, in a tab."),
        ("/tab close", "Close this tab, or the tab numbered."),
        ("/tab next", "Show the next tab."),
        ("/tab prev", "Show the previous tab."),
        ("/tab <n>", "Show the tab with this number."),
        ("/tab <name>", "Show the tab with this session."),
        ("/workspace", "Show this session's workspace folder."),
        ("/workspace <path>", "Set this session's workspace folder."),
        ("/workspace reset", "Use the default workspace folder again."),
        ("/clear", "Clear this session's conversation."),
        ("/settings", "Change the model, access, and channels."),
        ("/settings help", "Show every settings command."),
        ("/setup", "Show what is left to set up."),
        ("/setup hide", "Hide the setup list in empty conversations."),
        ("/statusline", "Choose the statusline details."),
        ("/statusline reset", "Restore the default statusline."),
        ("/animation", "Show the typewriter animation setting."),
        ("/animation on", "Turn the typewriter animation on."),
        ("/animation off", "Turn the typewriter animation off."),
        ("/quit", "Leave the TUI."),
        ("/exit", "Leave the TUI."),
    ];

    let mut command_rows = commands.to_vec();

    if daemon {
        command_rows.push(("!<command>", "Run a shell command in this session."));
    }

    let mut sections = vec![format!("Commands:\n{}", format_help_rows(&command_rows))];
    let mut conditional = Vec::new();

    if has_model {
        conditional.extend(MODEL_COMMANDS);
        conditional.push(("/compact", "Summarize older messages to free context."));
    }

    if daemon && has_model {
        conditional.extend(HATCH_COMMANDS);
    }

    // The runtime's own rows, so the TUI describes `/access` as every channel does.
    if daemon {
        conditional.extend(krabb_core::slash::find("access").map_or(&[][..], |spec| spec.forms));
    }

    if daemon && has_capability(home, "tool") {
        conditional.extend([
            ("/approval", "Show when Krabb asks before acting."),
            ("/approvals", "List actions waiting for approval."),
            ("/approve <id>", "Approve a waiting action."),
            ("/always <id>", "Approve, and stop asking for this action here."),
            ("/deny <id>", "Deny a waiting action."),
        ]);
    }

    if daemon && has_capability(home, "channel") {
        conditional.extend([
            ("/deliveries", "List pending channel deliveries."),
            ("/retry <id>", "Retry a delivery."),
            ("/drop <id>", "Drop a delivery."),
        ]);
    }

    if daemon && has_capability(home, "scheduler") {
        conditional.push(("/schedule", "Manage schedules."));
    }

    if daemon && has_capability(home, "memory") {
        conditional.push(("/memory", "Manage memories."));
    }

    if daemon && has_capability(home, "store") {
        conditional.push(("/data", "Manage this session's stored data."));
    }

    if !conditional.is_empty() {
        sections.push(format!("Conditional Commands:\n{}", format_help_rows(&conditional)));
    }

    sections.push(
        "Plugin commands run in the terminal as krabb <command>.\nPage Up and Page Down \
        scroll the conversation; the mouse wheel scrolls the pane under the pointer.\nHold Shift \
        while dragging to select text.\nCtrl+O starts a new line, as do Shift+Enter and \
        Alt+Enter where the terminal supports them."
            .into(),
    );

    format!("{}\n> ", sections.join("\n\n"))
}

pub(super) fn format_help_rows(rows: &[(&str, &str)]) -> String {
    let command_width = rows.iter().map(|(command, _)| command.len()).max().unwrap_or_default();

    rows.iter()
        .map(|(command, description)| format!("  {command:<command_width$}  {description}"))
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn session_help() -> String {
    let commands = [
        ("/session help", "Show these commands."),
        ("/session list [page]", "List sessions, 10 per page, active first, then recent."),
        ("/search <words>", "Find past messages and open one."),
        ("/session create <id>", "Create and switch to a session."),
        ("/session switch <id>", "Switch to a saved session."),
        ("/session rename <new-id>", "Rename the active session."),
        ("/session archive <id>...", "Archive saved sessions."),
        ("/session archive --all", "Archive every saved session."),
        ("/session unarchive <id>...", "Restore archived sessions."),
        ("/session unarchive --all", "Restore every archived session."),
        (
            "/session delete <id>... [-y] [--deep]",
            "Delete sessions for good; --deep also deletes their data.",
        ),
        ("/session delete --all [-y] [--deep]", "Delete every session for good."),
        ("/new <id>", "Create and switch to a session."),
    ];

    format!("Manage sessions.\n\nCommands:\n{}\n> ", format_help_rows(&commands))
}

pub(super) fn model_help() -> String {
    format!(
        "Manage the selected model.\n\nCommands:\n{}\n> ",
        format_help_rows(&[
            ("/model help", "Show this help."),
            (
                "/model list [part]",
                "List the available models, or those with a part in their name."
            ),
            ("/model show", "Show the selected model."),
            ("/model set <id>", "Select a model."),
            ("/model <id>", "Select a model."),
        ])
    )
}
