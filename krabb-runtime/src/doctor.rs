//! Implements `krabb doctor`, which checks the home, plugins, and daemon.

use crate::*;

pub(crate) fn installed_at(root: &Path) -> Vec<String> {
    let root = root.join("plugins");

    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };

    let mut ids = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
        .collect::<Vec<_>>();

    ids.sort();
    ids
}

pub(crate) async fn doctor(
    fix: bool,
    json: bool,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    // The checks are local, so a daemon that is stopped or does not answer changes nothing.
    let runtime = runtime_at(&home()).await.ok().flatten();

    doctor_at(&home(), fix, json, runtime.as_ref())
}

pub(crate) fn doctor_healthy(
    config_present: bool,
    config_valid: Option<bool>,
    plugins_directory_present: bool,
    workspace_directory_present: bool,
    krab_instructions_present: bool,
    klaw_instructions_present: bool,
) -> bool {
    config_present
        && config_valid == Some(true)
        && plugins_directory_present
        && workspace_directory_present
        && krab_instructions_present
        && klaw_instructions_present
}

pub(crate) fn doctor_at(
    root: &Path,
    fix: bool,
    json: bool,
    runtime: Option<&Runtime>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    schema::check(root)?;

    let settled = if fix { krabbfile::recover(root, runtime.is_some())? } else { None };

    let repaired = if fix { repair(root, settled.as_ref()) } else { Ok(Vec::new()) };

    let (repairs, Inspection { value, checks, healthy, installed }) = repaired
        .and_then(|repairs| Ok((repairs, inspect(root, runtime)?)))
        .map_err(|error| match &settled {
            // Nothing else tells it any more.
            Some(settled) => format!("{}\n{error}", settled.notice()).into(),
            None => error,
        })?;

    if fix {
        if repairs.is_empty() {
            info!(healthy, "Doctor repair completed with no changes needed.");
        } else {
            info!(repair_count = repairs.len(), healthy, "Doctor applied repairs.");
        }
    } else if healthy {
        info!("Doctor check passed.");
    } else {
        warn!("Doctor check found unhealthy local state.");
    }

    if json {
        if fix {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "import": settled,
                    "repairs": repairs,
                }))?
            );
        } else {
            println!("{}", serde_json::to_string_pretty(&value)?);
        }
    } else if fix {
        if let Some(settled) = &settled {
            println!("{}", settled.notice());

            if runtime.is_some() {
                println!("Restart Krabb to use it, such as with `krabb service restart`.");
            }
        }

        if repairs.is_empty() {
            println!("No repairs were needed.\nCheck the runtime and plugins with `krabb status`.");
        } else {
            let descriptions = repairs
                .iter()
                .map(|repair| match *repair {
                    "undid_import" => "undid an import that was cut off",
                    "set_import_aside" => "set the unreadable record of an import aside",
                    "created_config" => "default configuration",
                    "created_plugins_directory" => "plugins directory",
                    "created_workspace_directory" => "workspace directory",
                    "created_krab_instructions" => "KRAB.md instructions",
                    "created_klaw_instructions" => "KLAW.md instructions",
                    _ => repair,
                })
                .map(str::to_owned)
                .collect::<Vec<_>>();

            println!("Repairs applied:\n{}", format_tree_list(&descriptions));
        }
    } else {
        println!("{}", doctor_text(root, &checks, installed, healthy));
    }

    Ok(())
}

/// The local checks `krabb doctor` reports, as its JSON document, for a diagnostic bundle.
pub(crate) fn report(
    root: &Path,
) -> Result<serde_json::Value, Box<dyn std::error::Error + Send + Sync>> {
    schema::check(root)?;

    Ok(inspect(root, None)?.value)
}

/// What the local checks found.
struct Inspection {
    value: serde_json::Value,
    checks: Checks,
    healthy: bool,
    installed: usize,
}

/// Creates the safe local state that is missing, and names it after what became of an import that
/// was cut off, which is SETTLED.
fn repair(
    root: &Path,
    settled: Option<&krabbfile::Settled>,
) -> Result<Vec<&'static str>, Box<dyn std::error::Error + Send + Sync>> {
    let config_path = crate::home::at(root, "config.toml");
    let plugins_path = root.join("plugins");
    let workspace_path = root.join("workspace");
    let krab_path = root.join("data/system/KRAB.md");
    let klaw_path = root.join("data/system/KLAW.md");
    let config_was_present = load_config_text(root)?.is_some();
    let plugins_directory_was_present = directory_present(&plugins_path);
    let workspace_directory_was_present = directory_present(&workspace_path);
    let krab_instructions_were_present = regular_file_present(&krab_path);
    let klaw_instructions_were_present = regular_file_present(&klaw_path);
    let mut repairs = Vec::new();

    match settled {
        Some(krabbfile::Settled::Undone { .. }) => repairs.push("undid_import"),
        Some(krabbfile::Settled::SetAside { .. }) => repairs.push("set_import_aside"),

        Some(krabbfile::Settled::Kept) | None => {}
    }

    init_at(root)?;

    if !config_was_present && regular_file_present(&config_path) {
        repairs.push("created_config");
    }

    if !plugins_directory_was_present && directory_present(&plugins_path) {
        repairs.push("created_plugins_directory");
    }

    if !workspace_directory_was_present && directory_present(&workspace_path) {
        repairs.push("created_workspace_directory");
    }

    if !krab_instructions_were_present && regular_file_present(&krab_path) {
        repairs.push("created_krab_instructions");
    }

    if !klaw_instructions_were_present && regular_file_present(&klaw_path) {
        repairs.push("created_klaw_instructions");
    }

    Ok(repairs)
}

/// Checks the local installation without changing it. RUNTIME is what a running daemon reports.
fn inspect(
    root: &Path,
    runtime: Option<&Runtime>,
) -> Result<Inspection, Box<dyn std::error::Error + Send + Sync>> {
    let config_path = crate::home::at(root, "config.toml");
    let plugins_path = root.join("plugins");
    let workspace_path = root.join("workspace");
    let krab_path = root.join("data/system/KRAB.md");
    let klaw_path = root.join("data/system/KLAW.md");
    let config_present = regular_file_present(&config_path);
    let plugins_directory_present = directory_present(&plugins_path);
    let workspace_directory_present = directory_present(&workspace_path);
    let krab_instructions_present = regular_file_present(&krab_path);
    let klaw_instructions_present = regular_file_present(&klaw_path);
    let mut config_valid = None;
    let mut preset = None;
    let mut sudo = None;
    let mut unranked = Vec::new();
    let mut closed = Vec::new();
    let mut grouped = Vec::new();
    let mut pending = Vec::new();
    let lock = load_lock_at(root)?;

    if config_present {
        let config: Config = load_config_at(root)?;

        // On its own line, since a line with a colon that mentions a token is redacted as a whole.
        config.validate().map_err(|error| format!("Config is invalid.\n{error}"))?;
        config_valid = Some(true);

        preset = Some(match (config.preset, crate::access::legacy(&config)) {
            // The most open preset is named with its reach, so a check never reads as routine.
            (Some(crate::access::Preset::Unrestricted), _) => {
                Some("unrestricted, so every action runs without asking, machine-wide".to_owned())
            }

            (Some(preset), _) => Some(preset.to_string()),
            (None, false) => Some("set per role, channel, or client".to_owned()),
            (None, true) => None,
        });

        if !crate::access::legacy(&config) {
            unranked = unranked_channels(&config);
        }

        closed = admission::closed(&config, &lock);
        grouped = admission::grouped(&config, &lock);

        pending =
            runtime.map(|runtime| admission::pending(&config, &lock, runtime)).unwrap_or_default();

        if crate::access::command::elevates(&config) {
            #[cfg(windows)]
            {
                sudo = Some(crate::access::elevation::status());
            }

            #[cfg(any(target_os = "linux", target_os = "macos"))]
            {
                sudo = Some(crate::access::sudo::status());
            }
        }
    }

    for (id, entry) in &lock.plugins {
        let binary =
            binary_at(id, root).ok_or_else(|| format!("Plugin binary is missing: {id}."))?;

        let manifest = root.join("plugins").join(id).join("krabb-plugin.toml");

        verify_plugin_binary(id, entry, &manifest, &binary)?;
    }

    let missing = requirement::missing(root, &lock);
    let backup = backup_check(root);

    let backups = match &backup {
        Some(Backup::None) => serde_json::json!({"status": "none"}),
        Some(Backup::Damaged(name)) => serde_json::json!({"status": "damaged", "newest": name}),
        Some(Backup::Unreadable) => serde_json::json!({"status": "unreadable"}),
        None => serde_json::json!({"status": "ok"}),
    };

    let healthy = doctor_healthy(
        config_present,
        config_valid,
        plugins_directory_present,
        workspace_directory_present,
        krab_instructions_present,
        klaw_instructions_present,
    );

    let health = if healthy {
        serde_json::json!({"status": "healthy"})
    } else {
        serde_json::json!({
            "status": "unhealthy",
            "suggestion": "krabb doctor --fix"
        })
    };

    let value = serde_json::json!({
        "config": {"present": config_present, "valid": config_valid},
        "access": {
            "preset": preset.clone().flatten(),
            "sudo": sudo.map(crate::access::sudo::Status::name),
        },
        "channels": {
            "closed": closed
                .iter()
                .map(|id| serde_json::json!({"id": id, "setting": admission::opening(id)}))
                .collect::<Vec<_>>(),
            "groups_only": grouped,
            "restart": pending,
        },
        "health": health,
        "home": root,
        "mode": if krabb_file::system() { "system" } else { "user" },
        "account": krabb_file::system().then_some(crate::system::ACCOUNT),
        "folders": crate::home::folders(root),
        "plugin_integrity": "valid",
        "plugins": {
            "directory_present": plugins_directory_present,
            "installed": lock.plugins.keys().collect::<Vec<_>>(),
            "missing_programs": missing,
        },

        "workspace": {
            "directory_present": workspace_directory_present,
            "krab_instructions_present": krab_instructions_present,
            "klaw_instructions_present": klaw_instructions_present,
        },

        "backups": backups,
        "import": krabbfile::pending(root).map(krabbfile::Pending::name),

        "protocol": {
            "major": Protocol::CURRENT.major,
            "minor": Protocol::CURRENT.minor,
        },
    });

    let checks = Checks {
        configuration: config_valid == Some(true),
        plugins: plugins_directory_present,
        workspace: workspace_directory_present,
        krab: krab_instructions_present,
        klaw: klaw_instructions_present,
        preset,
        sudo,
        unranked,
        closed,
        grouped,
        pending,
        missing,
        held: crate::autoupdate::record::held(root),
        backup,
        unfinished: krabbfile::pending(root),
    };

    let installed = lock.plugins.len();

    Ok(Inspection { value, checks, healthy, installed })
}

/// What the read-only check found in the home.
#[derive(Clone)]
struct Checks {
    configuration: bool,
    plugins: bool,
    workspace: bool,
    krab: bool,
    klaw: bool,
    /// The configured security preset: none without a configuration, and an inner none when
    /// the home keeps its behavior from before presets.
    preset: Option<Option<String>>,
    /// Whether sudo runs approved admin commands, checked only when a role has an admin level.
    sudo: Option<crate::access::sudo::Status>,
    /// Channels that name no owner, admin, or member, where every sender is a guest.
    unranked: Vec<String>,
    /// Installed channels that accept no messages, since the configuration names nobody there.
    closed: Vec<String>,
    /// Installed channels that answer in the chats they list, and no direct messages.
    grouped: Vec<String>,
    /// Channels the running daemon still opens or closes as before a change.
    pending: Vec<String>,
    /// The install help of a program each plugin needs that is not on this shell's PATH.
    missing: BTreeMap<String, String>,
    /// Why scheduled updates wait for a person, after a failed update or for new access.
    held: Option<String>,
    /// What is wrong with the home's backups, when anything is.
    backup: Option<Backup>,
    /// Whether an import was cut off and still waits to be undone.
    unfinished: Option<krabbfile::Pending>,
}

#[derive(Clone, Debug, PartialEq)]
enum Backup {
    None,
    /// The newest backup is missing files or has no readable manifest.
    Damaged(String),
    /// The backups folder could not be listed, such as for missing permission.
    Unreadable,
}

fn backup_check(root: &Path) -> Option<Backup> {
    use crate::backup::catalog::{Status, listed};

    let Ok(backups) = listed(krabb_file::Layout::of(root).data()) else {
        return Some(Backup::Unreadable);
    };

    let Some(newest) = backups.first() else {
        return Some(Backup::None);
    };

    matches!(newest.status, Status::Damaged | Status::Unreadable)
        .then(|| Backup::Damaged(newest.name.clone()))
}

/// The check as the plugin tree layout, ending with the one command to run next.
use crate::access::sudo::Status;

/// What lets approved admin commands run here, and how to add it.
#[cfg(not(windows))]
const ADMIN: &str = "sudo rule";

#[cfg(not(windows))]
const ADD: &str = "Add the sudo rule with `krabb init preset`.";

#[cfg(windows)]
const ADMIN: &str = "admin task";

#[cfg(windows)]
const ADD: &str = "Add the admin task with `krabb init preset` in an administrator terminal.";

/// Channels under a preset whose policy names nobody, so every sender gets the guest role. Those
/// that answer in groups only have a line of their own.
fn unranked_channels(config: &Config) -> Vec<String> {
    config
        .channels
        .iter()
        .filter(|(id, _)| admission::policy(&config.channels, id).is_some())
        .filter(|(_, channel)| {
            channel.owner.is_none() && channel.admin.is_empty() && channel.member.is_empty()
        })
        .filter(|(_, channel)| !admission::groups_only(channel))
        .map(|(id, _)| id.clone())
        .collect()
}

fn doctor_text(root: &Path, checks: &Checks, installed: usize, healthy: bool) -> String {
    let present = |found: bool| if found { "present" } else { "missing" };

    let configuration = if checks.configuration { "valid" } else { "missing" };

    let headline = if healthy { "is healthy" } else { "needs repair" };

    let mut parts = crate::home::folder_lines(&crate::home::folders(root));

    if krabb_file::system() {
        parts.insert(0, "Mode: system service".to_owned());
    }

    parts.extend([
        format!("Configuration: {configuration}"),
        format!("Plugins directory: {}", present(checks.plugins)),
        format!("Workspace: {}", present(checks.workspace)),
        format!("KRAB.md instructions: {}", present(checks.krab)),
        format!("KLAW.md instructions: {}", present(checks.klaw)),
        format!(
            "Plugins: {installed} installed, integrity checks passed, protocol {}.{}",
            Protocol::CURRENT.major,
            Protocol::CURRENT.minor
        ),
    ]);

    match checks.unfinished {
        Some(krabbfile::Pending::Settling) => parts.push(
            "Import: cut off and not undone, so settings and plugins may not fit together".into(),
        ),

        Some(krabbfile::Pending::Restart) => {
            parts.push("Import: cut off before Krabb restarted to use it".into());
        }

        None => {}
    }

    let programs = if checks.missing.is_empty() {
        "found".to_owned()
    } else {
        let ids = checks.missing.keys().map(String::as_str).collect::<Vec<_>>();

        format!("missing for {}", ids.join(", "))
    };

    parts.push(format!("Plugin programs: {programs}"));

    match &checks.preset {
        Some(Some(preset)) => parts.push(format!("Security preset: {preset}")),

        Some(None) => {
            parts.push("Security preset: none, so tools follow the older settings".into())
        }

        None => {}
    }

    match checks.sudo {
        Some(Status::Root) => parts.push("Admin rights: Krabb runs as root".into()),
        Some(Status::Rule) => parts.push(format!("Admin rights: {ADMIN} found")),

        Some(Status::Missing) => parts.push(format!(
            "Admin rights: no {ADMIN}, so admin commands reply with the command to run"
        )),

        None => {}
    }

    if !checks.unranked.is_empty() {
        parts.push(format!(
            "Channel roles: none set for {}, so every sender there is a guest",
            checks.unranked.join(", ")
        ));
    }

    if !checks.pending.is_empty() {
        parts.push(format!(
            "Restart needed: {}, which the running Krabb still treats as before",
            checks.pending.join(", ")
        ));
    }

    for id in checks.grouped.iter().filter(|id| !checks.pending.contains(id)) {
        parts.push(format!(
            "Groups only: {id}, where everybody in a listed group may chat and direct messages are \
             ignored until `{}`, which then shuts out everybody not listed as `member`",
            admission::opening(id)
        ));
    }

    // Each names its own setting here, since another problem may take the closing line.
    for id in checks.closed.iter().filter(|id| !checks.pending.contains(id)) {
        parts.push(format!(
            "Closed channel: {id}, which accepts no messages until `{}`",
            admission::opening(id)
        ));
    }

    if let Some(reason) = &checks.held {
        parts.push(format!("Scheduled updates: {reason}"));
    }

    let backup = match &checks.backup {
        Some(Backup::None) => Some((
            "Backups: none yet".to_owned(),
            "Back up Krabb with `krabb backup create`.".to_owned(),
        )),

        Some(Backup::Damaged(name)) => Some((
            format!("Backups: the newest, {name}, is damaged"),
            format!("Find what is wrong with `krabb backup verify {name}`."),
        )),

        Some(Backup::Unreadable) => Some((
            "Backups: the backups folder could not be read".to_owned(),
            "Check that this user can read the backups folder in the data folder.".to_owned(),
        )),

        None => None,
    };

    if let Some((line, _)) = &backup {
        parts.push(line.clone());
    }

    let settled = |ids: &[String]| ids.iter().find(|id| !checks.pending.contains(id)).cloned();
    let shut = settled(&checks.closed);
    let unnamed = checks.unranked.first().cloned().or_else(|| settled(&checks.grouped));

    let owner = match (shut, unnamed) {
        (Some(id), _) => Some(format!(
            "Open {id} to yourself with `{}`, then restart Krabb.",
            admission::opening(&id)
        )),

        (None, Some(id)) => {
            Some(format!("Name yourself the owner with `{}`.", admission::opening(&id)))
        }

        (None, None) if !checks.pending.is_empty() => {
            Some("Apply the changed settings with `krabb service restart`.".to_owned())
        }

        (None, None) => None,
    };

    let next = match checks.missing.values().next() {
        _ if checks.unfinished == Some(krabbfile::Pending::Settling) => {
            "Import the Krabbfile again, or undo it with `krabb doctor --fix`."
        }

        _ if checks.unfinished == Some(krabbfile::Pending::Restart) => {
            "Restart Krabb if it runs, such as with `krabb service restart`."
        }

        _ if !healthy => "Restore the missing local state with `krabb doctor --fix`.",
        Some(help) => help.as_str(),
        None if checks.preset == Some(None) => "Choose a security preset with `krabb init preset`.",

        None if owner.is_some() => owner.as_deref().unwrap_or_default(),

        None if checks.sudo == Some(Status::Missing) => ADD,

        None if checks.held.is_some() => "Review the waiting update with `krabb update`.",

        None if let Some((_, next)) = &backup => next.as_str(),

        None => "Check that the runtime and plugins are running with `krabb status`.",
    };

    format!("The local installation {headline}\n{}\n\n{next}", format_tree_list(&parts))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_check_reads_as_a_tree_with_one_next_action() {
        let all = Checks {
            configuration: true,
            plugins: true,
            workspace: true,
            krab: true,
            klaw: true,
            preset: Some(Some("standard".into())),
            sudo: None,
            unranked: Vec::new(),
            closed: Vec::new(),
            grouped: Vec::new(),
            pending: Vec::new(),
            missing: BTreeMap::new(),
            held: None,
            backup: None,
            unfinished: None,
        };

        let protocol = format!("{}.{}", Protocol::CURRENT.major, Protocol::CURRENT.minor);

        assert_eq!(
            doctor_text(Path::new("/home/owner/.krabb"), &all, 2, true),
            format!(
                "The local installation is healthy\n\
             ├─ Home: /home/owner/.krabb\n\
             ├─ Configuration: valid\n\
             ├─ Plugins directory: present\n\
             ├─ Workspace: present\n\
             ├─ KRAB.md instructions: present\n\
             ├─ KLAW.md instructions: present\n\
             ├─ Plugins: 2 installed, integrity checks passed, protocol {protocol}\n\
             ├─ Plugin programs: found\n\
             └─ Security preset: standard\n\
             \n\
             Check that the runtime and plugins are running with `krabb status`."
            )
        );

        let help = "Install signal-cli from https://github.com/AsamK/signal-cli#installation.";

        let lacking = Checks {
            missing: BTreeMap::from([("signal".to_owned(), help.to_owned())]),
            ..all.clone()
        };

        let text = doctor_text(Path::new("/home/owner/.krabb"), &lacking, 1, true);

        assert!(text.contains("├─ Plugin programs: missing for signal\n"), "{text}");
        assert!(text.ends_with(&format!("\n\n{help}")), "{text}");

        let older = Checks { preset: Some(None), missing: BTreeMap::new(), ..lacking };
        let text = doctor_text(Path::new("/home/owner/.krabb"), &older, 1, true);

        assert!(text.contains("└─ Security preset: none, so tools follow the older settings\n"));
        assert!(text.ends_with("\n\nChoose a security preset with `krabb init preset`."), "{text}");

        let open = Checks { unranked: vec!["telegram".into()], ..all.clone() };
        let text = doctor_text(Path::new("/home/owner/.krabb"), &open, 2, true);

        assert!(
            text.contains("Channel roles: none set for telegram, so every sender there is a guest")
        );

        let setting = "`krabb config set channels.telegram.owner=<your ID>`";

        assert!(text.ends_with(&format!("Name yourself the owner with {setting}.")), "{text}");

        let closed = Checks { closed: vec!["telegram".into()], ..all.clone() };
        let text = doctor_text(Path::new("/home/owner/.krabb"), &closed, 2, true);

        assert!(text.contains(&format!(
            "Closed channel: telegram, which accepts no messages until {setting}\n"
        )));

        assert!(
            text.ends_with(&format!(
                "Open telegram to yourself with {setting}, then restart Krabb."
            )),
            "{text}"
        );

        let ruleless = Checks { sudo: Some(Status::Missing), ..all };
        let text = doctor_text(Path::new("/home/owner/.krabb"), &ruleless, 2, true);

        assert!(text.contains(&format!(
            "└─ Admin rights: no {ADMIN}, so admin commands reply with the command to run\n"
        )));

        assert!(text.ends_with(&format!("\n\n{ADD}")), "{text}");

        let broken = Checks { workspace: false, ..older };
        let text = doctor_text(Path::new("/home/owner/.krabb"), &broken, 0, false);

        assert!(text.starts_with("The local installation needs repair\n"), "{text}");
        assert!(text.contains("├─ Workspace: missing\n"), "{text}");
        assert!(text.ends_with("\n\nRestore the missing local state with `krabb doctor --fix`."));
    }

    #[test]
    fn a_missing_or_damaged_backup_is_named_with_its_next_step() {
        let base = Checks {
            configuration: true,
            plugins: true,
            workspace: true,
            krab: true,
            klaw: true,
            preset: Some(Some("standard".into())),
            sudo: None,
            unranked: Vec::new(),
            closed: Vec::new(),
            grouped: Vec::new(),
            pending: Vec::new(),
            missing: BTreeMap::new(),
            held: None,
            backup: Some(Backup::None),
            unfinished: None,
        };

        let none = doctor_text(Path::new("/home/owner/.krabb"), &base, 0, true);

        assert!(none.contains("Backups: none yet"), "{none}");
        assert!(none.ends_with("Back up Krabb with `krabb backup create`."), "{none}");

        let damaged = Checks { backup: Some(Backup::Damaged("krabb-1".into())), ..base };
        let text = doctor_text(Path::new("/home/owner/.krabb"), &damaged, 0, true);

        assert!(text.contains("Backups: the newest, krabb-1, is damaged"), "{text}");
        assert!(text.ends_with("`krabb backup verify krabb-1`."), "{text}");
    }

    #[test]
    fn the_backup_check_reads_the_backups_folder() {
        let root = crate::tests::test_root("doctor-backups");

        assert_eq!(backup_check(&root), Some(Backup::None));
    }

    #[test]
    fn the_checks_tell_closed_and_waiting_channels_apart() {
        let root = crate::tests::test_root("doctor-channels");
        let config = crate::home::at(&root, "config.toml");

        let mut entry: Entry = serde_json::from_value(serde_json::json!({
            "source": "fixture", "revision": "", "hash": "", "version": "0.1.0",
            "protocol": Protocol::CURRENT, "capabilities": ["channel"], "permissions": [],
        }))
        .unwrap();

        let shut = Runtime {
            active: vec!["telegram".into()],
            build: Some(crate::version_label().into()),
            restart: Some(Vec::new()),
            ..Runtime::default()
        };

        init_at(&root).unwrap();

        let binary = root.join("plugins/telegram/bin").join(plugin_name("telegram"));
        let manifest = root.join("plugins/telegram/krabb-plugin.toml");

        std::fs::create_dir_all(binary.parent().unwrap()).unwrap();
        std::fs::write(&binary, "must never be executed").unwrap();

        std::fs::write(
            &manifest,
            "id = 'telegram'\nversion = '0.1.0'\nprotocol = { major = 0, minor = 1 }\n\
             capabilities = ['channel']\n",
        )
        .unwrap();

        entry.hash = digest(&manifest, &binary).unwrap();

        save_lock_at(&root, &Lock { plugins: BTreeMap::from([("telegram".into(), entry)]) })
            .unwrap();

        let look = |runtime: Option<&Runtime>| {
            let found = inspect(&root, runtime).unwrap();

            let text = doctor_text(&root, &found.checks, found.installed, true);

            (found.value["channels"].clone(), text)
        };

        let opening = admission::opening("telegram");

        for runtime in [None, Some(&shut)] {
            let (value, text) = look(runtime);

            assert_eq!(value["closed"][0]["setting"], opening);
            assert_eq!(value["restart"], serde_json::json!([]));
            assert!(text.contains(&format!("until `{opening}`")), "{text}");
        }

        // A section that only selects a provider says no more about who may write than none.
        std::fs::write(
            &config,
            "preset = \"standard\"\n[channels.telegram]\nprovider = \"openai\"\n",
        )
        .unwrap();

        let (value, text) = look(Some(&shut));

        assert_eq!(value["closed"][0]["id"], "telegram");
        assert!(text.contains(&format!("until `{opening}`")), "{text}");
        assert!(!text.contains("every sender there is a guest"), "nobody gets in: {text}");

        std::fs::write(&config, "[channels.telegram]\nallow = []\n").unwrap();

        assert_eq!(look(None).0["closed"], serde_json::json!([]), "this one is wanted");

        std::fs::write(&config, "preset = \"standard\"\n[channels.telegram]\nallow = [\"-100\"]\n")
            .unwrap();

        let (value, text) = look(None);

        assert_eq!(value["groups_only"], serde_json::json!(["telegram"]));
        assert!(text.contains("Groups only: telegram, where everybody"), "{text}");
        assert!(!text.contains("every sender there is a guest"), "one line is enough: {text}");
        assert!(text.ends_with(&format!("Name yourself the owner with `{opening}`.")), "{text}");

        let waiting = Runtime { restart: Some(vec!["telegram".into()]), ..shut };
        let (value, text) = look(Some(&waiting));

        assert_eq!(value["restart"], serde_json::json!(["telegram"]));
        assert!(text.contains("Restart needed: telegram"), "{text}");

        // The other way around: the section is gone, and the daemon still accepts messages.
        std::fs::write(&config, "").unwrap();

        let (_, text) = look(Some(&waiting));

        assert!(text.contains("Restart needed: telegram"), "{text}");
        assert!(!text.contains("accepts no messages"), "{text}");

        let _ = std::fs::remove_dir_all(root);
    }
}
