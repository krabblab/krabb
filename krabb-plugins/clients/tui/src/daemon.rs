//! Daemon paths and control calls, compaction, uploads, and turn approvals.

use super::*;

pub(super) async fn compact_command<C, F>(
    home: &str,
    session: &str,
    plugin: &str,
    host: C,
) -> krabb_core::Result<(Option<(usize, usize)>, Option<String>, ui::SessionView)>
where
    C: Fn(String, String, Value) -> F + Copy + Send + Sync + 'static,
    F: Future<Output = krabb_core::Result<Value>> + Send + 'static,
{
    let reservation =
        host(home.to_owned(), "session.reserve".into(), serde_json::json!({"id": session})).await?;

    let owner = reservation["owner"].as_str().map(str::to_owned).ok_or_else(|| {
        krabb_core::Error::Denied("Session reservation returned no owner token.".into())
    })?;

    let mut reservation =
        SessionReservation::new(home.to_owned(), session.to_owned(), owner.clone(), host);

    let response = host(
        home.to_owned(),
        "session.compact".into(),
        serde_json::json!({"id": session, "plugin": plugin, "owner": owner}),
    )
    .await;

    let released = reservation.release().await;

    let value = match response {
        Ok(value) => {
            released?;

            value
        }

        Err(error) => {
            let _ = released;

            return Err(error);
        }
    };

    let view = read_session(home, session, host).await?;
    let compacted = value["compacted"].as_bool().unwrap_or(false).then(|| {
        (
            value["removed"].as_u64().unwrap_or_default() as usize,
            value["retained"].as_u64().unwrap_or_default() as usize,
        )
    });

    let reason = value["reason"].as_str().map(str::to_owned);

    Ok((compacted, reason, view))
}

#[cfg(test)]
pub(super) async fn local_aware(
    home: String,
    method: String,
    params: Value,
) -> krabb_core::Result<Value> {
    if method == "session.answer" {
        return Ok(serde_json::json!({"text": "Reply"}));
    }

    if method == "session.compact" {
        return Ok(serde_json::json!({"compacted": false}));
    }

    if method == "model.list" {
        return Ok(
            serde_json::json!({"text": "Codex models (1):\n  gpt-test - Test model (default)"}),
        );
    }

    if method == "plugin.list" {
        return Ok(serde_json::json!({"items": [{
            "id": "codex", "health": "ready", "capabilities": ["model"]
        }]}));
    }

    match control(&home, &method, params.clone()).await {
        Ok(value) => Ok(value),

        Err(error) if method.starts_with("session.") && error.is_unavailable() => {
            offline::control(&home, &method, params).await
        }

        Err(error) => Err(error.into_core()),
    }
}

/// The data folder of the home the host named, or of this user's own home.
pub(super) fn data_home() -> String {
    std::env::var("KRABB_HOME")
        .unwrap_or_else(|_| krabb_file::Layout::current().data().display().to_string())
}

/// Where RELATIVE, as a one-folder home names it, lives for the home whose data is HOME.
pub(super) fn located(home: &str, relative: &str) -> PathBuf {
    krabb_file::Layout::of(std::path::Path::new(home)).locate(relative)
}

/// The daemon's NAME file in its runtime folder, or beside the data of a home from before it.
pub(super) fn daemon_file(home: &str, name: &str) -> PathBuf {
    krabb_file::existing(located(home, &format!("run/{name}")), PathBuf::from(home).join(name))
}

pub(super) async fn require_daemon(home: &str) -> krabb_core::Result<()> {
    control(home, "status", serde_json::json!({})).await.map(|_| ()).map_err(|error| match error {
        ControlError::Unavailable(_) => krabb_core::Error::Denied(
            concat!("The Krabb daemon is not running.\n", "Start it with `krabb service start`.")
                .into(),
        ),
        ControlError::Failed(error) => error,
    })
}

/// Sends one attachment to the host, which reads it into message content.
pub(super) async fn upload<C, F>(
    home: &str,
    session: &str,
    attachment: &attachments::Attachment,
    host: C,
) -> Result<Vec<Content>, String>
where
    C: Fn(String, String, Value) -> F,
    F: std::future::Future<Output = krabb_core::Result<Value>>,
{
    let name = &attachment.name;
    let size =
        std::fs::metadata(&attachment.path).map_err(|_| format!("{name} is unavailable."))?;

    if size.len() > attachments::LIMIT {
        return Err(format!("{name} is larger than 4 MiB."));
    }

    let bytes = std::fs::read(&attachment.path).map_err(|_| format!("{name} is unavailable."))?;

    let params = serde_json::json!({
        "id": session,
        "name": name,
        "data": base64::engine::general_purpose::STANDARD.encode(bytes),
        "audio": attachment.audio(),
    });

    let reply = host(home.to_owned(), "session.attach".into(), params)
        .await
        .map_err(|error| format!("{name} was not attached: {}.", sentence(error.to_string())))?;

    serde_json::from_value(reply["content"].clone())
        .map_err(|_| format!("{name} was not attached: the reply was invalid."))
}

pub(super) fn decode_terminal_input(line: &str) -> String {
    serde_json::from_str::<String>(line).unwrap_or_else(|_| line.to_owned())
}

pub(super) async fn resolve_turn_approval<C, F>(
    home: &str,
    session: &str,
    owner: &str,
    command: &str,
    sequence: &mut u64,
    events: Option<&mpsc::UnboundedSender<EngineEvent>>,
    host: C,
) -> String
where
    C: Fn(String, String, Value) -> F + Copy,
    F: Future<Output = krabb_core::Result<Value>>,
{
    let list = match host(home.to_owned(), "approval.list".into(), serde_json::json!({})).await {
        Ok(list) => list,

        Err(error) => {
            return format!(
                "Pending approvals unavailable: {}.\nTry /approvals again in a moment.\n",
                sentence(error.to_string())
            );
        }
    };

    if command == "/approvals" {
        return format_approvals(&list);
    }

    let (approved, always, supplied_id) = if command == "/approve" {
        (true, false, "")
    } else if command == "/always" {
        (true, true, "")
    } else if command == "/deny" {
        (false, false, "")
    } else if let Some(id) = command.strip_prefix("/approve ") {
        (true, false, id.trim())
    } else if let Some(id) = command.strip_prefix("/always ") {
        (true, true, id.trim())
    } else if let Some(id) = command.strip_prefix("/deny ") {
        (false, false, id.trim())
    } else {
        return "Usage: /approve <id>, /always <id>, or /deny <id>.\n".into();
    };

    let Some(items) = list["items"].as_array() else {
        return "Pending approvals: none.\n".into();
    };

    let candidates = items
        .iter()
        .filter(|item| {
            if supplied_id.is_empty() {
                item["target"]["session"] == session
            } else {
                item["id"].as_str() == Some(supplied_id)
            }
        })
        .collect::<Vec<_>>();

    let Some(item) = (candidates.len() == 1).then(|| candidates[0]) else {
        return if candidates.is_empty() {
            "No matching pending approval.\nUse /approvals to see the current requests.\n".into()
        } else {
            "More than one approval is pending for this session, so use /approve <id> or /deny \
            <id>.\n"
                .into()
        };
    };

    let id = item["id"].as_str().unwrap_or_default();
    let result = host(
        home.to_owned(),
        "approval.resolve".into(),
        serde_json::json!({"id": id, "approved": approved, "always": always}),
    )
    .await;
    let reply = match result {
        Ok(value) if value["saved"] == true => {
            "Approval accepted. Krabb will not ask for this again here.".to_owned()
        }

        Ok(_) if always => {
            "Approval accepted once; this action cannot become a lasting rule.".to_owned()
        }

        Ok(_) if approved => "Approval accepted.".to_owned(),
        Ok(_) => "Approval denied.".to_owned(),
        Err(error) => sentence(error.to_string()),
    };

    *sequence = sequence.saturating_add(1);
    let user = Message {
        id: message_id("user", *sequence),
        session: session.into(),
        role: Role::User,
        sender: Some(client::TUI.into()),
        content: vec![Content::Text { text: command.into() }],
    };

    let saved = host(
        home.to_owned(),
        "session.append_reserved".into(),
        serde_json::json!({"id": session, "owner": owner, "message": user}),
    )
    .await;

    if saved.is_err() {
        return format!("{reply}\n");
    }

    if let Some(events) = events {
        let _ = events.send(EngineEvent::UserSaved(command.into()));
    }

    *sequence = sequence.saturating_add(1);
    let assistant = Message {
        id: message_id("system-assistant", *sequence),
        session: session.into(),
        role: Role::Assistant,
        sender: Some(krabb_core::types::SYSTEM.into()),
        content: vec![Content::Text { text: reply.clone() }],
    };

    let _ = host(
        home.to_owned(),
        "session.append_reserved".into(),
        serde_json::json!({"id": session, "owner": owner, "message": assistant}),
    )
    .await;

    format!("{reply}\n")
}

pub(super) async fn daemon_control(
    home: String,
    method: String,
    params: Value,
) -> krabb_core::Result<Value> {
    control(&home, &method, params).await.map_err(ControlError::into_core)
}

/// Controls the daemon for a one-shot run, where nobody can answer an approval, so each one is
/// denied at once instead of waiting for its timeout.
pub(super) async fn daemon_unattended_control(
    home: String,
    method: String,
    params: Value,
) -> krabb_core::Result<Value> {
    control_as(&home, &method, params, None, true).await.map_err(ControlError::into_core)
}

/// REPLY with a note when a one-shot run denied DENIED approvals, naming where to approve.
pub(super) fn unattended_reply(reply: &str, denied: usize) -> String {
    let actions = match denied {
        0 => return reply.to_owned(),
        1 => "a tool action".to_owned(),
        count => format!("{count} tool actions"),
    };

    let note = format!(
        "Krabb denied {actions}, because `krabb tui --once` cannot ask for approval.\nApprove \
         actions in the interactive terminal with `krabb tui`."
    );

    if reply.is_empty() { note } else { format!("{reply}\n\n{note}") }
}

pub(super) enum ControlError {
    Unavailable(krabb_core::Error),
    Failed(krabb_core::Error),
}

impl From<krabb_core::Error> for ControlError {
    fn from(error: krabb_core::Error) -> Self {
        Self::Failed(error)
    }
}

impl ControlError {
    #[cfg(test)]
    pub(super) fn is_unavailable(&self) -> bool {
        matches!(self, Self::Unavailable(_))
    }

    pub(super) fn into_core(self) -> krabb_core::Error {
        match self {
            Self::Unavailable(error) | Self::Failed(error) => error,
        }
    }
}

pub(super) fn unavailable_before_delivery(error: std::io::Error) -> ControlError {
    ControlError::Unavailable(error.into())
}

pub(super) fn daemon_unavailable(error: &krabb_core::Error) -> bool {
    match error {
        krabb_core::Error::Io(error) => matches!(
            error.kind(),
            std::io::ErrorKind::NotFound
                | std::io::ErrorKind::ConnectionRefused
                | std::io::ErrorKind::ConnectionReset
                | std::io::ErrorKind::ConnectionAborted
                | std::io::ErrorKind::TimedOut
                | std::io::ErrorKind::BrokenPipe
        ),
        krabb_core::Error::Denied(message) => message == transport::EXPIRED,
        _ => false,
    }
}

pub(super) async fn capability<C, F>(
    home: String,
    service: &str,
    method: &str,
    params: Value,
    host: C,
) -> krabb_core::Result<Value>
where
    C: Fn(String, String, Value) -> F,
    F: Future<Output = krabb_core::Result<Value>>,
{
    host(
        home,
        "capability.call".into(),
        serde_json::json!({"service": service, "method": method, "params": params}),
    )
    .await
}
