use std::fs;

use super::*;

fn host_archive(version: &str) -> String {
    let (target, extension) =
        releases::target(std::env::consts::OS, std::env::consts::ARCH).unwrap();

    releases::archive("core", version, target, extension)
}

fn temp_root(name: &str) -> PathBuf {
    let root = crate::tests::test_root(&format!("upgrade-{name}"));

    fs::create_dir_all(&root).unwrap();

    root
}

fn sha(path: &Path) -> String {
    crate::digest::sha256(fs::read(path).unwrap())
}

/// Packs `files` into the release archive `name`, in the format this host's releases use.
fn package(release: &Path, name: &str, files: &[(&str, &str)]) -> String {
    let zip = name.ends_with(".zip");
    let directory = name.trim_end_matches(".tar.gz").trim_end_matches(".zip");
    let work = release.join(".work").join(directory);

    for (path, content) in files {
        let file = work.join(path);

        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, content).unwrap();
    }

    let archive = release.join(name);
    let format: &[&str] = if zip { &["--format=zip", "-cf"] } else { &["-czf"] };

    let status = std::process::Command::new("tar")
        .args(format)
        .arg(&archive)
        .arg("-C")
        .arg(release.join(".work"))
        .arg(directory)
        .status()
        .unwrap();

    assert!(status.success());

    format!("{}  {name}\n", sha(&archive))
}

const NEXT: Protocol = Protocol { major: 1, minor: 0 };

const ECHO: &str = "id = 'echo'\nversion = '0.2.0'\ncapabilities = ['tool']\n\
                    permissions = ['network']\nsecrets = ['KRABB_ECHO_KEY']\n\n\
                    [protocol]\nmajor = 1\nminor = 0\n";

/// A host release directory with its core archive and checksum list.
fn release(root: &Path, version: &str) -> PathBuf {
    let release = root.join("release");
    let exe = std::env::consts::EXE_SUFFIX;
    let core = host_archive(version);

    fs::create_dir_all(&release).unwrap();

    let sums = package(
        &release,
        &core,
        &[
            (&format!("bin/krabb{exe}"), "new krabb"),
            (&format!("bin/krabb-daemon{exe}"), "new daemon"),
        ],
    );

    fs::write(release.join("SHA256SUMS"), sums).unwrap();

    release
}

/// Publishes echo 0.1.0 (protocol 0.1) and `version` (`manifest`) to a local index and
/// registry, returning the index location.
fn publish(root: &Path, manifest: &str, version: &str) -> String {
    let registry = root.join("registry");
    let work = root.join("plugins");

    let (target, extension) =
        releases::target(std::env::consts::OS, std::env::consts::ARCH).unwrap();

    let name = format!("krabb-echo-v{version}-{target}.{extension}");
    let exe = std::env::consts::EXE_SUFFIX;

    fs::create_dir_all(&work).unwrap();

    package(
        &work,
        &name,
        &[("krabb-plugin.toml", manifest), (&format!("bin/krabb-plugin-echo{exe}"), "echo")],
    );

    let archive = work.join(&name);
    let digest = sha(&archive);
    let size = fs::metadata(&archive).unwrap().len();
    let blobs = registry.join("blobs/sha256");

    fs::create_dir_all(&blobs).unwrap();
    fs::copy(&archive, blobs.join(&digest)).unwrap();

    let index = serde_json::json!({
        "schema": 1,
        "registry": format!("file://{}", registry.display()),
        "plugins": {"echo": [
            {
                "version": "0.1.0",
                "protocol": {"major": 0, "minor": 1},
                "released": "2026-11-01",
                "artifacts": {},
            },
            {
                "version": version,
                "protocol": NEXT,
                "released": "2026-11-20",
                "permissions": ["network"],
                "artifacts": {target: {"sha256": digest, "size": size}},
            },
        ]},
    });

    fs::write(root.join("index.json"), index.to_string()).unwrap();

    format!("file://{}", root.join("index.json").display())
}

fn inspection(protocol: Option<Protocol>) -> stage::Inspection {
    stage::Inspection {
        version: "0.2.0".into(),
        schema: stage::Schema { from: 1, to: 1, steps: Vec::new() },
        protocol,
        definition: false,
    }
}

fn entry(version: &str, source: &str, linked: bool) -> Entry {
    serde_json::from_value(serde_json::json!({
        "source": source,
        "version": version,
        "protocol": {"major": 0, "minor": 1},
        "capabilities": ["tool"],
        "permissions": ["filesystem"],
        "secrets": [],
        "linked": linked,
    }))
    .unwrap()
}

#[test]
fn changes_list_additions_and_removals() {
    let before = ["network".to_owned(), "filesystem".to_owned()];

    let after = ["network".to_owned(), "memory".to_owned()];

    assert_eq!(
        change("permissions", &before, &after).as_deref(),
        Some("permissions: adds memory, removes filesystem")
    );

    assert_eq!(change("secrets", &before, &before), None);
}

#[test]
fn swaps_replace_binaries_and_sweeps_remove_leftovers() {
    let root = temp_root("swap");
    let live = root.join("krabb");
    let replacement = root.join("new");

    fs::write(&live, "old").unwrap();
    fs::write(&replacement, "new").unwrap();
    stage::swap(&live, &replacement).unwrap();

    assert_eq!(fs::read_to_string(&live).unwrap(), "new");

    fs::write(root.join(".krabb.old-1"), "running").unwrap();
    stage::sweep(&live);

    let names = fs::read_dir(&root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();

    assert_eq!(names.len(), 2, "{names:?}");
    assert!(stage::swap(&live, &root.join("missing")).is_err());
    assert_eq!(fs::read_to_string(&live).unwrap(), "new");

    stage::swap(&root.join("fresh"), &replacement).unwrap();

    assert!(stage::writable(&live).is_ok());

    let error = stage::writable(&root.join("missing/krabb")).unwrap_err();

    assert!(error.to_string().contains("cannot replace files"));

    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_branch_update_refuses_a_plugin_it_did_not_build_that_the_new_host_cannot_load() {
    let root = temp_root("stage-unbuilt");
    let home = root.join("home");
    let base = format!("file://{}", release(&root, "0.2.0").display());
    let mut lock = Lock::default();

    fs::create_dir_all(&home).unwrap();

    let mut custom = entry("0.1.0", "/src/custom", false);

    custom.protocol = Protocol { major: 9, minor: 0 };
    lock.plugins.insert("custom".into(), custom);

    let staged = stage::prepare(&home, "0.2.0", Some(&base)).unwrap();
    let error = stage::loadable(&staged, &lock, &inspection(Some(NEXT))).unwrap_err();

    assert!(error.to_string().contains("Plugin custom uses protocol 9.0"), "{error}");

    lock.plugins.get_mut("custom").unwrap().protocol = NEXT;

    stage::loadable(&staged, &lock, &inspection(Some(NEXT))).unwrap();

    drop(staged);

    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_release_update_replaces_a_plugin_a_branch_build_made() {
    let root = temp_root("stage-branch");
    let home = root.join("home");
    let base = format!("file://{}", release(&root, "0.2.0").display());
    let location = publish(&root, ECHO, "0.2.0");
    let load = || index::load_from(&home, &location);
    let mut lock = Lock::default();

    fs::create_dir_all(&home).unwrap();

    // The branch build has the published version, which would otherwise count as current. The
    // lock still names it in the retired edge form, which reads the same.
    lock.plugins.insert("echo".into(), entry("0.2.0", "edge:echo", false));

    assert_eq!(index::official(&lock.plugins["echo"]), Some(("echo", None)));

    let mut staged = stage::prepare(&home, "0.2.0", Some(&base)).unwrap();

    stage::plugins(&mut staged, &lock, &inspection(Some(NEXT)), false, &load).unwrap();

    let plan = stage::plan(&staged.dir).unwrap();

    assert_eq!(plan.plugins.len(), 1);
    assert!(!plan.plugins[0].built);

    drop(staged);

    let _ = fs::remove_dir_all(root);
}

#[test]
fn staging_verifies_the_host_and_moves_plugins_it_cannot_load() {
    let root = temp_root("stage");
    let home = root.join("home");
    let release = release(&root, "0.2.0");
    let base = format!("file://{}", release.display());
    let location = publish(&root, ECHO, "0.2.0");
    let load = || index::load_from(&home, &location);

    fs::create_dir_all(&home).unwrap();

    let mut staged = stage::prepare(&home, "0.2.0", Some(&base)).unwrap();
    let dir = staged.dir.clone();

    assert_eq!(fs::read_to_string(&staged.krabb).unwrap(), "new krabb");
    assert_eq!(fs::read_to_string(&staged.daemon).unwrap(), "new daemon");

    let mut lock = Lock::default();
    let mut tui = entry("0.1.0", "/src/tui", true);

    tui.protocol = NEXT;
    lock.plugins.insert("echo".into(), entry("0.1.0", "index:echo@0.1.0", false));
    lock.plugins.insert("tui".into(), tui);
    lock.plugins.insert("codex".into(), entry("0.1.0", "index:codex", false));
    lock.plugins.get_mut("codex").unwrap().protocol = NEXT;

    stage::plugins(&mut staged, &lock, &inspection(Some(NEXT)), false, &load).unwrap();
    stage::compatible(&staged, &inspection(Some(NEXT))).unwrap();

    assert_eq!(staged.manifests["echo"].permissions, ["network"]);

    let plan = stage::plan(&dir).unwrap();

    assert_eq!(plan.version, "0.2.0");
    assert_eq!(plan.plugins[0].id, "echo");
    assert_eq!(plan.plugins[0].sha256, sha(&dir.join(&plan.plugins[0].file)));

    let schema = stage::Schema { from: 1, to: 2, steps: vec!["move".into()] };

    let preview = preview(
        (crate::VERSION, "0.2.0"),
        &lock,
        &staged,
        &schema,
        &root.join("none.service"),
        false,
        true,
    );

    let update = format!("Update Krabb {VERSION} to 0.2.0");
    let rollback = format!("`krabb update --rollback` restores {VERSION}");

    for row in [
        update.as_str(),
        "echo: 0.1.0 → 0.2.0 (pin to 0.1.0 removed because it cannot run on 0.2.0)",
        "echo permissions: adds network, removes filesystem",
        "echo secrets: adds KRABB_ECHO_KEY",
        "tui: refreshes from its linked development build after the update",
        "codex: stays at 0.1.0 (no longer in the plugin index)",
        "home schema: 1 → 2 (1 migration)",
        "service: not installed",
        "service definition: refreshes to the current format",
        rollback.as_str(),
    ] {
        assert!(preview.text.contains(row), "{row}\n{}", preview.text);
    }

    // Only additions need a person: a removed permission never holds a scheduled update.

    assert_eq!(
        preview.widened,
        ["echo permissions: adds network", "echo secrets: adds KRABB_ECHO_KEY"]
    );

    assert_eq!(preview.value["kept"], serde_json::json!(["codex"]));

    assert_eq!(preview.value["refresh"], serde_json::json!(["tui"]));
    assert_eq!(preview.value["supported"], serde_json::json!([]));

    let state = |schema, from: &[u32]| crate::updates::state::State { schema, from: from.to_vec() };
    let mut migrating = lock.clone();

    migrating.plugins.get_mut("echo").unwrap().state = Some(state(1, &[]));
    staged.manifests.get_mut("echo").unwrap().state = Some(state(2, &[1]));
    stage::readable(&home, &mut staged, &migrating).unwrap();

    let migration = super::preview(
        (crate::VERSION, "0.2.0"),
        &migrating,
        &staged,
        &schema,
        &root.join("none.service"),
        false,
        false,
    );

    assert!(
        migration.text.contains("echo state: schema 1 → 2 when it starts"),
        "{}",
        migration.text
    );

    assert_eq!(
        migration.value["plugins"][0]["state"],
        serde_json::json!({"from": 1, "to": 2, "text": "state: schema 1 → 2 when it starts"})
    );

    migrating.plugins.get_mut("echo").unwrap().state = Some(state(3, &[]));

    let error = stage::readable(&home, &mut staged, &migrating).unwrap_err().to_string();

    assert!(error.contains("older than the installed schema 3"), "{error}");
    assert!(error.ends_with("Uninstall it with `krabb plugin uninstall echo` before updating."));

    drop(staged);

    assert!(!dir.exists());

    let mut staged = stage::prepare(&home, "0.2.0", Some(&base)).unwrap();

    lock.plugins.remove("tui");
    lock.plugins.remove("codex");
    stage::plugins(&mut staged, &lock, &inspection(Some(Protocol::CURRENT)), false, &load).unwrap();

    assert!(stage::plan(&staged.dir).unwrap().plugins.is_empty());

    drop(staged);

    fs::write(
        release.join("SHA256SUMS"),
        fs::read_to_string(release.join("SHA256SUMS")).unwrap().replacen(
            &sha(&release.join(host_archive("0.2.0"))),
            &"0".repeat(64),
            1,
        ),
    )
    .unwrap();

    let error = stage::prepare(&home, "0.2.0", Some(&base)).err().unwrap();

    assert!(error.to_string().contains("failed verification"), "{error}");
    assert!(stage::prepare(&home, "0.3.0", Some(&base)).is_err());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn staging_updates_every_official_plugin_except_pinned_ones() {
    let root = temp_root("stage-all");
    let home = root.join("home");
    let release = release(&root, "0.2.0");
    let base = format!("file://{}", release.display());
    let location = publish(&root, ECHO, "0.2.0");
    let load = || index::load_from(&home, &location);

    fs::create_dir_all(&home).unwrap();

    let current = |version: &str, source: &str| {
        let mut entry = entry(version, source, false);

        entry.protocol = NEXT;
        entry
    };

    let mut lock = Lock::default();

    lock.plugins.insert("echo".into(), current("0.1.0", "index:echo"));

    let mut staged = stage::prepare(&home, "0.2.0", Some(&base)).unwrap();

    stage::plugins(&mut staged, &lock, &inspection(Some(NEXT)), false, &load).unwrap();

    let plan = stage::plan(&staged.dir).unwrap();

    assert_eq!(plan.plugins.len(), 1);
    assert_eq!(plan.plugins[0].id, "echo");
    assert_eq!(plan.plugins[0].pin, None);

    let schema = stage::Schema { from: 1, to: 1, steps: Vec::new() };

    let shown = preview(
        (crate::VERSION, "0.2.0"),
        &lock,
        &staged,
        &schema,
        &root.join("none.service"),
        false,
        false,
    );

    assert!(shown.text.contains("echo: 0.1.0 → 0.2.0\n"), "{}", shown.text);

    drop(staged);

    for (source, version, reason) in
        [("index:echo@0.1.0", "0.1.0", "pinned to 0.1.0"), ("index:echo", "0.2.0", "current")]
    {
        lock.plugins.insert("echo".into(), current(version, source));

        let mut staged = stage::prepare(&home, "0.2.0", Some(&base)).unwrap();

        stage::plugins(&mut staged, &lock, &inspection(Some(NEXT)), false, &load).unwrap();

        let shown = preview(
            (crate::VERSION, "0.2.0"),
            &lock,
            &staged,
            &schema,
            &root.join("none.service"),
            false,
            false,
        );
        let row = format!("echo: stays at {version} ({reason})");

        assert!(stage::plan(&staged.dir).unwrap().plugins.is_empty());
        assert!(shown.text.contains(&row), "{row}\n{}", shown.text);
    }

    lock.plugins.insert("echo".into(), current("0.1.0", "index:echo@0.3.0-rc.1"));

    lock.plugins.insert("codex".into(), current("0.1.0", "index:codex"));

    let mut staged = stage::prepare(&home, "0.2.0", Some(&base)).unwrap();

    stage::plugins(&mut staged, &lock, &inspection(Some(NEXT)), false, &load).unwrap();

    let shown = preview(
        (crate::VERSION, "0.2.0"),
        &lock,
        &staged,
        &schema,
        &root.join("none.service"),
        false,
        false,
    );

    assert!(stage::plan(&staged.dir).unwrap().plugins.is_empty());
    assert!(shown.text.contains("echo: stays at 0.1.0 (pinned to 0.3.0-rc.1)"), "{}", shown.text);
    assert!(shown.text.contains("codex: stays at 0.1.0 (no longer in the plugin index)"));

    drop(staged);

    let loads = std::cell::Cell::new(0);

    let offline = || -> Result<std::sync::Arc<index::Index>, PluginError> {
        loads.set(loads.get() + 1);
        Err("The plugin index is unreachable.".into())
    };

    lock.plugins.insert("echo".into(), current("0.1.0", "index:echo"));

    let mut staged = stage::prepare(&home, "0.2.0", Some(&base)).unwrap();

    stage::plugins(&mut staged, &lock, &inspection(Some(NEXT)), false, &offline).unwrap();

    let shown = preview(
        (crate::VERSION, "0.2.0"),
        &lock,
        &staged,
        &schema,
        &root.join("none.service"),
        false,
        false,
    );

    assert!(
        shown.text.contains("echo: stays at 0.1.0 (plugin index unavailable)"),
        "{}",
        shown.text
    );

    assert!(shown.text.contains("codex: stays at 0.1.0 (plugin index unavailable)"));
    assert_eq!(loads.get(), 1);

    drop(staged);

    lock.plugins.get_mut("codex").unwrap().protocol = Protocol { major: 0, minor: 1 };

    let mut staged = stage::prepare(&home, "0.2.0", Some(&base)).unwrap();

    assert!(stage::plugins(&mut staged, &lock, &inspection(Some(NEXT)), false, &offline).is_err());

    drop(staged);
    lock.plugins.remove("codex");

    let mut revision = current("0.1.0", "index:echo");

    revision.pinned = true;
    lock.plugins.insert("echo".into(), revision);

    let mut staged = stage::prepare(&home, "0.2.0", Some(&base)).unwrap();

    stage::plugins(&mut staged, &lock, &inspection(Some(NEXT)), false, &load).unwrap();

    let shown = preview(
        (crate::VERSION, "0.2.0"),
        &lock,
        &staged,
        &schema,
        &root.join("none.service"),
        false,
        false,
    );

    assert!(stage::plan(&staged.dir).unwrap().plugins.is_empty());
    assert!(shown.text.contains("echo: stays at 0.1.0 (pinned to a revision)"));

    drop(staged);

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn refresh_lets_the_new_host_review_plugin_updates_and_reports_failures() {
    use std::os::unix::fs::PermissionsExt;

    let root = temp_root("refresh");
    let script = root.join("krabb");
    let calls = root.join("calls");

    let write = |body: &str| {
        fs::write(
            &script,
            format!("#!/bin/sh\necho \"$KRABB_HOME $*\" >> '{}'\n{body}\n", calls.display()),
        )
        .unwrap();

        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    };

    write("exit 0");

    assert!(matches!(refresh(&root, &script).await, Refresh::Done));

    assert_eq!(
        fs::read_to_string(&calls).unwrap().trim(),
        format!("{} plugin update", root.display())
    );

    write("exit 3");

    let Refresh::Failed(error) = refresh(&root, &script).await else {
        panic!("a failing plugin update must be reported");
    };

    assert!(error.contains("`krabb plugin update` exited"), "{error}");

    let _ = fs::remove_dir_all(root);
}

/// Holds a file open for writing for a moment, as a process forked during the write does.
#[cfg(target_os = "linux")]
fn held(path: &Path) -> std::thread::JoinHandle<()> {
    let writer = fs::OpenOptions::new().append(true).open(path).unwrap();

    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(100));
        drop(writer);
    })
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn every_start_of_the_new_host_waits_while_its_file_is_still_open_for_writing() {
    use std::os::unix::fs::PermissionsExt;

    let root = temp_root("start-busy");
    let script = root.join("krabb");

    fs::write(&script, "#!/bin/sh\nexit 3\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

    let writer = held(&script);
    let inspected = stage::inspect(&script, &root).err().unwrap().to_string();

    writer.join().unwrap();

    // It ran and failed by itself, which is not the error of a program that could not start.

    assert!(inspected.contains("could not run on this system"), "{inspected}");

    let writer = held(&script);
    let refreshed = refresh(&root, &script).await;

    writer.join().unwrap();

    assert!(
        matches!(&refreshed, Refresh::Failed(why) if why.contains("exited with")),
        "the new host did not start"
    );

    for json in [false, true] {
        let writer = held(&script);
        let finished = hand_over(&root, &script, &root, false, json).await.unwrap_err();

        writer.join().unwrap();

        assert_eq!(finished.to_string(), "The new version could not finish activation.");
    }

    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn recovery_points_restore_binaries_and_state_but_not_credentials() {
    let root = temp_root("snapshot");
    let home = root.join("home");
    let bin = root.join("bin");
    let service = root.join("krabb.service");
    let binaries = [bin.join("krabb"), bin.join("krabb-daemon")];

    for (path, content) in [
        (home.join("config.toml"), "model = 'old'"),
        (home.join("plugins.lock"), "{}"),
        (home.join("plugins/echo/krabb-plugin.toml"), "old"),
        (home.join("data/sessions/index.json"), "old"),
        (home.join("data/media/photo.jpg"), "photo"),
        (home.join("credentials.json"), "old secret"),
        (binaries[0].clone(), "old krabb"),
        (binaries[1].clone(), "old daemon"),
    ] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    let mut point = snapshot::create(&home, "0.1.0", "0.2.0", &binaries, None, false).unwrap();

    assert!(!snapshot::load(&home).unwrap().unwrap().accepted);
    assert!(point.home.iter().all(|entry| !entry.path.starts_with("data/media")));
    assert!(point.home.iter().all(|entry| entry.path != "credentials.json"));

    snapshot::accept(&home, &mut point).unwrap();

    assert_eq!(recovery(&home).unwrap()["accepted"], true);

    for (path, content) in [
        (home.join("config.toml"), "model = 'new'"),
        (home.join("data/sessions/index.json"), "new"),
        (home.join("data/sessions/added.json"), "new"),
        (home.join(krabb_migrations::MARKER), "{\"schema\":2}"),
        (home.join("credentials.json"), "rotated secret"),
        (binaries[0].clone(), "new krabb"),
        (binaries[1].clone(), "new daemon"),
    ] {
        fs::write(path, content).unwrap();
    }

    fs::remove_dir_all(home.join("plugins/echo")).unwrap();

    snapshot::rollback(&home, &service, true, true).await.unwrap();

    assert_eq!(fs::read_to_string(home.join("config.toml")).unwrap(), "model = 'old'");
    assert_eq!(fs::read_to_string(home.join("data/sessions/index.json")).unwrap(), "old");
    assert_eq!(fs::read_to_string(home.join("plugins/echo/krabb-plugin.toml")).unwrap(), "old");
    assert_eq!(fs::read_to_string(home.join("credentials.json")).unwrap(), "rotated secret");
    assert_eq!(fs::read_to_string(home.join("data/media/photo.jpg")).unwrap(), "photo");
    assert_eq!(fs::read_to_string(&binaries[0]).unwrap(), "old krabb");
    assert_eq!(fs::read_to_string(&binaries[1]).unwrap(), "old daemon");
    assert!(!home.join("data/sessions/added.json").exists());
    assert!(!home.join(krabb_migrations::MARKER).exists());
    assert!(snapshot::load(&home).unwrap().is_none());
    assert!(recovery(&home).is_none());

    let error = snapshot::rollback(&home, &service, true, true).await.unwrap_err();

    assert!(error.to_string().contains("nothing to roll back"));

    let missing = snapshot::create(&home, "0.1.0", "0.2.0", &[bin.join("gone/krabb")], None, false);

    assert!(missing.is_ok());

    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn rollback_keeps_grants_of_plugins_uninstalled_after_the_update() {
    let root = temp_root("revoked");
    let home = root.join("home");
    let service = root.join("krabb.service");

    let config = r#"
[[visibility]]
data = ["context"]
resources = ["global", "channels.echo"]

[channels.telegram]
worktree = "older schema"
visibility = [{ data = ["files"], resources = ["channels.echo"] }]
"#;

    fs::create_dir_all(home.join("plugins/echo")).unwrap();
    fs::write(home.join("config.toml"), config).unwrap();
    fs::write(home.join("plugins.lock"), "{}").unwrap();

    snapshot::uninstalled(&home, "echo").unwrap();

    assert!(!snapshot::store(&home).join("revoked.json").exists());

    let mut point = snapshot::create(&home, "0.1.0", "0.2.0", &[], None, false).unwrap();

    snapshot::accept(&home, &mut point).unwrap();
    snapshot::uninstalled(&home, "echo").unwrap();
    snapshot::uninstalled(&home, "echo").unwrap();

    assert_eq!(
        fs::read_to_string(snapshot::store(&home).join("revoked.json")).unwrap(),
        "[\n  \"echo\"\n]"
    );

    crate::revoke::restored(&home, "echo").unwrap();
    fs::remove_dir_all(home.join("plugins/echo")).unwrap();

    snapshot::rollback(&home, &service, true, true).await.unwrap();

    let restored = fs::read_to_string(home.join("config.toml")).unwrap();

    assert!(home.join("plugins/echo").is_dir());
    assert!(!restored.contains("channels.echo"), "{restored}");
    assert!(restored.contains("global"), "{restored}");
    assert!(restored.contains("older schema"), "{restored}");
    assert!(!snapshot::store(&home).exists());

    snapshot::create(&home, "0.1.0", "0.2.0", &[], None, false).unwrap();
    snapshot::uninstalled(&home, "echo").unwrap();
    snapshot::create(&home, "0.2.0", "0.3.0", &[], None, false).unwrap();

    assert!(!snapshot::store(&home).join("revoked.json").exists());

    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn unreadable_uninstall_records_block_rollback_but_not_uninstall() {
    let root = temp_root("revoked-invalid");
    let home = root.join("home");
    let service = root.join("krabb.service");
    let record = snapshot::store(&home).join("revoked.json");

    fs::create_dir_all(&home).unwrap();
    fs::write(home.join("config.toml"), "model = 'old'").unwrap();
    snapshot::create(&home, "0.1.0", "0.2.0", &[], None, false).unwrap();
    fs::write(home.join("config.toml"), "model = 'new'").unwrap();
    krabb_file::save(&record, b"[\"../escape\"]").unwrap();

    snapshot::uninstalled(&home, "echo").unwrap();

    let error = snapshot::rollback(&home, &service, true, true).await.unwrap_err();

    assert!(error.to_string().contains("uninstalled since the update is invalid"), "{error}");
    assert_eq!(fs::read(&record).unwrap(), b"[\"../escape\"]");

    let full = (0..256).map(|index| format!("plugin{index}")).collect::<Vec<_>>();

    krabb_file::save(&record, serde_json::to_vec(&full).unwrap()).unwrap();
    snapshot::uninstalled(&home, "echo").unwrap();
    snapshot::uninstalled(&home, "other").unwrap();

    let error = snapshot::rollback(&home, &service, true, true).await.unwrap_err();
    let recorded: Vec<String> = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();

    assert!(error.to_string().contains("Too many plugins"), "{error}");
    assert_eq!(recorded.len(), 257);
    assert_eq!(fs::read_to_string(home.join("config.toml")).unwrap(), "model = 'new'");

    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn recovery_points_wait_for_plugin_changes_and_release_them() {
    let root = temp_root("revoked-lock");
    let home = root.join("home");

    fs::create_dir_all(&home).unwrap();
    fs::write(home.join("config.toml"), "").unwrap();

    let held = crate::lock_at(&home, ".plugins.lock").unwrap();

    let busy = std::thread::spawn({
        let home = home.clone();
        move || snapshot::create(&home, "0.1.0", "0.2.0", &[], None, false).map(drop)
    });

    std::thread::sleep(std::time::Duration::from_millis(200));

    assert!(snapshot::load(&home).unwrap().is_none());

    drop(held);

    busy.join().unwrap().unwrap();
    snapshot::rollback(&home, &root.join("krabb.service"), true, true).await.unwrap();

    assert!(crate::lock_at(&home, ".plugins.lock").is_ok());

    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn rollback_restores_only_the_installed_service_definition() {
    let root = temp_root("definition");
    let home = root.join("home");
    let unit = root.join("units/krabb.service");
    let directory = snapshot::store(&home);

    fs::create_dir_all(unit.parent().unwrap()).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::write(home.join("config.toml"), "").unwrap();
    fs::write(&unit, "old unit").unwrap();

    let point = snapshot::create(&home, "0.1.0", "0.2.0", &[], Some(&unit), false).unwrap();
    let saved = point.definition.as_ref().unwrap();

    assert_eq!(saved.path, unit);
    assert!(!snapshot::put_back(&directory, saved, &unit).unwrap());

    fs::write(&unit, "new unit").unwrap();

    assert!(snapshot::put_back(&directory, saved, &unit).unwrap());
    assert_eq!(fs::read_to_string(&unit).unwrap(), "old unit");

    let elsewhere = root.join("units/other.service");

    fs::write(&unit, "new unit").unwrap();

    assert!(!snapshot::put_back(&directory, saved, &elsewhere).unwrap());
    assert!(!elsewhere.exists());
    assert_eq!(fs::read_to_string(&unit).unwrap(), "new unit");

    let mut tampered = serde_json::to_value(&point).unwrap();

    tampered["definition"]["entries"][0]["path"] = "../escape".into();

    let tampered = serde_json::from_value::<snapshot::Point>(tampered).unwrap();
    let error = snapshot::restore(&home, &tampered, &unit, true).await.unwrap_err();

    assert!(error.to_string().contains("did not save"), "{error}");
    assert_eq!(fs::read_to_string(&unit).unwrap(), "new unit");

    let legacy = serde_json::json!({
        "from": "0.1.0", "to": "0.2.0", "created": 1, "accepted": false, "service": false,
        "binaries": [], "home": [],
    });

    assert!(serde_json::from_value::<snapshot::Point>(legacy).unwrap().definition.is_none());

    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn detached_plugins_carry_across_the_restart_and_missing_ones_are_reported() {
    let root = temp_root("carry");

    fs::create_dir_all(root.join("updates")).unwrap();

    finish::carry(&root, &[]).unwrap();

    assert!(root.join(DETACHED).exists());
    assert!(carried(&root).is_empty());
    assert!(!root.join(DETACHED).exists());

    finish::carry(&root, &["telegram".into(), "../escape".into()]).unwrap();

    assert_eq!(carried(&root), ["telegram".to_owned()].into_iter().collect());
    assert!(!root.join(DETACHED).exists());

    finish::carry(&root, &["telegram".into()]).unwrap();
    finish::carry(&root, &[]).unwrap();

    assert!(carried(&root).is_empty());

    let attached = ["echo".to_owned(), "tui".to_owned()];

    assert_eq!(finish::missing(&attached, &["tui".into()]), ["echo"]);
    assert!(finish::missing(&attached, &attached).is_empty());

    finish::carry(&root, &["telegram".into()]).unwrap();
    fs::write(root.join("config.toml"), "").unwrap();

    let point = snapshot::create(&root, "0.1.0", "0.2.0", &[], None, false).unwrap();

    snapshot::restore(&root, &point, &root.join("none.service"), true).await.unwrap();

    assert!(!root.join(DETACHED).exists());

    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn finishing_requires_the_staged_version() {
    let root = temp_root("finish");
    let dir = root.join("stage");

    fs::create_dir_all(&dir).unwrap();

    krabb_file::save(
        dir.join(stage::PLAN),
        serde_json::to_vec(&serde_json::json!({"version": "9.9.9", "plugins": []})).unwrap(),
    )
    .unwrap();

    let error = finish::run(&root, &dir, false, true).await.unwrap_err();

    assert!(error.to_string().contains("staged update is for 9.9.9"));
    assert!(finish::run(&root, &root.join("missing"), false, true).await.is_err());

    krabb_file::save(
        dir.join(stage::PLAN),
        serde_json::to_vec(&serde_json::json!({"version": VERSION, "plugins": []})).unwrap(),
    )
    .unwrap();

    finish::run(&root, &dir, false, true).await.unwrap();

    assert_eq!(krabb_migrations::version(&root).unwrap(), schema::plan(&root).unwrap().to);

    let _ = fs::remove_dir_all(root);
}

#[test]
fn update_options_parse_versions_and_rollback() {
    let parse = |args: &[&str]| crate::Cli::try_parse_from(args).map(|cli| cli.command);

    assert!(matches!(
        parse(&["krabb", "update", "0.2.0", "-y"]).unwrap(),
        crate::Command::Update(Options { version: Some(version), yes: true, .. }) if version == "0.2.0"
    ));

    assert!(matches!(
        parse(&["krabb", "update", "--rollback"]).unwrap(),
        crate::Command::Update(Options { rollback: true, version: None, .. })
    ));

    assert!(parse(&["krabb", "update", "0.2.0", "--rollback"]).is_err());
    assert!(parse(&["krabb", "update", "--start"]).is_err());

    assert!(matches!(
        parse(&["krabb", "update", "--snooze", "3d"]).unwrap(),
        crate::Command::Update(Options { snooze: Some(_), .. })
    ));

    // The schedule's own run is always confirmed ahead and never names a version.

    assert!(parse(&["krabb", "update", "--scheduled"]).is_err());
    assert!(parse(&["krabb", "update", "0.2.0", "--yes", "--scheduled"]).is_err());
    assert!(parse(&["krabb", "update", "--check", "--yes"]).is_err());
    assert!(parse(&["krabb", "update", "--pause", "--resume"]).is_err());

    // `/update` starts one confirmed version for one conversation, with the access it approved.

    let requested = ["krabb", "update", "0.2.0", "--yes", "--requested=telegram-7", "--accept=ab"];

    assert!(matches!(
        parse(&requested).unwrap(),
        crate::Command::Update(Options { requested: Some(session), accept: Some(_), .. })
            if session == "telegram-7"
    ));

    assert!(parse(&["krabb", "update", "--yes", "--requested=a", "--accept=ab"]).is_err());
    assert!(parse(&["krabb", "update", "0.2.0", "--requested=a", "--accept=ab"]).is_err());
    assert!(parse(&["krabb", "update", "0.2.0", "--yes", "--requested=a"]).is_err());
    assert!(parse(&["krabb", "update", "0.2.0", "--yes", "--accept=ab"]).is_err());
}

#[test]
fn update_access_digests_change_with_any_new_access() {
    let shown = vec!["echo permissions: adds network".to_owned()];
    let more = vec![shown[0].clone(), "echo secrets: adds TOKEN".to_owned()];

    assert_eq!(super::access_digest(&shown), super::access_digest(&shown.clone()));
    assert_ne!(super::access_digest(&shown), super::access_digest(&more));
    assert_ne!(super::access_digest(&[]), super::access_digest(&shown));
}

#[test]
fn interrupted_downloads_and_incompatible_plugins_never_reach_the_installation() {
    let root = temp_root("reject");
    let home = root.join("home");
    let release = release(&root, "0.2.0");
    let base = format!("file://{}", release.display());

    fs::create_dir_all(&home).unwrap();

    let mut lock = Lock::default();

    lock.plugins.insert("echo".into(), entry("0.1.0", "index:echo", false));

    let location = publish(&root, ECHO, "0.2.0");
    let load = || index::load_from(&home, &location);
    let blobs = root.join("registry/blobs/sha256");
    let blob = fs::read_dir(&blobs).unwrap().next().unwrap().unwrap().path();
    let complete = fs::read(&blob).unwrap();

    fs::write(&blob, &complete[..complete.len() / 2]).unwrap();

    let mut staged = stage::prepare(&home, "0.2.0", Some(&base)).unwrap();

    let error =
        stage::plugins(&mut staged, &lock, &inspection(Some(NEXT)), false, &load).unwrap_err();

    assert!(error.to_string().contains("failed verification"), "{error}");

    drop(staged);

    assert!(!home.join("updates/v0.2.0").exists());

    let mut staged = stage::prepare(&home, "0.2.0", Some(&base)).unwrap();

    let error = stage::plugins(
        &mut staged,
        &lock,
        &inspection(Some(Protocol { major: 2, minor: 0 })),
        false,
        &load,
    )
    .unwrap_err();

    assert!(error.to_string().contains("cannot load the installed echo plugin"), "{error}");

    assert!(error.to_string().ends_with(
        "The installation was not changed.\nUninstall it with `krabb plugin uninstall echo` before \
         updating."
    ));

    let mut linked = Lock::default();

    linked.plugins.insert("tui".into(), entry("0.1.0", "/src/tui", true));

    let error =
        stage::plugins(&mut staged, &linked, &inspection(Some(NEXT)), false, &load).unwrap_err();

    assert!(error.to_string().contains("Plugin tui uses protocol 0.1, which Krabb 0.2.0"));

    drop(staged);
    fs::remove_dir_all(root.join("registry")).unwrap();

    let location = publish(&root, &ECHO.replace("major = 1", "major = 9"), "0.2.0");
    let load = || index::load_from(&home, &location);
    let mut staged = stage::prepare(&home, "0.2.0", Some(&base)).unwrap();

    stage::plugins(&mut staged, &lock, &inspection(Some(NEXT)), false, &load).unwrap();

    let error = stage::compatible(&staged, &inspection(Some(NEXT))).unwrap_err();

    assert!(
        error.to_string().contains("Plugin echo 0.2.0 uses protocol 9.0, which Krabb 0.2.0"),
        "{error}"
    );

    assert!(stage::compatible(&staged, &inspection(None)).is_ok());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn staging_for_a_pre_release_host_follows_plugin_pre_releases_without_a_pin() {
    let root = temp_root("stage-prerelease-host");
    let home = root.join("home");
    let base = format!("file://{}", release(&root, "0.2.0-rc.1").display());
    let location = publish(&root, ECHO, "0.2.0-rc.1");
    let load = || index::load_from(&home, &location);
    let mut lock = Lock::default();

    fs::create_dir_all(&home).unwrap();
    lock.plugins.insert("echo".into(), entry("0.1.0", "index:echo", false));

    let target = stage::Inspection { version: "0.2.0-rc.1".into(), ..inspection(Some(NEXT)) };
    let mut staged = stage::prepare(&home, "0.2.0-rc.1", Some(&base)).unwrap();

    stage::plugins(&mut staged, &lock, &target, true, &load).unwrap();

    let plan = stage::plan(&staged.dir).unwrap();

    assert!(plan.plugins[0].file.contains("-v0.2.0-rc.1-"));
    assert_eq!(plan.plugins[0].pin, None);

    drop(staged);

    let _ = fs::remove_dir_all(root);
}

#[test]
fn staging_keeps_pre_release_pins_on_pre_releases() {
    let root = temp_root("stage-unstable");
    let home = root.join("home");
    let base = format!("file://{}", release(&root, "0.2.0").display());
    let location = publish(&root, ECHO, "0.2.0-rc.1");
    let load = || index::load_from(&home, &location);
    let mut lock = Lock::default();

    fs::create_dir_all(&home).unwrap();
    lock.plugins.insert("echo".into(), entry("0.1.0", "index:echo", false));

    let mut staged = stage::prepare(&home, "0.2.0", Some(&base)).unwrap();

    let error =
        stage::plugins(&mut staged, &lock, &inspection(Some(NEXT)), false, &load).unwrap_err();

    assert!(error.to_string().contains("No stable release of plugin echo"), "{error}");

    drop(staged);

    // The unstable channel takes plugin release candidates even onto a stable Krabb.
    let mut staged = stage::prepare(&home, "0.2.0", Some(&base)).unwrap();

    stage::plugins(&mut staged, &lock, &inspection(Some(NEXT)), true, &load).unwrap();

    assert!(stage::plan(&staged.dir).unwrap().plugins[0].file.contains("-v0.2.0-rc.1-"));

    drop(staged);
    lock.plugins.insert("echo".into(), entry("0.1.0-rc.1", "index:echo@0.1.0-rc.1", false));

    let mut staged = stage::prepare(&home, "0.2.0", Some(&base)).unwrap();

    stage::plugins(&mut staged, &lock, &inspection(Some(NEXT)), false, &load).unwrap();

    let plan = stage::plan(&staged.dir).unwrap();

    assert!(plan.plugins[0].file.contains("-v0.2.0-rc.1-"));
    assert_eq!(plan.plugins[0].pin.as_deref(), Some("0.2.0-rc.1"));

    let schema = stage::Schema { from: 1, to: 1, steps: Vec::new() };
    let service = root.join("none.service");

    let text =
        preview((crate::VERSION, "0.2.0"), &lock, &staged, &schema, &service, false, false).text;

    assert!(text.contains("echo: 0.1.0-rc.1 → 0.2.0 (pinned to pre-release 0.2.0-rc.1)"), "{text}");

    drop(staged);
    fs::remove_dir_all(root.join("registry")).unwrap();

    let location = publish(&root, ECHO, "0.2.0");
    let load = || index::load_from(&home, &location);
    let mut staged = stage::prepare(&home, "0.2.0", Some(&base)).unwrap();

    stage::plugins(&mut staged, &lock, &inspection(Some(NEXT)), false, &load).unwrap();

    assert_eq!(stage::plan(&staged.dir).unwrap().plugins[0].pin, None);

    let text =
        preview((crate::VERSION, "0.2.0"), &lock, &staged, &schema, &service, false, false).text;

    assert!(
        text.contains("(pre-release pin to 0.1.0-rc.1 replaced by the stable release)"),
        "{text}"
    );

    drop(staged);

    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn failed_activation_restores_the_previous_installation() {
    let root = temp_root("activation");
    let home = root.join("home");
    let bin = root.join("bin");
    let binaries = [bin.join("krabb"), bin.join("krabb-daemon")];

    for (path, content) in [
        (home.join("config.toml"), "model = 'old'"),
        (home.join("plugins.lock"), "{}"),
        (binaries[0].clone(), "old krabb"),
        (binaries[1].clone(), "old daemon"),
    ] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    let point = snapshot::create(&home, "0.1.0", "0.2.0", &binaries, None, false).unwrap();

    for (path, content) in [
        (home.join("config.toml"), "model = 'half migrated'"),
        (home.join(krabb_migrations::JOURNAL), "{}"),
        (binaries[0].clone(), "new krabb"),
        (binaries[1].clone(), "new daemon"),
    ] {
        fs::write(path, content).unwrap();
    }

    snapshot::restore(&home, &point, &root.join("none.service"), true).await.unwrap();

    assert_eq!(fs::read_to_string(home.join("config.toml")).unwrap(), "model = 'old'");
    assert_eq!(fs::read_to_string(&binaries[0]).unwrap(), "old krabb");
    assert_eq!(fs::read_to_string(&binaries[1]).unwrap(), "old daemon");
    assert!(!home.join(krabb_migrations::JOURNAL).exists());
    assert!(snapshot::load(&home).unwrap().is_none());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_json_host_error_folds_into_one_error_and_keeps_warnings() {
    let pretty =
        "Plugins not loaded after the update: echo.\n{\n  \"error\": \"Migration failed.\"\n}\n";

    assert_eq!(
        reported(pretty),
        ("Plugins not loaded after the update: echo.\n", Some("Migration failed.".into()))
    );

    assert_eq!(reported("{\"error\":\"Broken.\"}"), ("", Some("Broken.".into())));
    assert_eq!(reported("only a warning\n"), ("only a warning\n", None));
    assert_eq!(reported("note\n{\"other\":1}"), ("note\n{\"other\":1}", None));
}

#[test]
fn activation_reports_reach_the_json_result() {
    let root = temp_root("finish-report");

    fs::create_dir_all(&root).unwrap();

    assert_eq!(finish::report(&root), None);
    assert_eq!(super::definition_outcome(&finish::Report::default()), serde_json::Value::Null);

    let report = finish::Report {
        unloaded: vec!["echo".into()],
        refreshed: false,
        unrefreshed: Some("The service manager could not reload the service definition.".into()),
        kept: vec![finish::Kept {
            id: "memory".into(),
            version: "0.1.0".into(),
            reason: "Plugin memory did not advertise memory correctly.".into(),
        }],
        closed: vec!["telegram".into()],
        grouped: Vec::new(),
        open: Vec::new(),
    };

    krabb_file::save(root.join("finish.json"), serde_json::to_vec(&report).unwrap()).unwrap();

    let read = finish::report(&root).unwrap();

    assert_eq!(read, report);

    assert_eq!(
        super::definition_outcome(&read),
        serde_json::json!({
            "status": "failed",
            "error": "The service manager could not reload the service definition.",
        })
    );

    let refreshed = finish::Report { refreshed: true, ..finish::Report::default() };

    assert_eq!(super::definition_outcome(&refreshed), serde_json::json!({"status": "refreshed"}));

    fs::write(root.join("finish.json"), "not json").unwrap();

    assert_eq!(finish::report(&root), None);

    let _ = fs::remove_dir_all(root);
}

#[test]
fn failures_end_with_one_next_action() {
    let retried = super::unchanged("The latest release is unavailable.".into(), None).to_string();

    assert_eq!(
        retried,
        "The latest release is unavailable.\nThe installation was not changed.\nTry again with \
         `krabb update`."
    );

    let requested = super::unchanged("Network is down".into(), Some("0.3.0")).to_string();

    assert!(requested.ends_with(
        "Network is down.\nThe installation was not changed.\nTry again \
         with `krabb update 0.3.0`."
    ));

    let own = super::unchanged(
        "Archive exceeds the size limit.\nReport it at https://github.com/krabblab/krabb/issues."
            .into(),
        Some("0.3.0"),
    )
    .to_string();

    assert_eq!(
        own,
        "Archive exceeds the size limit.\nThe installation was not changed.\nReport it at \
         https://github.com/krabblab/krabb/issues."
    );

    let restored = super::ending(
        "The update to 0.3.0 failed, so Krabb 0.2.0 was restored.\nPlugin echo uses a protocol \
         Krabb 0.3.0 does not support.\nUninstall it with `krabb plugin uninstall echo` before \
         updating.",
        "The log at krabb.log has more detail.",
        Some("0.3.0"),
    );

    assert_eq!(restored.matches('`').count(), 2, "one next action: {restored}");

    assert!(
        restored
            .ends_with("detail.\nUninstall it with `krabb plugin uninstall echo` before updating.")
    );
}

/// A home and two binaries as an update to 0.2.0 from 0.1.0 leaves them at each phase.
fn interrupted_update(name: &str) -> (PathBuf, PathBuf, [PathBuf; 2]) {
    let root = temp_root(name);
    let home = root.join("home");
    let bin = root.join("bin");
    let suffix = std::env::consts::EXE_SUFFIX;
    let binaries = [bin.join(format!("krabb{suffix}")), bin.join(format!("krabb-daemon{suffix}"))];

    for (path, content) in [
        (home.join("config.toml"), "model = 'old'"),
        (home.join("plugins.lock"), "{}"),
        (binaries[0].clone(), "old krabb"),
        (binaries[1].clone(), "old daemon"),
    ] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    (root, home, binaries)
}

fn intent(home: &Path) {
    interrupted::intend(
        home,
        &interrupted::Intent { from: "0.1.0".into(), to: "0.2.0".into(), service: true },
    )
    .unwrap();
}

/// A service path with no definition, so recovery never reaches a real service manager.
fn no_service(root: &Path) -> PathBuf {
    root.join("none.service")
}

#[tokio::test]
async fn an_update_cut_off_after_staging_changes_nothing_and_says_so() {
    let (root, home, binaries) = interrupted_update("cut-staging");

    intent(&home);

    let outcome = interrupted::recover_locked(&home, &no_service(&root), "0.1.0", Caller::Command)
        .await
        .unwrap()
        .unwrap();

    assert_eq!((outcome.from.as_str(), outcome.kept.as_str()), ("0.1.0", "0.1.0"));
    assert!(!outcome.finished() && !outcome.restored);
    assert!(outcome.notice().ends_with("so Krabb 0.1.0 stays installed."), "{}", outcome.notice());
    assert!(!home.join("updates/intent.json").exists());
    assert_eq!(interrupted::outcome(&home), Some(outcome));
    assert_eq!(fs::read_to_string(&binaries[0]).unwrap(), "old krabb");

    let service = no_service(&root);
    let again = interrupted::recover_locked(&home, &service, "0.1.0", Caller::Command).await;

    assert_eq!(again.unwrap(), None, "nothing is left to recover");

    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn an_update_cut_off_before_activation_finished_restores_the_previous_version() {
    // After the recovery point, after each binary swap, and during activation.
    let phases: [(&str, &[usize], &str); 4] = [
        ("cut-point", &[], "0.1.0"),
        ("cut-first-swap", &[0], "0.2.0"),
        ("cut-second-swap", &[0, 1], "0.2.0"),
        ("cut-activation", &[0, 1], "0.2.0"),
    ];

    for (name, swapped, running) in phases {
        let (root, home, binaries) = interrupted_update(name);

        intent(&home);

        snapshot::create(&home, "0.1.0", "0.2.0", &binaries, None, true).unwrap();
        interrupted::clear_intent(&home).unwrap();

        for index in swapped {
            fs::write(&binaries[*index], "new").unwrap();
        }

        if name == "cut-activation" {
            fs::write(home.join("config.toml"), "model = 'half migrated'").unwrap();
            fs::create_dir_all(home.join("updates/v0.2.0")).unwrap();
        }

        let outcome =
            interrupted::recover_locked(&home, &no_service(&root), running, Caller::Command)
                .await
                .unwrap()
                .unwrap();

        assert_eq!(outcome.kept, "0.1.0", "{name}");
        assert_eq!(fs::read_to_string(&binaries[0]).unwrap(), "old krabb", "{name}");
        assert_eq!(fs::read_to_string(&binaries[1]).unwrap(), "old daemon", "{name}");
        assert_eq!(fs::read_to_string(home.join("config.toml")).unwrap(), "model = 'old'");
        assert!(snapshot::load(&home).unwrap().is_none(), "{name}");
        assert!(outcome.notice().contains("Krabb 0.1.0 was restored"), "{name}");

        let _ = fs::remove_dir_all(root);
    }
}

/// A lockfile can move only the plugins, so both versions are the same.
#[tokio::test]
async fn a_cut_off_update_of_only_the_plugins_says_it_was_restored() {
    let (root, home, binaries) = interrupted_update("cut-plugins");

    snapshot::create(&home, "0.1.0", "0.1.0", &binaries, None, true).unwrap();

    let outcome = interrupted::recover_locked(&home, &no_service(&root), "0.1.0", Caller::Command)
        .await
        .unwrap()
        .unwrap();

    assert!(outcome.restored && !outcome.finished(), "{}", outcome.notice());
    assert!(outcome.notice().contains("was restored"), "{}", outcome.notice());

    // Records of older releases do not say, and their updates always changed the version.
    let older = r#"{"from":"0.1.0","to":"0.2.0","kept":"0.2.0","at":1}"#;

    assert!(serde_json::from_str::<interrupted::Outcome>(older).unwrap().finished());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_lockfile_path_is_one_argument() {
    assert_eq!(lockfile::pasted("sets/krabb.lock"), "sets/krabb.lock");

    let spaced = if cfg!(windows) { "\"my set.lock\"" } else { "'my set.lock'" };

    assert_eq!(lockfile::pasted("my set.lock"), spaced);
}

#[test]
fn only_the_published_build_counts_as_the_same_version() {
    let root = temp_root("lockfile-same");

    fs::create_dir_all(&root).unwrap();

    let path = |name: &str| root.join(name);
    let installed = [path("krabb"), path("krabb-daemon")];
    let staged = [path("staged"), path("staged-daemon")];

    for file in installed.iter().chain(&staged) {
        fs::write(file, "published").unwrap();
    }

    assert!(same(&installed, [&staged[0], &staged[1]]).unwrap());

    fs::write(&installed[1], "built here").unwrap();

    assert!(!same(&installed, [&staged[0], &staged[1]]).unwrap());

    let _ = fs::remove_dir_all(root);
}

/// The state a host leaves when it finished activating but its update died before accepting.
fn finished_update(name: &str) -> (PathBuf, PathBuf, [PathBuf; 2]) {
    let (root, home, binaries) = interrupted_update(name);

    snapshot::create(&home, "0.1.0", "0.2.0", &binaries, None, true).unwrap();

    for binary in &binaries {
        fs::write(binary, "new").unwrap();
    }

    fs::create_dir_all(home.join("updates/v0.2.0")).unwrap();
    krabb_file::save(home.join("updates/v0.2.0/finish.json"), b"{}").unwrap();

    (root, home, binaries)
}

#[tokio::test]
async fn an_update_whose_activation_finished_is_kept_whichever_binary_recovers() {
    for host in ["0.2.0", "0.1.0"] {
        let (root, home, binaries) = finished_update(&format!("cut-finished-{host}"));
        let service = no_service(&root);

        let outcome = interrupted::recover_locked(&home, &service, host, Caller::Daemon)
            .await
            .unwrap()
            .unwrap();

        assert!(outcome.finished(), "{host}");
        assert!(!outcome.restored, "{host}");
        assert_eq!(fs::read_to_string(&binaries[0]).unwrap(), "new", "{host}");
        assert!(snapshot::load(&home).unwrap().unwrap().accepted, "{host}");
        assert!(!home.join("updates/v0.2.0").exists(), "the staged release is removed");
        assert!(outcome.notice().contains("so it was kept"), "{host}");

        let _ = fs::remove_dir_all(root);
    }
}

#[tokio::test]
async fn a_manual_reinstall_or_an_odd_record_is_left_to_an_explicit_rollback() {
    let (root, home, binaries) = interrupted_update("cut-reinstalled");
    let service = no_service(&root);

    snapshot::create(&home, "0.1.0", "0.2.0", &binaries, None, true).unwrap();

    let error = interrupted::recover_locked(&home, &service, "0.3.0", Caller::Command)
        .await
        .unwrap_err()
        .to_string();

    assert!(error.ends_with("Restore the previous version with `krabb update --rollback`."));
    assert!(snapshot::load(&home).unwrap().is_some_and(|point| !point.accepted));

    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn an_unreadable_intent_is_dropped_instead_of_blocking_every_start() {
    let (root, home, _) = interrupted_update("cut-unreadable");
    let service = no_service(&root);

    krabb_file::save(home.join("updates/intent.json"), br#"{"from":"\u001b[2J"}"#).unwrap();

    let outcome = interrupted::recover_locked(&home, &service, "0.1.0", Caller::Daemon).await;

    assert_eq!(outcome.unwrap(), None);
    assert!(!home.join("updates/intent.json").exists());

    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn a_running_update_is_never_recovered_underneath_it() {
    let (root, home, binaries) = interrupted_update("cut-live");

    snapshot::create(&home, "0.1.0", "0.2.0", &binaries, None, false).unwrap();

    let service = no_service(&root);

    // The update itself, then an activation whose update died, each hold a lock.
    for lock in [".update.lock", interrupted::FINISH_LOCK] {
        let _held = lock_at(&home, lock).unwrap();
        let command = interrupted::recover(&home, &service, Caller::Command).await;

        assert!(command.unwrap_err().to_string().starts_with("An update or its recovery"));
        assert_eq!(interrupted::recover(&home, &service, Caller::Daemon).await.unwrap(), None);
        assert!(snapshot::load(&home).unwrap().is_some_and(|point| !point.accepted), "{lock}");
    }

    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn commands_settle_what_an_update_left_and_wait_while_one_runs() {
    let (root, home, binaries) = interrupted_update("before-command");
    let service = no_service(&root);

    assert!(interrupted::before_command(&home, &service, true).await.is_ok(), "nothing to do");

    interrupted::intend(
        &home,
        &interrupted::Intent { from: VERSION.into(), to: "9.9.9".into(), service: false },
    )
    .unwrap();

    interrupted::before_command(&home, &service, true).await.unwrap();

    assert_eq!(interrupted::outcome(&home).unwrap().kept, VERSION);
    assert!(!home.join("updates/intent.json").exists());

    // A record recovery may not act on, naming neither this build nor its successor, is left in
    // place, and the command still runs.
    snapshot::create(&home, "7.0.0", "7.1.0", &binaries, None, false).unwrap();

    assert!(interrupted::before_command(&home, &service, true).await.is_ok());
    assert!(snapshot::load(&home).unwrap().is_some_and(|point| !point.accepted));

    let _update = lock_at(&home, ".update.lock").unwrap();
    let busy = interrupted::before_command(&home, &service, true).await.unwrap_err();

    assert!(busy.to_string().starts_with("An update or its recovery is still running."));

    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn an_update_settles_an_earlier_interruption_first() {
    let (root, home, _) = interrupted_update("before-update");
    let service = no_service(&root);

    interrupted::intend(
        &home,
        &interrupted::Intent { from: VERSION.into(), to: "9.9.9".into(), service: false },
    )
    .unwrap();

    {
        let _finishing = lock_at(&home, interrupted::FINISH_LOCK).unwrap();

        assert!(interrupted::before_update(&home, &service, true).await.is_err());
        assert!(home.join("updates/intent.json").exists());
    }

    interrupted::before_update(&home, &service, true).await.unwrap();

    assert!(!home.join("updates/intent.json").exists());
    assert!(interrupted::outcome(&home).is_some());

    let _ = fs::remove_dir_all(root);
}

#[cfg(not(target_os = "windows"))]
#[test]
fn a_service_for_another_home_that_runs_this_daemon_is_shared() {
    let root = temp_root("shares");
    let ours = root.join("bin/krabb-daemon");
    let theirs = root.join("other/krabb-daemon");
    let unit = root.join("units/krabb.service");

    for path in [&ours, &theirs, &unit] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
    }

    fs::write(&ours, "daemon").unwrap();
    fs::write(&theirs, "daemon").unwrap();

    assert!(!shares(&unit, &ours), "no definition shares nothing");

    fs::write(&unit, crate::service_text(&ours, &[])).unwrap();

    assert!(shares(&unit, &ours));
    assert!(!shares(&unit, &theirs), "a copy elsewhere is another installation");

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn activation_keeps_a_plugin_whose_new_version_fails_only_while_the_old_one_still_loads() {
    struct Cleanup(PathBuf);

    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    let root = temp_root("finish-keep");
    let _cleanup = Cleanup(root.clone());
    let dir = root.join("staged");

    init_at(&root).unwrap();

    for (id, capability) in [("memory", "memory"), ("sqlite", "store")] {
        let source = crate::tests::plugin_source(&root, id, capability, "0.1.0");

        link_at(
            Source {
                id: id.into(),
                source: Some(source.display().to_string()),
                revision: None,
                version: None,
                yes: true,
            },
            false,
            &root,
        )
        .unwrap();

        crate::tests::plugin_source(&dir, id, capability, "0.2.0");
    }

    crate::tests::prefix_test_plugin(&dir.join("sources/memory/bin/krabb-plugin-memory"), "exit 3");

    let staged = |id: &str| stage::Artifact {
        id: id.into(),
        file: format!("sources/{id}"),
        sha256: String::new(),
        pin: None,
        built: true,
    };

    let plan = stage::Plan {
        version: VERSION.into(),
        plugins: vec![staged("memory"), staged("sqlite")],
        attached: Vec::new(),
        detached: Vec::new(),
        exact: false,
    };

    let kept = finish::plugins(&root, &dir, &plan).unwrap();
    let mut lock = load_lock_at(&root).unwrap();

    assert_eq!(kept.len(), 1);
    assert_eq!((kept[0].id.as_str(), kept[0].version.as_str()), ("memory", "0.1.0"));
    assert!(kept[0].reason.contains("exited before hello"), "{}", kept[0].reason);
    assert_eq!(lock.plugins["memory"].version, "0.1.0");
    assert_eq!(lock.plugins["sqlite"].version, "0.2.0");

    // An installed version that was altered leaves nothing to keep, so the update fails.
    let binary = root.join("plugins/memory/bin/krabb-plugin-memory");
    let original = fs::read(&binary).unwrap();

    crate::tests::prefix_test_plugin(&binary, "true");

    let error = finish::plugins(&root, &dir, &plan).unwrap_err();

    assert!(error.to_string().starts_with("Plugin memory failed:"), "{error}");

    fs::write(&binary, original).unwrap();

    // So does one this Krabb cannot load.
    lock.plugins.get_mut("memory").unwrap().protocol = Protocol { major: 9, minor: 0 };
    save_lock_at(&root, &lock).unwrap();

    let error = finish::plugins(&root, &dir, &plan).unwrap_err();

    assert!(error.to_string().starts_with("Plugin memory failed:"), "{error}");

    // A lockfile promises the whole set, so nothing is kept back even when it still loads.
    lock.plugins.get_mut("memory").unwrap().protocol = Protocol::CURRENT;
    save_lock_at(&root, &lock).unwrap();

    let error = finish::plugins(&root, &dir, &stage::Plan { exact: true, ..plan }).unwrap_err();

    assert!(error.to_string().starts_with("Plugin memory could not move"), "{error}");
}

#[test]
fn a_plan_from_the_edge_channel_still_marks_built_plugins() {
    let written = serde_json::json!({"id": "memory", "file": "memory", "sha256": "", "edge": true});
    let artifact: stage::Artifact = serde_json::from_value(written).unwrap();

    assert!(artifact.built);

    let saved = serde_json::to_value(&artifact).unwrap();

    assert_eq!(saved["built"], true);
    assert!(saved.get("edge").is_none());
}

#[tokio::test]
async fn a_conversations_update_that_cannot_begin_still_answers_it() {
    let home = temp_root("requested-busy");
    let _held = lock_at(&home, ".update.lock").unwrap();

    let parse = |args: &[&str]| match crate::Cli::try_parse_from(args).unwrap().command {
        crate::Command::Update(options) => options,
        _ => unreachable!(),
    };

    let requested = ["krabb", "update", "9.0.0", "--yes", "--requested=telegram-7", "--accept=x"];
    let error = run(parse(&requested), &home, true).await.unwrap_err();

    assert_eq!(error.to_string(), "An update or an import is running.");

    let outcome = record::load(&home).answers.remove("telegram-7").unwrap();

    assert_eq!(outcome.kind, Kind::Failed);
    assert_eq!(outcome.text, "Krabb could not update: An update or an import is running.");

    let odd = ["krabb", "update", "9.0.0", "--yes", "--requested=$HOME", "--accept=x"];

    assert!(run(parse(&odd), &home, true).await.unwrap_err().to_string().contains("invalid ID"));

    let _ = fs::remove_dir_all(&home);
}

/// A lockfile that names Krabb 0.2.0 and echo 0.2.0 as published under ROOT.
fn locked(root: &Path, base: &str, location: &str) -> lockfile::Lockfile {
    let mut lock = Lock::default();

    lock.plugins.insert("echo".into(), entry("0.2.0", "index:echo", false));
    lock.plugins.insert("tui".into(), entry("0.1.0", "/src/tui", true));

    let load = || index::load_from(root, location);
    let (lockfile, skipped) = lockfile::resolve(&lock, "0.2.0", Some(base), &load).unwrap();

    assert_eq!(skipped, ["tui"]);

    // Every use reads the file back, as another machine does.
    let path = root.join("krabb.lock");

    fs::write(&path, toml::to_string_pretty(&lockfile).unwrap()).unwrap();
    lockfile::read(&path).unwrap()
}

#[test]
fn a_lockfile_moves_the_plugins_it_names_and_leaves_the_others() {
    let root = temp_root("lockfile");
    let home = root.join("home");
    let base = format!("file://{}", release(&root, "0.2.0").display());
    let location = publish(&root, ECHO, "0.2.0");
    let load = || index::load_from(&home, &location);
    let lockfile = locked(&root, &base, &location);

    fs::create_dir_all(&home).unwrap();

    let mut lock = Lock::default();
    let mut tui = entry("0.1.0", "/src/tui", true);
    let mut codex = entry("0.1.0", "index:codex", false);

    tui.protocol = NEXT;
    codex.protocol = NEXT;
    lock.plugins.insert("tui".into(), tui);
    lock.plugins.insert("codex".into(), codex);

    // A newer version goes back to the locked one, and its pin goes with it.
    lock.plugins.insert("echo".into(), entry("0.3.0", "index:echo@0.3.0", false));

    assert!(!lockfile.matches(&lock));

    let mut staged = stage::prepare(&home, "0.2.0", Some(&base)).unwrap();

    lockfile.krabb.verify("Krabb", &staged.digest).unwrap();

    stage::locked(&mut staged, &lock, &inspection(Some(NEXT)), &lockfile, false, &load).unwrap();

    let plan = stage::plan(&staged.dir).unwrap();

    assert_eq!(plan.plugins.len(), 1);
    assert_eq!(plan.plugins[0].id, "echo");
    assert_eq!(plan.plugins[0].pin.as_deref(), Some("0.2.0"));

    let schema = stage::Schema { from: 1, to: 1, steps: Vec::new() };
    let service = root.join("none.service");
    let shown = preview(("0.2.0", "0.2.0"), &lock, &staged, &schema, &service, false, false);

    for row in [
        "Update the plugins of Krabb 0.2.0",
        "krabb and krabb-daemon: stay at 0.2.0",
        "echo: 0.3.0 → 0.2.0 (pinned to 0.2.0)",
        "codex: stays at 0.1.0 (not in the lockfile)",
        "tui: stays as it is (linked development build)",
        "restores the previous versions",
    ] {
        assert!(shown.text.contains(row), "{row}\n{}", shown.text);
    }

    assert_eq!(shown.value["refresh"], serde_json::json!([]));

    lock.plugins.insert("echo".into(), entry("0.2.0", "index:echo", false));

    assert!(lockfile.matches(&lock));

    // A plugin the lockfile leaves alone must still load on the locked Krabb.
    lock.plugins.get_mut("codex").unwrap().protocol = Protocol { major: 0, minor: 1 };

    let error = stage::locked(&mut staged, &lock, &inspection(Some(NEXT)), &lockfile, false, &load)
        .unwrap_err()
        .to_string();

    assert!(error.contains("codex"), "{error}");

    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_lockfile_refuses_archives_with_another_digest() {
    let root = temp_root("lockfile-digest");
    let home = root.join("home");
    let base = format!("file://{}", release(&root, "0.2.0").display());
    let location = publish(&root, ECHO, "0.2.0");
    let load = || index::load_from(&home, &location);

    locked(&root, &base, &location);

    let path = root.join("krabb.lock");
    let text = fs::read_to_string(&path).unwrap();
    let mut staged = stage::prepare(&home, "0.2.0", Some(&base)).unwrap();
    let plugin = staged.digest.clone();
    let host = "0".repeat(64);

    // The host's digest is replaced everywhere it appears, and echo's by the host's.
    fs::write(&path, text.replace(&staged.digest, &host)).unwrap();

    let error = lockfile::read(&path).unwrap().krabb.verify("Krabb", &staged.digest).unwrap_err();

    assert!(error.to_string().contains("not the one the lockfile names"), "{error}");

    let index = load().unwrap();
    let artifacts = &index.plugins["echo"][1].artifacts;
    let echo = &artifacts.values().next().unwrap().sha256;

    fs::write(&path, text.replace(echo, &plugin)).unwrap();

    let mut lock = Lock::default();

    lock.plugins.insert("echo".into(), entry("0.1.0", "index:echo", false));

    let changed = lockfile::read(&path).unwrap();

    let error = stage::locked(&mut staged, &lock, &inspection(Some(NEXT)), &changed, false, &load)
        .unwrap_err()
        .to_string();

    assert!(error.contains("echo 0.2.0 is not the one the lockfile names"), "{error}");
    assert!(staged.plan.plugins.is_empty());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn invalid_lockfiles_name_their_problem() {
    let root = temp_root("lockfile-invalid");
    let path = root.join("krabb.lock");

    for (text, expected) in [
        ("", "Missing field `version`"),
        ("version = 2\nfuture = true\n", "It uses format 2"),
        ("version = 1\n[krabb]\nversion = '../x'\ndigests = {}\n", "The krabb entry"),
        (
            "version = 1\n[krabb]\nversion = '0.2.0'\ndigests = {}\n\
             [plugins.echo]\nversion = '0.2.0'\ndigests = {linux = 'short'}\n",
            "The echo entry",
        ),
        ("version = 1\nextra = 1\n[krabb]\nversion = '0.2.0'\ndigests = {}\n", "extra"),
        (
            "version = 1\n[krabb]\nversion = '0.2.0'\ndigests = {}\n\
             [plugins.\"\\u001b[2J\"]\nversion = '0.2.0'\ndigests = {}\n",
            "The \u{fffd}[2J entry",
        ),
    ] {
        fs::write(&path, text).unwrap();

        let error = lockfile::read(&path).unwrap_err().to_string();

        assert!(error.contains(expected), "{expected}: {error}");
    }

    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn an_update_names_the_channels_that_accept_no_messages() {
    let root = temp_root("finish-closed");
    let dir = root.join("stage");

    fs::create_dir_all(&dir).unwrap();

    krabb_file::save(
        dir.join(stage::PLAN),
        serde_json::to_vec(&serde_json::json!({"version": VERSION, "plugins": []})).unwrap(),
    )
    .unwrap();

    let channel = |version: &str| Entry {
        capabilities: vec!["channel".into()],
        ..entry(version, "fixture", false)
    };

    let plugins = BTreeMap::from([
        ("discord".to_owned(), channel("0.1.0")),
        ("line".to_owned(), channel("0.1.0")),
        ("signal".to_owned(), channel("0.1.0")),
        ("slack".to_owned(), channel("0.1.0")),
        ("telegram".to_owned(), channel("0.1.0")),
    ]);

    // Slack has a section that says nothing about who may write, Signal is public on purpose, and
    // LINE lists a group.
    let config = "[channels.discord]\nowner = \"42\"\n[channels.signal]\nallow = []\n\
                  [channels.line]\nallow = [\"C1\"]\n\
                  [channels.slack]\nprovider = \"openai\"\n";

    save_lock_at(&root, &Lock { plugins }).unwrap();
    fs::write(root.join("config.toml"), config).unwrap();

    finish::run(&root, &dir, false, false).await.unwrap();

    let report = finish::report(&dir).unwrap();

    assert_eq!(report.closed, ["slack", "telegram"]);
    assert_eq!(report.grouped, ["line"]);
    assert_eq!(report.open, ["signal"]);

    let _ = fs::remove_dir_all(root);
}
