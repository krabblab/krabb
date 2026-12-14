//! Loads and saves bounded home metadata: config, lock, manifests, and plugin listings.

use super::*;

pub(crate) fn load_metadata(path: &Path, limit: u64) -> std::io::Result<Option<Vec<u8>>> {
    // Callers hold .metadata.lock across recovery and access.
    if std::fs::symlink_metadata(path).is_ok() {
        krabb_file::private(path)?;
    }

    krabb_file::load(path, limit)
}

pub(crate) fn load_config_text(root: &Path) -> Result<Option<String>, PluginError> {
    if !root.try_exists()? {
        return Ok(None);
    }

    let _lock = metadata_lock(root)?;

    load_metadata(&crate::home::at(root, "config.toml"), LOCK_LIMIT)?
        .map(String::from_utf8)
        .transpose()
        .map_err(Into::into)
}

pub(crate) fn load_config_at(root: &Path) -> Result<Config, PluginError> {
    match load_config_text(root)? {
        Some(text) => {
            let text = crate::config::moves::normalized(text);

            toml::from_str(&text).map_err(|error| -> PluginError {
                match crate::config::moves::hint(&text) {
                    Some(hint) => format!("{error}\n{hint}").into(),
                    None => error.into(),
                }
            })
        }

        None => Ok(Config::default()),
    }
}

pub(crate) fn load_lock_at(root: &Path) -> Result<Lock, Box<dyn std::error::Error + Send + Sync>> {
    if !root.try_exists()? {
        return Ok(Lock::default());
    }

    let _lock = metadata_lock(root)?;

    let Some(bytes) = load_metadata(&crate::home::at(root, "plugins.lock"), LOCK_LIMIT)? else {
        return Ok(Lock::default());
    };

    Ok(serde_json::from_slice(&bytes)?)
}

pub(crate) fn save_lock_at(
    root: &Path,
    lock: &Lock,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    std::fs::create_dir_all(root)?;

    let bytes = serde_json::to_vec_pretty(lock)?;

    if bytes.len() as u64 > LOCK_LIMIT {
        return Err("Plugin lock exceeds the size limit.".into());
    }

    secure(crate::home::at(root, "plugins.lock"), bytes)?;

    Ok(())
}

pub(crate) fn secure(path: impl AsRef<Path>, content: impl AsRef<[u8]>) -> std::io::Result<()> {
    let path = path.as_ref();

    let _lock = if matches!(
        path.file_name().and_then(|name| name.to_str()),
        Some("config.toml" | "plugins.lock")
    ) {
        let lock = metadata_lock(path.parent().unwrap_or(Path::new(".")))?;
        krabb_file::recover(path)?;
        Some(lock)
    } else {
        None
    };

    save_file(path, content)
}

pub(crate) fn list_at(
    root: &Path,
    runtime: Option<Runtime>,
    page: usize,
    json: bool,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    validate_page(page)?;

    let plugin_root = root.join("plugins");
    let mut rows = Vec::new();

    let lock = load_lock_at(root).unwrap_or_default();
    let states = status::plugin_states(root, &lock, runtime);
    let table = load_config_at(root).map(|config| config.plugins).unwrap_or_default();
    let capabilities = composition::summary(&table, &lock);

    if plugin_root.exists() {
        for entry in std::fs::read_dir(&plugin_root)? {
            let entry = entry?;
            let path = entry.path();

            if !path.is_dir() || entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }

            let id = entry.file_name().to_string_lossy().into_owned();

            let manifest = read_manifest_checked(&path)
                .map_err(|error| format!("Plugin {id} is invalid: {error}."))?;

            let binary = path.join("bin").join(plugin_name(&id)).is_file();

            rows.push(status::listed(plugin_summary(&manifest, "installed"), &states, binary));
        }
    }

    rows.sort_by(|left: &Value, right: &Value| left["id"].as_str().cmp(&right["id"].as_str()));

    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "items": rows,
                "capabilities": capabilities,
            }))?
        );
    } else if rows.is_empty() {
        println!("{NO_PLUGINS}");
    } else {
        println!("{}", format_plugin_list(&rows, page)?);

        let lines = capabilities.iter().map(composition::line).collect::<Vec<_>>();

        println!("\nCapabilities\n{}", format_tree_list(&lines));
    }

    Ok(())
}

pub(crate) fn read_manifest(root: &Path) -> Option<Manifest> {
    read_manifest_checked(root).ok()
}

pub(crate) fn read_manifest_checked(
    root: &Path,
) -> Result<Manifest, Box<dyn std::error::Error + Send + Sync>> {
    let path = root.join("krabb-plugin.toml");

    let bytes = read_bounded(&path, MANIFEST_LIMIT).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            format!("manifest not found at {}", path.display())
        } else {
            format!("could not read manifest at {}: {error}", path.display())
        }
    })?;

    let manifest: Manifest = toml::from_slice(&bytes)
        .map_err(|error| format!("manifest parse failed at {}: {error}", path.display()))?;

    manifest
        .validate()
        .map_err(|error| format!("manifest validation failed at {}: {error}", path.display()))?;

    Ok(manifest)
}

pub(crate) fn read_bounded(path: &Path, limit: u64) -> std::io::Result<Vec<u8>> {
    let metadata = std::fs::symlink_metadata(path)?;

    if metadata.file_type().is_symlink() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "File cannot be a symbolic link.",
        ));
    }

    if !metadata.is_file() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "File is not regular."));
    }

    if metadata.len() > limit {
        return Err(std::io::Error::new(
            std::io::ErrorKind::FileTooLarge,
            "File exceeds the size limit.",
        ));
    }

    let mut bytes = Vec::new();

    std::fs::File::open(path)?.take(limit.saturating_add(1)).read_to_end(&mut bytes)?;

    if bytes.len() as u64 > limit {
        return Err(std::io::Error::new(
            std::io::ErrorKind::FileTooLarge,
            "File exceeds the size limit.",
        ));
    }

    Ok(bytes)
}
