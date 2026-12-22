//! The slash commands the composer offers, and the approval picker.

use super::*;

pub(super) const TUI_COMMANDS: &[(&str, &str)] = &[
    ("/help", "Show the commands you can use here."),
    ("/history list", "List your recent inputs."),
    ("/history clear", "Clear your saved inputs."),
    ("/history help", "Show the input history commands."),
    ("/status", "Show the health of Krabb and its plugins."),
    ("/task", "List saved tasks."),
    ("/task pause <id>", "Pause a task."),
    ("/task resume <id>", "Resume a paused task."),
    ("/task cancel <id>", "Cancel a task."),
    ("/task approve <id>", "Approve a task's pending action."),
    ("/task deny <id>", "Deny a task's pending action."),
    ("/task steer <id> <instruction>", "Give a task new instructions."),
    ("/task defer <id> <time> <timezone>", "Run a task later."),
    ("/task extend <id> <minutes>", "Give a task more time."),
    ("/plugin", "List installed plugins, by page."),
    ("/session help", "Show session commands."),
    ("/session list", "List sessions, by page."),
    ("/search <words>", "Find past messages and open one."),
    ("/session create <id>", "Create and switch to a session."),
    ("/session switch <id>", "Switch to a saved session."),
    ("/session rename <new-id>", "Rename the active session."),
    ("/session archive <id>", "Archive saved sessions."),
    ("/session archive --all", "Archive every saved session."),
    ("/session unarchive <id>", "Restore archived sessions."),
    ("/session unarchive --all", "Restore every archived session."),
    ("/session delete <id>", "Delete sessions for good; --deep also deletes their data."),
    ("/session delete --all", "Delete every session for good."),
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
    ("/settings show", "Show the model, access, and channel settings."),
    ("/settings help", "Show every settings command."),
    ("/setup", "Show what is left to set up."),
    ("/setup hide", "Hide the setup list in empty conversations."),
    ("/setup show", "Show the setup list in empty conversations again."),
    ("/statusline", "Choose the statusline details."),
    ("/statusline reset", "Restore the default statusline."),
    ("/animation", "Show the typewriter animation setting."),
    ("/animation on", "Turn the typewriter animation on."),
    ("/animation off", "Turn the typewriter animation off."),
    ("/attach <path>", "Attach an image, PDF, text, or audio file to the next message."),
    ("/quit", "Leave the TUI."),
    ("/exit", "Leave the TUI."),
];

pub(super) fn command_options(home: &str, has_model: bool) -> Vec<(&'static str, &'static str)> {
    let mut commands = TUI_COMMANDS.to_vec();

    if has_model {
        commands.extend(crate::MODEL_COMMANDS);
        commands.push(("/compact", "Summarize older messages to free context."));
        commands.extend(crate::HATCH_COMMANDS);
    }

    if crate::has_capability(home, "tool") {
        commands.extend([
            ("/approval", "Show when Krabb asks before acting."),
            ("/approvals", "List actions waiting for approval."),
            ("/queue", "List queued messages."),
            ("/unqueue <position>", "Cancel a queued message before it starts."),
            ("/approve <id>", "Approve a waiting action."),
            ("/always <id>", "Approve, and stop asking for this action here."),
            ("/deny <id>", "Deny a waiting action."),
        ]);
    }

    if crate::has_capability(home, "channel") {
        commands.extend([
            ("/deliveries", "List pending channel deliveries."),
            ("/retry <id>", "Retry a channel delivery."),
            ("/drop <id>", "Drop a channel delivery."),
        ]);
    }

    if crate::has_capability(home, "scheduler") {
        commands.extend([
            ("/schedule help", "Show schedule commands."),
            ("/schedule list", "List schedules and latest outcomes."),
            ("/schedule history <id>", "Show a schedule's run history."),
            ("/schedule add <timing> <text>", "Add a one-time or recurring task."),
            ("/schedule run <id>", "Run a task now."),
            ("/schedule retry <id>", "Retry a paused task."),
            ("/schedule pause <id>", "Pause a task."),
            ("/schedule resume <id>", "Resume a paused task."),
            ("/schedule remove <id>", "Cancel future runs."),
        ]);
    }

    if crate::has_capability(home, "memory") {
        commands.extend([
            ("/memory help", "Show memory commands."),
            ("/memory list", "List memories."),
            ("/memory remember <key>=<value>", "Save a memory for this session."),
            ("/memory forget <key>", "Remove a memory."),
        ]);
    }

    if crate::has_capability(home, "store") {
        commands.push(("/data <operation>", "Manage this session's stored data."));
    }

    commands
}

/// The part of a suggested COMMAND a person types as is: everything before its first
/// placeholder, followed by a space where an argument goes.
pub(super) fn typeable(command: &str) -> String {
    match command.find(['<', '[']) {
        Some(start) => format!("{} ", command[..start].trim_end()),
        None => command.to_owned(),
    }
}

pub(super) fn command_suggestions(
    input: &str,
    commands: &[(&'static str, &'static str)],
) -> Option<Vec<(&'static str, &'static str)>> {
    if !input.starts_with('/') || input.contains('\n') {
        return None;
    }

    let matches = commands
        .iter()
        .copied()
        .filter(|(command, _)| command.starts_with(input))
        .collect::<Vec<_>>();

    let exact_command_exists = matches.iter().any(|(command, _)| *command == input);

    (!matches.is_empty() && (!exact_command_exists || input == "/")).then_some(matches)
}

/// Approval prompts in TRANSCRIPT that no later line resolved. A resolution matches the id
/// of the `/approve` or `/deny` sent before it, or the only prompt when none was given. Lines
/// inside a prompt never count, since the model writes one of them.
pub(super) fn approval_prompts(transcript: &str) -> Option<Vec<String>> {
    let mut requests = Vec::<String>::new();
    let mut answered = None;
    let mut inside = false;

    for line in transcript.lines() {
        if let Some(id) = line.strip_prefix("Approve: /approve ") {
            requests.push(id.trim().to_owned());
            inside = false;
        } else if line == "Approval needed." {
            inside = true;
        } else if inside {
            // A prompt cut short ends where the next speaker starts.
            inside = !line.starts_with("You | ") && !line.starts_with("System | ");
        } else if let Some(id) = line.strip_prefix("/approve ").or(line.strip_prefix("/deny ")) {
            answered = Some(id.trim().to_owned());
        } else if matches!(line, "Approval accepted." | "Approval denied.") {
            match answered.take() {
                Some(id) => requests.retain(|request| *request != id),
                None if requests.len() == 1 => requests.clear(),

                None => {}
            }
        }
    }

    (!requests.is_empty()).then_some(requests)
}

pub(super) fn approval_picker(
    id: &str,
    summary: Option<String>,
    selected: usize,
    theme_enabled: bool,
) -> Vec<Line<'static>> {
    let title_style =
        if theme_enabled { Style::default().fg(Color::DarkGray) } else { Style::default() };

    let title = Line::styled("Approval needed", title_style);
    let details = Line::raw(summary.unwrap_or_else(|| format!("Request {id}")));

    let choices = Line::from(vec![
        Span::styled(
            if selected == 0 { "[Approve]" } else { " Approve " },
            if selected == 0 && theme_enabled {
                Style::default().fg(ACCENT_COLOR).add_modifier(Modifier::BOLD)
            } else if selected == 0 {
                Style::default().add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            },
        ),
        Span::raw("   "),
        Span::styled(
            if selected == 1 { "[Deny]" } else { " Deny " },
            if selected == 1 && theme_enabled {
                Style::default().fg(ACCENT_COLOR).add_modifier(Modifier::BOLD)
            } else if selected == 1 {
                Style::default().add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            },
        ),
    ]);

    vec![title, details, choices]
}
