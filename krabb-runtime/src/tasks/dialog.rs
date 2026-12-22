use super::*;
use krabb_text::reply::Reply;
use sha2::Digest;

const FORMS: [&str; 9] = [
    "/task",
    "/task pause <id>",
    "/task resume <id>",
    "/task cancel <id>",
    "/task approve <id>",
    "/task deny <id>",
    "/task steer <id> <instruction>",
    "/task defer <id> <time> <timezone>",
    "/task extend <id> <minutes>",
];

/// The longest goal a list shows, which names a task without filling the screen.
const GOAL: usize = 80;

const NO_TASKS: &str = "There are no unfinished tasks in this conversation.";

pub(crate) fn key(session: &str, message: &str) -> String {
    format!(
        "dialog-{}",
        &hex_digest(Sha256::digest(format!("{session}:{message}").as_bytes()))[..40]
    )
}

/// Applies an exact `/task` command once per message; other text is left for the model.
pub(crate) fn message(
    store: &mut state::Store,
    input: &Message,
    signals: &Signals,
) -> Result<Option<Reply>, PluginError> {
    let text = input.content.iter().map(Content::render).collect::<Vec<_>>().join("\n");

    if !krabb_core::task::command(&text) {
        return Ok(None);
    }

    let key = key(&input.session, &input.id);
    let author = input.sender.as_deref().unwrap_or("user");

    if let Some(reply) = store.control_reply(&input.session, &key, author, &text)? {
        return Ok(Some(serde_json::from_str(&reply).unwrap_or_else(|_| Reply::from(reply))));
    }

    let reply = apply(store, &input.session, input.sender.as_deref(), &key, &text, signals);

    // A sentence is saved as text, as receipts were before replies had branches.
    let receipt =
        if reply.branches.is_empty() { reply.text() } else { serde_json::to_string(&reply)? };

    store.record_control(&input.session, &key, author, &text, &receipt)?;
    Ok(Some(reply))
}

fn apply(
    store: &mut state::Store,
    session: &str,
    sender: Option<&str>,
    key: &str,
    text: &str,
    signals: &Signals,
) -> Reply {
    let rest = text.trim()[krabb_core::task::PREFIX.len()..].trim();
    let (action, rest) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    let (id, argument) = rest.trim().split_once(char::is_whitespace).unwrap_or((rest.trim(), ""));
    let argument = argument.trim();

    let mut args = serde_json::json!({"action":action, "id":id, "command":key});

    match action {
        "" | "list" if id.is_empty() => return list(store, session, sender, signals),

        "pause" | "resume" | "cancel" | "approve" | "deny" if argument.is_empty() => {}
        "steer" if !argument.is_empty() => args["instruction"] = argument.into(),
        "defer" if !argument.is_empty() => args["when"] = argument.into(),

        "extend" => match argument.parse::<u64>() {
            Ok(minutes) => args["minutes"] = minutes.into(),
            Err(_) => return usage(),
        },

        _ => return usage(),
    }

    if id.is_empty() {
        return usage();
    }

    let result = refusal(control(store, &args, session, sender, signals, true));

    match result.content.first() {
        Some(ToolContent::Text { text }) => text.lines().next().unwrap_or_default().into(),
        _ => usage(),
    }
}

fn usage() -> Reply {
    FORMS
        .into_iter()
        .fold(Reply::new("Task commands:"), |reply, form| reply.branch(form, Vec::new()))
}

fn list(store: &mut state::Store, session: &str, sender: Option<&str>, signals: &Signals) -> Reply {
    let args = serde_json::json!({"action":"list"});
    let items = control(store, &args, session, sender, signals, true)
        .ok()
        .and_then(|result| match result.content.into_iter().next() {
            Some(ToolContent::Text { text }) => serde_json::from_str::<Vec<Value>>(&text).ok(),
            _ => None,
        })
        .unwrap_or_default();

    let active = items
        .iter()
        .filter_map(|item| {
            let status = serde_json::from_value::<TaskStatus>(item["status"].clone()).ok()?;

            (!status.terminal()).then_some((item, status))
        })
        .collect::<Vec<_>>();

    if active.is_empty() {
        return NO_TASKS.into();
    }

    let waiting = active.iter().any(|(item, _)| item["approval"].is_string());

    let note = if waiting {
        "Answer one with `/task approve <id>` or `/task deny <id>`."
    } else {
        "Stop one with `/task cancel <id>`."
    };

    active
        .into_iter()
        .fold(Reply::new("Tasks:"), |reply, (item, status)| {
            let mut details = vec![match item["approval"].as_str() {
                Some(tool) => format!("Waits for your approval to run {tool}"),
                None => describe(status).into(),
            }];

            if let Ok(when) = serde_json::from_value(item["resume"].clone()) {
                details.push(format!("Resumes no earlier than {}", super::defer::describe(&when)));
            }

            details.push(format!("ID: {}", item["id"].as_str().unwrap_or_default()));

            reply.branch(goal(item["goal"].as_str().unwrap_or_default()), details)
        })
        .note(note)
}

/// GOAL on one line, short enough to name its task in a list.
fn goal(goal: &str) -> String {
    let goal = goal.split_whitespace().collect::<Vec<_>>().join(" ");

    match goal.char_indices().nth(GOAL) {
        Some((end, _)) => format!("{}…", goal[..end].trim_end()),
        None => goal,
    }
}

fn describe(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Queued => "Starts soon",
        TaskStatus::Running => "Running",
        TaskStatus::Waiting => "Waiting for its next step",
        TaskStatus::Pausing => "Pausing",
        TaskStatus::Paused => "Paused",
        TaskStatus::Blocked => "Stopped until you review it",
        TaskStatus::Cancelling => "Stopping",
        TaskStatus::Reporting => "Sending its result",
        TaskStatus::Cancelled => "Cancelled",
        TaskStatus::Completed => "Completed",
        TaskStatus::Failed => "Failed",
    }
}

pub(crate) fn channel(
    store: &mut state::Store,
    signals: &Signals,
    integration: &str,
    event: &Value,
) -> Result<bool, PluginError> {
    let Some(text) = event["text"].as_str().filter(|text| krabb_core::task::command(text)) else {
        return Ok(false);
    };

    let id = event_id(&event["id"]).ok_or("Control message has no identity.")?;
    let chat = event_id(&event["chat"]).ok_or("Control message has no destination.")?;
    let thread = event_id(&event["thread"]);
    let session = session_id(integration, &chat, thread.as_deref());

    if !store.sessions.contains_key(&session) {
        store.queue_delivery(
            key(&session, &id),
            integration,
            chat,
            event["private"] == true,
            thread,
            NO_TASKS,
        )?;
        return Ok(true);
    }

    store.route(&session, integration, &chat, thread.as_deref(), event["private"] == true)?;

    let input = Message {
        id: id.clone(),
        session: session.clone(),
        role: Role::User,
        sender: event_id(&event["sender"]),
        content: vec![Content::Text { text: text.into() }],
    };

    let Some(reply) = message(store, &input, signals)? else { return Ok(false) };

    for (index, text) in crate::slash::pieces(&reply).into_iter().enumerate() {
        let first = key(&session, &id);

        store.queue_delivery(
            if index == 0 { first } else { format!("{first}-{index}") },
            integration,
            chat.clone(),
            event["private"] == true,
            thread.clone(),
            text,
        )?;
    }

    Ok(true)
}
