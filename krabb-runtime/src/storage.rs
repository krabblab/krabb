use super::*;

const ATTACHMENTS: &str = "attachments";

/// Drops ownership entries for attachments that were deleted, in every workspace, so the
/// catalog stays bounded.
///
/// Pruning is housekeeping: a busy or unreadable catalog is logged and retried next time.
pub fn prune(home: &Path) {
    // The catalog covers every workspace, so any existing folder opens it.
    let pruned = krabb_file::Ownership::open(home, home)
        .and_then(|mut catalog| catalog.prune(Path::new(ATTACHMENTS)));

    match pruned {
        Ok(0) => {}
        Ok(removed) => tracing::info!(removed, "Stale attachment ownership entries pruned."),
        Err(error) => tracing::warn!(kind = ?error.kind(), "Attachment ownership pruning failed."),
    }
}

pub fn attachments(
    home: &Path,
    workspace: &Path,
    channel: &str,
    content: &[Content],
) -> Result<(), PluginError> {
    if !content.iter().any(|item| matches!(item, Content::Image { uri, .. } | Content::Audio { uri, .. } | Content::File { uri, .. } if uri.starts_with("file://"))) {
        return Ok(());
    }

    let root = std::fs::canonicalize(workspace)?;
    let mut catalog = krabb_file::Ownership::open(home, &root)?;

    catalog.prune(Path::new(ATTACHMENTS))?;

    let owner = String::from(sharing::principal(channel));

    for item in content {
        if let Content::Image { uri, .. } | Content::Audio { uri, .. } | Content::File { uri, .. } =
            item
            && let Some(path) = uri.strip_prefix("file://")
        {
            let path = std::fs::canonicalize(path)?;
            let relative = path.strip_prefix(&root)?;

            if catalog.owner(relative).is_some_and(|previous| previous != owner) {
                return Err("Attachment ownership collision.".into());
            }

            catalog.assign(relative, &owner)?;
        }
    }

    Ok(())
}

pub fn retain(home: &Path, limits: &limits::Config) -> std::io::Result<()> {
    for relative in ["logs", "logs/debug", "logs/schedules"] {
        let directory = crate::home::folder(home, relative)?;

        krabb_file::trim(&directory, limits.log_bytes(), 1_000, limits.log_age())?;
    }

    let directory = crate::home::folder(home, "cache")?;
    let month = std::time::Duration::from_secs(30 * 24 * 60 * 60);

    krabb_file::trim(&directory, 256 * 1024 * 1024, 1_000, month)
}

pub async fn maintain(home: PathBuf, limits: limits::Config, stop: Arc<Stop>) {
    let hour = std::time::Duration::from_secs(3_600);
    let mut interval = tokio::time::interval_at(tokio::time::Instant::now() + hour, hour);

    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            _ = stop.notified() => return,

            _ = interval.tick() => {}
        }

        let home = home.clone();

        let limits = limits.clone();

        let result = tokio::task::spawn_blocking(move || retain(&home, &limits)).await;

        if !matches!(result, Ok(Ok(()))) {
            warn!(
                "Diagnostic and cache retention could not complete, and it will retry next hour."
            );
        }
    }
}

pub fn assign(
    home: &Path,
    workspace: &Path,
    path: &Path,
    owner: &str,
    json: bool,
) -> Result<(), PluginError> {
    if owner != "global" {
        sharing::Principal::try_from(owner.to_owned())?;
    }

    let root = std::fs::canonicalize(workspace)?;
    let path = if path.is_absolute() { path.to_path_buf() } else { root.join(path) };

    let path = std::fs::canonicalize(path)?;
    let relative = path.strip_prefix(&root)?;

    if !path.is_file()
        || relative.components().any(|part| part.as_os_str().to_string_lossy().starts_with(".git"))
    {
        return Err("Select a content file inside the plain workspace.".into());
    }

    krabb_file::Ownership::open(home, &root)?.assign(relative, owner)?;

    if json {
        println!("{}", serde_json::json!({"path":relative,"owner":owner}));
    } else {
        println!("{} belongs to {owner}.", relative.display());
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initialization_preserves_complete_legacy_instructions_and_rejects_conflicts() {
        let home = crate::tests::test_root("legacy-instructions");

        std::fs::create_dir_all(home.join("workspace")).unwrap();

        let text = "custom instruction\n".repeat(2_000);

        std::fs::write(home.join("workspace/KRAB.md"), &text).unwrap();
        init_at(&home).unwrap();

        assert_eq!(std::fs::read_to_string(home.join("data/system/KRAB.md")).unwrap(), text);
        assert!(!home.join("workspace/KRAB.md").exists());

        init_at(&home).unwrap();
        std::fs::write(home.join("workspace/KRAB.md"), "conflict").unwrap();

        assert!(init_at(&home).is_err());
        assert_eq!(std::fs::read_to_string(home.join("data/system/KRAB.md")).unwrap(), text);
        assert_eq!(std::fs::read_to_string(home.join("workspace/KRAB.md")).unwrap(), "conflict");

        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn operator_assignments_and_attachment_ownership_stay_in_the_workspace() {
        let home = crate::tests::test_root("file-assignment");

        init_at(&home).unwrap();

        let workspace = home.join("workspace");

        std::fs::write(workspace.join("note.txt"), "notes").unwrap();
        assign(&home, &workspace, Path::new("note.txt"), "global", true).unwrap();
        assign(&home, &workspace, Path::new("note.txt"), "channels.telegram", false).unwrap();

        assert!(assign(&home, &workspace, Path::new("note.txt"), "invalid", true).is_err());
        assert!(assign(&home, &workspace, &home.join("config.toml"), "global", true).is_err());

        let content = vec![Content::File {
            uri: format!("file://{}", workspace.join("note.txt").display()),
            name: "note.txt".into(),
            mime: None,
        }];

        attachments(&home, &workspace, "telegram", &content).unwrap();

        assert!(attachments(&home, &workspace, "discord", &content).is_err());
        assert!(!workspace.join(".krabb").exists());

        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn deleted_attachments_leave_the_ownership_catalog() {
        let home = crate::tests::test_root("attachment-prune");

        init_at(&home).unwrap();

        let workspace = home.join("workspace");
        let voice = workspace.join("attachments/channels.telegram");

        std::fs::create_dir_all(&voice).unwrap();

        let audio = |name: &str| {
            let path = voice.join(name);

            std::fs::write(&path, "voice").unwrap();
            vec![Content::Audio { uri: format!("file://{}", path.display()), mime: None }]
        };

        let entries = || krabb_file::Ownership::open(&home, &workspace).unwrap().entries().count();

        for index in 0..5 {
            let name = format!("voice-{index}.ogg");

            attachments(&home, &workspace, "telegram", &audio(&name)).unwrap();
            std::fs::remove_file(voice.join(&name)).unwrap();
        }

        assert_eq!(entries(), 1);

        prune(&home);

        assert_eq!(entries(), 0);

        attachments(&home, &workspace, "telegram", &audio("kept.ogg")).unwrap();
        prune(&home);

        assert_eq!(entries(), 1);
        assert!(voice.join("kept.ogg").exists());

        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn attachments_follow_worktree_transitions_with_their_owner() {
        let home = crate::tests::test_root("attachment-transitions");

        init_at(&home).unwrap();

        let media = krabb_file::directory(&home, Path::new("data/media")).unwrap();

        std::fs::write(media.join("note.txt"), "attachment").unwrap();

        let mut store = state::Store::load(home.join("data/sessions/index.json")).unwrap();

        store.ensure("telegram-1", "fixture").unwrap();
        store.route("telegram-1", "telegram", "1", None, true).unwrap();
        store
            .push(
                "telegram-1",
                Message {
                    id: "1".into(),
                    session: "telegram-1".into(),
                    role: Role::User,
                    sender: None,
                    content: vec![Content::File {
                        uri: format!("file://{}", media.join("note.txt").display()),
                        name: "note.txt".into(),
                        mime: None,
                    }],
                },
            )
            .unwrap();

        let plain = home.join("workspace");
        let private = krabb_file::directory(&home, Path::new("worktrees/telegram-1")).unwrap();

        std::fs::write(private.join(".git"), "fixture").unwrap();

        for (root, isolated) in [(&plain, false), (&private, true), (&plain, false)] {
            store.storage("telegram-1", Some(root), isolated).unwrap();

            let content = &store.sessions["telegram-1"].messages[0].content[0];

            let Content::File { uri, .. } = content else {
                panic!("attachment lost");
            };

            let path = Path::new(uri.strip_prefix("file://").unwrap());

            let root = std::fs::canonicalize(root).unwrap();

            assert!(path.starts_with(root.join(worktree::media_path(&root, "telegram"))));
            assert_eq!(std::fs::read_to_string(path).unwrap(), "attachment");

            if !isolated {
                assert_eq!(
                    krabb_file::Ownership::open(&home, &plain)
                        .unwrap()
                        .owner(path.strip_prefix(&root).unwrap()),
                    Some("channels.telegram")
                );
            }
        }

        std::fs::remove_dir_all(home).unwrap();
    }

    /// Two conversations in the shared workspace, the first with one attachment, and its path.
    fn shared_attachment(home: &Path) -> (state::Store, PathBuf) {
        init_at(home).unwrap();

        let media = krabb_file::directory(home, Path::new("data/media")).unwrap();

        std::fs::write(media.join("note.txt"), "attachment").unwrap();

        let mut store = state::Store::load(home.join("data/sessions/index.json")).unwrap();

        let message = Message {
            id: "1".into(),
            session: "telegram-1".into(),
            role: Role::User,
            sender: None,
            content: vec![Content::File {
                uri: format!("file://{}", media.join("note.txt").display()),
                name: "note.txt".into(),
                mime: None,
            }],
        };

        store.ensure("telegram-1", "fixture").unwrap();
        store.route("telegram-1", "telegram", "1", None, true).unwrap();
        store.push("telegram-1", message).unwrap();
        store.storage("telegram-1", Some(&home.join("workspace")), false).unwrap();

        // A second conversation of the channel keeps sharing the workspace's attachments folder.
        store.ensure("telegram-2", "fixture").unwrap();
        store.route("telegram-2", "telegram", "2", None, true).unwrap();
        store.storage("telegram-2", Some(&home.join("workspace")), false).unwrap();

        let Content::File { uri, .. } = &store.sessions["telegram-1"].messages[0].content[0] else {
            panic!("attachment lost");
        };

        let path = PathBuf::from(uri.strip_prefix("file://").unwrap());

        (store, path)
    }

    fn owner(home: &Path, path: &Path) -> Option<String> {
        let workspace = std::fs::canonicalize(home.join("workspace")).unwrap();
        let catalog = krabb_file::Ownership::open(home, &workspace).unwrap();

        catalog.owner(path.strip_prefix(&workspace).unwrap()).map(str::to_owned)
    }

    #[test]
    fn removing_a_conversation_drops_its_attachment_ownership_at_once() {
        let home = crate::tests::test_root("attachment-forget");
        let (mut store, path) = shared_attachment(&home);

        assert_eq!(owner(&home, &path).as_deref(), Some("channels.telegram"));

        store.remove("telegram-1").unwrap();

        assert!(!path.exists());
        assert_eq!(owner(&home, &path), None);

        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_crash_after_the_file_went_is_repaired_by_the_start_prune() {
        let home = crate::tests::test_root("attachment-crash");
        let (_store, path) = shared_attachment(&home);

        // The process stopped after deleting the file and before forgetting its entry.
        std::fs::remove_file(&path).unwrap();

        assert!(owner(&home, &path).is_some());

        prune(&home);

        assert_eq!(owner(&home, &path), None);

        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn an_entry_that_cannot_be_dropped_yet_never_keeps_its_file() {
        let home = crate::tests::test_root("attachment-busy");
        let (mut store, path) = shared_attachment(&home);
        let workspace = std::fs::canonicalize(home.join("workspace")).unwrap();

        // Another process holds the catalog, so the entry outlives its file for now.
        let busy = krabb_file::Ownership::open(&home, &workspace).unwrap();

        store.remove("telegram-1").unwrap();
        drop(busy);

        assert!(!path.exists());
        assert!(owner(&home, &path).is_some());

        prune(&home);

        assert_eq!(owner(&home, &path), None);

        std::fs::remove_dir_all(home).unwrap();
    }

    #[tokio::test]
    async fn hourly_retention_runs_until_daemon_shutdown() {
        let home = crate::tests::test_root("hourly-retention");

        init_at(&home).unwrap();

        let file = home.join("cache/expired");

        std::fs::write(&file, "expired").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(std::time::SystemTime::UNIX_EPOCH))
            .unwrap();

        let stop = Arc::new(Stop::new());

        tokio::time::pause();

        let task =
            tokio::spawn(maintain(home.clone(), limits::Config::default(), Arc::clone(&stop)));

        tokio::task::yield_now().await;
        tokio::time::advance(std::time::Duration::from_secs(3_600)).await;
        tokio::time::resume();

        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while file.exists() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        stop.signal();
        task.await.unwrap();
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn retention_preserves_user_files() {
        let home = crate::tests::test_root("ownership");

        init_at(&home).unwrap();

        let workspace = home.join("workspace");

        std::fs::write(workspace.join("user.txt"), "keep").unwrap();

        let log = home.join("logs/old.log");

        std::fs::write(&log, "old").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&log)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(std::time::SystemTime::UNIX_EPOCH))
            .unwrap();

        retain(&home, &limits::Config::default()).unwrap();

        assert!(!log.exists());
        assert!(workspace.join("user.txt").is_file());

        let two_days = std::time::Duration::from_secs(2 * 24 * 60 * 60);
        let written = std::time::SystemTime::now() - two_days;

        std::fs::write(&log, "old").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&log)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(written))
            .unwrap();

        retain(&home, &limits::Config::default()).unwrap();

        assert!(log.exists());

        retain(&home, &limits::Config { log_days: 1, ..Default::default() }).unwrap();

        assert!(!log.exists());

        std::fs::remove_dir_all(home).unwrap();
    }
}
