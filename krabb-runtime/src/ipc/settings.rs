//! The settings a person changes from the terminal client, and what is left to set up.
//!
//! Secrets never pass through here: a channel's are reported only as set or not set, and
//! `krabb plugin setup` is the one place that asks for them.

use super::*;

use crate::access::command as access;
use crate::access::{Files, Grant, Preset, Role};
use crate::{ChannelConfig, Config, PluginError, sentence};

/// Who wrote a message, apart from the access roles this module also names.
use krabb_core::types::Role as Speaker;

/// Longest sender, chat, or model ID accepted, well above what any platform issues.
const ID_LIMIT: usize = 256;

/// Chats one channel may list, so the menu and the configuration stay readable.
const CHATS: usize = 256;

/// The model name that makes a channel follow the default again, as `krabb session model` has it.
const INHERIT: &str = "inherit";

/// A provider and model that a channel or client chose for itself.
type Scope<'a> = (Option<&'a str>, Option<&'a str>);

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
    let mut closed = Vec::new();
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

        let scope = (policy.provider.as_deref(), policy.model.as_deref());

        let variables = lock.plugins.get(id).map(|entry| entry.variables.as_slice());

        let secrets = variables
            .unwrap_or_default()
            .iter()
            .map(|name| {
                let state = match &secrets {
                    Some(saved) if saved.get(name).is_some_and(|value| !value.is_empty()) => "set",
                    Some(_) => "not set",
                    None => "unknown",
                };

                json!({"name": name, "state": state})
            })
            .collect::<Vec<_>>();

        if loaded && crate::admission::policy(&config.channels, id).is_none() {
            closed.push(id.clone());
        } else if loaded {
            running.push(id.clone());
        }

        // None while the channel is closed, or else whether it answers in groups only.
        let admits =
            |channels| crate::admission::policy(channels, id).map(crate::admission::groups_only);

        channels.push(json!({
            "id": id,
            "running": loaded,
            "closed": crate::admission::policy(&config.channels, id).is_none(),
            "groups_only": admits(&config.channels) == Some(true),
            "restart": loaded
                && crate::admission::changed(&state.config.channels, &config.channels, id),
            "provider": crate::selection::current(&config, scope, (None, None)).0,
            "own_provider": policy.provider.is_some(),
            "owner": policy.owner,
            "allow": policy.allow.unwrap_or_default(),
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

    let owner = crate::access::layered(&config, Role::Owner, None);
    let terminal = crate::selection::tui(&config, &[]).0;

    let mut value = json!({
        "provider": provider,
        "model": model,
        "providers": with("model"),
        "preset": (!owner.legacy).then_some(owner.preset),
        "access": granted(&owner),
        "presets": presets,
        "channels": channels,
        "terminal": {
            "ready": crate::model_plugin_at(&state.home, &terminal).is_ok(),
            "provider": terminal,
        },
        "restart": pending(&state.config, &config),
        "steps": [
            provider_step(&provider, ready),
            channel_step(&installed, &running, &closed),
            chat_step(chatted),
        ],
    });

    value["text"] = overview(&value).into();

    Ok(value)
}

/// What the owner may do, with any rights beyond the ones their preset gives.
fn granted(owner: &Grant) -> String {
    if owner.legacy {
        return "not set".into();
    }

    let mut text = owner.preset.to_string();

    if owner.elevation != owner.preset.elevation() {
        text.push_str(&format!(", with admin level {}", owner.elevation));
    }

    match owner.files.filter(|_| owner.files != owner.preset.files()) {
        Some(Files::Folder) => text.push_str(", with files in its own folder only"),
        Some(Files::Workspace) => text.push_str(", with files in the workspace only"),
        Some(Files::Home) => text.push_str(", with files in the home folder"),
        Some(Files::System) => text.push_str(", with files on the whole machine"),

        None => {}
    }

    text
}

/// Whether a person has had an answer in any conversation. Commands do not count, and neither
/// does a failure, which is saved as a system reply.
fn chatted(state: &State) -> Result<bool, PluginError> {
    let store = state.sessions.lock().map_err(lock)?;

    let asked = |message: &Message| {
        message.role == Speaker::User
            && message.content.iter().any(|content| {
                matches!(content, Content::Text { text } if !text.starts_with(['/', '!']))
            })
    };

    let system = |message: &Message| {
        message.id.starts_with("tui-system-")
            || message.sender.as_deref() == Some(krabb_core::types::SYSTEM)
    };

    Ok(store.sessions.values().filter(|session| !session.is_work()).any(|session| {
        let mut waiting = false;

        session.messages.iter().any(|message| {
            match message.role {
                Speaker::User => waiting = asked(message),
                Speaker::Assistant if waiting && !system(message) => return true,
                Speaker::Assistant => waiting = false,

                _ => {}
            }

            false
        })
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

fn channel_step(installed: &[String], running: &[String], closed: &[String]) -> Value {
    if !running.is_empty() {
        let text = format!("Channel: {}.", running.join(", "));

        return json!({"name": "channel", "done": true, "text": text});
    }

    if let Some(id) = closed.first() {
        return json!({
            "name": "channel",
            "done": false,
            "text": format!("Channel: {id} accepts no messages until it has an owner."),
            "next": "krabb init channel",
        });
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
        "First chat: Krabb has answered you."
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

        let clients = config
            .clients
            .iter()
            .map(|(id, client)| json!([id, client.preset, client.roles]))
            .collect::<Vec<_>>();

        json!([config.preset, config.roles, channels, clients])
    };

    view(running) != view(saved)
}

fn overview(value: &Value) -> String {
    let word = |value: &Value| value.as_str().unwrap_or_default().to_owned();

    let mut lines = vec![
        "Settings".to_owned(),
        format!("Model: {}.", word(&value["model"])),
        format!("Provider: {}.", word(&value["provider"])),
        format!("Access: {}.", word(&value["access"])),
    ];

    let channels = value["channels"].as_array().map(Vec::as_slice).unwrap_or_default();

    if channels.is_empty() {
        lines.push("Channels: none, so add one with `krabb init channel`.".into());
    }

    for channel in channels {
        lines.push(String::new());
        lines.push(format!("Channel {}", word(&channel["id"])));

        lines.push(match (channel["running"] == true, channel["closed"] == true) {
            _ if channel["restart"] == true => {
                "State: changed, which applies after `krabb service restart`.".into()
            }

            (_, true) => "State: closed, so it accepts no messages until it has an owner.".into(),

            (true, false) if channel["groups_only"] == true => {
                "State: running in groups only, so it ignores direct messages until it has an \
                 owner."
                    .into()
            }

            (true, false) => "State: running.".into(),
            (false, false) => "State: not running.".into(),
        });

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

        if channel["own_provider"] == true {
            lines.push(format!("Provider: {}.", word(&channel["provider"])));
        }

        for secret in channel["secrets"].as_array().into_iter().flatten() {
            lines.push(format!("{}: {}.", word(&secret["name"]), word(&secret["state"])));
        }
    }

    lines.push(String::new());

    if value["restart"] == true {
        lines.push("Some saved changes wait for a restart.".into());
        lines.push("Apply them with `krabb service restart`.".into());
        lines.push(String::new());
    }

    lines.push("Change them with `/settings`.".into());
    lines.push("See every command with `/settings help`.".into());
    lines.join("\n")
}

/// Sets the default model of new conversations, which the running daemon uses at once.
fn model(state: &State, value: &str) -> Result<Value, PluginError> {
    identifier(value, "model")?;
    selectable(&crate::load_config_at(&state.home)?, (None, None))?;

    let config = crate::save_setting(&state.home, "model", value.into())?;
    let (provider, used) = applied(state, &config)?;

    if used != value {
        return saved(outranked(value, &used));
    }

    Ok(json!({
        "saved": true,
        "provider": provider,
        "text": format!("New conversations use {value} from {provider}."),
    }))
}

/// Refuses a model for SCOPE while the environment picks another provider than the saved one,
/// since it would be saved beside a provider that does not have it.
fn selectable(config: &Config, scope: Scope<'_>) -> Result<(), PluginError> {
    let own = crate::selection::resolve(config, scope, (None, None), (None, None)).0;
    let used = crate::selection::current(config, scope, (None, None)).0;

    if own == used {
        return Ok(());
    }

    Err(format!(
        "KRABB_MODEL_PLUGIN makes Krabb use {used} instead of {own}.\nUnset it before you choose a \
         model."
    )
    .into())
}

fn outranked(model: &str, used: &str) -> String {
    format!(
        "Saved model {model}, but KRABB_MODEL makes Krabb use {used} instead.\nUnset it to use the \
         saved model."
    )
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

    // Models go first: one the new provider does not know must never be saved beside it. That
    // includes the ones channels and clients chose while they follow the default provider.
    crate::save_setting(&state.home, "model", "default".into())?;

    let channels = current
        .channels
        .iter()
        .map(|(id, policy)| ("channels", id, policy.model.is_some() && policy.provider.is_none()));

    let clients = current
        .clients
        .iter()
        .map(|(id, client)| ("clients", id, client.model.is_some() && client.provider.is_none()));

    let mut reset = Vec::new();

    for (section, id, _) in channels.chain(clients).filter(|(_, _, stale)| *stale) {
        crate::clear_setting(&state.home, &format!("{section}.{id}.model"))?;
        reset.push(id.as_str());
    }

    let config = crate::save_setting(&state.home, "provider", value.into())?;
    let (used, _) = applied(state, &config)?;

    if used != value {
        return saved(format!(
            "Saved provider {value}, but KRABB_MODEL_PLUGIN makes Krabb use {used} instead.\nUnset \
             it to use the saved provider."
        ));
    }

    let mut text = format!(
        "Krabb now uses {value} with its default model.\nThe terminal uses it the next time you \
         run `krabb tui`."
    );

    if !reset.is_empty() {
        text.push_str(&format!(
            "\nThe model chosen for {} belonged to the previous provider, so it is reset.",
            reset.join(", ")
        ));
    }

    saved(text)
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

    let owner = |config: &Config| crate::access::layered(config, Role::Owner, None);

    let before = owner(&crate::load_config_at(&state.home)?);
    let config = access::choose(&state.home, preset)?;
    let after = owner(&config);

    let mut text = format!("Access is now {}.\n{RESTART}", granted(&after));

    if before.elevation > after.elevation {
        text.push_str(&format!(
            "\nThe owner's admin level goes from {} to {}.",
            before.elevation, after.elevation
        ));
    }

    if before.files > after.files {
        text.push_str("\nThe owner reaches fewer files than before.");
    }

    // A place with its own access wins over this choice, which would otherwise look ignored.
    for (place, grants) in access::configured(&config) {
        let own = grants.iter().find(|grant| grant.role == Role::Owner).filter(|own| {
            (own.preset, own.elevation, own.files) != (after.preset, after.elevation, after.files)
        });

        if let Some(own) = own.filter(|_| place != "global") {
            let id = place.split_once('.').map_or(place.as_str(), |(_, id)| id);

            text.push_str(&format!(
                "\n{id} keeps its own access: {}.\nChange it with `krabb access set {id} owner \
                 {preset}`.",
                granted(own)
            ));
        }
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

            if value == INHERIT {
                applied(state, &crate::clear_setting(&state.home, &key)?)?;

                return saved(format!("New conversations in {id} use the default model."));
            }

            let scope = (policy.provider.as_deref(), Some(value));

            selectable(&config, scope)?;

            let config = crate::save_setting(&state.home, &key, value.into())?;

            applied(state, &config)?;

            let used = crate::selection::current(&config, scope, (None, None)).1;

            if used != value {
                return saved(outranked(value, &used));
            }

            saved(format!("New conversations in {id} use {value}."))
        }

        _ => Err("Unknown channel setting, so use owner, allow, remove, or model.".into()),
    }
}

/// How to open a channel that names nobody.
const OWNER: &str = "until you name its owner with `/settings channel <id> owner <your ID>`";

/// Lets Krabb answer in group chat CHAT of channel ID when ADD, and stops it otherwise.
fn chats(
    state: &State,
    id: &str,
    policy: &ChannelConfig,
    add: bool,
    chat: &str,
) -> Result<Value, PluginError> {
    identifier(chat, "chat")?;

    let listed = policy.allow.iter().flatten().any(|known| known == chat);

    if add == listed {
        return saved(if add {
            format!("Krabb already answers in {chat}.")
        } else {
            format!("Krabb does not answer in {chat}, so nothing changed.")
        });
    }

    if add && policy.allow.as_ref().is_some_and(|allow| allow.len() >= CHATS) {
        return Err(format!("A channel lists at most {CHATS} chats, so remove one first.").into());
    }

    let mut allow = policy.allow.clone().unwrap_or_default();

    if add {
        allow.push(chat.to_owned());
    } else {
        allow.retain(|known| known != chat);
    }

    let key = format!("channels.{id}.allow");

    // An empty list opens direct messages to everybody, now or once the owner's name is taken out,
    // and nobody asks for that by taking the last chat away. Without the list it stays shut.
    let config = if allow.is_empty() {
        crate::clear_setting(&state.home, &key)?
    } else {
        let list = allow.into_iter().collect::<toml_edit::Array>();

        crate::save_setting(&state.home, &key, list.into())?
    };

    let text = if add { "Krabb may answer in" } else { "Krabb no longer answers in" };

    let direct = match crate::admission::policy(&config.channels, id) {
        None => format!("\n{id} accepts no messages now, {OWNER}."),

        Some(policy) if crate::admission::groups_only(policy) => {
            format!(
                "\nDirect messages on {id} are ignored, {OWNER}.\nThen it answers only people you \
                 name, so list the others in `channels.{id}.member`."
            )
        }

        Some(_) => String::new(),
    }
    .replace("<id>", id);

    saved(format!("{text} {chat} on {id}.{direct}\n{RESTART}"))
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
