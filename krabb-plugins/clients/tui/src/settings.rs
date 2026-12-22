//! `/settings` and `/setup`, which the daemon answers, checks, and saves.

use super::*;

/// Every form of `/settings` a person can type.
pub(super) const FORMS: &[(&str, &str)] = &[
    ("/settings", "Open the settings menu."),
    ("/settings show", "Show the model, access, and channel settings."),
    ("/settings model <model>", "Set the model new conversations use."),
    ("/settings provider <provider>", "Set the provider new conversations use."),
    ("/settings access <preset>", "Set how much Krabb may do without asking."),
    ("/settings access <preset> confirm", "Accept the risk of a more open preset."),
    ("/settings channel <channel> owner <sender>", "Set who owns Krabb in a channel."),
    ("/settings channel <channel> allow <chat>", "Let Krabb answer in a group chat."),
    ("/settings channel <channel> remove <chat>", "Stop Krabb answering in a group chat."),
    ("/settings channel <channel> model <model>", "Set the model a channel uses."),
    ("/settings channel <channel> model inherit", "Use the default model in a channel again."),
];

/// One thing a new Krabb needs, whether it is done, and the shell command that does it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Step {
    pub(super) done: bool,
    pub(super) text: String,
    pub(super) next: Option<String>,
}

/// The setup steps in a `settings.read` reply; empty when a daemon sent none.
///
/// The terminal keeps the provider it started with, so one that was MISSING then still fails
/// after another is installed. The chat step says so, or the first message would not work.
pub(super) fn steps(value: &Value, missing: Option<&str>) -> Vec<Step> {
    let provider = value["provider"].as_str().unwrap_or_default();

    let ready = value["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|step| step["name"] == "provider" && step["done"] == true);

    let restart = ready && missing.is_some_and(|missing| missing != provider);

    let items = value["steps"].as_array().map(Vec::as_slice).unwrap_or_default();

    items
        .iter()
        .filter_map(|item| {
            Some(Step {
                done: item["done"].as_bool()?,
                text: if restart && item["name"] == "chat" {
                    format!(
                        "First chat: leave with /quit and run `krabb tui` again to use {provider}."
                    )
                } else {
                    item["text"].as_str()?.to_owned()
                },
                next: item["next"].as_str().map(str::to_owned),
            })
        })
        .collect()
}

/// Each step on its own line, and what to run right under the ones left.
pub(super) fn checklist(steps: &[Step]) -> Vec<String> {
    let mut lines = Vec::new();

    for step in steps {
        lines.push(format!("{} {}", if step.done { "✓" } else { "○" }, step.text));

        if let Some(next) = step.next.as_ref().filter(|_| !step.done) {
            lines.push(format!("Run `{next}` in another terminal."));
        }
    }

    lines
}

/// Why the daemon could not answer, with the one thing to do about it.
pub(super) fn unavailable(error: &krabb_core::Error) -> String {
    if daemon_unavailable(error) {
        return "Settings need the running daemon.\nStart it with `krabb service start`.".into();
    }

    match error {
        krabb_core::Error::Denied(message) if message == "Method not found." => {
            "The running daemon is older than this terminal.\nUpdate it with `krabb update`.".into()
        }

        error => format!("{}.", sentence(error.to_string())),
    }
}

pub(super) async fn setup_command<C, F>(
    home: String,
    command: &str,
    missing: Option<&str>,
    host: C,
) -> String
where
    C: Fn(String, String, Value) -> F,
    F: Future<Output = krabb_core::Result<Value>>,
{
    if !command.is_empty() {
        return "Use /setup to see what is left to set up.\n> ".into();
    }

    let value = match host(home, "settings.read".into(), serde_json::json!({})).await {
        Ok(value) => value,
        Err(error) => return format!("{}\n> ", unavailable(&error)),
    };

    let steps = steps(&value, missing);
    let mut lines = checklist(&steps);

    if steps.iter().all(|step| step.done) {
        lines.push(String::new());
        lines.push("Your Krabb is ready.".into());
    }

    format!("{}\n> ", lines.join("\n"))
}

/// The `settings.write` request COMMAND asks for, or none when it is not a complete form.
fn request(command: &str) -> Option<Value> {
    let words = command.split_whitespace().collect::<Vec<_>>();

    match words.as_slice() {
        [setting @ ("model" | "provider" | "access"), value] => {
            Some(serde_json::json!({"setting": setting, "value": value}))
        }

        ["access", value, "confirm"] => {
            Some(serde_json::json!({"setting": "access", "value": value, "confirmed": true}))
        }

        ["channel", channel, field @ ("owner" | "allow" | "remove" | "model"), value] => {
            Some(serde_json::json!({
                "setting": "channel", "channel": channel, "field": field, "value": value,
            }))
        }

        _ => None,
    }
}

/// Runs `/settings COMMAND` and returns its answer, and the model it chose when SESSION, which
/// PLUGIN answers, can use it too.
pub(super) async fn settings_command<C, F>(
    home: String,
    session: &str,
    plugin: &str,
    command: &str,
    host: C,
) -> (String, Option<String>)
where
    C: Fn(String, String, Value) -> F,
    F: Future<Output = krabb_core::Result<Value>>,
{
    let answer = |text: String| (format!("{text}\n> "), None);

    if matches!(command, "" | "show") {
        let shown = host(home, "settings.read".into(), serde_json::json!({})).await;

        return answer(match shown {
            Ok(value) => value["text"].as_str().unwrap_or_default().to_owned(),
            Err(error) => unavailable(&error),
        });
    }

    let Some(request) = request(command) else {
        return answer(format!("Change settings.\n\nCommands:\n{}", format_help_rows(FORMS)));
    };

    let model = (request["setting"] == "model").then(|| request["value"].clone());

    let saved = match host(home.clone(), "settings.write".into(), request).await {
        Ok(value) => value,
        Err(error) => return answer(unavailable(&error)),
    };

    let text = saved["text"].as_str().unwrap_or("The setting was saved.").to_owned();

    // A session of another provider cannot use this provider's model.
    let Some(model) = model.filter(|_| saved["provider"] == plugin) else {
        return answer(text);
    };

    let chosen = serde_json::json!({"id": session, "model": model});

    match host(home, "session.model".into(), chosen).await {
        Ok(_) => {
            let model = model.as_str().unwrap_or_default();

            (format!("{text}\n{}\n> ", adopted(model)), Some(model.to_owned()))
        }

        Err(error) => answer(format!(
            "{text}\nThis conversation keeps its own model: {}.",
            sentence(error.to_string())
        )),
    }
}

/// The line that says this conversation uses MODEL too, which the view also watches for.
pub(super) fn adopted(model: &str) -> String {
    format!("This conversation now uses {model}.")
}
