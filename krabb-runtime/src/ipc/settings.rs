//! The settings a person changes from the terminal client, and what is left to set up.
//!
//! Secrets never pass through here: a channel's are reported only as set or not set, and
//! `krabb plugin setup` is the one place that asks for them.

use super::*;

use crate::access::command as access;
use crate::access::{Preset, Role};
use crate::{ChannelConfig, Config, PluginError, sentence};

/// Who wrote a message, apart from the access roles this module also names.
use krabb_core::types::Role as Speaker;

/// Longest sender, chat, or model ID accepted, well above what any platform issues.
const ID_LIMIT: usize = 256;

/// Chats one channel may list, so the menu and the configuration stay readable.
const CHATS: usize = 256;

const RESTART: &str = "It applies after the daemon restarts, for example with `krabb service \
                       restart`.";

/// `settings.read`: the saved settings, what they may change to, and the steps left.
pub(super) async fn read(request: &IpcRequest, state: &State) -> IpcResponse {
    answer(request, report(state).await)
}

/// `settings.write`: checks and saves one setting, or asks to confirm a risky one.
pub(super) async fn write(request: &IpcRequest, state: &State) -> IpcResponse {
    let text = |name: &str| request.params[name].as_str().unwrap_or_default().trim();
    let confirmed = request.params["confirmed"] == true;

    let saved = match text("setting") {
        "model" => model(state, text("value")),
        "provider" => provider(state, text("value")),
        "access" => preset(state, text("value"), confirmed),
        "channel" => channel(state, text("channel"), text("field"), text("value")),
        _ => Err("Unknown setting, so use model, provider, access, or channel.".into()),
    };

    answer(request, saved)
}

fn answer(request: &IpcRequest, result: Result<Value, PluginError>) -> IpcResponse {
    match result {
        Ok(value) => IpcResponse::ok(request.id, value),
        Err(error) => IpcResponse::fail(request.id, -32602, sentence(error.to_string())),
    }
}

fn saved(text: String) -> Result<Value, PluginError> {
    Ok(json!({"saved": true, "text": text}))
}

async fn report(state: &State) -> Result<Value, PluginError> {
    let config = crate::load_config_at(&state.home)?;
    let lock = crate::load_lock_at(&state.home)?;
    let (provider, model) = crate::selection::current(&config, (None, None), (None, None));

    let with = |capability: &str| {
        lock.plugins
            .iter()
            .filter(|(_, entry)| entry.capabilities.iter().any(|name| name == capability))
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>()
    };

    let mut channels = Vec::new();
    let mut running = Vec::new();
    let installed = with("channel");

    // An unreadable credentials file says so in setup and doctor; here it only means unknown.
    let secrets = crate::credentials::read(
        &crate::credentials::path(&state.home),
        &crate::credentials::key_path(&state.home),
    )
    .ok();

    for id in &installed {
        let loaded = state.plugins.get(id).await.is_some();
        let policy = config.channels.get(id).cloned().unwrap_or_default();

        let variables = lock.plugins.get(id).map(|entry| entry.variables.as_slice());

        let secrets = variables
            .unwrap_or_default()
            .iter()
            .map(|name| {
                let set = secrets
                    .as_ref()
                    .map(|saved| saved.get(name).is_some_and(|value| !value.is_empty()));

                json!({"name": name, "set": set})
            })
            .collect::<Vec<_>>();

        if loaded {
            running.push(id.clone());
        }

        channels.push(json!({
            "id": id,
            "running": loaded,
            "owner": policy.owner,
            "allow": policy.allow,
            "model": policy.model,
            "secrets": secrets,
        }));
    }

    let ready = crate::model_plugin_at(&state.home, &provider).is_ok();
    let chatted = chatted(state)?;

    let presets = Preset::ALL
        .iter()
        .map(|preset| {
            json!({
                "name": preset.name(),
                "about": crate::onboard::promise(*preset),
                "risk": access::risk(Role::Owner, *preset, None),
            })
        })
        .collect::<Vec<_>>();

    let mut value = json!({
        "provider": provider,
        "model": model,
        "providers": with("model"),
        "preset": config.preset,
        "presets": presets,
        "channels": channels,
        "restart": pending(&state.config, &config),
        "steps": [
            provider_step(&provider, ready),
            channel_step(&installed, &running),
            chat_step(chatted),
        ],
    });

    value["text"] = overview(&value).into();

    Ok(value)
}

/// Whether a person has had an answer in any conversation. Commands do not count.
fn chatted(state: &State) -> Result<bool, PluginError> {
    let store = state.sessions.lock().map_err(lock)?;

    let asked = |message: &Message| {
        message.role == Speaker::User
            && message.content.iter().any(|content| {
                matches!(content, Content::Text { text } if !text.starts_with(['/', '!']))
            })
    };

    Ok(store.sessions.values().filter(|session| !session.is_work()).any(|session| {
        let mut messages = session.messages.iter().skip_while(|message| !asked(message));

        messages.any(|message| message.role == Speaker::Assistant)
    }))
}

fn provider_step(id: &str, ready: bool) -> Value {
    if ready {
        return json!({"name": "provider", "done": true, "text": format!("Provider: {id}.")});
    }

    json!({
        "name": "provider",
        "done": false,
        "text": "Provider: choose which model Krabb thinks with.",
        "next": "krabb init provider",
    })
}

fn channel_step(installed: &[String], running: &[String]) -> Value {
    if !running.is_empty() {
        let text = format!("Channel: {}.", running.join(", "));

        return json!({"name": "channel", "done": true, "text": text});
    }

    // An installed channel that does not run usually lacks its credentials.
    match installed.first() {
        Some(id) => json!({
            "name": "channel",
            "done": false,
            "text": format!("Channel: {id} is installed but not running, so finish its setup."),
            "next": format!("krabb plugin setup {id}"),
        }),

        None => json!({
            "name": "channel",
            "done": false,
            "text": "Channel: talk to Krabb from an app such as Telegram.",
            "next": "krabb init channel",
        }),
    }
}

fn chat_step(done: bool) -> Value {
    let text = if done {
        "First chat: done."
    } else {
        "First chat: type a message below and press Enter."
    };

    json!({"name": "chat", "done": done, "text": text})
}

/// Whether SAVED changes access or channels that RUNNING, read when the daemon started, still
/// has. The provider and model are left out because they apply without a restart.
fn pending(running: &Config, saved: &Config) -> bool {
    let view = |config: &Config| {
        let mut channels = config.channels.clone();

        for channel in channels.values_mut() {
            channel.provider = None;
            channel.model = None;
        }

        json!([config.preset, config.roles, channels])
    };

    view(running) != view(saved)
}

fn overview(value: &Value) -> String {
    let word = |value: &Value| value.as_str().unwrap_or_default().to_owned();

    let mut lines = vec![
        "Settings".to_owned(),
        format!("Model: {} with {}.", word(&value["provider"]), word(&value["model"])),
        match value["preset"].as_str() {
            Some(preset) => format!("Access: {preset}."),
            None => "Access: no preset is set.".into(),
        },
    ];

    let channels = value["channels"].as_array().map(Vec::as_slice).unwrap_or_default();

    if channels.is_empty() {
        lines.push("Channels: none, so add one with `krabb init channel`.".into());
    }

    for channel in channels {
        lines.push(String::new());
        lines.push(format!("Channel {}", word(&channel["id"])));

        lines.push(
            if channel["running"] == true { "State: running." } else { "State: not running." }
                .into(),
        );

        lines.push(match channel["owner"].as_str() {
            Some(owner) => format!("Owner: {owner}."),
            None => "Owner: not set.".into(),
        });

        let allow = channel["allow"].as_array().map(Vec::as_slice).unwrap_or_default();

        lines.push(if allow.is_empty() {
            "Group chats: none.".into()
        } else {
            format!("Group chats: {}.", allow.iter().map(word).collect::<Vec<_>>().join(", "))
        });

        if let Some(model) = channel["model"].as_str() {
            lines.push(format!("Model: {model}."));
        }

        for secret in channel["secrets"].as_array().into_iter().flatten() {
            let state = match secret["set"].as_bool() {
                Some(true) => "set",
                Some(false) => "not set",
                None => "unknown",
            };

            lines.push(format!("{}: {state}.", word(&secret["name"])));
        }
    }

    lines.push(String::new());

    if value["restart"] == true {
        lines.push("Some saved changes wait for a restart.".into());
        lines.push("Apply them with `krabb service restart`.".into());
        lines.push(String::new());
    }

    lines.push("Change them with `/settings model`, `access`, or `channel`.".into());
    lines.push("See every form with `/settings help`.".into());
    lines.join("\n")
}

/// Sets the default model of new conversations, which the running daemon uses at once.
fn model(state: &State, value: &str) -> Result<Value, PluginError> {
    identifier(value, "model")?;

    let config = crate::save_setting(&state.home, "model", value.into())?;
    let (provider, used) = applied(state, &config)?;

    if used != value {
        return saved(format!(
            "Saved model {value}, but KRABB_MODEL makes Krabb use {used} instead.\nUnset it to use \
             the saved model."
        ));
    }

    Ok(json!({
        "saved": true,
        "provider": provider,
        "text": format!("New conversations use {value} from {provider}."),
    }))
}

/// Sets the default provider, whose own default model replaces the previous provider's.
fn provider(state: &State, value: &str) -> Result<Value, PluginError> {
    identifier(value, "provider")?;

    // The error names the providers that are ready.
    crate::model_plugin_at(&state.home, value)?;

    let current = crate::load_config_at(&state.home)?;

    if crate::selection::resolve(&current, (None, None), (None, None), (None, None)).0 == value {
        return saved(format!("Krabb already uses {value}."));
    }

    // The model goes first: one the new provider does not know must never be saved beside it.
    crate::save_setting(&state.home, "model", "default".into())?;

    let config = crate::save_setting(&state.home, "provider", value.into())?;
    let (used, _) = applied(state, &config)?;

    if used != value {
        return saved(format!(
            "Saved provider {value}, but KRABB_MODEL_PLUGIN makes Krabb use {used} instead.\nUnset \
             it to use the saved provider."
        ));
    }

    saved(format!(
        "Channels now use {value} with its default model.\nThe terminal uses it the next time you \
         run `krabb tui`."
    ))
}

/// Puts CONFIG's selection in use and returns the provider and model it resolves to.
fn applied(state: &State, config: &Config) -> Result<(String, String), PluginError> {
    *state.plugins.selection.lock().map_err(lock)? = Some(crate::selection::Policy::new(config));

    Ok(crate::selection::current(config, (None, None), (None, None)))
}

/// Sets how much Krabb may do without asking, once the person accepts a preset's RISK.
fn preset(state: &State, value: &str, confirmed: bool) -> Result<Value, PluginError> {
    let preset = access::parse::<Preset>(value, "preset", &access::presets())?;

    if let Some(risk) = access::risk(Role::Owner, preset, None).filter(|_| !confirmed) {
        return Ok(json!({
            "saved": false,
            "text": format!("{risk}\nTo go ahead, send `/settings access {preset} confirm`."),
        }));
    }

    let config = access::choose(&state.home, preset)?;
    let mut text = format!("Access is now {preset}.\n{RESTART}");

    // The terminal's own preset wins over this one, which would otherwise look ignored.
    let own = access::here(&config, krabb_core::client::TUI)
        .into_iter()
        .find(|grant| grant.role == Role::Owner)
        .map(|grant| grant.preset)
        .filter(|own| *own != preset);

    if let Some(own) = own {
        text.push_str(&format!(
            "\nThe terminal keeps its own preset, {own}.\nChange it with `krabb access set tui \
             owner {preset}`."
        ));
    }

    if preset == Preset::Unrestricted {
        text.push_str("\nAllow admin commands on this machine with `krabb init preset`.");
    }

    saved(text)
}

fn channel(state: &State, id: &str, field: &str, value: &str) -> Result<Value, PluginError> {
    let config = crate::load_config_at(&state.home)?;
    let lock = crate::load_lock_at(&state.home)?;

    let installed = lock
        .plugins
        .get(id)
        .is_some_and(|entry| entry.capabilities.iter().any(|name| name == "channel"));

    if !installed && !config.channels.contains_key(id) {
        return Err(
            format!("No channel is named {id}.\nAdd a channel with `krabb init channel`.").into()
        );
    }

    let policy = config.channels.get(id).cloned().unwrap_or_default();

    match field {
        "owner" => {
            identifier(value, "sender")?;
            crate::save_setting(&state.home, &format!("channels.{id}.owner"), value.into())?;

            saved(format!("The owner in {id} is now {value}.\n{RESTART}"))
        }

        "allow" | "remove" => chats(state, id, &policy, field == "allow", value),

        "model" => {
            identifier(value, "model")?;

            let key = format!("channels.{id}.model");
            let config = crate::save_setting(&state.home, &key, value.into())?;

            applied(state, &config)?;

            saved(format!("New conversations in {id} use {value}."))
        }

        _ => Err("Unknown channel setting, so use owner, allow, remove, or model.".into()),
    }
}

/// Lets Krabb answer in group chat CHAT of channel ID when ADD, and stops it otherwise.
fn chats(
    state: &State,
    id: &str,
    policy: &ChannelConfig,
    add: bool,
    chat: &str,
) -> Result<Value, PluginError> {
    identifier(chat, "chat")?;

    let listed = policy.allow.iter().any(|known| known == chat);

    if add == listed {
        return saved(if add {
            format!("Krabb already answers in {chat}.")
        } else {
            format!("Krabb does not answer in {chat}, so nothing changed.")
        });
    }

    if add && policy.allow.len() >= CHATS {
        return Err(format!("A channel lists at most {CHATS} chats, so remove one first.").into());
    }

    let mut allow = policy.allow.clone();

    if add {
        allow.push(chat.to_owned());
    } else {
        allow.retain(|known| known != chat);
    }

    let list = allow.into_iter().collect::<toml_edit::Array>();

    crate::save_setting(&state.home, &format!("channels.{id}.allow"), list.into())?;

    let text = if add { "Krabb may answer in" } else { "Krabb no longer answers in" };

    saved(format!("{text} {chat} on {id}.\n{RESTART}"))
}

/// Rejects a VALUE that no platform or provider issues as an ID, such as one with spaces.
fn identifier(value: &str, what: &str) -> Result<(), PluginError> {
    if value.is_empty() {
        return Err(format!("Give a {what} ID.").into());
    }

    let plain = |character: char| !character.is_whitespace() && !character.is_control();

    if value.len() > ID_LIMIT || !value.chars().all(plain) {
        return Err(format!(
            "That is not a {what} ID.\nUse up to {ID_LIMIT} characters without spaces."
        )
        .into());
    }

    Ok(())
}
