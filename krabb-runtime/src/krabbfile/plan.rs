//! Works out what an import changes: the home's settings become the ones the Krabbfile holds.
//!
//! A setting, channel, client, or role the file no longer names goes, or somebody would keep an
//! access the file was meant to take away. Saved approvals and client tokens belong to this home
//! and stay, except where what they were given for changes or goes: they would otherwise allow
//! something nobody approved, or come back once somebody uses the name again.

use super::*;

use crate::access::rules::Rule;
use serde_json::{Value, json};
use toml_edit::{DocumentMut, Item, TableLike};

/// Longest value a change shows in full, so a line stays readable.
const SHOWN: usize = 60;

/// One setting an import changes. Only a changed one tells its value before and after: one that
/// comes or goes is named, since a whole client could hold its token.
#[derive(Debug, PartialEq, Serialize)]
pub(super) struct Change {
    pub key: String,
    pub change: Kind,
    pub before: Option<String>,
    pub after: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Kind {
    Added,
    Changed,
    Removed,
}

impl Change {
    fn new(key: String, before: Option<&toml::Value>, after: Option<&toml::Value>) -> Self {
        match (before, after) {
            (Some(before), Some(after)) => Self {
                key,
                change: Kind::Changed,
                before: Some(shown(before)),
                after: Some(shown(after)),
            },

            (_, None) => Self { key, change: Kind::Removed, before: None, after: None },
            (None, _) => Self { key, change: Kind::Added, before: None, after: None },
        }
    }

    fn line(&self) -> String {
        match (self.change, &self.before, &self.after) {
            (Kind::Changed, Some(before), Some(after)) => {
                format!("{}: {after}, was {before}", self.key)
            }

            (Kind::Removed, ..) => format!("{}: removed", self.key),
            _ => format!("{}: added", self.key),
        }
    }
}

/// What one import does, worked out before it changes anything.
pub(super) struct Plan {
    /// The whole `config.toml` the import writes.
    pub text: String,
    pub changes: Vec<Change>,
    /// Plugins whose version or source changes, one line each.
    pub plugins: Vec<String>,
    /// Installed plugins the Krabbfile does not name, which stay installed.
    pub unnamed: Vec<String>,
    /// This home's saved approvals that stay.
    pub kept: Vec<Rule>,
    /// Approvals of this home or the Krabbfile that no longer fit, so none of them applies.
    pub forgotten: Vec<Rule>,
    /// Clients of this home that keep their token.
    pub clients: Vec<String>,
    /// Those of them whose access the import changes.
    pub reaching: Vec<String>,
    /// Clients that are gone, and their token with them.
    pub revoked: Vec<String>,
    /// Channels that accept no messages afterwards, since nothing says who may write there.
    pub closed: Vec<String>,
    /// Channels the import opens to whoever writes there, since it names nobody.
    pub open: Vec<String>,
    /// Channels that ignore direct messages from now on, since they only list groups.
    pub grouped: Vec<String>,
}

impl Plan {
    /// Replaces the home's configuration TEXT with HELD, the one in FILE. LOCK is what is
    /// installed.
    pub(super) fn new(
        file: &Krabbfile,
        held: &dyn TableLike,
        text: Option<&str>,
        lock: &Lock,
    ) -> Result<Self, PluginError> {
        let mut document = text.unwrap_or_default().parse::<DocumentMut>()?;

        crate::config::moves::normalize(document.as_table_mut());

        let before: Config = toml::from_str(&document.to_string())?;

        prune(document.as_table_mut(), held, &mut Vec::new());
        merge(document.as_table_mut(), held, &mut Vec::new());

        let merged: Config = toml::from_str(&document.to_string())?;
        let same_tools = tools_stay(lock, &file.plugins);

        let (kept, forgotten) = approvals(&before, &file.config, &merged, same_tools);
        let own = before.rules.iter().filter(|rule| kept.contains(rule)).cloned().collect();

        // Rewritten only when it differs, so a list a person arranged keeps its layout.
        if kept != before.rules {
            set_rules(&mut document, &kept)?;
        }

        let text = document.to_string();
        let after: Config = toml::from_str(&text)?;

        after.validate().map_err(|error| -> PluginError {
            format!("The Krabbfile does not fit this configuration: {error}").into()
        })?;

        let (clients, revoked) = before
            .clients
            .iter()
            .filter(|(_, client)| client.token.is_some())
            .map(|(id, _)| id.clone())
            .partition::<Vec<_>, _>(|id| after.clients.contains_key(id));

        let unnamed = lock
            .plugins
            .keys()
            .filter(|id| !file.plugins.iter().any(|plugin| plugin.id == **id))
            .cloned()
            .collect();

        let reaching =
            clients.iter().filter(|id| reach(&before, id) != reach(&after, id)).cloned().collect();

        Ok(Self {
            text,
            changes: changes(&before, &after)?,
            plugins: replaced(lock, &file.plugins),
            unnamed,
            kept: own,
            forgotten,
            clients,
            reaching,
            revoked,
            closed: closed(&after, lock, &file.plugins),
            open: opened(&before, &after),
            grouped: grouped(&before, &after),
        })
    }

    /// Everything the import changes, as the tree shown before it is confirmed.
    pub(super) fn listing(&self) -> String {
        let mut lines = self.changes.iter().map(Change::line).collect::<Vec<_>>();

        lines.extend(self.plugins.iter().cloned());

        lines.extend(self.forgotten.iter().map(|rule| {
            let what = rule.command.as_deref().or(rule.path.as_deref()).unwrap_or_default();

            format!("Approval {} forgotten: {} of {what:?}", rule.scope, rule.tool)
        }));

        lines.extend(self.reaching.iter().map(|id| {
            format!("Client {id} keeps its token, which now gives the access imported here")
        }));

        lines.extend(self.revoked.iter().map(|id| format!("The token of client {id} ends")));

        lines.extend(self.open.iter().map(|id| {
            format!("Channel {id} takes direct messages from anybody, since it names no owner")
        }));

        lines.extend(self.closed.iter().map(|id| {
            format!("Channel {id} accepts no messages until `{}`", crate::admission::opening(id))
        }));

        lines.extend(self.grouped.iter().map(|id| {
            format!(
                "Channel {id} answers in its listed groups but no direct messages until `{}`",
                crate::admission::opening(id)
            )
        }));

        let mut text = if lines.is_empty() {
            "This import changes no setting.".to_owned()
        } else {
            format!("This import changes:\n{}", format_tree_list(&lines))
        };

        if !self.unnamed.is_empty() {
            text.push_str(&format!(
                "\nPlugins the file does not name stay installed: {}.\nRemove one with `krabb \
                 plugin uninstall <id>`.",
                self.unnamed.join(", ")
            ));
        }

        text
    }

    /// What stayed, for the closing message.
    pub(super) fn outcome(&self) -> String {
        let count = |count: usize, noun: &str| match count {
            1 => format!("1 {noun}"),
            _ => format!("{count} {noun}s"),
        };

        let named = |ids: BTreeSet<&str>| ids.into_iter().collect::<Vec<_>>().join(", ");

        let approvals = match self.kept.len() {
            0 => "no saved approval".to_owned(),

            kept => {
                let scopes = self.kept.iter().map(|rule| rule.scope.as_str()).collect();

                format!("{} for {}", count(kept, "saved approval"), named(scopes))
            }
        };

        let tokens = match self.clients.len() {
            0 => "no client token".to_owned(),
            1 => format!("the token of {}", self.clients[0]),
            _ => format!("the tokens of {}", self.clients.join(", ")),
        };

        let mut text = format!("Kept {approvals}, {tokens}, and the local credentials.");

        if !self.forgotten.is_empty() {
            text.push_str(&format!(
                "\nForgot {}, since the access or the tools behind it changed or went.\nKrabb \
                 asks again for each.",
                count(self.forgotten.len(), "saved approval")
            ));
        }

        text
    }
}

/// Whether the setting KEY below PLACE belongs to this home and not to a Krabbfile: approvals,
/// which are settled apart, and the token of a client that has one, since a file from another
/// home must not decide who gets into this one.
fn local(place: &[String], key: &str) -> bool {
    match place {
        [] => key == "rules",
        [group, _] => group == "clients" && key == "token",
        _ => false,
    }
}

/// Takes everything out of BASE that HELD does not name.
fn prune(base: &mut dyn TableLike, held: &dyn TableLike, path: &mut Vec<String>) {
    let gone = base
        .iter()
        .map(|(key, _)| key.to_owned())
        .filter(|key| !held.contains_key(key) && !local(path, key))
        .collect::<Vec<_>>();

    for key in gone {
        base.remove(&key);
    }

    for (key, item) in held.iter() {
        if let (Some(base), Some(held)) =
            (base.get_mut(key).and_then(Item::as_table_like_mut), item.as_table_like())
        {
            path.push(key.to_owned());
            prune(base, held, path);
            path.pop();
        }
    }
}

/// Lays HELD over BASE, without what is local to this home.
fn merge(base: &mut dyn TableLike, held: &dyn TableLike, path: &mut Vec<String>) {
    for (key, item) in held.iter() {
        if local(path, key) && (path.is_empty() || base.contains_key(key)) {
            continue;
        }

        let nested = item.is_table_like() && base.get(key).is_some_and(Item::is_table_like);

        if !nested {
            // An unchanged value keeps the comment beside it.
            if base.get(key).is_none_or(|current| plain(current) != plain(item)) {
                replace(base, key, item.clone());
            }

            continue;
        }

        if let (Some(base), Some(held)) =
            (base.get_mut(key).and_then(Item::as_table_like_mut), item.as_table_like())
        {
            path.push(key.to_owned());
            merge(base, held, path);
            path.pop();
        }
    }
}

/// Sets KEY of BASE to ITEM and keeps the comments the owner wrote above and beside it.
fn replace(base: &mut dyn TableLike, key: &str, mut item: Item) {
    let above = base.key(key).map(|key| key.leaf_decor().clone());

    if let (Some(value), Some(current)) =
        (item.as_value_mut(), base.get(key).and_then(Item::as_value))
    {
        *value.decor_mut() = current.decor().clone();
    }

    base.insert(key, item);

    if let (Some(above), Some(mut key)) = (above, base.key_mut(key)) {
        *key.leaf_decor_mut() = above;
    }
}

/// ITEM's value without its layout, so two spellings of one value compare equal.
fn plain(item: &Item) -> Option<toml::Table> {
    let mut document = DocumentMut::new();

    document.insert("value", item.clone());
    toml::from_str(&document.to_string()).ok()
}

/// The approvals that apply after the import, and those left out. One stays only while the access
/// it was given under is the same in MERGED as in the configuration it comes from, and while the
/// place it was given in is still there.
fn approvals(
    before: &Config,
    file: &Config,
    merged: &Config,
    same_tools: bool,
) -> (Vec<Rule>, Vec<Rule>) {
    let fits = |from: &Config, rule: &Rule| {
        present(merged, &rule.scope) && access(from, &rule.scope) == access(merged, &rule.scope)
    };

    let mut kept = Vec::<Rule>::new();
    let mut forgotten = Vec::<Rule>::new();

    let own = before.rules.iter().map(|rule| (rule, same_tools && fits(before, rule)));
    let brought = file.rules.iter().map(|rule| (rule, fits(file, rule)));

    for (rule, stays) in own.chain(brought) {
        let list = if stays { &mut kept } else { &mut forgotten };

        if !list.iter().any(|known| known.id == rule.id) {
            list.push(rule.clone());
        }
    }

    forgotten.retain(|rule| !kept.iter().any(|known| known.id == rule.id));

    (kept, forgotten)
}

/// Whether the channel, client, or agent SCOPE names can still talk to Krabb.
fn present(config: &Config, scope: &str) -> bool {
    match scope.split_once(':').unwrap_or((scope, "")) {
        ("agent", id) => config.agents.contains_key(id),

        (place, _) => {
            krabb_core::client::known(place)
                || config.clients.contains_key(place)
                || crate::admission::policy(&config.channels, place).is_some()
        }
    }
}

/// Who may act in the conversation SCOPE names, such as `telegram:42`, and with which rights.
fn access(config: &Config, scope: &str) -> Value {
    let (place, id) = scope.split_once(':').map_or((scope, None), |(place, id)| (place, Some(id)));

    let grants = crate::access::command::here(config, place)
        .iter()
        .map(|grant| format!("{grant:?}"))
        .collect::<Vec<_>>();

    let channel = config.channels.get(place).map(|channel| {
        let people = |ids: &[String]| ids.iter().cloned().collect::<BTreeSet<_>>();

        json!([
            channel.owner,
            people(&channel.admin),
            people(&channel.member),
            channel.tools,
            channel.shell,
            channel.worktree,
            channel.approval,
            // A group chat that is no longer listed must not get its approvals back later.
            id.is_some_and(|chat| channel.allow.iter().flatten().any(|listed| listed == chat)),
            crate::admission::groups_only(channel),
        ])
    });

    let agent = id.filter(|_| place == "agent").and_then(|id| config.agents.get(id));

    json!([config.approval, grants, channel, agent, reach(config, place)])
}

/// What client ID may do, whoever holds its token.
fn reach(config: &Config, id: &str) -> Value {
    let client = config.clients.get(id).map(|client| {
        let agents = client
            .agents
            .iter()
            .map(|name| json!([name, config.agents.get(name)]))
            .collect::<Vec<_>>();

        json!([
            client.approval,
            client.worktree,
            client.visibility,
            client.search,
            client.preset,
            client.roles,
            client.grants,
            agents,
        ])
    });

    json!([client, config.client_tools(id), config.client_shell(id)])
}

/// Whether every installed plugin with tools still comes from the same source, so an approved
/// tool stays the one that was approved.
fn tools_stay(lock: &Lock, plugins: &[KrabbPlugin]) -> bool {
    plugins.iter().all(|plugin| {
        lock.plugins.get(&plugin.id).is_none_or(|entry| {
            !entry.capabilities.iter().any(|capability| capability == "tool")
                || same_source(entry, plugin)
        })
    })
}

/// The channels installed after the import that accept no messages under AFTER.
fn closed(after: &Config, lock: &Lock, plugins: &[KrabbPlugin]) -> Vec<String> {
    let mut closed = crate::admission::closed(after, lock);

    let brought = plugins
        .iter()
        .filter(|plugin| plugin.capabilities.iter().any(|name| name == "channel"))
        .filter(|plugin| crate::admission::policy(&after.channels, &plugin.id).is_none())
        .map(|plugin| plugin.id.clone());

    closed.extend(brought);
    closed.sort();
    closed.dedup();
    closed
}

/// The channels AFTER opens without an owner, admin, or member, so to everybody.
fn opened(before: &Config, after: &Config) -> Vec<String> {
    newly(before, after, crate::admission::public)
}

/// The channels that answer in groups only under AFTER and did not under BEFORE.
fn grouped(before: &Config, after: &Config) -> Vec<String> {
    newly(before, after, crate::admission::groups_only)
}

/// The channels that are like FITS under AFTER and were not under BEFORE.
fn newly(before: &Config, after: &Config, fits: fn(&ChannelConfig) -> bool) -> Vec<String> {
    let is = |config: &Config, id: &str| config.channels.get(id).is_some_and(fits);

    after.channels.keys().filter(|id| is(after, id) && !is(before, id)).cloned().collect()
}

fn same_source(entry: &Entry, plugin: &KrabbPlugin) -> bool {
    entry.source == plugin.source || entry.source == canonical_source(&plugin.source)
}

/// The installed plugins whose version or source the import changes, and the ones it adds.
fn replaced(lock: &Lock, plugins: &[KrabbPlugin]) -> Vec<String> {
    plugins
        .iter()
        .filter_map(|plugin| {
            let KrabbPlugin { id, version, source, .. } = plugin;

            match lock.plugins.get(id) {
                None => Some(format!("Plugin {id}: {version} added")),

                Some(entry) if !same_source(entry, plugin) => {
                    Some(format!("Plugin {id}: {version} from {source}, was from {}", entry.source))
                }

                Some(entry) if entry.version != *version => {
                    Some(format!("Plugin {id}: {version}, was {}", entry.version))
                }

                Some(_) => None,
            }
        })
        .collect()
}

/// Every setting whose effect differs between BEFORE and AFTER, defaults included. A section that
/// is new is one change, and approvals are told apart from settings.
fn changes(before: &Config, after: &Config) -> Result<Vec<Change>, PluginError> {
    let (before, after) = (toml::Table::try_from(before)?, toml::Table::try_from(after)?);
    let mut found = Vec::new();

    compare(&before, &after, "", &mut found);

    Ok(found)
}

/// Whether the table at PLACE holds one entry for each channel, client, agent, or role.
fn named(place: &str) -> bool {
    matches!(place, "agents" | "channels" | "clients" | "roles")
}

fn compare(before: &toml::Table, after: &toml::Table, path: &str, found: &mut Vec<Change>) {
    let keys = before.keys().chain(after.keys()).collect::<BTreeSet<_>>();

    for key in keys {
        let place = if path.is_empty() { key.clone() } else { format!("{path}.{key}") };

        if place == "rules" {
            continue;
        }

        match (before.get(key), after.get(key)) {
            (left, right) if left == right => {}

            (Some(toml::Value::Table(before)), Some(toml::Value::Table(after))) => {
                compare(before, after, &place, found);
            }

            // Who loses or gets access is told by name, even when the whole group comes or goes.
            (Some(toml::Value::Table(before)), None) if named(&place) => {
                compare(before, &toml::Table::new(), &place, found);
            }

            (None, Some(toml::Value::Table(after))) if named(&place) => {
                compare(&toml::Table::new(), after, &place, found);
            }

            (left, right) => found.push(Change::new(place, left, right)),
        }
    }
}

/// VALUE in one short line. Only its size shows when it is long, such as instructions.
fn shown(value: &toml::Value) -> String {
    let text = match value {
        toml::Value::String(text) => text.clone(),
        value => value.to_string(),
    };

    if text.chars().count() > SHOWN || text.contains(char::is_control) {
        return "a longer value".into();
    }

    if text.is_empty() { "empty".into() } else { text }
}

fn set_rules(document: &mut DocumentMut, rules: &[Rule]) -> Result<(), PluginError> {
    document.remove("rules");

    if rules.is_empty() {
        return Ok(());
    }

    let listed = toml::to_string(&BTreeMap::from([("rules", rules)]))?;
    let mut listed = listed.parse::<DocumentMut>()?;

    if let Some(rules) = listed.remove("rules") {
        document.insert("rules", rules);
    }

    Ok(())
}
