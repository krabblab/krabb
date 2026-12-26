//! Lasting "Always allow" rules: a tool and an exact command or path, in one chat or client.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{Elevation, Role};
use crate::{Config, PluginError};

/// How many rules a home keeps, so matching stays cheap and `config.toml` readable.
pub(crate) const LIMIT: usize = 256;

const TEXT_LIMIT: usize = 4096;

/// One saved rule. `scope` is the chat or client it was given in, such as `telegram:42` or
/// `tui`, every thread of that chat included; `command` matches a shell command exactly, and
/// `path` matches a written file's path exactly or, ending in `/**`, everything below a folder.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Rule {
    pub id: String,
    pub scope: String,
    pub tool: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub saved_by: Role,
}

impl Rule {
    /// The rule for TOOL with ARGS in SCOPE, saved by ROLE, or none for a call a rule cannot
    /// describe exactly.
    pub(crate) fn new(
        scope: &str,
        tool: &str,
        args: &serde_json::Value,
        role: Role,
    ) -> Option<Self> {
        let (command, path) = match tool {
            "shell_run" => (Some(args["command"].as_str()?.to_owned()), None),
            "file_write" => (None, Some(args["path"].as_str()?.to_owned())),
            _ => return None,
        };

        let long =
            command.iter().chain(&path).any(|text| text.is_empty() || text.len() > TEXT_LIMIT);

        if long || scope.is_empty() {
            return None;
        }

        let mut rule = Self {
            id: String::new(),
            scope: scope.into(),
            tool: tool.into(),
            command,
            path,
            saved_by: role,
        };

        rule.id = rule.digest();

        Some(rule)
    }

    /// A short ID derived from what the rule allows, so saving the same rule twice keeps one.
    fn digest(&self) -> String {
        let text = format!(
            "{}\0{}\0{}\0{}",
            self.scope,
            self.tool,
            self.command.as_deref().unwrap_or_default(),
            self.path.as_deref().unwrap_or_default()
        );

        crate::digest::sha256(text)[..16].to_owned()
    }

    /// Whether the rule allows TOOL with ARGS in SCOPE.
    pub(crate) fn allows(&self, scope: &str, tool: &str, args: &serde_json::Value) -> bool {
        if !self.valid() || self.scope != scope || self.tool != tool {
            return false;
        }

        match (&self.command, &self.path) {
            (Some(command), None) => args["command"].as_str() == Some(command.as_str()),
            (None, Some(path)) => args["path"].as_str().is_some_and(|value| covers(path, value)),
            _ => false,
        }
    }

    /// Whether the rule has a shape Krabb can match exactly; a rule for any other tool, such
    /// as a patch whose real paths are inside its text, never counts.
    pub(crate) fn valid(&self) -> bool {
        matches!(
            (self.tool.as_str(), &self.command, &self.path),
            ("shell_run", Some(_), None) | ("file_write", None, Some(_))
        )
    }
}

/// Whether PATTERN covers PATH: the same path, or a path below `folder/**` without `..`.
fn covers(pattern: &str, path: &str) -> bool {
    match pattern.strip_suffix("/**") {
        Some(folder) => {
            path.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/'))
                && !path.split(['/', '\\']).any(|part| part == "..")
        }

        None => pattern == path,
    }
}

/// The conversation a rule belongs to: a client by its ID, a channel chat as `channel:chat`.
pub(crate) fn scope(source: &crate::sharing::Principal, chat: &str) -> String {
    match source {
        crate::sharing::Principal::Client(id) => id.clone(),
        crate::sharing::Principal::Channel(id) => format!("{id}:{chat}"),
        crate::sharing::Principal::Agent(id) => format!("agent:{id}"),
    }
}

/// Whether a saved rule lets TOOL with ARGS run unasked in SCOPE for a turn from REQUESTER.
/// A rule counts only for turns of the role that saved it or a lower one, as an approval
/// would, and a rule for an admin command only while that role keeps the level it needs here.
pub(crate) fn allowed(
    config: &Config,
    saved: &[Rule],
    scope: &str,
    tool: &str,
    args: &serde_json::Value,
    requester: Role,
) -> bool {
    saved.iter().any(|rule| {
        rule.allows(scope, tool, args)
            && super::approves(rule.saved_by, Some(requester))
            && super::needs(args["command"].as_str().unwrap_or_default())
                .is_none_or(|level| level <= elevation(config, scope, rule.saved_by))
    })
}

/// Whether ROLE may save a rule for TOOL with ARGS in SCOPE: anyone who may approve it, except
/// that a rule for an admin command needs the owner, or a role whose level there covers it.
pub(crate) fn may_save(
    config: &Config,
    scope: &str,
    role: Role,
    tool: &str,
    args: &serde_json::Value,
) -> bool {
    let level = super::needs(if tool == "shell_run" {
        args["command"].as_str().unwrap_or_default()
    } else {
        ""
    });

    level.is_none_or(|level| role == Role::Owner || level <= elevation(config, scope, role))
}

/// ROLE's admin level in the channel or client a rule's SCOPE names, such as `telegram:42`.
fn elevation(config: &Config, scope: &str, role: Role) -> Elevation {
    let place = scope.split_once(':').map_or(scope, |(place, _)| place);

    super::command::here(config, place)
        .into_iter()
        .find(|grant| grant.role == role)
        .map_or(Elevation::None, |grant| grant.elevation)
}

/// Appends RULE to `config.toml` in ROOT, keeping one copy of an identical rule.
pub(crate) fn save(root: &Path, rule: &Rule) -> Result<(), PluginError> {
    append(root, rule)?;

    // The approval is saved, so a list that cannot be read is for the next import to name.
    if let Err(error) = crate::krabbfile::allowed_again(root, rule) {
        tracing::warn!(%error, "A forgotten approval that was given again is still remembered.");
    }

    Ok(())
}

fn append(root: &Path, rule: &Rule) -> Result<(), PluginError> {
    edit(root, |rules| {
        if rules.iter().any(|table| table.get("id").and_then(|id| id.as_str()) == Some(&rule.id)) {
            return Ok(false);
        }

        if rules.len() >= LIMIT {
            return Err(format!("Krabb keeps at most {LIMIT} rules, so forget one first.").into());
        }

        let value = toml::Value::try_from(rule)?;
        let text = toml::to_string(&value)?;
        let table = text.parse::<toml_edit::DocumentMut>()?.as_table().clone();

        rules.push(table);

        Ok(true)
    })
}

/// Removes the rule with ID from ROOT because somebody asked for it, and says whether one was
/// there. No Krabbfile brings it back until somebody allows it again.
pub(crate) fn forget(root: &Path, id: &str) -> Result<bool, PluginError> {
    let rules = crate::load_config_at(root)?.rules;

    // First, since a removed approval that comes back is worse than one that is remembered twice.
    if let Some(rule) = rules.into_iter().find(|rule| rule.id == id)
        && let Err(error) = crate::krabbfile::removed(root, rule)
    {
        tracing::warn!(%error, "A Krabbfile can bring a removed approval back.");
    }

    remove(root, id)
}

/// Removes the rule with ID from `config.toml` in ROOT, and says whether one was there.
pub(crate) fn remove(root: &Path, id: &str) -> Result<bool, PluginError> {
    let mut found = false;

    edit(root, |rules| {
        let before = rules.len();

        rules.retain(|table| table.get("id").and_then(|value| value.as_str()) != Some(id));
        found = rules.len() < before;

        Ok(found)
    })?;

    Ok(found)
}

/// Changes the `[[rules]]` array with CHANGE, then validates and writes the file when it
/// reports a change.
fn edit(
    root: &Path,
    change: impl FnOnce(&mut toml_edit::ArrayOfTables) -> Result<bool, PluginError>,
) -> Result<(), PluginError> {
    let path = crate::home::at(root, "config.toml");
    let text = crate::load_config_text(root)?.ok_or("Configuration was not found.")?;
    let mut document = text.parse::<toml_edit::DocumentMut>()?;

    // Written with its keys moved, since the old names no longer load.
    crate::config::moves::normalize(document.as_table_mut());

    if !document.contains_key("rules") {
        document["rules"] = toml_edit::Item::ArrayOfTables(toml_edit::ArrayOfTables::new());
    }

    let rules = document["rules"]
        .as_array_of_tables_mut()
        .ok_or("`rules` in config.toml is not a list of rules.")?;

    if !change(rules)? {
        return Ok(());
    }

    if rules.is_empty() {
        document.remove("rules");
    }

    let rendered = document.to_string();
    let config = crate::config::parse(&rendered)?;

    config.validate().map_err(|error| -> PluginError { error.into() })?;
    crate::secure(&path, rendered.as_bytes())?;

    Ok(())
}

#[derive(Debug, clap::Subcommand)]
pub(crate) enum Command {
    #[command(about = "List the approvals waiting for an answer.")]
    List,
    #[command(about = "Approve a waiting request by its ID.")]
    Approve {
        #[arg(help = "Request ID, as `krabb approval list` shows it.")]
        id: String,
        #[arg(long, help = "Also save a rule, as Always allow does.")]
        always: bool,
    },
    #[command(about = "Deny a waiting request by its ID.")]
    Deny {
        #[arg(help = "Request ID, as `krabb approval list` shows it.")]
        id: String,
    },
    #[command(about = "Save a rule ahead of time for an exact command or path.")]
    Allow {
        #[arg(help = "The conversation, such as tui or telegram:42.")]
        place: String,
        #[arg(help = "shell_run or file_write.")]
        tool: String,
        #[arg(
            long,
            conflicts_with = "path",
            required_unless_present = "path",
            help = "The exact command to allow."
        )]
        command: Option<String>,
        #[arg(long, help = "A path, or a folder followed by /** for everything below it.")]
        path: Option<String>,
    },
    #[command(about = "List the saved rules.")]
    Rules,
    #[command(about = "Remove a saved rule by its ID.")]
    Forget {
        #[arg(help = "Rule ID, as `krabb approval rules` shows it.")]
        id: String,
    },
}

/// Runs `krabb approval`. Answers need the running daemon; rules are saved through it when it
/// runs, so they take effect at once, and in `config.toml` when it does not.
pub(crate) async fn run(command: Command, root: &Path, json: bool) -> Result<(), PluginError> {
    match command {
        Command::List => {
            let value =
                daemon(root, "approval.list", serde_json::json!({})).await?.ok_or(STOPPED)?;

            match json {
                true => println!("{}", serde_json::to_string_pretty(&value["items"])?),
                false => println!("{}", pending(&value)),
            }
        }

        Command::Approve { id, always } => {
            let params = serde_json::json!({
                "id": id, "approved": true, "always": always, "source": "cli",
            });

            answer(root, &id, params, json).await?;
        }

        Command::Deny { id } => {
            let params = serde_json::json!({"id": id, "approved": false, "source": "cli"});

            answer(root, &id, params, json).await?;
        }

        Command::Allow { place, tool, command, path } => {
            let args = serde_json::json!({"command": command, "path": path});

            let rule = match daemon(
                root,
                "approval.allow",
                serde_json::json!({"scope": place, "tool": tool, "args": args, "source": "cli"}),
            )
            .await?
            {
                Some(value) => serde_json::from_value(value["rule"].clone())?,
                None => allow_offline(root, &place, &tool, &args)?,
            };

            match json {
                true => println!("{}", serde_json::to_string(&rule)?),

                false => {
                    println!("Saved rule {}.\n{}", rule.id, listing(std::slice::from_ref(&rule)))
                }
            }
        }

        Command::Rules => {
            let config = crate::load_config_at(root)?;

            if json {
                println!("{}", serde_json::to_string_pretty(&config.rules)?);
            } else if config.rules.is_empty() {
                println!("No rules are saved.\nChoose Always allow on an approval to save one.");
            } else {
                println!("{}", listing(&config.rules));
            }
        }

        Command::Forget { id } => {
            let params = serde_json::json!({"id": id, "source": "cli"});

            let found = match daemon(root, "approval.forget", params).await? {
                Some(value) => value["removed"] == true,
                None => forget(root, &id)?,
            };

            match (json, found) {
                (true, _) => println!("{}", serde_json::json!({"id": id, "removed": found})),
                (false, true) => println!("Forgot rule {id}. Krabb asks again for that action."),

                (false, false) => {
                    return Err(format!(
                        "No rule has the ID {id}.\nList them with `krabb approval rules`."
                    )
                    .into());
                }
            }
        }
    }

    Ok(())
}

const STOPPED: &str = "Krabb is not running, so no approval is waiting.\nStart it with `krabb \
                       service start`.";

/// Calls the running daemon's local API, or returns none when no daemon listens. Any other
/// failure is an error, so a rule is never changed only on disk while a daemon still holds it.
async fn daemon(
    root: &Path,
    method: &str,
    params: serde_json::Value,
) -> Result<Option<serde_json::Value>, PluginError> {
    use std::io::ErrorKind;

    match crate::ipc::call(root, method, params).await {
        Ok(value) => Ok(Some(value)),

        Err(error)
            if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) =>
        {
            Ok(None)
        }

        Err(error) => Err(error.into()),
    }
}

async fn answer(
    root: &Path,
    id: &str,
    params: serde_json::Value,
    json: bool,
) -> Result<(), PluginError> {
    let approved = params["approved"] == true;

    let always = params["always"] == true;

    let value = daemon(root, "approval.resolve", params).await?.ok_or(STOPPED)?;

    if json {
        println!("{value}");
        return Ok(());
    }

    let text = match (approved, always, value["saved"] == true) {
        (false, ..) => format!("Denied {id}. Nothing ran."),
        (true, _, true) => format!("Approved {id}. Krabb will not ask for this again here."),

        (true, true, false) => {
            format!("Approved {id} once; this action cannot become a lasting rule.")
        }

        (true, false, false) => format!("Approved {id}."),
    };

    println!("{text}");

    Ok(())
}

/// Saves a rule while the daemon is stopped, with the same owner checks it applies.
fn allow_offline(
    root: &Path,
    place: &str,
    tool: &str,
    args: &serde_json::Value,
) -> Result<Rule, PluginError> {
    let config = crate::load_config_at(root)?;

    let rule = Rule::new(place, tool, args, Role::Owner)
        .filter(|_| may_save(&config, place, Role::Owner, tool, args))
        .ok_or("A rule needs shell_run with a command, or file_write with a path.")?;

    save(root, &rule)?;

    Ok(rule)
}

/// The waiting approvals as `id  place  tool`, each with its fact line and exact request.
fn pending(value: &serde_json::Value) -> String {
    let items = value["items"].as_array().cloned().unwrap_or_default();

    if items.is_empty() {
        return "Nothing is waiting for approval.".into();
    }

    // Piped output keeps each line whole, for whatever reads it.
    let columns = if std::io::IsTerminal::is_terminal(&std::io::stdout()) {
        usize::from(crate::terminal::columns()).saturating_sub(4)
    } else {
        usize::MAX
    };

    let lines: Vec<String> = items
        .iter()
        .map(|item| {
            let target = &item["target"];
            let tool = target["tool"].as_str().unwrap_or_default();
            let place = place(target);
            let fact = crate::dispatch::approval_text(tool, &target["args"], None);

            format!(
                "  {}  {place}  {tool}\n    {}",
                item["id"].as_str().unwrap_or_default(),
                krabb_text::prompt::outline_within(&fact, columns).replace('\n', "\n    ")
            )
        })
        .collect();

    format!(
        "Waiting for approval\n{}\nAnswer with `krabb approval approve <id>` or `deny <id>`.",
        lines.join("\n")
    )
}

/// Where a request came from, written as rules name the conversation.
fn place(target: &serde_json::Value) -> String {
    let source: Option<crate::sharing::Principal> =
        serde_json::from_value(target["source"].clone()).ok();

    match source {
        Some(source) => scope(&source, target["chat"].as_str().unwrap_or_default()),
        None => target["channel"].as_str().unwrap_or_default().to_owned(),
    }
}

/// The rules as `id  scope  tool  what`, one per line.
fn listing(rules: &[Rule]) -> String {
    let lines: Vec<String> = rules
        .iter()
        .map(|rule| {
            let what = rule.command.as_deref().or(rule.path.as_deref()).unwrap_or_default();

            format!(
                "  {}  {}  {}  {what:?}, saved by {}",
                rule.id, rule.scope, rule.tool, rule.saved_by
            )
        })
        .collect();

    format!("Saved rules\n{}", lines.join("\n"))
}

#[cfg(test)]
mod tests;
