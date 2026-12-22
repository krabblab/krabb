//! Workspaces, session reads and actions, and the session list.

use super::*;

pub(super) fn workspace_root(home: &str, session_workspace: Option<&str>) -> PathBuf {
    session_workspace
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("KRABB_ROOT").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from(home).join("workspace"))
}

pub(super) fn resolve_workspace(value: &str) -> Result<Option<String>, &'static str> {
    let current = std::env::var_os("KRABB_TUI_LAUNCH_DIR").map(PathBuf::from).map_or_else(
        || std::env::current_dir().map_err(|_| "the current directory is unavailable"),
        Ok,
    )?;

    resolve_workspace_at(value, &current)
}

pub(super) fn resolve_workspace_at(
    value: &str,
    current: &std::path::Path,
) -> Result<Option<String>, &'static str> {
    if value == "reset" {
        return Ok(None);
    }

    let path = PathBuf::from(value);
    let path = if path.is_absolute() { path } else { current.join(path) };

    let path = path.canonicalize().map_err(|_| "the directory is unavailable")?;

    if !path.is_dir() {
        return Err("the selected path is not a directory");
    }

    Ok(Some(path.to_string_lossy().into_owned()))
}

pub(super) async fn ensure_session<C, F>(
    home: &str,
    id: &str,
    model: &str,
    host: C,
) -> krabb_core::Result<ui::SessionView>
where
    C: Fn(String, String, Value) -> F + Copy,
    F: Future<Output = krabb_core::Result<Value>>,
{
    host(home.into(), "session.ensure".into(), serde_json::json!({"id": id, "model": model}))
        .await?;
    read_session_with_reservation(home, id, host, true).await
}

pub(super) async fn read_session<C, F>(
    home: &str,
    id: &str,
    host: C,
) -> krabb_core::Result<ui::SessionView>
where
    C: Fn(String, String, Value) -> F + Copy,
    F: Future<Output = krabb_core::Result<Value>>,
{
    read_session_with_reservation(home, id, host, false).await
}

pub(super) async fn read_session_reserved<C, F>(
    home: &str,
    id: &str,
    host: C,
) -> krabb_core::Result<ui::SessionView>
where
    C: Fn(String, String, Value) -> F + Copy,
    F: Future<Output = krabb_core::Result<Value>>,
{
    read_session_with_reservation(home, id, host, true).await
}

async fn read_session_with_reservation<C, F>(
    home: &str,
    id: &str,
    host: C,
    reserved: bool,
) -> krabb_core::Result<ui::SessionView>
where
    C: Fn(String, String, Value) -> F + Copy,
    F: Future<Output = krabb_core::Result<Value>>,
{
    let value = host(home.into(), "session.get".into(), serde_json::json!({"id": id})).await?;

    if !reserved && (value["status"] == "working" || value["inflight"] == true) {
        return Err(krabb_core::Error::Denied(krabb_core::types::SESSION_BUSY.into()));
    }

    let model = value["model"]
        .as_str()
        .filter(|model| !model.trim().is_empty())
        .ok_or_else(|| krabb_core::Error::Denied("Session has no model configured.".into()))?
        .to_owned();

    let messages = serde_json::from_value(value["messages"].clone())?;
    let workspace = value["workspace"].as_str().map(str::to_owned);
    let context_usage = serde_json::from_value(value["context_usage"].clone()).ok().flatten();
    let working = value["status"] == "working" || value["inflight"] == true;
    let queue = queue::parse(&value);

    Ok(ui::SessionView {
        id: id.to_owned(),
        model,
        workspace,
        context_usage,
        messages,
        working,
        queue,
    })
}

pub(super) fn send_session_view(
    session_events: &Option<mpsc::UnboundedSender<ui::SessionView>>,
    view: ui::SessionView,
) {
    if let Some(session_events) = session_events {
        let _ = session_events.send(view);
    }
}

pub(super) fn valid_session(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

#[derive(Default)]
pub(super) struct SessionTargets {
    pub(super) ids: Vec<String>,
    pub(super) all: bool,
    pub(super) confirmed: bool,
    pub(super) deep: bool,
}

pub(super) fn parse_session_targets(
    value: &str,
    allow_confirmation: bool,
) -> Result<SessionTargets, ()> {
    let mut targets = SessionTargets::default();

    for part in value.split_whitespace() {
        match part {
            "--all" if !targets.all => targets.all = true,

            "-y" | "--yes" if allow_confirmation && !targets.confirmed => {
                targets.confirmed = true;
            }

            "-y" | "--yes" => return Err(()),

            "--deep" if allow_confirmation && !targets.deep => targets.deep = true,

            "--deep" => return Err(()),

            _ if valid_session(part) && !targets.ids.iter().any(|id| id == part) => {
                targets.ids.push(part.to_owned());
            }

            _ => return Err(()),
        }
    }

    if (targets.all && !targets.ids.is_empty()) || (!targets.all && targets.ids.is_empty()) {
        return Err(());
    }

    Ok(targets)
}

pub(super) async fn apply_session_action<C, F>(
    home: &str,
    action: &str,
    targets: SessionTargets,
    active: &str,
    host: C,
) -> String
where
    C: Fn(String, String, Value) -> F + Copy,
    F: Future<Output = krabb_core::Result<Value>>,
{
    let mut ids = targets.ids.into_iter().map(|id| tui_session_id(&id)).collect::<Vec<_>>();

    if targets.all {
        let sessions =
            match host(home.to_owned(), "session.list".into(), serde_json::json!({})).await {
                Ok(value) => value,
                Err(error) => return sentence(error.to_string()),
            };

        let archived = action == "unarchive";

        ids = sessions["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|item| item["id"].as_str().is_some_and(|id| tui_session_name(id).is_some()))
            .filter(|item| {
                action == "delete" || item["archived"].as_bool().unwrap_or(false) == archived
            })
            .filter_map(|item| item["id"].as_str().map(str::to_owned))
            .filter(|id| valid_session(id))
            .collect();
    }

    if ids.is_empty() {
        return format!("No sessions to {action}.");
    }

    let mut completed = Vec::new();
    let mut already = Vec::new();
    let mut failures = Vec::new();
    let mut active_skipped = false;

    for id in ids {
        if id == active && matches!(action, "archive" | "delete") {
            active_skipped = true;
            continue;
        }

        let method = match action {
            "archive" => "session.archive",
            "unarchive" => "session.unarchive",
            _ => "session.delete",
        };

        let params = serde_json::json!({
            "id": id,
            "deep": action == "delete" && targets.deep,
        });

        match host(home.to_owned(), method.into(), params).await {
            Ok(result) if action == "delete" || result["changed"] != false => {
                let name = tui_session_name(&id).unwrap_or(&id).to_owned();

                if action == "delete"
                    && targets.deep
                    && let Err(error) = data::delete_fallback_session(home, &id)
                {
                    failures.push(format!(
                        "Could not remove local fallback for {name}: {}",
                        sentence(error.to_string())
                    ));
                }

                completed.push(name);
            }

            Ok(_) => already.push(tui_session_name(&id).unwrap_or(&id).to_owned()),
            Err(error) => failures.push(sentence(error.to_string())),
        }
    }

    if completed.len() + already.len() + failures.len() == 1 && !active_skipped {
        if let Some(id) = completed.first() {
            return if action == "delete" {
                format!("Deleted session {id}.")
            } else {
                format_session_archive(id, action == "archive", true)
            };
        }

        if let Some(id) = already.first() {
            return format_session_archive(id, action == "archive", false);
        }

        return failures.into_iter().next().unwrap_or_else(|| "Session action failed.".into());
    }

    let verb = match action {
        "archive" => "Archived",
        "unarchive" => "Unarchived",
        _ => "Deleted",
    };

    let no_op_verb = match action {
        "archive" => "archived",
        "unarchive" => "unarchived",
        _ => "deleted",
    };

    let mut summary = if completed.is_empty() {
        format!("No sessions were {no_op_verb}")
    } else {
        format!("{verb} {} sessions: {}", completed.len(), completed.join(", "))
    };

    if !already.is_empty() {
        summary.push_str(&format!(".\nAlready in that state: {}", already.join(", ")));
    }

    if active_skipped {
        summary.push_str(&format!(
            ".\nKept active session {}",
            tui_session_name(active).unwrap_or(active)
        ));
    }

    if !failures.is_empty() {
        summary.push_str(&format!(".\nFailed: {}", failures.join(", ")));
    }

    summary.push('.');
    summary
}

pub(super) fn valid_model(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':' | b'/')
        })
}

#[cfg(test)]
pub(super) fn invalid_model_error(message: &str) -> bool {
    let message = message.to_ascii_lowercase();

    ["invalid model", "unknown model", "model not found"]
        .iter()
        .any(|phrase| message.contains(phrase))
}

pub(super) fn plugin_binary_path(home: &str, id: &str) -> std::path::PathBuf {
    std::path::Path::new(home)
        .join("plugins")
        .join(id)
        .join("bin")
        .join(krabb_core::plugin::binary_name(id))
}

pub(super) fn parse_session_list_page(command: &str) -> Result<usize, ()> {
    let mut parts = command.split_whitespace();

    if parts.next() != Some("/session") || parts.next() != Some("list") {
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

/// The past messages that hold every word of QUERY, as lines for a plain terminal.
pub(super) async fn found<C, F>(home: &str, query: &str, host: C) -> String
where
    C: Fn(String, String, Value) -> F,
    F: Future<Output = krabb_core::Result<Value>>,
{
    let params = serde_json::json!({"query": query, "prefix": tui_session_id("")});

    let value = match host(home.into(), "session.search".into(), params).await {
        Ok(value) => value,
        Err(error) => return settings::unavailable(&error),
    };

    let items = value["items"].as_array().map(Vec::as_slice).unwrap_or_default();

    if items.is_empty() {
        return format!("No message matches {query}.\nTry fewer words, or part of one.");
    }

    let mut lines = vec!["Messages Found".to_owned()];

    for item in items {
        let id = item["session"].as_str().unwrap_or_default();
        let name = tui_session_name(id).unwrap_or(id);

        lines.push(String::new());
        lines.push(item["text"].as_str().unwrap_or_default().to_owned());
        lines.push(format!("Open it with /session switch {name}"));
    }

    if value["more"] == true {
        lines.push(String::new());
        lines.push("Only the newest are shown, so add a word to narrow it.".into());
    }

    lines.join("\n")
}

pub(super) fn format_sessions(
    value: &Value,
    active_session: &str,
    model_available: bool,
    page: usize,
) -> String {
    let Some(items) = value["items"].as_array() else {
        return "No sessions yet.\n> ".into();
    };

    let mut items = items.iter().filter(|item| item["id"].as_str().is_some()).collect::<Vec<_>>();

    items.retain(|item| item["id"].as_str().is_some_and(|id| tui_session_name(id).is_some()));

    if items.is_empty() {
        return "No sessions yet.\n> ".into();
    }

    items.sort_by(|left, right| {
        SessionState::from_item(left, active_session)
            .priority()
            .cmp(&SessionState::from_item(right, active_session).priority())
            .then_with(|| {
                right["updated"]
                    .as_u64()
                    .unwrap_or_default()
                    .cmp(&left["updated"].as_u64().unwrap_or_default())
            })
            .then_with(|| left["id"].as_str().cmp(&right["id"].as_str()))
    });

    let total = items.len();
    let pages = total.div_ceil(SESSION_LIST_PAGE_SIZE);

    if page > pages {
        return format!("Page {page} is out of range, because sessions have {pages} pages.\n> ");
    }

    let start = (page - 1) * SESSION_LIST_PAGE_SIZE;
    let end = (start + SESSION_LIST_PAGE_SIZE).min(total);
    let sessions = items[start..end]
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            let id = item["id"].as_str()?;
            let state = SessionState::from_item(item, active_session);
            let status = state.label();

            let model = if model_available {
                item["model"].as_str().filter(|model| !model.is_empty()).unwrap_or("unset")
            } else {
                "unset"
            };

            let mut details = vec![format!("model: {model}")];

            if let Some(created) = item["created"].as_u64().map(krabb_date::format_date) {
                details.push(format!("created: {created}"));
            }

            if let Some(updated) = item["updated"].as_u64().map(krabb_date::format_date) {
                details.push(format!("updated: {updated}"));
            }

            if let Some(messages) = item["messages"].as_u64() {
                details.push(format!("messages: {messages}"));
            }

            Some((index, format!("{} | {status}", tui_session_name(id).unwrap_or(id)), details))
        })
        .collect::<Vec<_>>();

    let session_count = sessions.len();
    let sessions = sessions
        .into_iter()
        .map(|(index, label, details)| {
            format_tree_entry(&label, &details, index + 1 == session_count)
        })
        .collect::<Vec<_>>();

    if sessions.is_empty() {
        "No sessions yet.\n> ".into()
    } else {
        format!(
            "Sessions | {}–{} of {total} | page {page}/{pages}:\n{}\n> ",
            start + 1,
            end,
            sessions.join("\n\n")
        )
    }
}

pub(super) struct SessionState<'a> {
    status: &'a str,
    working: bool,
    active: bool,
    archived: bool,
}

impl<'a> SessionState<'a> {
    pub(super) fn from_item(item: &'a Value, active_session: &str) -> Self {
        Self {
            status: item["status"].as_str().unwrap_or("unknown"),
            working: item["status"] == "working" || item["inflight"] == true,
            active: item["id"] == active_session,
            archived: item["archived"] == true,
        }
    }

    pub(super) fn label(&self) -> &'a str {
        match (self.archived, self.working, self.active) {
            (true, _, _) => "archived",
            (false, true, _) => "working",
            (false, false, true) => "active",
            (false, false, false) => self.status,
        }
    }

    pub(super) fn priority(&self) -> u8 {
        match (self.working, self.active, self.archived) {
            (true, _, _) => 0,
            (false, true, _) => 1,
            (false, false, true) => 3,
            (false, false, false) => 2,
        }
    }
}

pub(super) fn format_session_archive(id: &str, archived: bool, changed: bool) -> String {
    if !changed {
        let state = if archived { "archived" } else { "unarchived" };

        return format!("Session {id} is already {state}.");
    }

    let action = if archived { "Archived" } else { "Unarchived" };

    format!("{action} session {id}.")
}
