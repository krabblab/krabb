//! The status, plugin, and delivery screens, and shared commands.

use super::*;

/// The status screen `krabb status` prints, as the daemon renders it.
pub(super) async fn status_screen<C, F>(home: &str, host: C) -> String
where
    C: Fn(String, String, Value) -> F,
    F: Future<Output = krabb_core::Result<Value>>,
{
    match host(home.into(), "status.report".into(), serde_json::json!({})).await {
        Ok(value) if value["text"].is_string() => {
            format!("{}\n> ", value["text"].as_str().unwrap_or_default())
        }

        // A slow daemon is still running, so only a refused connection means it stopped.
        Err(krabb_core::Error::Denied(message)) if message == transport::EXPIRED => {
            format!("Runtime status unavailable: {message}\n> ")
        }

        Err(error) if daemon_unavailable(&error) => format_status(false),

        // A daemon from an older release answers without the report.
        Ok(_) => format_status(true),

        Err(krabb_core::Error::Denied(message)) if message == "Method not found." => {
            format_status(true)
        }

        Err(error) => format!("Runtime status unavailable: {}.\n> ", sentence(error.to_string())),
    }
}

/// The status screen when the daemon cannot render the one `krabb status` prints.
pub(super) fn format_status(running: bool) -> String {
    let runtime = if running { "running" } else { "stopped" };

    format!(
        "Krabb {}\n└─ Runtime: {runtime}\n\nSee the full status with `krabb status`.\n> ",
        env!("CARGO_PKG_VERSION")
    )
}

pub(super) fn parse_plugin_list_page(command: &str) -> Result<usize, ()> {
    let mut parts = command.split_whitespace();

    if parts.next() != Some("/plugin") {
        return Err(());
    }

    let page = match parts.next() {
        Some(value) => value.parse::<usize>().ok().filter(|page| *page > 0).ok_or(())?,
        None => 1,
    };

    if parts.next().is_some() {
        return Err(());
    }

    Ok(page)
}

/// The plugin list exactly as `krabb plugin list` prints it.
pub(super) fn format_plugins(value: &Value, page: usize) -> String {
    let items = value["items"].as_array().map(Vec::as_slice).unwrap_or_default();

    match krabb_text::listing::format_plugin_list(items, page, PLUGIN_LIST_PAGE_SIZE) {
        Ok(text) | Err(text) => text,
    }
}

pub(super) fn local_plugin_list(home: &str) -> Value {
    let root = std::path::PathBuf::from(home).join("plugins");

    let mut items = std::fs::read_dir(root)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let file_type = entry.file_type().ok()?;

            if !file_type.is_dir() {
                return None;
            }

            let id = entry.file_name().into_string().ok()?;

            if id.is_empty()
                || !id
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
            {
                return None;
            }

            let manifest_path = entry.path().join("krabb-plugin.toml");
            let manifest = krabb_file::load(&manifest_path, 64 * 1024)
                .ok()
                .flatten()
                .and_then(|bytes| toml::from_str::<Value>(&String::from_utf8_lossy(&bytes)).ok())
                .unwrap_or(Value::Null);

            // Without the daemon only the binary can be checked, which does not make it ready.
            let health =
                if plugin_binary_path(home, &id).is_file() { "installed" } else { "missing" };

            let filled = |value: &Value| match value {
                Value::Array(items) => !items.is_empty(),
                Value::Object(items) => !items.is_empty(),
                _ => false,
            };

            let setup = (filled(&manifest["secrets"]) || filled(&manifest["settings"]))
                .then(|| format!("krabb plugin setup {id}"));

            Some(serde_json::json!({
                "id": id,
                "version": manifest["version"],
                "protocol": manifest["protocol"],
                "capabilities": manifest["capabilities"],
                "commands": manifest["commands"],
                "permissions": manifest["permissions"],
                "health": health,
                "setup_command": setup,
            }))
        })
        .collect::<Vec<_>>();

    items.sort_by(|left, right| left["id"].as_str().cmp(&right["id"].as_str()));

    serde_json::json!({"items": items})
}

pub(super) fn format_deliveries(value: &Value) -> String {
    let Some(items) = value["items"].as_array() else {
        return "Deliveries: none.\n> ".into();
    };

    let names = items
        .iter()
        .filter_map(|item| {
            let id = item["id"].as_str()?;
            let status = item["status"].as_str().unwrap_or("unknown");
            Some(format!("{id} ({status})"))
        })
        .collect::<Vec<_>>();

    if names.is_empty() {
        "Deliveries: none.\n> ".into()
    } else {
        format!("Deliveries: {}.\n> ", names.join(", "))
    }
}

pub(super) fn sentence(value: String) -> String {
    let mut value = value.trim();

    while let Some(message) = value.strip_prefix("Denied: ") {
        value = message.trim();
    }

    let value = value.trim_end_matches('.');
    let value = value.replace("Session was not found", "Session not found");

    if value.is_empty() {
        return "Unknown error".into();
    }

    let mut chars = value.chars();

    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => "Unknown error".into(),
    }
}

/// Runs a command shared with every conversation, such as `/hatch`, through the runtime, and
/// names the command as unknown when the runtime does not handle it or is not running. Shared
/// commands such as `/hatch` can wait on the model, so they get the compaction deadline.
pub(super) async fn shared_command<C, F>(home: &str, session: &str, line: &str, host: C) -> String
where
    C: Fn(String, String, Value) -> F + Copy,
    F: Future<Output = krabb_core::Result<Value>>,
{
    let params = serde_json::json!({"client": "tui", "session": session, "text": line});

    match host(home.into(), "command.run".into(), params).await {
        Ok(result) if result["handled"] == true => {
            result["text"].as_str().unwrap_or_default().to_owned()
        }

        Err(error @ krabb_core::Error::Io(_)) if daemon_unavailable(&error) => format!(
            "{} needs Krabb running.\nStart it with `krabb service start`.",
            line.split_whitespace().next().unwrap_or(line)
        ),

        Err(error) => format!("{}.", sentence(error.to_string())),

        _ => unknown_command(line),
    }
}

/// Commands the runtime answers for every conversation, which the TUI shows as the channels do.
/// Others stay local, because the TUI gives commands such as `/session` and `/help` its own
/// meaning.
const SHARED: [&str; 2] = ["hatch", "access"];

/// Whether LINE names a command the runtime shares with every conversation.
pub(super) fn shared(line: &str) -> bool {
    line.split_whitespace()
        .next()
        .and_then(|name| name.strip_prefix('/'))
        .is_some_and(|name| SHARED.contains(&name))
}

pub(super) fn unknown_command(line: &str) -> String {
    format!(
        "Unknown TUI command: {}.\nUse /help to see available commands.",
        line.split_whitespace().next().unwrap_or(line)
    )
}

/// Changes the Krabb's personality through the runtime's shared `/hatch` command.
pub(crate) const HATCH_COMMANDS: [(&str, &str); 2] = [
    ("/hatch <what to change>", "Change my name, personality, or writing style."),
    ("/hatch undo", "Go back to my previous personality."),
];

pub(crate) const MODEL_COMMANDS: [(&str, &str); 5] = [
    ("/model help", "Show model commands."),
    ("/model list", "List the available models."),
    ("/model list <part>", "List the models with a part in their name."),
    ("/model show", "Show the selected model."),
    ("/model set <id>", "Select a model."),
];

/// Reads `/reply <target> <message>`: `None` for other input, and `Some(None)` when the command
/// lacks its target or message.
pub(super) fn reply_command(line: &str) -> Option<Option<(&str, &str)>> {
    let rest = line.strip_prefix("/reply")?;

    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }

    Some(
        rest.trim_start()
            .split_once(char::is_whitespace)
            .map(|(target, text)| (target, text.trim_start()))
            .filter(|(target, text)| !target.is_empty() && !text.trim().is_empty()),
    )
}
