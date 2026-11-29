use super::*;
use krabb_file::Os;

struct Fixture {
    root: PathBuf,
    legacy: PathBuf,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "krabb-migrate-{name}-{}-{}",
            std::process::id(),
            unix_seconds()
        ));

        let legacy = root.join("home/.config/krabb");

        for folder in ["data/sessions", "logs", "run", "cache", "worktrees/a"] {
            std::fs::create_dir_all(legacy.join(folder)).unwrap();
        }

        let worktree = legacy.join("worktrees/a").display().to_string();
        let index = serde_json::json!({"sessions": [{"isolated": worktree, "name": "keep me"}]});

        std::fs::write(legacy.join("config.toml"), "preset = \"standard\"\n").unwrap();
        std::fs::write(legacy.join("plugins.lock"), "lock").unwrap();
        std::fs::write(legacy.join("credentials.json"), "{}").unwrap();
        krabb_file::save(legacy.join("data/sessions/index.json"), index.to_string()).unwrap();
        std::fs::write(legacy.join("logs/today.log"), "line").unwrap();
        std::fs::write(legacy.join("run/ipc.token"), "token").unwrap();
        std::fs::write(legacy.join("cache/index.json"), "{}").unwrap();
        std::fs::write(legacy.join(".metadata.lock"), "").unwrap();

        Self { root, legacy }
    }

    fn target(&self, os: Os) -> Layout {
        let home = self.root.join("home").into_os_string();
        let temp = self.root.join("tmp").into_os_string();

        Layout::resolve(
            os,
            |name| match name {
                "HOME" | "USERPROFILE" => Some(home.clone()),
                "TMPDIR" => Some(temp.clone()),
                _ => None,
            },
            |_| true,
        )
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn moves_a_one_folder_home_into_the_linux_folders() {
    let fixture = Fixture::new("linux");
    let target = fixture.target(Os::Linux);

    let record = copy(&fixture.legacy, &target).unwrap();

    assert_eq!(record.from, fixture.legacy);
    assert!(!record.moved.contains(&"config.toml".to_owned()));
    assert!(!record.moved.contains(&"run".to_owned()));

    assert_eq!(target.config(), fixture.legacy);
    assert!(target.data().join("credentials.json").is_file());
    assert!(target.state().join("logs/today.log").is_file());
    assert!(!target.data().join("run").exists());
    assert!(!target.data().join("cache").exists());
    assert!(!sibling(target.data(), "partial").unwrap().exists());

    let index = std::fs::read_to_string(target.data().join("data/sessions/index.json")).unwrap();
    let index: Value = serde_json::from_str(&index).unwrap();

    assert_eq!(
        index["sessions"][0]["isolated"],
        target.data().join("worktrees/a").display().to_string()
    );

    assert_eq!(index["sessions"][0]["name"], "keep me");

    assert!(fixture.legacy.join("credentials.json").is_file());
    assert_eq!(load(target.data()).unwrap().unwrap().moved, record.moved);
}

#[test]
fn moves_config_into_its_own_folder_where_the_os_has_one() {
    let fixture = Fixture::new("macos");
    let target = fixture.target(Os::Macos);

    copy(&fixture.legacy, &target).unwrap();

    assert_eq!(target.config(), target.data());
    assert!(target.data().join("config.toml").is_file());
    assert!(target.data().join("plugins.lock").is_file());
    assert!(target.state().join("logs/today.log").is_file());
}

#[test]
fn an_interrupted_move_starts_again_and_never_switches_half_done() {
    let fixture = Fixture::new("interrupted");
    let target = fixture.target(Os::Linux);
    let staging = sibling(target.data(), "partial").unwrap();

    std::fs::create_dir_all(staging.join("data")).unwrap();
    std::fs::write(staging.join("data/half"), "partial").unwrap();

    copy(&fixture.legacy, &target).unwrap();

    assert!(!target.data().join("data/half").exists());
    assert!(target.data().join("credentials.json").is_file());
    assert!(!staging.exists());
}

#[test]
fn refuses_to_move_onto_an_existing_home() {
    let fixture = Fixture::new("existing");
    let target = fixture.target(Os::Linux);

    std::fs::create_dir_all(target.data()).unwrap();

    let error = copy(&fixture.legacy, &target).unwrap_err().to_string();

    assert!(error.contains("already exists"), "{error}");
}

#[test]
fn a_copy_that_differs_is_refused() {
    let fixture = Fixture::new("verify");
    let copied = fixture.root.join("copy");

    copy_tree(&fixture.legacy, &copied).unwrap();
    verify(&fixture.legacy, &copied).unwrap();

    std::fs::write(copied.join("credentials.json"), "{ }").unwrap();

    assert!(verify(&fixture.legacy, &copied).is_err());

    std::fs::write(copied.join("credentials.json"), "[]").unwrap();

    assert!(verify(&fixture.legacy, &copied).is_err());
}

#[test]
fn undo_sets_the_moved_home_aside_and_finish_keeps_linux_config() {
    let fixture = Fixture::new("undo");
    let target = fixture.target(Os::Linux);
    let record = copy(&fixture.legacy, &target).unwrap();

    let kept = back(target.data(), &record).unwrap();

    assert!(!target.data().exists());
    assert!(kept.join(RECORD).is_file());
    assert!(back(target.data(), &record).is_err());

    remove_old(&record, target.config()).unwrap();

    assert!(fixture.legacy.join("config.toml").is_file());
    assert!(fixture.legacy.join("plugins.lock").is_file());
    assert!(fixture.legacy.join(".metadata.lock").is_file());
    assert!(!fixture.legacy.join("credentials.json").exists());
    assert!(!fixture.legacy.join("run").exists());
}

#[test]
fn finish_removes_the_old_folder_where_config_moved_too() {
    let fixture = Fixture::new("finish");
    let target = fixture.target(Os::Macos);
    let record = copy(&fixture.legacy, &target).unwrap();

    remove_old(&record, target.config()).unwrap();

    assert!(!fixture.legacy.exists());
    assert!(target.data().join("config.toml").is_file());
}

#[test]
fn a_rollback_moves_back_only_to_a_point_from_before_the_move() {
    let fixture = Fixture::new("rollback");
    let target = fixture.target(Os::Linux);
    let record = copy(&fixture.legacy, &target).unwrap();

    assert_eq!(before_rollback(target.data(), record.created + 1, true, false).unwrap(), None);
    assert!(target.data().is_dir());

    let from = before_rollback(target.data(), record.created - 1, true, false).unwrap();

    assert_eq!(from.as_deref(), Some(fixture.legacy.as_path()));
    assert!(!target.data().exists());
}

#[cfg(unix)]
#[test]
fn rebase_rewrites_only_absolute_paths_inside_the_old_home() {
    let from = Path::new("/old/krabb");

    let to = Moved {
        from: from.to_path_buf(),
        layout: Layout::single(Path::new("/new/krabb"), Origin::Home),
    };

    let mut value = serde_json::json!({
        "inside": "/old/krabb/worktrees/a",
        "itself": "/old/krabb",
        "outside": "/old/krabbx/a",
        "text": "old/krabb/a",
        "list": ["/old/krabb/b", 1],
    });

    assert!(rebase_value(&mut value, &to));

    assert_eq!(value["inside"], "/new/krabb/worktrees/a");
    assert_eq!(value["itself"], "/new/krabb");
    assert_eq!(value["outside"], "/old/krabbx/a");
    assert_eq!(value["text"], "old/krabb/a");
    assert_eq!(value["list"][0], "/new/krabb/b");
}

#[test]
fn a_different_config_already_in_the_config_folder_is_kept_aside() {
    let fixture = Fixture::new("aside");
    let config = fixture.root.join("config");
    let home = fixture.root.join("home").into_os_string();
    let named = config.clone().into_os_string();

    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("config.toml"), "name = \"other\"\n").unwrap();

    let target = Layout::resolve(
        Os::Linux,
        |name| match name {
            "HOME" => Some(home.clone()),
            "KRABB_CONFIG_DIR" => Some(named.clone()),
            _ => None,
        },
        |_| true,
    );

    copy(&fixture.legacy, &target).unwrap();

    assert_eq!(
        std::fs::read_to_string(config.join("config.toml")).unwrap(),
        "preset = \"standard\"\n"
    );

    assert_eq!(
        std::fs::read_to_string(config.join("config.toml.replaced")).unwrap(),
        "name = \"other\"\n"
    );
}

#[cfg(unix)]
#[test]
fn a_read_only_folder_still_receives_its_contents() {
    let fixture = Fixture::new("readonly");
    let folder = fixture.legacy.join("data/locked");

    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("kept"), "yes").unwrap();
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o500)).unwrap();

    let target = fixture.target(Os::Linux);
    let result = copy(&fixture.legacy, &target);

    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();

    let moved = target.data().join("data/locked");

    result.unwrap();

    assert_eq!(std::fs::read_to_string(moved.join("kept")).unwrap(), "yes");

    std::fs::set_permissions(&moved, std::fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn sessions_saved_in_the_old_home_point_into_the_moved_one() {
    let fixture = Fixture::new("sessions");
    let index = fixture.legacy.join("data/sessions/index.json");
    let workspace = fixture.legacy.join("workspace");

    std::fs::remove_file(&index).unwrap();
    std::fs::create_dir_all(&workspace).unwrap();

    let mut store = crate::state::Store::load(&index).unwrap();

    store.create("main", "model").unwrap();
    store.storage("main", Some(&workspace), false).unwrap();

    drop(store);

    let target = fixture.target(Os::Linux);

    copy(&fixture.legacy, &target).unwrap();

    let moved = target.data().join("data/sessions/index.json");
    let store = crate::state::Store::load(&moved).unwrap();

    assert_eq!(store.sessions["main"].directory, Some(target.data().join("workspace")));

    // The relocated record was saved, so it no longer needs the record of the move.
    std::fs::remove_file(target.data().join(RECORD)).unwrap();

    let reloaded = crate::state::Store::load(&moved).unwrap();

    assert_eq!(reloaded.sessions["main"].directory, Some(target.data().join("workspace")));
}

#[cfg(unix)]
#[test]
fn a_home_reached_through_a_link_relocates_its_real_paths() {
    let fixture = Fixture::new("linked");
    let real = fixture.root.join("real");
    let linked = fixture.root.join("linked");

    std::fs::create_dir_all(real.join("worktrees/a")).unwrap();
    std::os::unix::fs::symlink(&real, &linked).unwrap();

    let target = fixture.root.join("target");

    std::fs::create_dir_all(target.join("worktrees/a")).unwrap();

    let moved = Moved { from: linked, layout: Layout::single(&target, Origin::Home) };
    let stored = std::fs::canonicalize(real.join("worktrees/a")).unwrap();

    assert_eq!(moved.locate(&stored), Some(target.join("worktrees/a")));

    assert_eq!(moved.locate(Path::new("/elsewhere/a")), None);
}

#[test]
fn a_move_leaves_a_marker_that_names_the_new_home_until_it_goes_back() {
    let fixture = Fixture::new("marker");
    let target = fixture.target(Os::Linux);
    let record = copy(&fixture.legacy, &target).unwrap();

    let marker = std::fs::read_to_string(fixture.legacy.join(krabb_file::MOVED)).unwrap();
    let marker: Value = serde_json::from_str(&marker).unwrap();

    assert_eq!(marker["to"], target.data().display().to_string());

    back(target.data(), &record).unwrap();

    assert!(!fixture.legacy.join(krabb_file::MOVED).exists());
}

#[test]
fn only_a_home_from_before_the_layout_moves_during_an_update() {
    let fixture = Fixture::new("older");
    let target = fixture.target(Os::Linux);

    assert!(older(&fixture.legacy, &fixture.legacy, &target));
    assert!(!older(&fixture.root.join("elsewhere"), &fixture.legacy, &target));

    std::fs::create_dir_all(target.data()).unwrap();

    assert!(!older(&fixture.legacy, &fixture.legacy, &target));

    std::fs::remove_dir_all(target.data()).unwrap();
    std::fs::remove_dir_all(fixture.legacy.join("data")).unwrap();

    assert!(!older(&fixture.legacy, &fixture.legacy, &target));
}

#[test]
fn reverting_a_move_deletes_the_copy_and_its_marker() {
    let fixture = Fixture::new("revert");
    let target = fixture.target(Os::Linux);
    let record = copy(&fixture.legacy, &target).unwrap();
    let data = target.data().to_path_buf();

    Update { data: data.clone(), record }.revert().unwrap();

    assert!(!data.exists());
    assert!(!fixture.legacy.join(krabb_file::MOVED).exists());
    assert!(fixture.legacy.join("credentials.json").is_file());
}

#[test]
fn each_rollback_sets_the_moved_home_aside_under_a_new_name() {
    let fixture = Fixture::new("aside");
    let target = fixture.target(Os::Linux);

    let first = copy(&fixture.legacy, &target).unwrap();
    let kept = back(target.data(), &first).unwrap();

    let second = copy(&fixture.legacy, &target).unwrap();
    let again = back(target.data(), &second).unwrap();

    assert_ne!(kept, again);
    assert!(kept.is_dir() && again.is_dir());
}

#[test]
fn a_moved_service_keeps_its_own_variables_and_points_its_paths_at_the_new_folders() {
    let fixture = Fixture::new("service");
    let target = fixture.target(Os::Linux);
    let old = fixture.legacy.display().to_string();
    let moved = Moved { from: fixture.legacy.clone(), layout: target.clone() };

    let environment = [
        ("KRABB_HOME", old.clone()),
        ("KRABB_CREDENTIALS", format!("{old}/credentials.json")),
        ("KRABB_OLLAMA_HOST", "http://127.0.0.1:11434".to_owned()),
        ("KRABB_CODEX_HOME", "/home/a/.codex".to_owned()),
        ("KRABB_DATA_DIR", "/stale".to_owned()),
    ]
    .map(|(name, value)| (name.to_owned(), value));

    let values = relocated(&environment, &moved, &target);

    let value =
        |name: &str| values.iter().find(|(key, _)| key == name).map(|(_, value)| value.clone());

    assert_eq!(value("KRABB_HOME"), Some(target.data().display().to_string()));

    assert_eq!(
        value("KRABB_CREDENTIALS"),
        Some(target.data().join("credentials.json").display().to_string())
    );

    assert_eq!(value("KRABB_OLLAMA_HOST").as_deref(), Some("http://127.0.0.1:11434"));
    assert_eq!(value("KRABB_CODEX_HOME").as_deref(), Some("/home/a/.codex"));
    assert_eq!(value("KRABB_DATA_DIR"), Some(target.data().display().to_string()));
    assert_eq!(value("KRABB_STATE_DIR"), Some(target.state().display().to_string()));
    assert_eq!(values.iter().filter(|(key, _)| key == "KRABB_DATA_DIR").count(), 1);
}
