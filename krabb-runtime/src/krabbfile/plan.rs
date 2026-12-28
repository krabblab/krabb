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
        // Every request carries these words as the owner's, so whoever imports them reads them all.
        let prompt = key.starts_with("prompts.");
        let shown = |value: &toml::Value| match value.as_str() {
            Some(text) if prompt => format!("{text:?}"),
            _ => shown(value),
        };

        match (before, after) {
            (Some(before), Some(after)) => Self {
                key,
                change: Kind::Changed,
                before: Some(shown(before)),
                after: Some(shown(after)),
            },

            (_, None) => Self { key, change: Kind::Removed, before: None, after: None },

            (None, after) => Self {
                key,
                change: Kind::Added,
                before: None,
                after: after.filter(|_| prompt).map(shown),
            },
        }
    }

    fn line(&self) -> String {
        match (self.change, &self.before, &self.after) {
            (Kind::Changed, Some(before), Some(after)) => {
                format!("{}: {after}, was {before}", self.key)
            }

            (Kind::Removed, ..) => format!("{}: removed", self.key),
            (Kind::Added, _, Some(after)) => format!("{}: added, {after}", self.key),
            _ => format!("{}: added", self.key),
        }
    }
}

/// A plugin the import installs. Its sources are shown without what may be secret in them.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct PluginChange {
    pub id: String,
    pub version: String,
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub was: Option<Installed>,
    #[serde(skip)]
    pub line: String,
}

/// The plugin an import replaces.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct Installed {
    pub version: String,
    pub source: String,
}

/// What one import does, worked out before it changes anything.
pub(super) struct Plan {
    before: Option<Config>,
    after: Config,
    same_tools: bool,
    /// The whole `config.toml` the import writes.
    pub text: String,
    pub changes: Vec<Change>,
    /// The plugins it installs. Those that are here as the Krabbfile describes them stay.
    pub plugins: Vec<PluginChange>,
    /// Installed plugins the Krabbfile does not name, which stay installed.
    pub unnamed: Vec<String>,
    /// This home's saved approvals that stay.
    pub kept: Vec<Rule>,
    /// Approvals the Krabbfile brings.
    pub added: Vec<Rule>,
    /// Approvals of this home or the Krabbfile that no longer fit, so none of them applies.
    pub forgotten: Vec<Rule>,
    /// Approvals of the Krabbfile that an earlier import forgot. They stay that way.
    pub ignored: Vec<Rule>,
    /// Approvals of the Krabbfile for a place that is not there afterwards, or under another
    /// access than its own. They are only left out, so they come in once the place is there.
    pub unplaced: Vec<Rule>,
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
    /// Capabilities whose chosen plugin is neither installed nor in the Krabbfile.
    pub absent: Vec<Absent>,
}

/// A plugin the imported settings choose for CAPABILITY that will not be there.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct Absent {
    pub capability: String,
    pub plugin: String,
}

impl Plan {
    /// Replaces the home's configuration TEXT with HELD, the one in FILE. LOCK is what is
    /// installed, except for the plugins in BROKEN, whose files are not what it says. GONE are
    /// the approvals earlier imports forgot.
    pub(super) fn new(
        file: &Krabbfile,
        held: &dyn TableLike,
        text: Option<&str>,
        lock: &Lock,
        broken: &BTreeSet<String>,
        gone: &[Rule],
    ) -> Result<Self, PluginError> {
        let mut document = text.unwrap_or_default().parse::<DocumentMut>()?;

        crate::config::moves::normalize(document.as_table_mut());

        let before: Config = toml::from_str(&document.to_string())?;

        prune(document.as_table_mut(), held, &mut Vec::new());
        merge(document.as_table_mut(), held, &mut Vec::new());

        let merged: Config = toml::from_str(&document.to_string())?;
        let same_tools = tools_stay(lock, &file.plugins);

        let configured = text.is_some();
        let home = configured.then_some(&before);
        let Approvals { kept, added, forgotten, ignored, unplaced } =
            approvals(home, &file.config, &merged, same_tools, gone);

        let rules = kept.iter().chain(&added).cloned().collect::<Vec<_>>();

        // Rewritten only when it differs, so a list a person arranged keeps its layout.
        if rules != before.rules {
            set_rules(&mut document, &rules)?;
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
            plugins: installs(lock, &file.plugins, broken),
            unnamed,
            kept,
            added,
            forgotten,
            ignored,
            unplaced,
            clients,
            reaching,
            revoked,
            closed: closed(&after, lock, &file.plugins),
            open: opened(&before, &after),
            grouped: grouped(&before, &after),
            absent: absent(&after, lock, &file.plugins),
            before: configured.then_some(before),
            after,
            same_tools,
        })
    }

    /// Whether the home already is what the Krabbfile describes.
    pub(super) fn unchanged(&self) -> bool {
        self.before.is_some()
            && self.changes.is_empty()
            && self.plugins.is_empty()
            && self.added.is_empty()
            && self.forgotten.is_empty()
    }

    /// The approvals of NOW that somebody saved while the import ran and that do not fit it.
    /// They follow the rule of all others, and those that fit count as kept.
    pub(super) fn came_in(&mut self, now: &[Rule]) -> Vec<Rule> {
        let Some(before) = &self.before else { return Vec::new() };

        let new = now.iter().filter(|rule| !holds(&self.after.rules, rule)).cloned();

        let (stay, go) =
            new.partition::<Vec<_>, _>(|rule| self.same_tools && fits(before, &self.after, rule));

        self.kept.extend(stay);
        self.forgotten.extend(go.iter().cloned());

        go
    }

    /// Everything the import changes, as the tree shown before it is confirmed.
    pub(super) fn listing(&self) -> String {
        let mut lines = self.changes.iter().map(Change::line).collect::<Vec<_>>();

        lines.extend(self.plugins.iter().map(|plugin| plugin.line.clone()));

        for (rules, what) in [(&self.added, "added"), (&self.forgotten, "forgotten")] {
            lines.extend(
                rules
                    .iter()
                    .map(|rule| format!("Approval {} {what}: {}", rule.scope, allowed(rule))),
            );
        }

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

        lines.extend(self.absent.iter().map(Absent::line));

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

        for line in self.left_out() {
            text.push('\n');
            text.push_str(&line);
        }

        text
    }

    /// Names the approvals of the Krabbfile that do not come in, and why.
    pub(super) fn left_out(&self) -> Vec<String> {
        let named = |rules: &[Rule]| {
            rules
                .iter()
                .map(|rule| format!("{} {}", rule.scope, allowed(rule)))
                .collect::<Vec<_>>()
                .join(", ")
        };

        let mut lines = Vec::new();

        if !self.ignored.is_empty() {
            lines.push(format!(
                "Approvals that were forgotten here stay that way: {}.\nAllow one again with \
                 `krabb approval allow`.",
                named(&self.ignored)
            ));
        }

        if !self.unplaced.is_empty() {
            lines.push(format!(
                "Approvals for a place that is not set up as in the file are left out: {}.",
                named(&self.unplaced)
            ));
        }

        lines
    }

    /// The plugins to install that are new here, or that replace one.
    pub(super) fn installs(&self, new: bool) -> Vec<&PluginChange> {
        self.plugins.iter().filter(|plugin| plugin.was.is_none() == new).collect()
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

impl Absent {
    pub(super) fn line(&self) -> String {
        format!(
            "No plugin provides {} until `krabb plugin install {}`, since the settings choose it",
            self.capability, self.plugin
        )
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
pub(super) fn replace(base: &mut dyn TableLike, key: &str, mut item: Item) {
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
pub(super) fn plain(item: &Item) -> Option<toml::Table> {
    let mut document = DocumentMut::new();

    document.insert("value", item.clone());
    toml::from_str(&document.to_string()).ok()
}

/// What RULE allows.
pub(super) fn allowed(rule: &Rule) -> String {
    let what = rule.command.as_deref().or(rule.path.as_deref()).unwrap_or_default();

    format!("{} of {what:?}", rule.tool)
}

/// The approvals this home keeps, those the Krabbfile brings, those a change here ends, those that
/// already were ended, and those that have no place here.
struct Approvals {
    kept: Vec<Rule>,
    added: Vec<Rule>,
    forgotten: Vec<Rule>,
    ignored: Vec<Rule>,
    unplaced: Vec<Rule>,
}

/// Settles every approval of the home, none when there is no configuration yet, and of FILE under
/// the configuration MERGED. One stays only while the access it was given under is the same.
///
/// For what this home already has, an approval or the place it applies in, the home alone decides:
/// the file's copy was given under the file's access, so it would always seem to fit. What an
/// earlier import forgot is in GONE, or the same file would bring it back the next time. One for a
/// place that is not here was never given up, so it stays free to come in later.
fn approvals(
    home: Option<&Config>,
    file: &Config,
    merged: &Config,
    same_tools: bool,
    gone: &[Rule],
) -> Approvals {
    let own = home.map(|home| home.rules.as_slice()).unwrap_or_default();

    let (kept, mut forgotten) = own.iter().cloned().partition::<Vec<_>, _>(|rule| {
        same_tools && home.is_some_and(|home| fits(home, merged, rule))
    });

    let (ignored, brought) = file
        .rules
        .iter()
        .filter(|rule| !holds(own, rule))
        .cloned()
        .partition::<Vec<_>, _>(|rule| holds(gone, rule));

    let (mut added, mut unplaced) = (Vec::<Rule>::new(), Vec::new());

    for rule in &brought {
        let known = home.filter(|home| present(home, &rule.scope));
        let ends = known.is_some_and(|home| !same_tools || !fits(home, merged, rule));

        let list = match fits(file, merged, rule) {
            _ if ends => &mut forgotten,
            true => &mut added,
            false => &mut unplaced,
        };

        if !holds(list, rule) {
            list.push(rule.clone());
        }
    }

    Approvals { kept, added, forgotten, ignored, unplaced }
}

/// Whether RULE, given under the access of BEFORE, may still apply under AFTER.
fn fits(before: &Config, after: &Config, rule: &Rule) -> bool {
    present(after, &rule.scope) && access(before, &rule.scope) == access(after, &rule.scope)
}

/// Whether RULES hold one that allows the same as RULE, or that has its ID.
pub(super) fn holds(rules: &[Rule], rule: &Rule) -> bool {
    let what = |rule: &Rule| {
        (rule.scope.clone(), rule.tool.clone(), rule.command.clone(), rule.path.clone())
    };

    rules.iter().any(|known| known.id == rule.id || what(known) == what(rule))
}

/// Whether the channel, client, or agent SCOPE names can still talk to Krabb.
pub(super) fn present(config: &Config, scope: &str) -> bool {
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
pub(super) fn access(config: &Config, scope: &str) -> Value {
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

/// Whether an approved call still runs the tool that was approved. Approvals cover only
/// `shell_run` and `file_write`, and the plugin named here owns those names before any other. So a
/// new plugin with tools changes nothing while that one is installed, and could take the names
/// when it is not.
fn tools_stay(lock: &Lock, plugins: &[KrabbPlugin]) -> bool {
    let provides = |names: &[String]| names.iter().any(|name| name == "tool");

    plugins.iter().all(|plugin| match lock.plugins.get(&plugin.id) {
        Some(entry) => {
            same_source(entry, plugin)
                || !(provides(&entry.capabilities) || provides(&plugin.capabilities))
        }

        None => !provides(&plugin.capabilities) || lock.plugins.contains_key("tools"),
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

pub(super) fn same_source(entry: &Entry, plugin: &KrabbPlugin) -> bool {
    entry.source == plugin.source || entry.source == canonical_source(&plugin.source)
}

/// Whether ENTRY is at the revision PLUGIN asks for. An official version is always the same, and
/// a file that names no revision takes the one that is there.
pub(super) fn same_revision(entry: &Entry, plugin: &KrabbPlugin) -> bool {
    matches!(plugin.revision.as_str(), "" | "local")
        || index::parse(&plugin.source).is_some()
        || entry.revision == plugin.revision
}

/// The plugins the import installs: new ones, those that change, and those in BROKEN.
fn installs(lock: &Lock, plugins: &[KrabbPlugin], broken: &BTreeSet<String>) -> Vec<PluginChange> {
    let short = |revision: &str| revision.chars().take(12).collect::<String>();

    plugins
        .iter()
        .filter_map(|plugin| {
            let KrabbPlugin { id, version, .. } = plugin;
            let source = public_source(&plugin.source);
            let entry = lock.plugins.get(id);

            let line = match entry {
                None => format!("Plugin {id}: {version} added"),

                Some(entry) if !same_source(entry, plugin) => {
                    let before = public_source(&entry.source);

                    // A new password or token in an address changes it without showing.
                    match before == source {
                        true => format!("Plugin {id}: {version} from {source}, with new access"),
                        false => format!("Plugin {id}: {version} from {source}, was from {before}"),
                    }
                }

                Some(entry) if entry.version != *version => {
                    format!("Plugin {id}: {version}, was {}", entry.version)
                }

                Some(entry) if !same_revision(entry, plugin) => format!(
                    "Plugin {id}: {version} at {}, was at {}",
                    short(&plugin.revision),
                    short(&entry.revision)
                ),

                Some(entry) if broken.contains(id) || entry.capabilities != plugin.capabilities => {
                    format!("Plugin {id}: {version} installed again")
                }

                Some(_) => return None,
            };

            Some(PluginChange {
                id: id.clone(),
                version: version.clone(),
                source,
                was: entry.map(|entry| Installed {
                    version: entry.version.clone(),
                    source: public_source(&entry.source),
                }),
                line,
            })
        })
        .collect()
}

/// SOURCE without the user, password, and query of its address, any of which may be a secret.
pub(super) fn public_source(source: &str) -> String {
    let Some((scheme, rest)) = source.split_once("://") else { return source.to_owned() };

    let (rest, fragment) = match rest.split_once('#') {
        Some((rest, fragment)) => (rest, format!("#{fragment}")),
        None => (rest, String::new()),
    };

    let (address, query) = match rest.split_once('?') {
        Some((address, _)) => (address, "?[redacted]"),
        None => (rest, ""),
    };

    let (host, path) = address.find('/').map_or((address, ""), |start| address.split_at(start));

    let host = match host.rsplit_once('@') {
        Some((_, host)) => format!("[redacted]@{host}"),
        None => host.to_owned(),
    };

    format!("{scheme}://{host}{path}{query}{fragment}")
}

/// The plugins AFTER chooses for a capability that no plugin of LOCK or PLUGINS provides.
fn absent(after: &Config, lock: &Lock, plugins: &[KrabbPlugin]) -> Vec<Absent> {
    let provides = |id: &str, capability: &str| {
        let brought = plugins.iter().find(|plugin| plugin.id == id);

        brought
            .map(|plugin| &plugin.capabilities)
            .or_else(|| lock.plugins.get(id).map(|entry| &entry.capabilities))
            .is_some_and(|names| names.iter().any(|name| name == capability))
    };

    after
        .plugins
        .iter()
        .flat_map(|(capability, choice)| {
            choice.primary.iter().chain(&choice.also).map(move |id| (capability, id))
        })
        .filter(|(capability, id)| !provides(id, capability))
        .map(|(capability, id)| Absent { capability: capability.clone(), plugin: id.clone() })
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

/// Whether each entry of the table at PLACE is told apart: every channel, client, agent, and role,
/// and every prompt.
fn named(place: &str) -> bool {
    matches!(place, "agents" | "channels" | "clients" | "prompts" | "roles")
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

pub(super) fn set_rules(document: &mut DocumentMut, rules: &[Rule]) -> Result<(), PluginError> {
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
