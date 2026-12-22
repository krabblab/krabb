//! `krabb access`: shows and changes what each role may do, globally or in one place.

use krabb_text::tree::format_tree;
use std::collections::BTreeMap;
use std::path::Path;

use super::{Elevation, Files, Grant, Preset, Role, RoleSetting, Scope, Visibility, layered};
use crate::{Config, PluginError};

#[derive(Debug, clap::Subcommand)]
pub(crate) enum Command {
    #[command(about = "Show what each role may do, globally and per place.")]
    List,
    #[command(
        about = "Give a role a preset, and optionally an admin level, globally or in one place."
    )]
    Set {
        #[arg(help = "`global`, or a channel or client ID such as telegram or tui.")]
        place: String,
        #[arg(help = "owner, admin, member, or guest.")]
        role: String,
        #[arg(help = "restricted, hardened, standard, loose, or unrestricted.")]
        preset: String,
        #[arg(long, help = "none, packages, services, or full.")]
        elevation: Option<String>,
        #[arg(short, long, help = "Skip the confirmation for access above the role's default.")]
        yes: bool,
    },
}

/// Runs `krabb access list` or `krabb access set`.
pub(crate) fn run(command: Command, root: &Path, json: bool) -> Result<(), PluginError> {
    match command {
        Command::List => {
            let config = crate::load_config_at(root)?;
            let places = places(&config);

            if json {
                let confined = confined();

                let value: Vec<_> = places
                    .iter()
                    .map(|(place, grants)| {
                        serde_json::json!({"place": place, "roles": grants
                        .iter()
                        .map(|grant| serde_json::json!({
                            "role": grant.role, "preset": grant.preset,
                            "elevation": grant.elevation, "visibility": grant.visibility,
                            "files": grant.files, "limit": mark(grant, confined),
                            "search": search(&config, place, grant),
                        }))
                        .collect::<Vec<_>>()})
                    })
                    .collect();

                println!("{}", serde_json::to_string_pretty(&value)?);
            } else {
                println!("{}", listing(&config, &places));
            }
        }

        Command::Set { place, role, preset, elevation, yes } => {
            let role = parse::<Role>(&role, "role", "owner, admin, member, or guest")?;
            let preset = parse::<Preset>(&preset, "preset", &presets())?;

            let elevation = elevation
                .map(|value| {
                    parse::<Elevation>(&value, "admin level", "none, packages, services, or full")
                })
                .transpose()?;

            key(&crate::load_config_at(root)?, &place, role)?;

            if let Some(risk) = risk(role, preset, elevation) {
                let question = format!("{risk} Continue?");

                if !crate::agent::confirm_action(yes, json, &question)? {
                    crate::agent::print_cancelled("Access change", json);
                    return Ok(());
                }
            }

            let key = save(root, &place, role, preset, elevation)?;

            match json {
                true => println!(
                    "{}",
                    serde_json::json!({"key": key, "preset": preset, "elevation": elevation})
                ),
                false => println!(
                    "Saved {key}. Restart the service to apply it: `krabb service restart`."
                ),
            }
        }
    }

    Ok(())
}

/// Gives ROLE PRESET, and ELEVATION when set, in PLACE, and returns the configuration key.
pub(crate) fn save(
    root: &Path,
    place: &str,
    role: Role,
    preset: Preset,
    elevation: Option<Elevation>,
) -> Result<String, PluginError> {
    let config = crate::load_config_at(root)?;
    let key = key(&config, place, role)?;
    let current = current(&config, place, role);

    // The most open preset reaches the whole machine, so its reach is written out: an earlier
    // narrower level here, or one inherited from the global roles, must not quietly override
    // it. An admin level given now still applies.
    let current = if preset == Preset::Unrestricted {
        RoleSetting { files: Some(Files::System), elevation: Some(Elevation::Full), ..current }
    } else {
        current
    };

    let setting =
        RoleSetting { preset: Some(preset), elevation: elevation.or(current.elevation), ..current };

    crate::save_setting(root, &key, value(setting))?;

    Ok(key)
}

/// Makes PRESET the owner's in every place without one of its own, and returns the configuration.
///
/// A setting of the owner's role would win over it, so that one follows. Admin rights and file
/// reach beyond what PRESET gives go too, or the owner would keep them under a preset that
/// promises neither; a narrower limit someone set stays. The most open preset writes out both.
pub(crate) fn choose(root: &Path, preset: Preset) -> Result<Config, PluginError> {
    let owner = current(&crate::load_config_at(root)?, "global", Role::Owner);

    if preset == Preset::Unrestricted {
        save(root, "global", Role::Owner, preset, None)?;
    } else if owner.preset.is_some() || owner.files.is_some() || owner.elevation.is_some() {
        let setting = RoleSetting {
            preset: Some(preset),
            files: owner.files.filter(|files| Some(*files) < preset.files()),
            elevation: owner.elevation.filter(|elevation| *elevation < preset.elevation()),
            ..owner
        };

        crate::save_setting(root, "roles.owner", value(setting))?;
    }

    crate::save_setting(root, "preset", preset.name().into())
}

/// ROLE's own setting in PLACE as config.toml has it, before any layering.
fn current(config: &Config, place: &str, role: Role) -> RoleSetting {
    let roles = match place {
        "global" => Some(&config.roles),

        place => config
            .channels
            .get(place)
            .map(|channel| &channel.roles)
            .or_else(|| config.clients.get(place).map(|client| &client.roles)),
    };

    roles.and_then(|roles| roles.get(&role)).copied().unwrap_or_default()
}

/// The grant of every role in the channel or client ID, highest role first.
pub(crate) fn here(config: &Config, id: &str) -> Vec<Grant> {
    let scope = match (config.channels.get(id), config.clients.get(id)) {
        (Some(channel), _) => Some((channel.preset, &channel.roles)),
        (None, Some(client)) => Some((client.preset, &client.roles)),
        (None, None) => None,
    };

    Role::ALL.iter().rev().map(|role| layered(config, *role, scope)).collect()
}

/// GRANTS in one line, such as `owner standard, admin standard (admin packages), guest restricted`.
pub(crate) fn summary(grants: &[Grant]) -> String {
    grants
        .iter()
        .map(|grant| match grant.elevation {
            Elevation::None => format!("{} {}", grant.role, grant.preset),
            level => format!("{} {} (admin {level})", grant.role, grant.preset),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The global grants, then those of each place with its own access settings.
pub(crate) fn configured(config: &Config) -> Vec<(String, Vec<Grant>)> {
    let own = |preset: Option<Preset>, roles: &BTreeMap<Role, RoleSetting>| {
        preset.is_some() || !roles.is_empty()
    };

    places(config)
        .into_iter()
        .filter(|(place, _)| {
            let id = place.split_once('.').map_or(place.as_str(), |(_, id)| id);

            place == "global"
                || config
                    .channels
                    .get(id)
                    .is_some_and(|channel| own(channel.preset, &channel.roles))
                || config.clients.get(id).is_some_and(|client| own(client.preset, &client.roles))
        })
        .collect()
}

/// Sets ROLE's global admin level and keeps the rest of its setting.
pub(crate) fn save_elevation(
    root: &Path,
    role: Role,
    elevation: Elevation,
) -> Result<(), PluginError> {
    let config = crate::load_config_at(root)?;
    let setting = config.roles.get(&role).copied().unwrap_or_default();
    let setting = RoleSetting { elevation: Some(elevation), ..setting };

    crate::save_setting(root, &format!("roles.{role}"), value(setting))?;

    Ok(())
}

/// SETTING as config.toml writes it: a bare preset name, or an inline table.
fn value(setting: RoleSetting) -> toml_edit::Value {
    if let (Some(preset), None, None, None, None) =
        (setting.preset, setting.visibility, setting.files, setting.elevation, setting.search)
    {
        return preset.name().into();
    }

    let mut table = toml_edit::InlineTable::new();

    if let Some(preset) = setting.preset {
        table.insert("preset", preset.name().into());
    }

    if let Some(visibility) = setting.visibility {
        table.insert("visibility", visibility.name().into());
    }

    if let Some(files) = setting.files {
        table.insert("files", files.name().into());
    }

    if let Some(elevation) = setting.elevation {
        table.insert("elevation", elevation.name().into());
    }

    if let Some(search) = setting.search {
        table.insert("search", search.into());
    }

    table.into()
}

/// Whether any role in any place may run admin commands.
pub(crate) fn elevates(config: &Config) -> bool {
    !super::legacy(config)
        && places(config)
            .iter()
            .any(|(_, grants)| grants.iter().any(|grant| grant.elevation != Elevation::None))
}

/// Every place with its own access settings, `global` first, each with the grant of every role.
fn places(config: &Config) -> Vec<(String, Vec<Grant>)> {
    let grants = |scope: Scope<'_>| {
        Role::ALL.iter().rev().map(|role| layered(config, *role, scope)).collect()
    };

    let mut places = vec![("global".to_owned(), grants(None))];

    for (id, channel) in &config.channels {
        places.push((format!("channels.{id}"), grants(Some((channel.preset, &channel.roles)))));
    }

    for (id, client) in &config.clients {
        places.push((format!("clients.{id}"), grants(Some((client.preset, &client.roles)))));
    }

    places
}

/// Whether the provider's own web search may run for GRANT's role in PLACE.
fn search(config: &Config, place: &str, grant: &Grant) -> bool {
    let source = match place.split_once('.') {
        Some(("channels", id)) => Some(crate::sharing::Principal::Channel(id.into())),
        Some(("clients", id)) => Some(crate::sharing::Principal::Client(id.into())),
        _ => None,
    };

    super::searches(config, source.as_ref(), Some(grant))
}

fn listing(config: &Config, places: &[(String, Vec<Grant>)]) -> String {
    listing_with(config, places, confined())
}

/// Whether a container or OS sandbox holds the shell to each role's file limit here.
fn confined() -> bool {
    matches!(
        crate::permissions::Place::current(),
        crate::permissions::Place::Container(_) | crate::permissions::Place::Sandbox(_)
    )
}

/// The listing: a tree per place with a branch per role and a labeled line per setting, each
/// role's file limit marked enforced when CONFINED, that is when a container or OS sandbox holds
/// the shell to it, and advisory otherwise.
fn listing_with(config: &Config, places: &[(String, Vec<Grant>)], confined: bool) -> String {
    let legacy = super::legacy(config);

    let sections = places
        .iter()
        .map(|(place, grants)| {
            let roles = grants
                .iter()
                .map(|grant| {
                    let label = format!("{}: {} preset", grant.role.name(), grant.preset.name());

                    (label, settings(config, place, grant, confined))
                })
                .collect::<Vec<_>>();

            format!("{}\n{}", heading(place), format_tree(&roles))
        })
        .collect::<Vec<_>>();

    let mut text = sections.join("\n\n");

    // The sandbox is the same for every place, so the warning is said once under the trees.
    if !confined && !legacy {
        text.push_str(
            "\n\nFile limits are advisory: no container or OS sandbox is available, so commands \
             can open any file this user can.",
        );
    }

    if legacy {
        text.push_str(
            "\n\nNo preset is set, so tools follow the older settings until one is.\nChoose one \
             with `krabb init preset`.",
        );
    }

    text
}

fn heading(place: &str) -> String {
    if place == "global" { "Global access".into() } else { format!("Access in {place}") }
}

/// GRANT's settings in PLACE, one labeled line each, in words rather than setting values.
fn settings(config: &Config, place: &str, grant: &Grant, confined: bool) -> Vec<String> {
    let search = if search(config, place, grant) { "allowed" } else { "not allowed" };

    vec![
        format!("Files: {}", files(grant, confined)),
        format!("Admin rights: {}", rights(grant.elevation)),
        format!("Sees: {}", sees(grant.visibility)),
        format!("Provider search: {search}"),
    ]
}

/// GRANT's file reach and whether anything holds the shell to it.
fn files(grant: &Grant, confined: bool) -> String {
    let (Some(files), Some(mark)) = (grant.files, mark(grant, confined)) else {
        return "none".into();
    };

    let reach = match files {
        Files::Folder => "the conversation's own folder",
        Files::Workspace => "the shared workspace",
        Files::Home => "the workspace, and reading the home folder",
        Files::System => "the workspace, and reading the whole filesystem",
    };

    let mark = match mark {
        "enforced" => "enforced by a sandbox",
        "advisory" => "advisory, no sandbox",
        other => other,
    };

    format!("{reach}, {mark}")
}

/// Whether GRANT's file limit is enforced, advisory, or lifted, or none without file tools.
fn mark(grant: &Grant, confined: bool) -> Option<&'static str> {
    grant.files?;

    Some(match super::files::reach(grant) {
        Some("host") => "unconfined",
        _ if confined => "enforced",
        _ => "advisory",
    })
}

fn rights(elevation: Elevation) -> &'static str {
    match elevation {
        Elevation::None => "none",
        Elevation::Packages => "system packages",
        Elevation::Services => "system packages and services",
        Elevation::Full => "any admin command",
    }
}

fn sees(visibility: Visibility) -> &'static str {
    match visibility {
        Visibility::Chat => "this conversation only",

        Visibility::Integration => {
            "conversations in the same channel or client, and shared sources"
        }

        Visibility::All => "every conversation and source, except those in their own worktree",
    }
}

/// The configuration key that holds ROLE's setting in PLACE.
pub(crate) fn key(config: &Config, place: &str, role: Role) -> Result<String, PluginError> {
    if place == "global" {
        return Ok(format!("roles.{role}"));
    }

    if config.channels.contains_key(place) {
        return Ok(format!("channels.{place}.roles.{role}"));
    }

    if config.clients.contains_key(place) || krabb_core::client::known(place) {
        return Ok(format!("clients.{place}.roles.{role}"));
    }

    Err(format!(
        "No channel or client is named {place}.\nUse `global` or a configured ID; list them with \
         `krabb access list`."
    )
    .into())
}

/// The one-line risk of giving ROLE more than its default, or none within it.
pub(crate) fn risk(role: Role, preset: Preset, elevation: Option<Elevation>) -> Option<String> {
    let elevation = elevation.unwrap_or(preset.elevation());

    if preset == Preset::Unrestricted {
        let root = if elevation == Elevation::Full { " and as root when needed" } else { "" };

        return Some(format!(
            "The {role} role runs every action without asking, across this whole machine{root}, \
             at your risk."
        ));
    }

    if elevation == Elevation::Full {
        return Some(format!(
            "The {role} role gets full admin rights, so anyone in it can ask Krabb to change this \
             machine as root."
        ));
    }

    (preset > role.preset() || elevation > role.preset().elevation()).then(|| {
        format!("The {role} role gets more than its default ({}), at your risk.", role.preset())
    })
}

/// Every preset name, lowest first, as a list a refusal offers.
pub(crate) fn presets() -> String {
    let names = Preset::ALL.map(Preset::name);
    let (last, rest) = names.split_last().unwrap_or((&"", &[]));

    format!("{}, or {last}", rest.join(", "))
}

pub(crate) fn parse<T: serde::de::DeserializeOwned>(
    value: &str,
    what: &str,
    choices: &str,
) -> Result<T, PluginError> {
    use serde::de::IntoDeserializer;

    let parsed: Result<T, serde::de::value::Error> = T::deserialize(value.into_deserializer());

    parsed.map_err(|_| format!("Unknown {what} {value}, so use {choices}.").into())
}

#[cfg(test)]
mod tests;
