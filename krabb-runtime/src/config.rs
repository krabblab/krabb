//! Reads and saves configuration values, and the checks and derived settings of a loaded config.

use super::*;

pub(crate) mod moves;

/// Saves one configuration value without disturbing the rest of the file, and rejects a
/// result the host could not load.
/// Reads a `config set` value as TOML, and a plain word such as `prompt` as text, so the
/// command reads as naturally as the configuration file without shell quoting.
pub(crate) fn setting_value(raw: &str) -> Result<toml_edit::Value, toml_edit::TomlError> {
    let raw = raw.trim();
    let word = !raw.is_empty()
        && raw
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "-_.".contains(character));

    match raw.parse::<toml_edit::Value>() {
        Err(_) if word => Ok(toml_edit::Value::from(raw)),
        parsed => parsed,
    }
}

/// Reads TEXT, a whole configuration, as written or with its old keys moved, so a home whose
/// file the migration has not reached yet, such as one whose binary an installer replaced, still
/// works. An error names what is still wrong once old keys moved, and says where they went.
pub(crate) fn parse(text: &str) -> Result<Config, PluginError> {
    let written = match toml::from_str(text) {
        Ok(config) => return Ok(config),
        Err(error) => error,
    };

    let normalized = moves::normalized(text.to_owned());

    if normalized == text {
        return Err(written.into());
    }

    // The moved file's own error, since the written one may only name a key that moved.
    toml::from_str(&normalized).map_err(|error| described(error, text))
}

fn described(error: toml::de::Error, text: &str) -> PluginError {
    match moves::hint(text) {
        Some(hint) => format!("{error}\n{hint}").into(),
        None => error.into(),
    }
}

pub(crate) fn save_setting(
    root: &Path,
    key: &str,
    value: toml_edit::Value,
) -> Result<Config, PluginError> {
    change_setting(root, key, Some(value))
}

/// Removes KEY, so what it overrode applies again.
pub(crate) fn clear_setting(root: &Path, key: &str) -> Result<Config, PluginError> {
    change_setting(root, key, None)
}

fn change_setting(
    root: &Path,
    key: &str,
    value: Option<toml_edit::Value>,
) -> Result<Config, PluginError> {
    let path = crate::home::at(root, "config.toml");
    let text = load_config_text(root)?.ok_or("Configuration was not found.")?;
    let parts = key.split('.').collect::<Vec<_>>();

    if parts.is_empty()
        || parts.iter().any(|part| {
            part.is_empty()
                || !part.bytes().all(|byte| {
                    byte.is_ascii_lowercase()
                        || byte.is_ascii_digit()
                        || byte == b'_'
                        || byte == b'-'
                })
        })
    {
        return Err("Configuration key is invalid.".into());
    }

    let mut document = text.parse::<toml_edit::DocumentMut>()?;

    // A home not yet migrated is saved with its keys moved, as the migration would.
    moves::normalize(document.as_table_mut());

    // A section may be written inline, such as `tui = { model = "x" }`.
    let mut table: &mut dyn toml_edit::TableLike = document.as_table_mut();

    for part in &parts[..parts.len() - 1] {
        if !table.contains_key(part) {
            table.insert(part, toml_edit::Item::Table(toml_edit::Table::new()));
        }

        table = table
            .get_mut(part)
            .and_then(toml_edit::Item::as_table_like_mut)
            .ok_or_else(|| format!("{part} is not a configuration table."))?;
    }

    let name = parts[parts.len() - 1];

    match value {
        Some(value) => table.insert(name, toml_edit::Item::Value(value)),
        None => table.remove(name),
    };

    let rendered = document.to_string();
    let config: Config = toml::from_str(&rendered).map_err(|error| described(error, &rendered))?;

    config.validate().map_err(|error| -> PluginError { error.into() })?;
    secure(&path, rendered.as_bytes())?;
    info!(key, "Configuration value changed.");

    Ok(config)
}

/// Reads the value of KEY in `config set`. A sender ID is always text, so its owner may be typed
/// without the quotes TOML needs around a number, which shells treat differently.
pub(crate) fn typed_value(key: &str, raw: &str) -> Result<toml_edit::Value, toml_edit::TomlError> {
    let raw = raw.trim();
    let parts = key.split('.').collect::<Vec<_>>();
    let bare = !raw.is_empty()
        && !raw.starts_with(['"', '\'', '[', '{'])
        && !raw.chars().any(|character| character.is_whitespace() || character.is_control());

    match parts.as_slice() {
        ["channels", _, "owner"] if bare => Ok(raw.into()),
        _ => setting_value(raw),
    }
}

pub(crate) async fn config_command(
    command: ConfigCommand,
    root: &Path,
    json: bool,
) -> Result<(), PluginError> {
    let text = load_config_text(root)?.ok_or("Configuration was not found.")?;

    match command {
        ConfigCommand::Get(args) => {
            let config: toml::Value = toml::from_str(&moves::normalized(text))?;
            let value = args.key.as_deref().map_or(Some(&config), |key| {
                key.split('.').try_fold(&config, |value, part| value.get(part))
            });

            let Some(value) = value else {
                return Err("Configuration key was not found.".into());
            };

            if json {
                println!("{}", serde_json::to_string_pretty(value)?);
            } else if let Some(key) = args.key {
                println!("{key} = {}", value);
            } else {
                print!("{}", toml::to_string_pretty(&config)?);
            }
        }

        ConfigCommand::Set(args) => {
            let (key, raw_value) = args
                .assignment
                .split_once('=')
                .ok_or("Use KEY=VALUE, for example clients.tui.tools=true.")?;

            let key = match key.trim() {
                "clients.tui" => "clients.tui.tools",
                key => key,
            };

            let value = typed_value(key, raw_value)?;
            let config = save_setting(root, key, value)?;

            let selection = selection::reloadable(key);
            let hot = key == "clients.tui.tools" || selection;
            let next_launch = key == "clients.tui.theme";
            let applied = if selection {
                control_at("config.selection.reload", serde_json::json!({}), root).await?.is_some()
            } else if hot {
                control_at(
                    "config.client.set",
                    serde_json::json!({
                        "client": "tui",
                        "tools": config.client_tools(client::TUI),
                    }),
                    root,
                )
                .await?
                .is_some()
            } else {
                false
            };

            let restarted = if !hot && !next_launch && args.force {
                restart_daemon(root).await?
            } else {
                false
            };

            let effect = if applied {
                "applied"
            } else if restarted {
                "applied_after_restart"
            } else if hot {
                "apply_on_daemon_start"
            } else if next_launch {
                "apply_on_next_tui_launch"
            } else {
                "restart_required"
            };

            // The setting is saved, but nobody can write there yet, or only in groups.
            let quiet = key.strip_prefix("channels.").and_then(|rest| {
                let id = rest.split('.').next()?;

                match admission::policy(&config.channels, id) {
                    None => Some((id, admission::notice(id))),

                    Some(policy) => {
                        admission::groups_only(policy).then(|| (id, admission::groups_notice(id)))
                    }
                }
            });

            debug!(key, effect, "Configuration activation status determined.");

            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "key": key,
                        "value": raw_value,
                        "saved": true,
                        "applied": applied,
                        "restarted": restarted,
                        "restart_required": !hot && !next_launch && !restarted,
                        "opening": quiet.as_ref().map(|(id, _)| admission::opening(id)),
                    }))?
                );
            } else if applied {
                println!("Updated {key}, and the running daemon will use it for new turns.");
            } else if restarted {
                println!("Updated {key}, and the daemon was restarted to apply it.");
            } else if hot {
                println!("Updated {key}, which will apply when the daemon starts.");
            } else if next_launch {
                println!("Updated {key}, which will apply the next time you run `krabb tui`.");
            } else {
                println!("Updated {key}.");
                println!("Restart the daemon to apply this setting.");
            }

            if let Some((_, notice)) = quiet.filter(|_| !json) {
                println!("{notice}");
            }
        }
    }

    Ok(())
}

impl Config {
    pub(crate) fn tui_shell(&self) -> bool {
        self.client_shell(client::TUI)
    }

    pub(crate) fn client_tools(&self, id: &str) -> bool {
        let setting = self.clients.get(id).and_then(|client| client.tools);

        if self.remote_client(id) {
            return setting.unwrap_or(false);
        }

        access::client(self, setting, id == client::TUI)
    }

    pub(crate) fn client_shell(&self, id: &str) -> bool {
        let setting = self.clients.get(id).and_then(|client| client.shell);

        // A remote caller gets tools or the shell only when the owner turns them on for it.
        if self.remote_client(id) {
            return setting.unwrap_or(false);
        }

        access::client(self, setting, self.shell)
    }

    fn remote_client(&self, id: &str) -> bool {
        self.clients.get(id).is_some_and(|client| client.token.is_some())
    }

    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.rules.len() > access::rules::LIMIT {
            return Err(format!("Keep at most {} rules.", access::rules::LIMIT));
        }

        if let Some(rule) = self.rules.iter().find(|rule| !rule.valid()) {
            return Err(format!(
                "Rule {} must be shell_run with a command or file_write with a path.",
                rule.id
            ));
        }

        context::validate(self)?;
        self.inference.validate()?;
        self.operations.validate()?;
        self.concurrency.validate()?;
        self.limits.validate()?;
        self.prompts.validate()?;
        selection::validate(self.provider.as_deref(), self.model.as_deref())?;
        composition::validate(&self.plugins)?;
        shares::validate(&self.secrets.shared)?;

        for (id, channel) in &self.channels {
            if !valid(id) {
                return Err(
                    "Channel IDs must contain lowercase letters, digits, or hyphens.".into()
                );
            }

            if client::known(id) {
                return Err(format!("Channel ID `{id}` is reserved for a built-in client."));
            }

            selection::validate(channel.provider.as_deref(), channel.model.as_deref())?;
        }

        for client in self.clients.values() {
            selection::validate(client.provider.as_deref(), client.model.as_deref())?;
        }

        if self.clients.keys().any(|id| !valid(id)) {
            return Err("Client IDs must contain lowercase letters, digits, or hyphens.".into());
        }

        remote::validate(&self.agents, &self.clients)?;

        if self.name.trim().is_empty()
            || self.name.len() > 64
            || self.name.chars().any(char::is_control)
        {
            return Err("The Krabb name must contain 1–64 visible characters.".into());
        }

        match self.updates.plugins.as_str() {
            "off" | "check" | "prompt" | "auto" => Ok(()),
            value => Err(format!("Unsupported plugin update mode: {value}.")),
        }?;

        match self.approval.as_str() {
            "off" | "prompt" | "auto" => Ok(()),
            value => Err(format!("Unsupported approval mode: {value}.")),
        }?;

        self.validate_updates()?;

        let timezones = [&self.timezone, &self.schedules.timezone, &self.updates.timezone];

        for timezone in timezones.into_iter().flatten() {
            jiff::tz::TimeZone::get(timezone)
                .map_err(|_| format!("Timezone is invalid: {timezone}."))?;
        }

        match self.schedules.missed.as_str() {
            "skip" | "coalesce" => Ok(()),
            value => Err(format!("Unsupported scheduler missed-run policy: {value}.")),
        }
    }

    /// The timezone schedules run in: their own, or else the person's.
    pub(crate) fn schedule_timezone(&self) -> Option<&String> {
        self.schedules.timezone.as_ref().or(self.timezone.as_ref())
    }

    /// The timezone scheduled updates keep their window in: their own, the person's, or else
    /// the machine's.
    pub(crate) fn update_timezone(&self) -> jiff::tz::TimeZone {
        self.updates
            .timezone
            .as_ref()
            .or(self.timezone.as_ref())
            .and_then(|name| jiff::tz::TimeZone::get(name).ok())
            .unwrap_or_else(jiff::tz::TimeZone::system)
    }

    fn validate_updates(&self) -> Result<(), String> {
        let updates = &self.updates;

        if !matches!(updates.krabb.as_str(), "off" | "check" | "auto") {
            return Err(format!("Unsupported Krabb update mode: {}.", updates.krabb));
        }

        crate::autoupdate::window::Window::parse(&updates.window)?;

        if !(1..=1_440).contains(&updates.wait) {
            return Err("The update wait is from 1 to 1440 minutes.".into());
        }

        let line = |pin: &String| {
            !pin.is_empty() && pin.split('.').all(|part| part.parse::<u64>().is_ok())
        };

        if let Some(pin) = updates.pin.as_ref().filter(|pin| !line(pin)) {
            return Err(format!("The update pin {pin} is not a release line, such as 0.2."));
        }

        match updates.notify.as_deref() {
            Some(target) if target != "tui" && !self.channels.contains_key(target) => Err(format!(
                "Update notices go to {target}, which is not a configured channel or `tui`."
            )),

            _ => Ok(()),
        }
    }

    pub(crate) fn approval_mode(&self) -> ApprovalMode {
        match self.approval.as_str() {
            "prompt" => ApprovalMode::Prompt,
            "auto" => ApprovalMode::Auto,
            _ => ApprovalMode::Off,
        }
    }
}
