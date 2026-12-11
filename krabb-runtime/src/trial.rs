//! Start checks: a new plugin version starts in a scratch home and completes its handshake
//! before an install or update keeps it.

use super::*;

/// The longest a start check may take, handshake and shutdown together.
pub(crate) const LIMIT: Duration = Duration::from_secs(30);

/// Variables that lead a plugin to the files Krabb keeps for it, which a check points elsewhere.
const STATE: &[&str] =
    &["KRABB_DB", "KRABB_MEMORY", "KRABB_MEDIA", "KRABB_TIMER", "KRABB_ROOT", "KRABB_SYSTEM"];

/// A private folder beside the installed plugins, removed when the check ends.
struct Scratch {
    path: PathBuf,
}

impl Scratch {
    fn new(root: &Path, id: &str) -> Result<Self, PluginError> {
        let plugins = root.join("plugins");

        std::fs::create_dir_all(&plugins)?;

        let path = plugins.join(format!(".{id}.check-{}-{}", std::process::id(), now()));

        let builder = std::fs::DirBuilder::new();

        // Private from creation, so the plugin's first files are never readable by others.
        #[cfg(unix)]
        let builder = {
            let mut builder = builder;

            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
            builder
        };

        builder.create(&path)?;

        let scratch = Self { path };

        home::private(&scratch.path)?;

        Ok(scratch)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// ENV with every home, layout and state variable pointing into SCRATCH instead.
pub(crate) fn environment(env: &[(String, String)], scratch: &Path) -> Vec<(String, String)> {
    let mut values = env.iter().filter(|(name, _)| !redirected(name)).cloned().collect::<Vec<_>>();

    values.push(("KRABB_HOME".into(), scratch.display().to_string()));
    values.push(("KRABB_ROOT".into(), scratch.join("workspace").display().to_string()));
    values
}

fn redirected(name: &str) -> bool {
    let layout = krabb_file::Kind::ALL.iter().any(|kind| kind.variable() == name);

    name == "KRABB_HOME" || name.starts_with("KRABB_UPDATE_") || layout || STATE.contains(&name)
}

/// Proves the plugin image at PATH starts and advertises ID's manifest, without touching the
/// state the installed version keeps.
pub(crate) fn health(
    root: &Path,
    path: PathBuf,
    id: &str,
    config: &Config,
) -> Result<(), PluginError> {
    #[cfg(unix)]
    if !runnable(krabb_file::system(), crate::access::superuser()) {
        eprintln!(
            "Plugin {id} is checked when the service starts it, since root does not run plugins \
             on a system install."
        );

        return Ok(());
    }

    let root = root.to_path_buf();
    let id = id.to_owned();
    let config = config.clone();

    // Callers run inside and outside a runtime, so the check gets its own.
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Runtime::new()?;

        runtime.block_on(async move {
            let verified = launch::verify_unlocked(&root, path, &id, &config)?;

            run(&root, &id, &verified).await
        })
    })
    .join()
    .map_err(|_| "Plugin start check panicked.")?
}

/// Whether this process may run a start check. An administrator's update of a system install
/// keeps root, and root runs no program from the plugin folders the service account owns.
#[cfg(unix)]
fn runnable(system: bool, superuser: bool) -> bool {
    !(system && superuser)
}

/// Runs the start check of a verified image in a scratch home that is removed afterwards.
pub(crate) async fn run(root: &Path, id: &str, verified: &Verified) -> Result<(), PluginError> {
    let scratch = Scratch::new(root, id)?;

    verified.check(&scratch.path).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn root_never_runs_a_start_check_on_a_system_install() {
        assert!(!runnable(true, true));
        assert!(runnable(true, false));
        assert!(runnable(false, true));
        assert!(runnable(false, false));
    }

    #[test]
    fn checks_point_every_kept_location_into_the_scratch_home() {
        let scratch = Path::new("/scratch");

        let env = [
            ("KRABB_HOME", "/home"),
            ("KRABB_DATA_DIR", "/data"),
            ("KRABB_CONFIG_DIR", "/config"),
            ("KRABB_DB", "/home/krabb.db"),
            ("KRABB_MEMORY", "/home/memory.json"),
            ("KRABB_TIMER", "/home/timer.json"),
            ("KRABB_ROOT", "/home/workspace"),
            ("KRABB_SYSTEM", "1"),
            ("KRABB_UPDATE_BEGAN", "1"),
            ("KRABB_NAME", "Krabb"),
            ("PATH", "/bin"),
        ]
        .map(|(name, value)| (name.to_owned(), value.to_owned()));

        let checked = environment(&env, scratch);

        let names = checked.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>();

        assert_eq!(names, ["KRABB_NAME", "PATH", "KRABB_HOME", "KRABB_ROOT"]);
        assert_eq!(checked[2].1, "/scratch");
        assert_eq!(checked[3].1, Path::new("/scratch").join("workspace").display().to_string());
    }
}
