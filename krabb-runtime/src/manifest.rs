//! Checks a plugin manifest against this host and its required Krabb version.

use super::*;

impl Manifest {
    /// Why this Krabb is too old for the plugin, when the manifest needs a newer one. Call it
    /// after `validate`, which refuses a malformed `krabb` value.
    pub(crate) fn needs_newer_krabb(&self) -> Option<String> {
        let krabb = self.krabb.as_deref().filter(|krabb| !index::Host::CURRENT.at_least(krabb))?;

        Some(index::needs_krabb(&self.id, &self.version, krabb))
    }

    pub(crate) fn validate(&self) -> Result<(), String> {
        if !valid(&self.id) {
            return Err("Plugin IDs must contain lowercase letters, digits, or hyphens.".into());
        }

        if self.version.trim().is_empty() || self.version.chars().any(char::is_control) {
            return Err("Plugin versions must be visible text.".into());
        }

        if !Protocol::CURRENT.compatible(self.protocol) {
            return Err("Plugin protocol is not compatible with this daemon.".into());
        }

        if self.commit.as_deref().is_some_and(|commit| krabb_text::commit::valid(commit).is_none())
        {
            return Err("The commit key must name a Git commit by its hexadecimal digits.".into());
        }

        if self.krabb.as_deref().is_some_and(|krabb| !releases::valid_version(krabb)) {
            return Err("The krabb key must name a Krabb version, such as 0.1.0.".into());
        }

        if let Some(state) = &self.state {
            state.validate()?;
        }

        if let Some(typing) = &self.typing {
            if !self.capabilities.iter().any(|capability| capability == "channel") {
                return Err("Only channel plugins declare a typing indicator.".into());
            }

            typing.validate()?;
        }

        let mut capabilities = self.capabilities.clone();
        capabilities.sort();
        capabilities.dedup();

        if capabilities.len() != self.capabilities.len()
            || self.capabilities.iter().any(|capability| {
                !(serde_json::from_value::<Capability>(Value::String(capability.clone())).is_ok()
                    || self.id == "timer" && capability == "timer")
            })
        {
            return Err("Plugin capabilities must be known and unique.".into());
        }

        let known_permissions =
            ["network", "process", "filesystem", "memory", "scheduler", "terminal", "audio"];

        if self
            .permissions
            .iter()
            .any(|permission| !known_permissions.contains(&permission.as_str()))
        {
            return Err("Plugin permissions must be known.".into());
        }

        let mut commands =
            self.commands.iter().map(|command| command.name.clone()).collect::<Vec<_>>();
        commands.sort();
        commands.dedup();

        if commands.len() != self.commands.len()
            || self.commands.iter().any(|command| {
                !valid(&command.name)
                    || command.description.trim().is_empty()
                    || command.description.chars().any(char::is_control)
            })
        {
            return Err("Plugin commands must be named uniquely and described.".into());
        }

        let mut variables = self.variables.clone();
        variables.extend(self.settings.iter().map(|setting| setting.name.clone()));
        variables.sort();
        variables.dedup();

        if variables.len() != self.variables.len() + self.settings.len()
            || variables.iter().any(|name| {
                name.is_empty()
                    || !name.starts_with("KRABB_")
                    || !name.bytes().all(|byte| {
                        byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_'
                    })
            })
        {
            return Err(
                "Plugin secrets and settings must be unique KRABB_ environment variable names."
                    .into(),
            );
        }

        for setting in &self.settings {
            if let Some(default) = &setting.default {
                setup::validate(default)?;
            }
        }

        let defaults = self
            .settings
            .iter()
            .map(|setting| (setting.name.clone(), setting.default.clone()))
            .collect::<Vec<_>>();

        setup::validate_prompts(&self.setup, &variables, &defaults)?;
        requirement::validate(&self.requires, &variables)?;

        Ok(())
    }
}
