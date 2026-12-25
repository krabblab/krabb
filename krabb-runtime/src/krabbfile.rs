//! Exports, validates, and imports Krabbfiles.

use crate::*;

mod forgotten;
mod legacy;
mod plan;
#[cfg(test)]
mod tests;
mod undo;

use crate::access::rules::Rule;
use plan::Plan;
use undo::Undo;

pub(crate) use forgotten::{allowed_again, removed};
pub(crate) use undo::{Pending, Settled, before_command, pending, recover, restarted};

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Krabbfile {
    pub(crate) version: String,
    pub(crate) config: Config,
    pub(crate) plugins: Vec<KrabbPlugin>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct KrabbPlugin {
    pub(crate) id: String,
    pub(crate) source: String,
    pub(crate) revision: String,
    pub(crate) version: String,
    pub(crate) capabilities: Vec<String>,
}

impl Krabbfile {
    pub(crate) fn validate(&self) -> Result<(), String> {
        supported(&self.version)?;

        self.config.validate().map_err(|error| format!("configuration: {error}"))?;

        let mut ids = BTreeSet::new();

        for plugin in &self.plugins {
            if !valid(&plugin.id) {
                return Err(format!(
                    "plugin {} has an invalid ID, which must use lowercase letters, digits, or \
                    hyphens",
                    plugin.id
                ));
            }

            if plugin.source.trim().is_empty() {
                return Err(format!("plugin {} has an empty source", plugin.id));
            }

            if !ids.insert(&plugin.id) {
                return Err(format!("plugin {} is listed more than once", plugin.id));
            }
        }

        Ok(())
    }
}

pub(crate) const KRABBFILE_VERSION: &str = "0.1";

fn supported(version: &str) -> Result<(), String> {
    if version == KRABBFILE_VERSION {
        return Ok(());
    }

    Err(format!("unsupported version {version} (expected {KRABBFILE_VERSION})"))
}

pub(crate) fn export_krabbfile(
    args: KrabbfileExport,
    json: bool,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    export_krabbfile_at_mode(args, &home(), json)
}

#[cfg(test)]
pub(crate) fn export_krabbfile_at(
    args: KrabbfileExport,
    root: &Path,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    export_krabbfile_at_mode(args, root, false)
}

pub(crate) fn export_krabbfile_at_mode(
    args: KrabbfileExport,
    root: &Path,
    json: bool,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let path = krabbfile_output_path(args.destination, args.path)?;

    if path.exists() && !args.force {
        return Err(format!(
            "Krabbfile already exists at {}, so use --force to overwrite it.",
            path.display()
        )
        .into());
    }

    let config = load_config_at(root)?;

    let lock = load_lock_at(root)?;

    let mut plugins = lock
        .plugins
        .into_iter()
        .map(|(id, entry)| KrabbPlugin {
            id,
            source: entry.source,
            revision: entry.revision,
            version: entry.version,
            capabilities: entry.capabilities,
        })
        .collect::<Vec<_>>();

    plugins.sort_by(|left, right| left.id.cmp(&right.id));

    let file = Krabbfile { version: KRABBFILE_VERSION.into(), config, plugins };
    let text = toml::to_string_pretty(&file)?;

    secure(&path, text.as_bytes())?;

    if json {
        println!(
            "{}",
            serde_json::json!({
                "action": "export",
                "path": path,
                "plugins": file.plugins.len(),
                "status": "exported"
            })
        );
    } else {
        println!("Exported {}.", path.display());
    }

    info!(plugins = file.plugins.len(), "Krabbfile exported.");

    Ok(())
}

pub(crate) async fn import_krabbfile(
    args: KrabbfileImport,
    json: bool,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    import_krabbfile_at_mode(args, &home(), json).await
}

pub(crate) fn validate_krabbfile(
    args: KrabbfileValidate,
    json: bool,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let path = input_path(args.path);
    let file = read_krabbfile(&path)?;

    validate_krabbfile_spec(&file, &path)?;

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "path": path,
                "plugins": file.plugins.len(),
                "status": "valid",
                "version": file.version,
            }))?
        );
    } else {
        println!("Krabbfile at {} is valid.", path.display());
    }

    info!(plugins = file.plugins.len(), "Krabbfile validated.");

    Ok(())
}

#[cfg(test)]
pub(crate) async fn import_krabbfile_at(
    args: KrabbfileImport,
    root: &Path,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    import_krabbfile_at_mode(args, root, false).await
}

pub(crate) async fn import_krabbfile_at_mode(
    args: KrabbfileImport,
    root: &Path,
    json: bool,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let path = input_path(args.path);
    let (mut file, held) = load_krabbfile(&path)?;

    // A client keeps the token it has here, so a file that leaves it out is still complete.
    if let Ok(own) = load_config_at(root) {
        for (id, client) in &mut file.config.clients {
            if client.token.is_none() {
                client.token = own.clients.get(id).and_then(|client| client.token.clone());
            }
        }
    }

    validate_krabbfile_spec(&file, &path)?;

    let running = control_at("status", serde_json::json!({}), root).await?.is_some();
    let settled = recover(root, running)?;

    if let Some(settled) = &settled
        && !json
    {
        println!("{}", settled.notice());
    }

    let imported =
        import_settled(&path, &file, &held, args.yes, args.force, root, json, running, &settled);

    // Everybody else has read it above.
    imported.await.map_err(|error| match &settled {
        Some(settled) if json => format!("{}\n{error}", settled.notice()).into(),
        _ => error,
    })
}

/// Imports FILE from PATH, with HELD as its settings are written, once an earlier import that was
/// cut off is SETTLED.
#[allow(clippy::too_many_arguments)]
async fn import_settled(
    path: &Path,
    file: &Krabbfile,
    held: &toml_edit::Table,
    yes: bool,
    force: bool,
    root: &Path,
    json: bool,
    running: bool,
    settled: &Option<Settled>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let previous = load_config_text(root)?;
    let lock = load_lock_at(root)?;
    let gone = forgotten::load(root)?;

    let mut plan = Plan::new(file, held, previous.as_deref(), &lock, &broken(root, &lock), &gone)?;

    if plan.unchanged() {
        // A Krabb that runs since before the cut still goes by what was there then.
        let restarting = running && settled.is_some();

        if restarting {
            restart(root).await?;
            restarted(root)?;
        }

        if json {
            println!("{}", report(path, file, &plan, settled, "unchanged", restarting));
        } else {
            println!("Krabb already is as {} describes, so nothing changed.", path.display());

            for absent in &plan.absent {
                println!("{}.", absent.line());
            }

            for line in plan.left_out() {
                println!("{line}");
            }

            if restarting {
                println!("Restarted Krabb, so it uses all of it.");
            }
        }

        return Ok(());
    }

    if previous.is_some() && !force {
        return Err(format!(
            "Configuration already exists, so use --force to import into it.\n{}",
            plan.listing()
        )
        .into());
    }

    if !json {
        println!("{}", plan.listing());

        if running {
            println!("Krabb restarts afterwards to use it.");
        }
    }

    if !confirm_action(yes, json, &format!("Import configuration from {}?", path.display()))? {
        print_cancelled("Import", json);
        return Ok(());
    }

    let mut undo = Undo::begin(root, previous.clone(), file, &plan)?;

    let spinner = if !json && !plan.plugins.is_empty() {
        terminal::Spinner::start("Importing configuration and plugins...")
    } else {
        None
    };

    // The question can stay open for long, and a chat may have saved an approval meanwhile.
    let imported = match unmoved(root, previous.as_deref(), &lock) {
        Ok(()) => apply(root, file, &plan, force, &mut undo)
            .and_then(|()| settle(root, &mut plan, &mut undo))
            .and_then(|()| undo.placed()),

        Err(error) => {
            undo.abandon()?;
            return Err(error);
        }
    };

    drop(spinner);

    let restarting = running && imported.is_ok();

    let outcome = match imported {
        Ok(()) if running => restart(root).await,
        outcome => outcome,
    };

    if let Err(error) = outcome {
        let undone = undo.restore(&error.to_string())?;

        // A daemon that was never stopped still runs with the configuration that is back.
        if restarting {
            revive(root).await.map_err(|failure| {
                format!(
                    "{}\nThe import was undone, but Krabb did not start again: {}",
                    sentence(error.to_string()),
                    sentence(failure.to_string())
                )
            })?;

            restarted(root)?;
        }

        return Err(format!(
            "{}\nThe import was undone, and everything is as before.{}",
            sentence(error.to_string()),
            undone.lost()
        )
        .into());
    }

    undo.discard()?;

    if json {
        println!("{}", report(path, file, &plan, settled, "imported", running));
    } else {
        let count = file.plugins.len();
        let noun = if count == 1 { "plugin" } else { "plugins" };

        println!(
            "Imported configuration from {} with {count} {noun}.\n{}",
            path.display(),
            plan.outcome()
        );

        if running {
            println!("Restarted Krabb to use it.");
        }
    }

    info!(plugins = file.plugins.len(), "Krabbfile imported.");

    Ok(())
}

/// What an import did, or that there was nothing to do, for `--json`.
fn report(
    path: &Path,
    file: &Krabbfile,
    plan: &Plan,
    settled: &Option<Settled>,
    status: &str,
    restarted: bool,
) -> serde_json::Value {
    serde_json::json!({
        "action": "import",
        "path": path,
        "plugins": file.plugins.len(),
        "status": status,
        "changes": plan.changes,
        "plugin_changes": {
            "added": plan.installs(true),
            "replaced": plan.installs(false),
            "unnamed": plan.unnamed,
        },
        "approvals": {
            "added": plan.added,
            "forgotten": plan.forgotten,
            "ignored": plan.ignored,
            "kept": plan.kept,
            "unplaced": plan.unplaced,
        },
        "clients": {
            "kept": plan.clients,
            "changed": plan.reaching,
            "removed": plan.revoked,
        },
        "channels": {
            "closed": plan.closed,
            "groups_only": plan.grouped,
            "open": plan.open,
        },
        "missing_plugins": plan.absent,
        "recovered": settled,
        "restarted": restarted,
    })
}

/// The installed plugins of ROOT whose files are missing or not those LOCK recorded.
fn broken(root: &Path, lock: &Lock) -> BTreeSet<String> {
    let intact = |id: &str, entry: &Entry| {
        let manifest = root.join("plugins").join(id).join("krabb-plugin.toml");

        binary_at(id, root)
            .is_some_and(|binary| verify_plugin_binary(id, entry, &manifest, &binary).is_ok())
    };

    lock.plugins.iter().filter(|(id, entry)| !intact(id, entry)).map(|(id, _)| id.clone()).collect()
}

/// Refuses when the settings or plugins of ROOT are no longer TEXT and LOCK, which the import
/// was worked out and confirmed for.
fn unmoved(
    root: &Path,
    text: Option<&str>,
    lock: &Lock,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let plugins = |lock: &Lock| serde_json::to_value(lock);

    if load_config_text(root)?.as_deref() == text
        && plugins(&load_lock_at(root)?)? == plugins(lock)?
    {
        return Ok(());
    }

    Err("The configuration changed meanwhile, so nothing was imported.\nRun the import again."
        .into())
}

/// Forgets the approvals somebody saved while plugins were installed that do not fit PLAN.
fn settle(
    root: &Path,
    plan: &mut Plan,
    undo: &mut Undo,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let came = plan.came_in(&load_config_at(root)?.rules);

    if came.is_empty() {
        return Ok(());
    }

    undo.forget(&came)?;

    for rule in &came {
        crate::access::rules::forget(root, &rule.id)?;
    }

    Ok(())
}

/// Writes PLAN's configuration, then installs each plugin of FILE that is not there yet. The
/// configuration goes first because it decides what a plugin may use when it starts for its check.
fn apply(
    root: &Path,
    file: &Krabbfile,
    plan: &Plan,
    force: bool,
    undo: &mut Undo,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    init_at(root)?;

    // Before the settings, since after a cut the next import finds only what is left in them.
    undo.forget(&plan.forgotten)?;

    secure(crate::home::at(root, "config.toml"), plan.text.as_bytes())?;

    let changes = |plugin: &&KrabbPlugin| plan.plugins.iter().any(|item| item.id == plugin.id);

    for plugin in file.plugins.iter().filter(changes) {
        let official = index::parse(&plugin.source);

        let revision =
            (!plugin.revision.is_empty() && plugin.revision != "local" && official.is_none())
                .then(|| plugin.revision.clone());

        let fetched = match official {
            Some((id, None)) => index::source(id, Some(&plugin.version)),
            _ => plugin.source.clone(),
        };

        link_recorded(
            Source {
                id: plugin.id.clone(),
                source: Some(fetched),
                revision,
                version: None,
                yes: force,
            },
            false,
            root,
            official.map(|_| plugin.source.as_str()),
        )?;

        let lock = load_lock_at(root)?;

        let entry = lock
            .plugins
            .get(&plugin.id)
            .ok_or_else(|| format!("Plugin {} was not recorded after import.", plugin.id))?;

        if entry.version != plugin.version || entry.capabilities != plugin.capabilities {
            return Err(
                format!("Plugin {} metadata did not match the Krabbfile.", plugin.id).into()
            );
        }
    }

    Ok(())
}

/// Restarts the daemon that runs ROOT and waits until it answers with the new configuration.
async fn restart(root: &Path) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    restart_daemon(root).await?;
    require_tui_daemon(root, true, DAEMON_STARTUP_CHECKS).await
}

/// Brings the daemon back with the configuration of ROOT after its restart failed.
async fn revive(root: &Path) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    crate::restart::revive_daemon(root).await?;
    require_tui_daemon(root, true, DAEMON_STARTUP_CHECKS).await
}

pub(crate) fn read_krabbfile(
    path: &Path,
) -> Result<Krabbfile, Box<dyn std::error::Error + Send + Sync>> {
    parse_krabbfile(read_source(path)?, path)
}

/// The Krabbfile at PATH, and its configuration as written, which tells what it holds from what
/// it leaves out.
fn load_krabbfile(
    path: &Path,
) -> Result<(Krabbfile, toml_edit::Table), Box<dyn std::error::Error + Send + Sync>> {
    let source = read_source(path)?;
    let file = parse_krabbfile(source.clone(), path)?;
    let mut document = normalized(source).parse::<toml_edit::DocumentMut>()?;

    let held =
        document.remove("config").and_then(|config| config.into_table().ok()).unwrap_or_default();

    Ok((file, held))
}

fn read_source(path: &Path) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
    std::fs::read_to_string(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            format!(
                "Krabbfile not found at {}. Use --path <PATH> to choose a Krabbfile.",
                path.display()
            )
        } else {
            format!("Could not read Krabbfile at {}: {error}.", path.display())
        }
        .into()
    })
}

/// Reads SOURCE, the text of the Krabbfile at PATH.
pub(crate) fn parse_krabbfile(
    source: String,
    path: &Path,
) -> Result<Krabbfile, Box<dyn std::error::Error + Send + Sync>> {
    // A Krabbfile exported before a key moved still applies, as the home it came from would.
    let source = normalized(source);

    // Before the keys, since a newer format has some that mean nothing here.
    if let Ok(table) = toml::from_str::<toml::Table>(&source)
        && let Some(version) = table.get("version").and_then(toml::Value::as_str)
    {
        supported(version)
            .map_err(|error| format!("Krabbfile at {} is invalid: {error}.", path.display()))?;
    }

    toml::from_str(&source).map_err(|error: toml::de::Error| {
        let location = error.span().map(|span| toml_position(&source, span.start));
        let location = location
            .map_or_else(String::new, |(line, column)| format!(" at line {line}, column {column}"));

        format!("Krabbfile at {} is invalid{}: {}.", path.display(), location, error.message())
            .into()
    })
}

/// SOURCE with its configuration's moved keys in their new places.
fn normalized(source: String) -> String {
    let Ok(mut document) = source.parse::<toml_edit::DocumentMut>() else {
        return source;
    };

    let moved = document
        .get_mut("config")
        .and_then(toml_edit::Item::as_table_like_mut)
        .is_some_and(crate::config::moves::normalize);

    if moved { document.to_string() } else { source }
}

pub(crate) fn validate_krabbfile_spec(
    file: &Krabbfile,
    path: &Path,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    file.validate()
        .map_err(|error| format!("Krabbfile at {} is invalid: {error}", path.display()).into())
}

pub(crate) fn default_krabbfile_path() -> PathBuf {
    PathBuf::from("./Krabbfile")
}

/// PATH when one was given, otherwise the Krabbfile in the current folder.
fn input_path(path: Option<PathBuf>) -> PathBuf {
    path.unwrap_or_else(|| default_input_in(Path::new(".")))
}

/// The Krabbfile to read in DIRECTORY when the command names none.
#[allow(deprecated)]
pub(crate) fn default_input_in(directory: &Path) -> PathBuf {
    legacy::resolve(directory)
}

pub(crate) fn krabbfile_output_path(
    destination: Option<PathBuf>,
    path: Option<PathBuf>,
) -> Result<PathBuf, Box<dyn std::error::Error + Send + Sync>> {
    let path = match (destination, path) {
        (Some(_), Some(_)) => {
            return Err("Choose either a positional export path or --path, not both.".into());
        }

        (Some(path), None) | (None, Some(path)) => path,
        (None, None) => default_krabbfile_path(),
    };

    Ok(if path.is_dir() { path.join("Krabbfile") } else { path })
}
