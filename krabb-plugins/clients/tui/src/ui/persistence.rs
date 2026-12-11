//! Loading, polling, and saving the session the window shows.

use super::*;

pub(super) async fn load_session<C, F>(home: &str, id: &str, host: C) -> Result<SessionView>
where
    C: Fn(String, String, serde_json::Value) -> F,
    F: std::future::Future<Output = Result<serde_json::Value>>,
{
    load_session_snapshot(home, id, host).await
}

async fn load_session_snapshot<C, F>(home: &str, id: &str, host: C) -> Result<SessionView>
where
    C: Fn(String, String, serde_json::Value) -> F,
    F: std::future::Future<Output = Result<serde_json::Value>>,
{
    let value = host(home.to_owned(), "session.get".into(), serde_json::json!({"id": id})).await?;

    session_view(id, &value)
}

/// Fetches the session only when it changed since KNOWN, returning it with its new revision.
pub(super) async fn poll_session<C, F>(
    home: &str,
    id: &str,
    known: Option<String>,
    host: C,
) -> Result<Option<(SessionView, Option<String>)>>
where
    C: Fn(String, String, serde_json::Value) -> F,
    F: std::future::Future<Output = Result<serde_json::Value>>,
{
    let params = serde_json::json!({"id": id, "revision": known});
    let value = host(home.to_owned(), "session.get".into(), params).await?;

    if value["unchanged"] == true {
        return Ok(None);
    }

    let revision = value["revision"].as_str().map(str::to_owned);

    Ok(Some((session_view(id, &value)?, revision)))
}

fn session_view(id: &str, value: &serde_json::Value) -> Result<SessionView> {
    let model = value["model"]
        .as_str()
        .filter(|model| !model.trim().is_empty())
        .ok_or_else(|| krabb_core::Error::Denied("Session has no model configured.".into()))?
        .to_owned();

    let messages = serde_json::from_value(value["messages"].clone())?;
    let workspace = value["workspace"].as_str().map(str::to_owned);
    let context_usage = serde_json::from_value(value["context_usage"].clone()).ok().flatten();
    let working = value["status"] == "working" || value["inflight"] == true;
    let queue = crate::queue::parse(value);

    Ok(SessionView { id: id.to_owned(), model, workspace, context_usage, messages, working, queue })
}

/// Saves INTERACTION, marking its user line saved first, so a retry appends only the rest.
pub(super) async fn persist_interaction<C, F>(
    home: &str,
    interaction: &mut SavedInteraction,
    after: Option<&str>,
    host: C,
) -> Result<usize>
where
    C: Fn(String, String, serde_json::Value) -> F + Copy,
    F: std::future::Future<Output = Result<serde_json::Value>>,
{
    if !interaction.user_message_persisted {
        let message = Message {
            id: interaction.user_message_id.clone(),
            session: interaction.session.clone(),
            role: Role::User,
            sender: Some("tui".to_owned()),
            content: vec![krabb_core::types::Content::Text {
                text: bounded_interaction_text(&interaction.input),
            }],
        };

        interaction.counted = Some(append_message(home, message, after, host).await?);
        interaction.user_message_persisted = true;
    }

    let output = if interaction.output.is_empty() {
        "No response was produced."
    } else {
        interaction.output.as_str()
    };

    let message = Message {
        id: interaction.assistant_message_id.clone(),
        session: interaction.session.clone(),
        role: Role::Assistant,
        sender: interaction.output.is_empty().then(|| krabb_core::types::SYSTEM.to_owned()),
        content: vec![krabb_core::types::Content::Text { text: bounded_interaction_text(output) }],
    };

    // The reply follows the user line, so anything between them also came from elsewhere. The
    // engine saves a prompt's user line under an identity this window never learns, so then the
    // reply counts from the last message seen, less that one line of its own.
    match interaction.counted {
        Some(counted) => {
            let between =
                append_message(home, message, Some(&interaction.user_message_id), host).await?;

            Ok(counted + between)
        }

        None => Ok(append_message(home, message, after, host).await?.saturating_sub(1)),
    }
}

/// Saves MESSAGE, and returns how many messages arrived after AFTER, the last this window saw.
async fn append_message<C, F>(
    home: &str,
    message: Message,
    after: Option<&str>,
    host: C,
) -> Result<usize>
where
    C: Fn(String, String, serde_json::Value) -> F + Copy,
    F: std::future::Future<Output = Result<serde_json::Value>>,
{
    let params = serde_json::json!({"id": message.session, "message": message, "after": after});
    let saved = host(home.to_owned(), "session.append".into(), params).await?;

    Ok(saved["concurrent"].as_u64().unwrap_or_default() as usize)
}

pub(super) async fn save<C, F>(
    home: &str,
    unsaved: &mut Unsaved,
    after: Option<&str>,
    host: C,
) -> Result<usize>
where
    C: Fn(String, String, serde_json::Value) -> F + Copy,
    F: std::future::Future<Output = Result<serde_json::Value>>,
{
    let saved = match unsaved {
        Unsaved::Interaction(interaction) => {
            return persist_interaction(home, interaction, after, host).await;
        }

        Unsaved::System(saved) => saved,
    };

    let message = Message {
        id: saved.id.clone(),
        session: saved.session.clone(),
        role: Role::Assistant,
        sender: Some(krabb_core::types::SYSTEM.into()),
        content: vec![krabb_core::types::Content::Text { text: saved.text.clone() }],
    };

    append_message(home, message, after, host).await
}

impl Unsaved {
    pub(super) fn session(&self) -> &str {
        match self {
            Unsaved::Interaction(interaction) => &interaction.session,
            Unsaved::System(message) => &message.session,
        }
    }

    /// The last message it saves, which this window has then seen.
    pub(super) fn last(&self) -> &str {
        match self {
            Unsaved::Interaction(interaction) => &interaction.assistant_message_id,
            Unsaved::System(message) => &message.id,
        }
    }
}

/// Saves UNSAVED, or keeps it for a later retry, so a daemon restart or a busy session never
/// closes the window. A refusal because the session is busy does not use up an attempt.
async fn save_or_keep<C, F>(home: &str, app: &mut App, mut unsaved: Unsaved, attempts: u32, host: C)
where
    C: Fn(String, String, serde_json::Value) -> F + Copy,
    F: std::future::Future<Output = Result<serde_json::Value>>,
{
    // Saves run in order and each moves `seen` past itself, so the count names only messages
    // from other interfaces, never this window's own earlier replies.
    let here = unsaved.session() == app.session;
    let after = app.seen.clone().filter(|_| here);

    let error = match save(home, &mut unsaved, after.as_deref(), host).await {
        Ok(count) => {
            if here {
                app.seen = Some(unsaved.last().to_owned());
            }

            // A status rather than a transcript line, since the next snapshot redraws the
            // transcript, which then shows those messages in their order.
            if count > 0 {
                app.status = concurrent(count);
            }

            return;
        }

        Err(error) => error,
    };

    // Another message holds this one's identity, so it is saved as a new message instead.
    if error.to_string().contains(krabb_core::types::MESSAGE_CONFLICT) {
        app.reidentify(&mut unsaved);
        app.status = REIDENTIFIED.into();
    }

    let busy = error.to_string().contains(krabb_core::types::SESSION_BUSY);

    app.keep_unsaved(unsaved, attempts.saturating_add(u32::from(!busy)));
}

/// Saves each of UNSAVED in order, behind any earlier saves still waiting for a retry.
async fn persist_all<C, F>(home: &str, app: &mut App, unsaved: Vec<Unsaved>, host: C)
where
    C: Fn(String, String, serde_json::Value) -> F + Copy,
    F: std::future::Future<Output = Result<serde_json::Value>>,
{
    for item in unsaved {
        if app.unsaved.is_empty() {
            save_or_keep(home, app, item, 0, host).await;
        } else {
            app.keep_unsaved(item, 0);
        }
    }
}

pub(super) async fn persist_interactions<C, F>(
    home: &str,
    app: &mut App,
    interactions: Vec<SavedInteraction>,
    host: C,
) where
    C: Fn(String, String, serde_json::Value) -> F + Copy,
    F: std::future::Future<Output = Result<serde_json::Value>>,
{
    let unsaved = interactions.into_iter().map(Unsaved::Interaction).collect();

    persist_all(home, app, unsaved, host).await;
}

pub(super) async fn persist_pending<C, F>(home: &str, app: &mut App, host: C)
where
    C: Fn(String, String, serde_json::Value) -> F + Copy,
    F: std::future::Future<Output = Result<serde_json::Value>>,
{
    let interactions = app.take_persistable_interactions().into_iter().map(Unsaved::Interaction);
    let messages = app.take_persistable_system_messages().into_iter().map(Unsaved::System);
    let unsaved = interactions.chain(messages).collect();

    persist_all(home, app, unsaved, host).await;
}

/// Whether EVENT sends a prompt while earlier saves wait, so they are tried first and the
/// prompt is not saved ahead of them.
pub(super) fn submits(event: &Event, app: &App) -> bool {
    let Event::Key(key) = event else {
        return false;
    };

    let first = app.input.iter().find(|character| !character.is_whitespace());

    key.kind == KeyEventKind::Press
        && key.code == KeyCode::Enter
        && !key.modifiers.intersects(KeyModifiers::SHIFT | KeyModifiers::ALT)
        && !app.unsaved.is_empty()
        && first.is_some_and(|character| !matches!(character, '/' | '!'))
}

/// Retries the saves the daemon refused, once nothing runs in the session.
pub(super) async fn retry_unsaved<C, F>(home: &str, app: &mut App, host: C)
where
    C: Fn(String, String, serde_json::Value) -> F + Copy,
    F: std::future::Future<Output = Result<serde_json::Value>>,
{
    if app.generation_active || app.compaction_active || app.reply_pending || app.session_working {
        return;
    }

    for (unsaved, attempts) in std::mem::take(&mut app.unsaved) {
        if app.unsaved.is_empty() {
            save_or_keep(home, app, unsaved, attempts, host).await;
        } else {
            app.keep_unsaved(unsaved, attempts);
        }
    }
}

pub(super) fn bounded_interaction_text(text: &str) -> String {
    if text.len() <= INTERACTION_LIMIT {
        return text.to_owned();
    }

    let mut end = INTERACTION_LIMIT - "\n[history entry truncated]".len();

    while !text.is_char_boundary(end) {
        end -= 1;
    }

    format!("{}\n[history entry truncated]", &text[..end])
}
