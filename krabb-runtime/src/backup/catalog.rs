//! Lists, shows, and removes the backups in the backups folder.

use std::collections::BTreeMap;

use krabb_text::tree::{format_tree, format_tree_entry};

use super::*;

#[derive(clap::Args, Debug)]
pub(crate) struct ListArgs {
    #[arg(value_name = "PAGE", default_value_t = 1, help = "The page to show.")]
    pub page: usize,
    #[arg(long, value_name = "N", default_value_t = crate::CLI_LIST_PAGE_SIZE,
        help = "How many backups a page shows.")]
    pub page_size: usize,
}

#[derive(clap::Args, Debug)]
pub(crate) struct RemoveArgs {
    #[arg(value_name = "BACKUP", help = "The backup's name in the backups folder, or its path.")]
    pub backup: PathBuf,
    #[arg(short, long, help = "Delete without asking.")]
    pub yes: bool,
}

/// What a listed backup is, as `krabb backup list` reports it.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Status {
    /// Every file the manifest lists is there with its size.
    Complete,
    /// A file is missing or has another size; `krabb backup verify` names it.
    Damaged,
    /// It is being written or restored right now.
    Busy,
    /// It has no manifest Krabb can read.
    Unreadable,
}

/// One backup in the backups folder.
#[derive(Debug, Serialize)]
pub(crate) struct Listed {
    pub name: String,
    pub path: PathBuf,
    pub status: Status,
    pub created: Option<String>,
    pub version: Option<String>,
    pub bytes: u64,
    pub files: usize,
    pub sealed: bool,
    pub offline: bool,
    pub workspace: bool,
    pub media: bool,
}

/// Every backup in DATA's backups folder, newest first.
pub(crate) fn listed(data: &Path) -> Result<Vec<Listed>, Error> {
    let folder = data.join(FOLDER);

    let listing = match fs::read_dir(&folder) {
        Ok(listing) => listing,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };

    let mut backups = Vec::new();

    for entry in listing {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();

        // Lock files and anything else a person put there are not backups.
        if !entry.file_type()?.is_dir() || name.starts_with('.') {
            continue;
        }

        backups.push(describe(&folder, &name));
    }

    // Krabb's names sort by time; the manifest's time decides for any other name.
    backups.sort_by(|left, right| {
        right.created.cmp(&left.created).then_with(|| right.name.cmp(&left.name))
    });

    Ok(backups)
}

fn describe(folder: &Path, name: &str) -> Listed {
    let path = folder.join(name);

    let mut listed = Listed {
        name: name.to_owned(),
        path: path.clone(),
        status: Status::Unreadable,
        created: None,
        version: None,
        bytes: 0,
        files: 0,
        sealed: false,
        offline: false,
        workspace: false,
        media: false,
    };

    if busy(folder, name) {
        listed.status = Status::Busy;
        return listed;
    }

    let Some(manifest) = manifest(&path) else {
        return listed;
    };

    let sized = manifest.files.iter().all(|entry| {
        fs::symlink_metadata(path.join(&entry.path))
            .is_ok_and(|metadata| metadata.is_file() && metadata.len() == entry.size)
    });

    listed.status = if sized { Status::Complete } else { Status::Damaged };
    listed.created = Some(manifest.created.clone());
    listed.version = Some(manifest.version.clone());
    listed.bytes = manifest.files.iter().map(|entry| entry.size).sum();
    listed.files = manifest.files.len();
    listed.sealed = manifest.sealed;
    listed.offline = manifest.offline;
    listed.workspace = !manifest.excluded.iter().any(|part| part == "workspace");
    listed.media = !manifest.excluded.iter().any(|part| part == "media");
    listed
}

/// The manifest at PATH, read without checking the files it lists.
fn manifest(path: &Path) -> Option<Manifest> {
    let bytes = krabb_file::load(path.join(MANIFEST), MANIFEST_LIMIT).ok().flatten()?;

    serde_json::from_slice::<Manifest>(&bytes).ok().filter(|manifest| manifest.format == FORMAT)
}

/// The page of BACKUPS to show, as text and as JSON.
pub(crate) fn list(backups: &[Listed], args: &ListArgs) -> Result<(String, Value), Error> {
    if args.page_size == 0 {
        return Err("A page shows at least 1 backup.".into());
    }

    if backups.is_empty() {
        let text = "No backups yet.\nBack up this home with `krabb backup create`.".to_owned();

        return Ok((text, json!({"items": [], "page": 1, "pages": 0, "total": 0})));
    }

    let total = backups.len();
    let (start, end, pages) =
        krabb_text::listing::page_bounds(args.page, total, args.page_size, "backups")?;

    let page = &backups[start..end];

    let mut text =
        format!("Backups ({}–{end} of {total}, page {} of {pages})", start + 1, args.page);

    for (index, backup) in page.iter().enumerate() {
        let separator = if index == 0 { "\n" } else { "\n\n" };
        let label = format!("{} | {}", backup.name, status(&backup.status));

        text.push_str(separator);
        text.push_str(&format_tree_entry(&label, &details(backup), index + 1 == page.len()));
    }

    if pages > 1 && args.page < pages {
        text.push_str(&format!(
            "\n\nShow the next page with `krabb backup list {}`.",
            args.page + 1
        ));
    }

    let value = json!({"items": page, "page": args.page, "pages": pages, "total": total});

    Ok((text, value))
}

fn status(status: &Status) -> &'static str {
    match status {
        Status::Complete => "complete",
        Status::Damaged => "damaged, check it with `krabb backup verify`",
        Status::Busy => "being written or restored",
        Status::Unreadable => "unreadable",
    }
}

fn details(backup: &Listed) -> Vec<String> {
    let (Some(created), Some(version)) = (&backup.created, &backup.version) else {
        return Vec::new();
    };

    let mut parts = Vec::new();

    if backup.sealed {
        parts.push("sealed credentials");
    }

    if backup.workspace {
        parts.push("workspace");
    }

    if backup.media {
        parts.push("media");
    }

    if backup.offline {
        parts.push("plugin programs");
    }

    let includes = if parts.is_empty() {
        "Holds the configuration and state".to_owned()
    } else {
        format!("Holds the configuration, state, {}", parts.join(", "))
    };

    vec![
        format!("Made on {created} by Krabb {version}"),
        format!("{} files, {}", backup.files, bytes(backup.bytes)),
        includes,
    ]
}

/// The backup GIVEN names: a name in DATA's backups folder, or a path to one anywhere.
pub(crate) fn find(data: &Path, given: &Path) -> Result<PathBuf, Error> {
    let named = given.components().count() == 1;
    let path = if named { data.join(FOLDER).join(given) } else { given.to_path_buf() };

    if !path.join(MANIFEST).is_file() {
        return Err(format!(
            "No backup was found at {}.\nList backups with `krabb backup list`.",
            path.display()
        )
        .into());
    }

    Ok(path)
}

/// The contents of the backup at PATH as a tree with a size on each branch.
pub(crate) fn show(path: &Path) -> Result<(String, Value), Error> {
    let manifest = manifest(path).ok_or("The backup's manifest cannot be read.")?;
    let parts = parts(&manifest);
    let total = manifest.files.iter().map(|entry| entry.size).sum::<u64>();

    let heading = format!(
        "Backup {} from Krabb {}, made on {}: {} files, {}",
        path.file_name().map_or_else(
            || path.display().to_string(),
            |name| { name.to_string_lossy().into_owned() }
        ),
        manifest.version,
        manifest.created,
        manifest.files.len(),
        bytes(total)
    );

    let mut branches = Vec::new();

    for part in &parts {
        let label = match part.size {
            Some(size) => format!("{}: {}", part.name, bytes(size)),
            None => format!("{}: {}", part.name, part.note),
        };

        let details = part
            .children
            .iter()
            .map(|(name, size)| format!("{name}: {}", bytes(*size)))
            .collect::<Vec<_>>();

        branches.push((label, details));
    }

    let plugins = manifest
        .plugins
        .iter()
        .map(|plugin| json!({"id": plugin.id, "version": plugin.version, "official": plugin.official}))
        .collect::<Vec<_>>();

    let value = json!({
        "path": path,
        "created": manifest.created,
        "version": manifest.version,
        "files": manifest.files.len(),
        "bytes": total,
        "sealed": manifest.sealed,
        "offline": manifest.offline,
        "parts": parts.iter().map(|part| json!({
            "name": part.name,
            "bytes": part.size,
            "note": (!part.note.is_empty()).then_some(&part.note),
            "children": part.children.iter()
                .map(|(name, size)| json!({"name": name, "bytes": size}))
                .collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "plugins": plugins,
    });

    Ok((format!("{heading}\n{}", format_tree(&branches)), value))
}

/// One branch of a backup's tree.
struct Part {
    name: &'static str,
    /// Its size, or None when the backup does not hold it.
    size: Option<u64>,
    /// Why it is not there, or what it holds when it is not a folder.
    note: String,
    children: Vec<(String, u64)>,
}

fn parts(manifest: &Manifest) -> Vec<Part> {
    let mut config = BTreeMap::new();
    let mut state = BTreeMap::new();
    let mut programs = BTreeMap::new();
    let mut workspace = 0;
    let mut media = 0;

    for entry in &manifest.files {
        let (branch, child) = branch(&entry.path);

        let tally = match branch {
            Branch::Configuration => &mut config,
            Branch::State => &mut state,
            Branch::Plugins => &mut programs,

            Branch::Workspace => {
                workspace += entry.size;
                continue;
            }

            Branch::Media => {
                media += entry.size;
                continue;
            }
        };

        *tally.entry(child).or_insert(0) += entry.size;
    }

    let sum = |tally: &BTreeMap<String, u64>| tally.values().sum::<u64>();

    let left_out = |part: &str| manifest.excluded.iter().any(|excluded| excluded == part);

    let optional = |name, part: &str, size| Part {
        name,
        size: (!left_out(part)).then_some(size),
        note: if left_out(part) { "left out".into() } else { String::new() },
        children: Vec::new(),
    };

    let versions = manifest
        .plugins
        .iter()
        .map(|plugin| {
            let size = programs.get(&plugin.id).copied().unwrap_or_default();

            (format!("{} {}", plugin.id, plugin.version), size)
        })
        .collect::<Vec<_>>();

    let plugins = Part {
        name: "Plugins",
        size: manifest.offline.then(|| sum(&programs)),
        note: if manifest.offline {
            String::new()
        } else {
            format!("{} recorded, installed again on restore", manifest.plugins.len())
        },
        children: versions,
    };

    let credentials = Part {
        name: "Credentials",
        size: None,
        note: if manifest.sealed { "sealed".into() } else { "not included".into() },
        children: Vec::new(),
    };

    vec![
        Part {
            name: "Configuration",
            size: Some(sum(&config)),
            note: String::new(),
            children: config.into_iter().collect(),
        },
        Part {
            name: "State",
            size: Some(sum(&state)),
            note: String::new(),
            children: state.into_iter().collect(),
        },
        plugins,
        optional("Workspace", "workspace", workspace),
        optional("Media", "media", media),
        credentials,
    ]
}

enum Branch {
    Configuration,
    State,
    Plugins,
    Workspace,
    Media,
}

/// The branch a manifest PATH belongs to, and the child it counts toward.
fn branch(path: &str) -> (Branch, String) {
    if let Some(name) = path.strip_prefix("config/") {
        return (Branch::Configuration, name.to_owned());
    }

    let relative = path.strip_prefix("data/").unwrap_or(path);

    for (part, prefix) in OPTIONAL {
        if relative == *prefix || relative.starts_with(&format!("{prefix}/")) {
            let branch = if *part == "workspace" { Branch::Workspace } else { Branch::Media };

            return (branch, String::new());
        }
    }

    let mut components = relative.split('/');
    let first = components.next().unwrap_or_default();

    if first == "plugins" {
        return (Branch::Plugins, components.next().unwrap_or_default().to_owned());
    }

    // Saved state groups one level deeper, so sessions and each plugin's data stand apart.
    let child = match (first, components.next()) {
        ("data", Some(second)) => format!("data/{second}"),
        _ => first.to_owned(),
    };

    (Branch::State, child)
}

/// Deletes the backup GIVEN names after asking, refusing one outside DATA's backups folder or
/// one that is being written or restored.
pub(crate) fn remove(data: &Path, args: &RemoveArgs, json: bool) -> Result<(), Error> {
    let path = find(data, &args.backup)?;
    let folder = fs::canonicalize(data.join(FOLDER)).ok();
    let canonical = fs::canonicalize(&path)?;

    let inside = folder.as_deref().is_some_and(|folder| canonical.parent() == Some(folder));

    // Only what Krabb keeps is Krabb's to delete; a backup elsewhere is the person's own.
    if !inside || fs::symlink_metadata(&path)?.file_type().is_symlink() {
        return Err(format!(
            "{} is not in the backups folder, so Krabb does not delete it.",
            path.display()
        )
        .into());
    }

    let name = canonical.file_name().map(|name| name.to_string_lossy().into_owned());
    let name = name.ok_or("The backup has no name.")?;

    let question = format!("Delete the backup {name}? This cannot be undone.");

    if !crate::confirm_action(args.yes, json, &question)? {
        crate::print_cancelled("Removal", json);
        return Ok(());
    }

    let held = hold(data, &canonical)?;

    fs::remove_dir_all(&canonical)?;
    drop(held);
    release(data, &name);

    let text = format!("Deleted the backup {name}.");

    super::report(json, &(text, json!({"deleted": canonical})))
}

/// Whether backup NAME in FOLDER is being written or restored.
pub(crate) fn busy(folder: &Path, name: &str) -> bool {
    let lock = lock_name(name);

    // Only a backup that was ever held has a lock file, so listing creates none.
    folder.join(&lock).is_file()
        && matches!(crate::lock_at(folder, &lock), Err(error) if error.kind() == io::ErrorKind::AlreadyExists)
}

fn lock_name(name: &str) -> String {
    format!(".{name}.lock")
}

/// Holds the backup at PATH while it is written, restored, or deleted, when it sits in DATA's
/// backups folder, where removal and pruning reach; elsewhere nothing else deletes it.
pub(crate) fn hold(data: &Path, path: &Path) -> Result<Option<crate::DaemonLock>, Error> {
    let folder = data.join(FOLDER);

    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Ok(None);
    };

    let same = parent == folder
        || fs::canonicalize(parent)
            .is_ok_and(|parent| fs::canonicalize(&folder).is_ok_and(|folder| folder == parent));

    if !same {
        return Ok(None);
    }

    let name = name.to_string_lossy();

    match crate::lock_at(&folder, &lock_name(&name)) {
        Ok(lock) => Ok(Some(lock)),

        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Err(format!(
            "The backup {name} is being written or restored, so try again once that ends."
        )
        .into()),

        Err(error) => Err(error.into()),
    }
}

/// Removes the lock file of the deleted backup NAME; one still held stays until it is free.
pub(crate) fn release(data: &Path, name: &str) {
    let _ = fs::remove_file(data.join(FOLDER).join(lock_name(name)));
}
