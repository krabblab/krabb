//! Exports, validates, and imports Krabbfiles.

use crate::*;

mod legacy;

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Krabbfile {
    pub(crate) version: String,
    pub(crate) config: Config,
    pub(crate) plugins: Vec<KrabbPlugin>,
}

#[derive(Debug, Deserialize, Serialize)]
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
        if self.version != KRABBFILE_VERSION {
            return Err(format!(
                "unsupported version {} (expected {})",
                self.version, KRABBFILE_VERSION
            ));
        }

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

pub(crate) fn import_krabbfile(
    args: KrabbfileImport,
    json: bool,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    import_krabbfile_at_mode(args, &home(), json)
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
pub(crate) fn import_krabbfile_at(
    args: KrabbfileImport,
    root: &Path,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    import_krabbfile_at_mode(args, root, false)
}

pub(crate) fn import_krabbfile_at_mode(
    args: KrabbfileImport,
    root: &Path,
    json: bool,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let path = input_path(args.path);

    let file = read_krabbfile(&path)?;

    validate_krabbfile_spec(&file, &path)?;

    let destination = crate::home::at(root, "config.toml");

    let previous_config = load_config_text(root)?;

    if previous_config.is_some() && !args.force {
        return Err("Configuration already exists, so use --force to replace it.".into());
    }

    if !confirm_action(args.yes, json, &format!("Import configuration from {}?", path.display()))? {
        print_cancelled("Import", json);
        return Ok(());
    }

    init_at(root)?;

    let backup = super::temp("krabb-import")?;
    // The lock sits with config, which may be apart from the plugins in data.
    let config = krabb_file::Layout::of(root).config().to_path_buf();
    let lock = ["plugins.lock".to_owned()];

    let entries =
        krabb_migrations::recovery::save(root, &backup.join("home"), &["plugins".to_owned()])
            .and_then(|home| {
                Ok((
                    home,
                    krabb_migrations::recovery::save(&config, &backup.join("config"), &lock)?,
                ))
            });

    let entries = match entries {
        Ok(entries) => entries,

        Err(error) => {
            let _ = krabb_migrations::recovery::remove(&backup);

            return Err(error.into());
        }
    };

    secure(&destination, toml::to_string_pretty(&file.config)?.as_bytes())?;

    let spinner = if !json && !file.plugins.is_empty() {
        terminal::Spinner::start("Importing configuration and plugins...")
    } else {
        None
    };

    let result = (|| -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        for plugin in &file.plugins {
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
                    yes: args.force,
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
    })();

    drop(spinner);

    let restored = match &result {
        Ok(()) => Ok(()),

        Err(_) => {
            let _lock = metadata_lock(root)?;

            krabb_migrations::recovery::restore(root, &backup.join("home"), &entries.0)?;
            krabb_migrations::recovery::restore(&config, &backup.join("config"), &entries.1)
        }
    };

    let _ = krabb_migrations::recovery::remove(&backup);

    if let Err(error) = result {
        match previous_config {
            Some(text) => secure(&destination, text.as_bytes())?,

            None => {
                let _lock = metadata_lock(root)?;
                let _ = std::fs::remove_file(&destination);
            }
        }

        if let Err(failure) = restored {
            return Err(format!(
                "{}\nThe plugins installed before the failure could not be removed: {}\nRemove \
                 them with `krabb plugin uninstall <id>`.",
                sentence(error.to_string()),
                sentence(failure.to_string())
            )
            .into());
        }

        return Err(error);
    }

    if json {
        println!(
            "{}",
            serde_json::json!({
                "action": "import",
                "path": path,
                "plugins": file.plugins.len(),
                "status": "imported"
            })
        );
    } else {
        let count = file.plugins.len();
        let noun = if count == 1 { "plugin" } else { "plugins" };

        println!(
            "Imported configuration from {} with {count} {noun}.\nLocal credentials were preserved.",
            path.display(),
        );
    }

    info!(plugins = file.plugins.len(), "Krabbfile imported.");

    Ok(())
}

pub(crate) fn read_krabbfile(
    path: &Path,
) -> Result<Krabbfile, Box<dyn std::error::Error + Send + Sync>> {
    let source = std::fs::read_to_string(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            format!(
                "Krabbfile not found at {}. Use --path <PATH> to choose a Krabbfile.",
                path.display()
            )
        } else {
            format!("Could not read Krabbfile at {}: {error}.", path.display())
        }
    })?;

    parse_krabbfile(source, path)
}

/// Reads SOURCE, the text of the Krabbfile at PATH.
pub(crate) fn parse_krabbfile(
    source: String,
    path: &Path,
) -> Result<Krabbfile, Box<dyn std::error::Error + Send + Sync>> {
    // A Krabbfile exported before a key moved still applies, as the home it came from would.
    let source = normalized(source);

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
