use std::fmt;

use serde::de::{self, IntoDeserializer, MapAccess, Visitor, value::MapAccessDeserializer};
use serde::{Deserializer, Serializer};

use super::origin::Origin;
use super::sharing::Principal;
use super::*;

pub(crate) use krabb_core::access::{Action, Elevation, Files, Preset, Role, Verdict, Visibility};

/// One role's access settings: a bare preset name, or a table that may also set the rest.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RoleSetting {
    pub preset: Option<Preset>,
    pub visibility: Option<Visibility>,
    pub files: Option<Files>,
    pub elevation: Option<Elevation>,
    /// Whether the provider's own web search may run for the role, whatever its preset.
    pub search: Option<bool>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Table {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preset: Option<Preset>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    visibility: Option<Visibility>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    files: Option<Files>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    elevation: Option<Elevation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    search: Option<bool>,
}

impl From<Table> for RoleSetting {
    fn from(table: Table) -> Self {
        Self {
            preset: table.preset,
            visibility: table.visibility,
            files: table.files,
            elevation: table.elevation,
            search: table.search,
        }
    }
}

impl Serialize for RoleSetting {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if let (Some(preset), None, None, None, None) =
            (self.preset, self.visibility, self.files, self.elevation, self.search)
        {
            return preset.serialize(serializer);
        }

        Table {
            preset: self.preset,
            visibility: self.visibility,
            files: self.files,
            elevation: self.elevation,
            search: self.search,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for RoleSetting {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(SettingVisitor)
    }
}

struct SettingVisitor;

impl<'de> Visitor<'de> for SettingVisitor {
    type Value = RoleSetting;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(
            "a preset name or a table of preset, visibility, files, elevation, and search",
        )
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<RoleSetting, E> {
        let preset = Preset::deserialize(value.into_deserializer())?;

        Ok(RoleSetting { preset: Some(preset), ..RoleSetting::default() })
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<RoleSetting, A::Error> {
        Table::deserialize(MapAccessDeserializer::new(map)).map(RoleSetting::from)
    }
}

/// The access a request gets. `legacy` means no preset or role is configured anywhere, so
/// Krabb keeps its behavior from before presets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Grant {
    pub role: Role,
    pub preset: Preset,
    pub visibility: Visibility,
    pub files: Option<Files>,
    pub elevation: Elevation,
    /// The role's own `search` setting, which beats the section's and the preset's.
    pub search: Option<bool>,
    pub legacy: bool,
}

impl Grant {
    /// How far the turn's data reaches. Without presets, every conversation keeps the sharing
    /// it had before them.
    pub fn reach(&self) -> Visibility {
        if self.legacy { Visibility::Integration } else { self.visibility }
    }
}

/// Whether the provider's own web search may run for SOURCE under GRANT. The role's own
/// `search` setting decides first, then the section's for everyone in it; otherwise every
/// preset from `standard` up allows it, as does a home without presets.
pub(crate) fn searches(
    config: &Config,
    source: Option<&crate::sharing::Principal>,
    grant: Option<&Grant>,
) -> bool {
    let explicit = match source {
        Some(crate::sharing::Principal::Channel(id)) => {
            config.channels.get(id).and_then(|section| section.search)
        }

        Some(crate::sharing::Principal::Client(id)) => {
            config.clients.get(id).and_then(|section| section.search)
        }

        _ => None,
    };

    grant.and_then(|grant| grant.search).or(explicit).unwrap_or_else(|| {
        grant.is_none_or(|grant| grant.legacy || grant.preset >= Preset::Standard)
    })
}

/// The highest list that names the sender, directly or through one of its platform roles.
pub(crate) fn listed(policy: &ChannelConfig, sender: &str, roles: &[String]) -> Option<Role> {
    // A sender the platform does not name comes as an empty one, which must match nobody.
    let named = |list: &[String]| {
        list.iter()
            .filter(|value| crate::admission::given(value))
            .any(|value| value == sender || roles.contains(value))
    };

    if policy.owner.as_deref() == Some(sender) && crate::admission::given(sender) {
        Some(Role::Owner)
    } else if named(&policy.admin) {
        Some(Role::Admin)
    } else if named(&policy.member) {
        Some(Role::Member)
    } else {
        None
    }
}

pub(crate) fn sender(policy: &ChannelConfig, event: &serde_json::Value) -> Option<Role> {
    let sender = event_id(&event["sender"]).unwrap_or_default();

    let roles =
        event["roles"].as_array().into_iter().flatten().filter_map(event_id).collect::<Vec<_>>();

    listed(policy, &sender, &roles)
}

/// Layers built-in role defaults, `[roles]`, then the channel's or client's own `preset` and
/// `roles`; the most specific setting wins. A `preset` is the owner's preset and caps the other
/// roles' presets from the layers below it, and explicit `files` or `elevation` beat the
/// preset's own.
pub(crate) fn resolve(config: &Config, origin: &Origin) -> Grant {
    let (role, scope) = match origin.source() {
        Principal::Client(id) => {
            let role = if client::known(&id) { Role::Owner } else { Role::Member };

            let scope = config.clients.get(&id).map(|client| (client.preset, &client.roles));

            (role, scope)
        }

        Principal::Channel(id) => {
            let scope = config.channels.get(&id);
            let sender = origin.sender.as_deref().unwrap_or_default();

            let role = scope
                .and_then(|channel| listed(channel, sender, &origin.roles))
                .unwrap_or(Role::Guest);

            (role, scope.map(|channel| (channel.preset, &channel.roles)))
        }

        Principal::Agent(_) => (Role::Member, None),
    };

    layered(config, role, scope)
}

/// A channel's or client's own `preset` and `roles`, layered over the global ones.
pub(crate) type Scope<'a> = Option<(Option<Preset>, &'a BTreeMap<Role, RoleSetting>)>;

/// The grant ROLE gets in SCOPE, or with the global settings alone when SCOPE is none.
pub(crate) fn layered(config: &Config, role: Role, scope: Scope<'_>) -> Grant {
    let global = config.roles.get(&role).copied().unwrap_or_default();
    let local = scope.and_then(|(_, roles)| roles.get(&role).copied()).unwrap_or_default();
    let named = global.preset.unwrap_or(role.preset());

    let preset = local
        .preset
        .or_else(|| scope.and_then(|(preset, _)| preset).map(|base| capped(role, named, base)))
        .or(global.preset)
        .or_else(|| config.preset.map(|base| capped(role, role.preset(), base)))
        .unwrap_or(role.preset());

    Grant {
        role,
        preset,
        visibility: local.visibility.or(global.visibility).unwrap_or(role.visibility()),
        files: local.files.or(global.files).or(preset.files()),
        elevation: local.elevation.or(global.elevation).unwrap_or(preset.elevation()),
        search: local.search.or(global.search),
        legacy: legacy(config),
    }
}

/// POLICY as a turn from EVENT's sender sees it. Under a preset, the sender's role decides
/// whether tools and the shell are on, and an explicit `tools` or `shell` of false still turns
/// them off; without presets the policy is unchanged.
pub(crate) fn effective(
    config: &Config,
    id: &str,
    policy: &ChannelConfig,
    event: &serde_json::Value,
) -> ChannelConfig {
    let mut policy = policy.clone();

    if legacy(config) {
        return policy;
    }

    let capable = event_grant(config, id, event).preset != Preset::Restricted;
    let tools = capable && policy.tools != Some(false);

    policy.shell = Some(tools && policy.shell != Some(false));
    policy.tools = Some(tools);

    policy
}

/// The grant of EVENT's sender in channel ID.
pub(crate) fn event_grant(config: &Config, id: &str, event: &serde_json::Value) -> Grant {
    let origin = Origin {
        source: Some(Principal::Channel(id.into())),
        integration: id.into(),
        chat: String::new(),
        session: String::new(),
        thread: None,
        private: event["private"].as_bool(),
        sender: event_id(&event["sender"]),
        roles: event["roles"].as_array().into_iter().flatten().filter_map(event_id).collect(),
    };

    resolve(config, &origin)
}

/// Whether a client turns tools or the shell on: its own SETTING, or, under a preset, on unless
/// set to false; without presets, FALLBACK.
pub(crate) fn client(config: &Config, setting: Option<bool>, fallback: bool) -> bool {
    match legacy(config) {
        true => setting.unwrap_or(fallback),
        false => setting.unwrap_or(true),
    }
}

/// The grant for the turn running in SESSION: its source, and the sender of the message the
/// turn answers. A task or schedule runs with the role of the person who started it.
pub(crate) fn turn(
    config: &Config,
    source: Principal,
    integration: &str,
    session: Option<&state::Session>,
) -> Grant {
    let creator = session.and_then(|session| session.origin.as_ref());

    let (sender, roles) = match creator {
        Some(origin) => (origin.sender.clone(), origin.roles.clone()),

        None => (
            session
                .and_then(|session| session.inflight.as_ref())
                .and_then(|message| message.sender.clone()),
            session.map(|session| session.inflight_roles.clone()).unwrap_or_default(),
        ),
    };

    let origin = Origin {
        source: Some(source),
        integration: integration.into(),
        chat: String::new(),
        session: String::new(),
        thread: None,
        private: session.map(|session| session.private),
        sender,
        roles,
    };

    resolve(config, &origin)
}

/// How a tool call proceeds: without presets, None, so the approval mode decides alone.
/// Under a preset, its verdict, narrowed by an approval mode of `off`.
pub(crate) fn gate(
    config: &Config,
    saved: &[rules::Rule],
    grant: &Grant,
    scope: &str,
    name: &str,
    args: &serde_json::Value,
    mode: ApprovalMode,
) -> Option<Verdict> {
    if legacy(config) {
        return None;
    }

    let above = name == "shell_run"
        && needs(args["command"].as_str().unwrap_or_default())
            .is_some_and(|level| level > grant.elevation);

    match verdict(grant, name, args) {
        Verdict::Deny => Some(Verdict::Deny),
        _ if above => Some(Verdict::Deny),
        _ if mode == ApprovalMode::Off && answer::mutating(name, args) => Some(Verdict::Deny),

        Verdict::Ask if rules::allowed(config, saved, scope, name, args, grant.role) => {
            Some(Verdict::Run)
        }

        verdict => Some(verdict),
    }
}

/// Whether APPROVER may answer a request from REQUESTER: only that role or a higher one may,
/// so a member cannot approve what an admin asked for. Requests from before presets carry no
/// role and keep the channel's own approvers.
pub(crate) fn approves(approver: Role, requester: Option<Role>) -> bool {
    requester.is_none_or(|requester| approver >= requester)
}

/// What the preset does with a tool call: run it, ask first, or refuse it.
pub(crate) fn verdict(grant: &Grant, name: &str, args: &serde_json::Value) -> Verdict {
    grant.preset.decide(action(name, args))
}

/// The class of a tool call. Shell commands are read by the host's classifier; tools Krabb
/// does not know count as shell commands, so presets never run them unasked by mistake.
pub(crate) fn action(name: &str, args: &serde_json::Value) -> Action {
    match name {
        "web_fetch" => Action::Fetch,
        "file_write" | "memory_remember" => Action::Write,

        // A patch can delete or rename files and run the repository's filters in spellings no
        // reading of its text catches reliably, so it is gated like the Git command it runs.
        "file_patch" => Action::Shell,
        "shell_run" => shell(args["command"].as_str().unwrap_or_default()),
        "message_send" => Action::Message,
        settings::TOOL | personality::TOOL => Action::Settings,
        name if name.starts_with("schedule_") || tasks::action(name).is_some() => Action::Schedule,
        routing::NAME => Action::Schedule,
        name if !answer::mutating(name, args) => Action::Read,
        _ => Action::Shell,
    }
}

/// Why the gate refused a tool call, with the one thing the owner can do instead.
pub(crate) fn refusal(grant: &Grant, name: &str, args: &serde_json::Value) -> String {
    let command = args["command"].as_str().unwrap_or_default();

    match needs(command).filter(|level| name == "shell_run" && *level > grant.elevation) {
        Some(level) => format!(
            "This command needs the `{level}` admin level, and the {role} role has `{elevation}`, \
             so nothing ran. The owner can run it: `{command}`",
            role = grant.role,
            elevation = grant.elevation,
        ),

        None => format!(
            "The {preset} preset does not allow `{name}` for the {role} role here, so nothing \
             ran. The owner can change it with `/access` or `krabb access set`.",
            preset = grant.preset,
            role = grant.role,
        ),
    }
}

/// The admin level COMMAND needs, or none when it runs with the user's own rights: system
/// package changes need `packages`, service changes `services`, and any other elevated
/// command `full`. Each elevated part counts on its own and the highest wins, so an approved
/// package install cannot carry a broader admin command with it. When Krabb itself runs as
/// root, package and service commands need their level without `sudo` too.
pub(crate) fn needs(command: &str) -> Option<Elevation> {
    use krabb_core::command::{Parse, parse};

    let parsed = parse(command, dialect());
    let root = superuser();
    let elevated = parsed.verdict().elevated;

    if !(root || elevated) {
        return None;
    }

    if elevated && !parsed.hazards.is_empty() {
        return Some(Elevation::Full);
    }

    let single = |segment: &krabb_core::command::Segment| Parse {
        segments: vec![segment.clone()],
        hazards: Vec::new(),
    };

    // The whole command runs outside the OS sandbox and able to gain privileges, so any other
    // part, even a read-only one, could read what the role's files level hides or use a broader
    // sudo rule than the elevated part needs. Only system package managers' queries ride along;
    // user package managers such as cargo or go run project code even to answer a query.
    let carried = parsed.segments.iter().any(|segment| {
        let part = single(segment);

        !segment.elevated && (!query(&part.findings()) || loads(&part))
    });

    if elevated && carried {
        return Some(Elevation::Full);
    }

    let parts = parsed.segments.iter().filter(|segment| root || segment.elevated);
    let levels = parts.map(|segment| level(&single(segment), segment.elevated));

    levels.max().flatten().or((!root).then_some(Elevation::Full))
}

/// The level one command needs. Package changes that can run code of their own choosing as
/// root, through a configuration option or a local package file, need `full`.
fn level(single: &krabb_core::command::Parse, elevated: bool) -> Option<Elevation> {
    use krabb_core::command::{Action as Change, Kind};

    let verdict = single.findings();

    let package = verdict
        .packages
        .as_ref()
        .filter(|packages| packages.system && packages.action != Change::Query);

    match package {
        Some(_) if loads(single) => Some(Elevation::Full),

        Some(_) => Some(Elevation::Packages),
        None if verdict.kind == Kind::Services => Some(Elevation::Services),
        None if elevated || verdict.elevated => Some(Elevation::Full),
        None => None,
    }
}

/// Whether a package command points its manager at other configuration, hooks, roots, or a
/// package file, any of which can run code of its own choosing.
fn loads(single: &krabb_core::command::Parse) -> bool {
    let unbound = |arg: &String| {
        UNBOUND.iter().any(|option| arg == option || arg.starts_with(&format!("{option}=")))
            || ATTACHED.iter().any(|option| arg.starts_with(option))
    };

    let manager = single.findings().packages.map(|packages| packages.manager).unwrap_or_default();
    let known = KNOWN.iter().find(|known| known.managers.contains(&manager.as_str()));

    // For the managers of the sudoers rule every option must be a known harmless one. Their
    // parsers take options joined (`-yc FILE`) and shortened (`--hookd`), so no list of the
    // dangerous spellings can be complete.
    let unknown = |arg: &String| known.is_some_and(|known| !known.allows(arg));

    // Every argument counts, not only the names a manager's options leave, since an option
    // read as taking a value could hide the package file after it.
    let mut args = single.segments.iter().flat_map(|segment| &segment.args);

    // An option's value after `=` can name a repository, hook, or package of its own as well.
    let value = |arg: &String| match arg.strip_prefix('-') {
        Some(option) => option.split_once('=').is_some_and(|(_, value)| local(value)),
        None => local(arg),
    };

    args.any(|arg| unbound(arg) || value(arg) || unknown(arg)) || expands(single)
}

/// Whether the shell may turn a word into something else before the manager reads it. A
/// wildcard can match a file named like an option, and a variable can hold one.
fn expands(single: &krabb_core::command::Parse) -> bool {
    use krabb_core::command::Reason;

    // Every reason, since the list for people is cut short and wrappers in front fill it.
    single
        .findings()
        .reasons
        .iter()
        .any(|reason| matches!(reason, Reason::Wildcard(_) | Reason::Pattern(_) | Reason::Variable))
}

/// The options of a package manager that cannot make it load code, by their exact spelling.
struct Known {
    managers: &'static [&'static str],
    /// Letters that may stand alone or joined after one dash, such as `-yq` or `-Syu`.
    letters: &'static str,
    /// Long options, and short ones that take the next word as a harmless value.
    exact: &'static [&'static str],
}

impl Known {
    fn allows(&self, arg: &str) -> bool {
        let Some(option) = arg.strip_prefix('-') else { return true };

        if option.is_empty() || option == "-" {
            return true;
        }

        let name = arg.split_once('=').map_or(arg, |(name, _)| name);
        let joined = !option.starts_with('-') && option.chars().all(|c| self.letters.contains(c));

        joined || self.exact.contains(&name)
    }
}

const KNOWN: [Known; 4] = [
    Known {
        managers: &["apt", "apt-get"],
        letters: "yqVfmudsa",
        exact: &[
            "-t",
            "--target-release",
            "--yes",
            "--assume-yes",
            "--quiet",
            "--verbose-versions",
            "--no-install-recommends",
            "--install-recommends",
            "--no-install-suggests",
            "--install-suggests",
            "--purge",
            "--auto-remove",
            "--autoremove",
            "--reinstall",
            "--no-upgrade",
            "--only-upgrade",
            "--fix-broken",
            "--fix-missing",
            "--show-upgraded",
            "--with-new-pkgs",
            "--download-only",
            "--installed",
            "--upgradable",
            "--upgradeable",
            "--all-versions",
            "--allow-downgrades",
            "--allow-change-held-packages",
            "--allow-releaseinfo-change",
            "--dry-run",
            "--simulate",
            "--no-remove",
        ],
    },
    Known {
        managers: &["dnf", "yum"],
        letters: "yqvbC",
        exact: &[
            "--assumeyes",
            "--quiet",
            "--verbose",
            "--refresh",
            "--best",
            "--nobest",
            "--allowerasing",
            "--skip-broken",
            "--skip-unavailable",
            "--cacheonly",
            "--installed",
            "--available",
            "--upgrades",
            "--all",
            "--enablerepo",
            "--disablerepo",
            "--exclude",
            "--nodocs",
        ],
    },
    Known {
        managers: &["pacman"],
        letters: "SRQyuswncqvidemtlo",
        exact: &[
            "--sync",
            "--remove",
            "--query",
            "--refresh",
            "--sysupgrade",
            "--noconfirm",
            "--needed",
            "--recursive",
            "--nosave",
            "--quiet",
            "--verbose",
            "--noprogressbar",
            "--asdeps",
            "--asexplicit",
            "--color",
        ],
    },
    Known {
        managers: &["zypper"],
        letters: "nqvylift",
        exact: &[
            "--non-interactive",
            "--quiet",
            "--verbose",
            "--no-confirm",
            "--no-recommends",
            "--auto-agree-with-licenses",
            "--type",
            "--force",
            "--dry-run",
            "--allow-downgrade",
            "--allow-vendor-change",
        ],
    },
];

/// Whether a command part only queries the system package manager, with no redirect, variable,
/// outside path, or anything else that could make it write, load code, or read hidden files.
fn query(verdict: &krabb_core::command::Verdict) -> bool {
    use krabb_core::command::{Action as Change, Reason};

    // A shell word in front, such as `!` or `exec`, is on record as an unlisted program.
    let plain = verdict.reasons.iter().all(|reason| {
        matches!(reason, Reason::Acts(_, effect) if *effect != krabb_core::command::Effect::Unlisted)
    });

    plain
        && verdict
            .packages
            .as_ref()
            .is_some_and(|packages| packages.system && packages.action == Change::Query)
}

/// Package manager options that point it at other configuration, hooks, or roots.
const UNBOUND: [&str; 22] = [
    "--option",
    "--setopt",
    "-c",
    "--config",
    "--config-file",
    "--root",
    "--installroot",
    "--sysroot",
    "--dbpath",
    "--hookdir",
    "--gpgdir",
    "--cachedir",
    "--repofrompath",
    "--plus-repo",
    "-U",
    "-s",
    "--source",
    "--cache-location",
    "-ia",
    "--install-arguments",
    "--ia",
    "--override-arguments",
];

/// Short options that take their value in the same word, such as `-cFILE` or `-oNAME=VALUE`.
const ATTACHED: [&str; 2] = ["-o", "-c"];

/// Whether NAME is a package file on disk or a URL instead of a repository package.
fn local(name: &str) -> bool {
    let file = [".deb", ".rpm", ".pkg.tar.zst", ".pkg.tar.xz", ".nupkg", ".msi", ".snap", ".apk"];
    let lower = name.to_ascii_lowercase();

    // dnf and zypper take a word with one of these schemes as a package file, slashes or not.
    let fetched = ["http:", "https:", "ftp:", "file:", "dir:"];

    name.contains('/')
        || file.iter().any(|suffix| lower.ends_with(suffix))
        || fetched.iter().any(|scheme| lower.starts_with(scheme))
}

/// The host-owned key that lets the tools plugin run a shell command that may gain admin
/// rights. Only the host sets it, after the gate let an admin command through.
pub(crate) const ELEVATE: &str = "elevate";

/// Whether a tool call is a shell command that uses sudo or another elevating wrapper. Under a
/// preset such a command always asks unless an exact Always allow rule covers it, and the gate
/// refuses it above the role's admin level, so one that gets past the gate may elevate.
pub(crate) fn elevated(name: &str, args: &serde_json::Value) -> bool {
    let command = args["command"].as_str().unwrap_or_default();

    name == "shell_run" && krabb_core::command::classify(command, dialect()).elevated
}

/// Whether the daemon runs with admin rights already.
pub(crate) fn superuser() -> bool {
    #[cfg(unix)]
    return rustix::process::geteuid().is_root();

    // An administrator's own rights, as a terminal started with Run as administrator has.
    #[cfg(windows)]
    return krabb_process::elevation::elevated();

    #[cfg(not(any(unix, windows)))]
    false
}

fn shell(command: &str) -> Action {
    use krabb_core::command::{Kind, classify};

    let verdict = classify(command, dialect());

    if verdict.elevated {
        return Action::Elevate;
    }

    match verdict.kind {
        Kind::ReadOnly => Action::Inspect,
        Kind::Deletes => Action::Delete,
        Kind::Installs => Action::Install,
        Kind::Services => Action::Elevate,
        Kind::Writes | Kind::Unknown => Action::Shell,
    }
}

/// The shell a command runs in: a container runs `sh`; otherwise the host's own shell.
fn dialect() -> krabb_core::command::Dialect {
    use krabb_core::command::Dialect;

    let contained = std::env::var("KRABB_SANDBOX_RUNTIME")
        .is_ok_and(|runtime| matches!(runtime.as_str(), "docker" | "podman"));

    if cfg!(windows) && !contained { Dialect::Cmd } else { Dialect::Sh }
}

fn capped(role: Role, below: Preset, base: Preset) -> Preset {
    if role == Role::Owner { base } else { below.min(base) }
}

pub(crate) fn legacy(config: &Config) -> bool {
    config.preset.is_none()
        && config.roles.is_empty()
        && config
            .channels
            .values()
            .all(|channel| channel.preset.is_none() && channel.roles.is_empty())
        && config.clients.values().all(|client| client.preset.is_none() && client.roles.is_empty())
}

pub(crate) mod command;

pub(crate) mod files;

pub(crate) mod migration;

pub(crate) mod rules;
#[cfg_attr(windows, allow(dead_code, reason = "Windows runs admin commands through its task"))]
pub(crate) mod sudo;

#[cfg(any(windows, target_os = "macos"))]
pub(crate) mod admin;

#[cfg(windows)]
pub(crate) mod elevation;

#[cfg(any(windows, target_os = "macos", test))]
#[cfg_attr(test, allow(dead_code, reason = "Linux grants no pinned admin access"))]
pub(crate) mod pins;

#[cfg(test)]
mod tests;
