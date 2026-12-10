//! Applies model-issued task controls and reads scheduled message requests.

use super::*;

pub(crate) struct ScheduledMessage {
    pub(crate) channel: String,
    pub(crate) chat: String,
    pub(crate) private: bool,
    pub(crate) thread: Option<String>,
    pub(crate) text: String,
}

/// Applies a model-issued task control for the conversation's current sender.
pub(crate) fn control_task(
    sessions: &Arc<Mutex<state::Store>>,
    session: &str,
    action: &str,
    args: &serde_json::Value,
    plugins: &Plugins,
) -> Result<ToolResult, Box<dyn std::error::Error + Send + Sync>> {
    let mut args = args.clone();

    args["action"] = action.into();

    let mut store = sessions.lock().map_err(|_| state::POISONED)?;
    let sender = tasks::sender(&store, session);

    Ok(tasks::refusal(tasks::control(
        &mut store,
        &args,
        session,
        sender.as_deref(),
        &plugins.tasks,
        false,
    )))
}

pub(crate) fn scheduled_message(
    args: &serde_json::Value,
) -> Result<ScheduledMessage, &'static str> {
    let channel = args["channel"]
        .as_str()
        .filter(|value| valid(value))
        .ok_or("A valid installed channel ID is required.")?;

    let chat = args["chat"]
        .as_str()
        .filter(|value| {
            !value.trim().is_empty() && value.len() <= 256 && !value.chars().any(char::is_control)
        })
        .ok_or("A recipient ID of at most 256 visible characters is required.")?;

    let private = args["private"].as_bool().ok_or("The recipient type must be specified.")?;

    let text = args["text"]
        .as_str()
        .map(str::trim)
        .filter(|value| {
            !value.is_empty()
                && value.len() <= TEXT_LIMIT
                && !value.chars().any(|character| {
                    character.is_control() && character != '\n' && character != '\t'
                })
        })
        .ok_or("Message text is required and must fit within the message limit.")?;

    let thread =
        args["thread"].as_str().map(str::to_owned).filter(|value| !value.trim().is_empty());

    if channel == krabb_core::client::TUI
        && !valid_tui_destination(&AuthorizedDestination {
            channel: channel.into(),
            chat: chat.into(),
            private,
            thread: thread.clone(),
        })
    {
        return Err("TUI messages must target a TUI session without a thread.");
    }

    if thread.as_ref().is_some_and(|value| value.len() > 256 || value.chars().any(char::is_control))
    {
        return Err("Thread IDs must contain at most 256 visible characters.");
    }

    Ok(ScheduledMessage {
        channel: channel.into(),
        chat: chat.into(),
        private,
        thread,
        text: text.into(),
    })
}
