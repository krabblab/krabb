//! Lists installed plugins and the settings that grant tools, for the setup note.

use super::*;

pub(super) async fn installed_plugins(plugins: &Plugins) -> Vec<(String, Vec<&'static str>)> {
    plugins
        .all()
        .await
        .into_iter()
        .map(|(id, plugin)| {
            let capabilities = plugin.hello.capabilities.iter().map(launch::capability_name);
            (id, capabilities.collect())
        })
        .collect()
}

/// Reads the source's own settings, so the setup note can say which one turned a capability
/// off. A channel checks its sender before the turn, so a channel with `tools` on that still
/// grants neither tools nor schedules did not allow the sender.
pub(super) fn grants(
    config: &Config,
    source: &sharing::Principal,
    tools_enabled: bool,
    schedule_enabled: bool,
) -> context::Grants {
    match source {
        sharing::Principal::Channel(id) => {
            let section = config.channels.get(id).cloned().unwrap_or_default();
            let tools = section.tools == Some(true);
            let sender = tools_enabled || schedule_enabled || !tools;

            context::Grants { tools, shell: section.shell == Some(true), sender }
        }

        sharing::Principal::Client(id) => {
            context::Grants { tools: tools_enabled, shell: config.client_shell(id), sender: true }
        }

        sharing::Principal::Agent(_) => {
            context::Grants { tools: tools_enabled, shell: false, sender: true }
        }
    }
}
