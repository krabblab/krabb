//! Host-owned registry of home schema migrations.

use std::{io, path::Path};

use krabb_migrations::{Registry, Step};
use tracing::{info, warn};

static STEPS: &[Step] = &[
    Step { name: "Record the home schema", paths: &[], apply: baseline },
    Step {
        name: "Rename the chat preset and keep the owner's preset",
        paths: &["config.toml"],
        apply: crate::access::migration::apply,
    },
    Step {
        name: "Move configuration keys into their groups",
        paths: &["config.toml"],
        apply: crate::config::moves::apply,
    },
];

static REGISTRY: Registry = Registry::new(STEPS);

fn baseline(_: &Path) -> io::Result<()> {
    Ok(())
}

/// Restores an interrupted migration and applies pending steps; the caller owns the home.
pub(super) fn migrate(root: &Path) -> io::Result<()> {
    let plan = krabb_migrations::migrate(root, &REGISTRY)?;

    if plan.interrupted {
        warn!("Restored the Krabb home after an interrupted migration.");
    }

    if !plan.steps.is_empty() {
        info!(from = plan.from, to = plan.to, "Migrated the Krabb home schema.");
    }

    Ok(())
}

/// The newest home schema this build reads.
pub(super) fn latest() -> u32 {
    REGISTRY.latest()
}

/// Pending migrations for this home, computed without changing it.
pub(super) fn plan(root: &Path) -> io::Result<krabb_migrations::Plan> {
    krabb_migrations::plan(root, &REGISTRY).map_err(Into::into)
}

/// Rejects a home with a newer or unreadable schema without changing it.
pub(super) fn check(root: &Path) -> io::Result<()> {
    krabb_migrations::plan(root, &REGISTRY).map(|_| ()).map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use std::{fs, io};

    #[test]
    fn homes_are_stamped_and_newer_schemas_are_refused() {
        let root = std::env::temp_dir().join(format!("krabb-schema-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);

        fs::create_dir_all(&root).unwrap();
        super::check(&root).unwrap();
        super::migrate(&root).unwrap();

        assert_eq!(krabb_migrations::version(&root).unwrap(), super::REGISTRY.latest());

        krabb_file::save(root.join(krabb_migrations::MARKER), br#"{"schema":99}"#).unwrap();

        let error = super::check(&root).unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("schema 99"));
        assert!(super::migrate(&root).is_err());

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn exclusive_owners_restore_interrupted_migrations_before_opening_state() {
        let root = std::env::temp_dir().join(format!("krabb-schema-owner-{}", std::process::id()));
        let backup = root.join(krabb_migrations::BACKUP);
        let _ = fs::remove_dir_all(&root);

        fs::create_dir_all(&backup).unwrap();
        fs::write(backup.join("config.toml"), "original").unwrap();
        fs::write(root.join("config.toml"), "half written").unwrap();

        krabb_file::save(
            root.join(krabb_migrations::JOURNAL),
            br#"{"from":0,"to":1,"paths":[{"path":"config.toml","present":true}]}"#,
        )
        .unwrap();

        let lock = crate::daemon_lock(&root).unwrap();

        assert_eq!(fs::read_to_string(root.join("config.toml")).unwrap(), "original");
        assert!(!root.join(krabb_migrations::JOURNAL).exists());
        assert_eq!(krabb_migrations::version(&root).unwrap(), super::REGISTRY.latest());

        drop(lock);

        let _ = fs::remove_dir_all(root);
    }

    /// A 0.1 home's configuration, with settings every step moves or renames.
    #[cfg(target_os = "linux")]
    fn old_config() -> String {
        let padding = "# A note its owner wrote, which every update must keep.\n".repeat(60);

        format!(
            "{padding}name = \"Krabb\"\npreset = \"chat\"\nupdate = \"auto\"\nupdates = \"frequent\"\nhatch = \
             \"admin\"\n\n[scheduler]\ntimezone = \"Europe/Rome\"\nmissed = \"replay\"\n"
        )
    }

    /// Migrates the home a parent test names, as that test's child under a file size limit.
    #[cfg(target_os = "linux")]
    #[test]
    fn child_migrates_under_a_file_size_limit() {
        let Some(root) = std::env::var_os("KRABB_TEST_CUT_HOME") else { return };

        if let Err(error) = super::migrate(std::path::Path::new(&root)) {
            println!("REFUSED {error}");
            std::process::exit(3);
        }
    }

    /// The kernel cuts each write at the limit, as a full disk does. The process then gets an
    /// error, or is killed when it does not ignore the signal, as a crash would.
    #[cfg(target_os = "linux")]
    #[test]
    fn writes_cut_short_at_any_size_never_lose_the_configuration() {
        let base = std::env::temp_dir().join(format!("krabb-schema-cut-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);

        let original = old_config();
        let reference = base.join("reference");

        fs::create_dir_all(&reference).unwrap();
        fs::write(reference.join("config.toml"), &original).unwrap();
        super::migrate(&reference).unwrap();

        let migrated = fs::read_to_string(reference.join("config.toml")).unwrap();

        assert_ne!(migrated, original);

        let size = original.len();
        let mut unsaved = 0;
        let mut rolled_back = 0;
        let mut killed = 0;

        for limit in [0, size / 2, size, size + 8, size * 2] {
            for signal in ["trap '' XFSZ;", ""] {
                let case = format!("limit {limit}, {signal:?}");
                let root = base.join("home");
                let _ = fs::remove_dir_all(&root);

                fs::create_dir_all(&root).unwrap();
                fs::write(root.join("config.toml"), &original).unwrap();

                let output = std::process::Command::new("sh")
                    .args([
                        "-c",
                        &format!("{signal} ulimit -c 0; exec prlimit --fsize={limit} \"$@\""),
                        "sh",
                    ])
                    .arg(std::env::current_exe().unwrap())
                    .args(["--exact", "schema::tests::child_migrates_under_a_file_size_limit"])
                    .arg("--nocapture")
                    .env("KRABB_TEST_CUT_HOME", &root)
                    // A coverage run writes a profile too, which the limit would cut short.
                    .env("LLVM_PROFILE_FILE", "/dev/null")
                    .output()
                    .unwrap();

                match output.status.code() {
                    Some(0) => {}

                    // A refusal leaves the home as it was, without waiting for another run.
                    Some(3) => {
                        let text = String::from_utf8_lossy(&output.stdout);

                        if text.contains("nothing was migrated") {
                            unsaved += 1;
                        } else if text.contains("rolled back") {
                            rolled_back += 1;
                        } else {
                            panic!("{case}: {text}");
                        }

                        assert_eq!(
                            fs::read_to_string(root.join("config.toml")).unwrap(),
                            original,
                            "{case}"
                        );
                    }

                    None => killed += 1,

                    Some(code) => {
                        panic!("{case}: exit {code}: {}", String::from_utf8_lossy(&output.stderr))
                    }
                }

                super::migrate(&root).unwrap_or_else(|error| panic!("{case}: {error}"));

                assert_eq!(
                    fs::read_to_string(root.join("config.toml")).unwrap(),
                    migrated,
                    "{case}"
                );

                assert_eq!(krabb_migrations::version(&root).unwrap(), super::latest(), "{case}");
                assert!(!root.join(krabb_migrations::JOURNAL).exists(), "{case}");
                assert!(!root.join(krabb_migrations::BACKUP).exists(), "{case}");
            }
        }

        assert!(
            unsaved > 0 && rolled_back > 0 && killed > 0,
            "unsaved {unsaved}, rolled back {rolled_back}, killed {killed}"
        );

        let _ = fs::remove_dir_all(base);
    }
}
