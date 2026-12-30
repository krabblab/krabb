//! Runs shell commands on the host, in a container sandbox, or inside the OS sandbox.

use super::*;

#[cfg(test)]
pub(super) async fn shell(command: &str, root: &Path) -> std::io::Result<std::process::Output> {
    shell_with(command, root, Placement::Host, false, None, COMMAND_LIMIT).await
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Sandbox {
    pub(super) runtime: String,
    pub(super) image: String,
}

impl Sandbox {
    pub(super) fn from_env() -> std::io::Result<Option<Self>> {
        let runtime = std::env::var("KRABB_SANDBOX_RUNTIME").ok();
        let image = std::env::var("KRABB_SANDBOX_IMAGE").ok();

        Self::parse(runtime.as_deref(), image.as_deref())
    }

    pub(super) fn parse(
        runtime: Option<&str>,
        image: Option<&str>,
    ) -> std::io::Result<Option<Self>> {
        let Some(runtime) = runtime else {
            if image.is_some() {
                return Err(invalid("KRABB_SANDBOX_IMAGE requires KRABB_SANDBOX_RUNTIME."));
            }

            return Ok(None);
        };

        if runtime == "off" {
            if image.is_some() {
                return Err(invalid("KRABB_SANDBOX_IMAGE cannot be set when sandboxing is off."));
            }

            return Ok(None);
        }

        if !matches!(runtime, "docker" | "podman") {
            return Err(invalid("KRABB_SANDBOX_RUNTIME must be docker, podman, or off."));
        }

        let image = image
            .filter(|value| {
                !value.is_empty()
                    && value.len() <= 255
                    && !value.starts_with('-')
                    && value
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"./:@_-".contains(&byte))
            })
            .ok_or_else(|| invalid("KRABB_SANDBOX_IMAGE must name a valid local image."))?;

        Ok(Some(Self { runtime: runtime.into(), image: image.into() }))
    }

    pub(super) fn process(
        &self,
        command: &str,
        root: &Path,
        cidfile: &Path,
    ) -> std::io::Result<Command> {
        let root = root
            .to_str()
            .filter(|path| !path.contains(',') && !path.chars().any(char::is_control))
            .ok_or_else(|| invalid("Sandbox workspace path cannot be represented safely."))?;

        let mut process = Command::new(&self.runtime);

        process.arg("create");

        #[cfg(unix)]
        process.arg("--user").arg(format!(
            "{}:{}",
            rustix::process::getuid().as_raw(),
            rustix::process::getgid().as_raw()
        ));

        process
            .args([
                "--pull=never",
                "--read-only",
                "--network=none",
                "--cap-drop=ALL",
                "--security-opt=no-new-privileges",
                "--pids-limit=128",
                "--memory=1g",
                "--cpus=2",
                "--tmpfs=/tmp:rw,noexec,nosuid,size=64m",
                "--entrypoint=sh",
                "--mount",
            ])
            .arg(format!("type=bind,source={root},target=/workspace"));

        for name in [".git", ".krabb"] {
            let protected = Path::new(root).join(name);

            if std::fs::symlink_metadata(&protected).is_ok_and(|metadata| !metadata.is_symlink()) {
                process.arg("--mount").arg(format!(
                    "type=bind,source={},target=/workspace/{name},readonly",
                    protected.display()
                ));
            }
        }

        process
            .arg("--cidfile")
            .arg(cidfile)
            .args(["--workdir", "/workspace"])
            .arg(&self.image)
            .args(["-lc", command])
            .current_dir(root);

        Ok(process)
    }

    async fn remove(&self, cidfile: &Path) -> std::io::Result<()> {
        let id = match std::fs::read_to_string(cidfile) {
            Ok(id) => id.trim().to_owned(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };

        if !(12..=128).contains(&id.len()) || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(invalid("Container runtime returned an invalid container ID."));
        }

        let mut process = Command::new(&self.runtime);

        process
            .args(["rm", "--force", &id])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);

        let status = timeout(Duration::from_secs(10), process.status()).await.map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "Container cleanup exceeded the time limit.",
            )
        })??;

        if status.success() {
            Ok(())
        } else {
            Err(std::io::Error::other("Container runtime could not stop the timed-out command."))
        }
    }
}

/// The OS sandbox on this machine and the paths it keeps out of reach below any folder a call
/// is granted.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Reach {
    pub(super) hidden: Vec<PathBuf>,
    pub(super) home: Option<PathBuf>,
}

impl Reach {
    /// The sandbox, when this machine has one and the host started the plugin, hiding what the
    /// host listed in `KRABB_HIDDEN` or, without that list, every folder of Krabb's home. A list
    /// that does not parse stops the plugin rather than hiding less.
    pub(super) fn from_env() -> krabb_core::Result<Option<Self>> {
        if krabb_process::Mechanism::current().is_none() {
            return Ok(None);
        }

        let hidden = match std::env::var("KRABB_HIDDEN") {
            Ok(value) => serde_json::from_str::<Vec<PathBuf>>(&value)
                .map_err(|_| denied("KRABB_HIDDEN is not a list of paths"))?,

            Err(_) if state_homes().is_empty() => return Ok(None),
            Err(_) => state_homes().to_vec(),
        };

        let home = std::env::var_os("KRABB_USER_HOME").map(PathBuf::from);

        Ok(Some(Self { hidden, home }))
    }

    /// The bounds of a call that starts in ROOT at the host-owned LEVEL; `host`, which the host
    /// sets only for `system` files with full admin rights, runs unconfined.
    pub(super) fn bound(&self, root: &Path, level: Option<&str>) -> Option<Bound<'_>> {
        krabb_process::roots(level, root, self.home.as_deref())
            .map(|roots| Bound { reach: self, roots })
    }
}

/// The folders one call's confined commands reach, the first being where they start.
#[derive(Debug)]
pub(super) struct Bound<'a> {
    reach: &'a Reach,
    pub(super) roots: Vec<PathBuf>,
}

impl Bound<'_> {
    pub(super) fn command(
        bound: Option<&Self>,
        program: &str,
    ) -> std::io::Result<(Command, Option<krabb_process::Confinement>)> {
        let Some(bound) = bound else {
            #[cfg(target_os = "macos")]
            return Ok((Command::from(krabb_process::unprivileged(program)), None));

            #[cfg(not(target_os = "macos"))]
            return Ok((Command::new(program), None));
        };

        let confinement = krabb_process::Confinement::new(&bound.roots, &bound.reach.hidden)?;

        let command = Command::from(confinement.command(program));

        Ok((command, Some(confinement)))
    }
}

/// Where shell commands run: a container, then an OS sandbox, then the host.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Placement<'a> {
    Container(&'a Sandbox),
    Sandbox(&'a Reach),
    Host,
}

impl<'a> Placement<'a> {
    /// The OS sandbox for host-run Git, or an error inside a container.
    pub(super) fn reach(self) -> Result<Option<&'a Reach>, &'a Sandbox> {
        match self {
            Self::Container(sandbox) => Err(sandbox),
            Self::Sandbox(reach) => Ok(Some(reach)),
            Self::Host => Ok(None),
        }
    }
}

pub(super) fn placement<'a>(
    sandbox: Option<&'a Sandbox>,
    reach: Option<&'a Reach>,
) -> Placement<'a> {
    if let Some(sandbox) = sandbox {
        return Placement::Container(sandbox);
    }

    if let Some(reach) = reach {
        return Placement::Sandbox(reach);
    }

    Placement::Host
}

/// Runs COMMAND in the shell. Only the host sets ELEVATE, after an approval or an exact
/// Always allow rule for an admin command within the role's admin level; such a command may
/// gain privileges through sudo, and everything else stays unable to.
pub(super) async fn shell_with(
    command: &str,
    root: &Path,
    placement: Placement<'_>,
    elevate: bool,
    level: Option<&str>,
    limit: Duration,
) -> std::io::Result<std::process::Output> {
    match placement {
        Placement::Container(sandbox) => sandbox_shell(command, root, sandbox, limit).await,

        Placement::Sandbox(reach) if !elevate => {
            host_shell(command, root, reach.bound(root, level).as_ref(), false, limit).await
        }

        // An OS sandbox forbids gaining privileges, so an approved admin command, already
        // capped by the role's admin level, runs outside it or sudo could never work.
        Placement::Sandbox(_) | Placement::Host => {
            host_shell(command, root, None, elevate, limit).await
        }
    }
}

pub(super) async fn host_shell(
    command: &str,
    root: &Path,
    bound: Option<&Bound<'_>>,
    elevate: bool,
    limit: Duration,
) -> std::io::Result<std::process::Output> {
    // Windows has no sudo rule, so the admin task runs the command as SYSTEM.
    // Its helper keeps a time of its own, which a longer setting must not outlast.
    #[cfg(windows)]
    if elevate {
        let mut process = Command::new(std::env::current_exe()?);

        process
            .arg(krabb_process::elevation::REQUEST)
            .current_dir(root)
            .env(krabb_process::AGENT, "shell");

        return Box::pin(contained(process, Some(command.as_bytes()), limit.min(COMMAND_LIMIT)))
            .await;
    }

    #[cfg(windows)]
    let (mut process, _confinement) = {
        let (process, confinement) = Bound::command(bound, "cmd")?;
        (windows_shell(process, command), confinement)
    };

    // An approved admin command must be able to start sudo, which an unconfined command on macOS
    // cannot.
    #[cfg(not(windows))]
    let (mut process, _confinement) = {
        let (mut process, confinement) = match elevate {
            true => (Command::new("sh"), None),
            false => Bound::command(bound, "sh")?,
        };

        process.args(["-c", command]);
        (process, confinement)
    };

    process.env(krabb_process::AGENT, "shell");

    #[cfg(windows)]
    process.current_dir(shell_directory(root));

    // An inherited PWD names another directory, so the shell would ask getcwd, which the
    // macOS sandbox refuses because it hides the workspace's parents.
    #[cfg(not(windows))]
    process.current_dir(root).env("PWD", root);

    #[cfg(target_os = "linux")]
    if elevate {
        return elevated(process, None, limit).await;
    }

    // macOS runs an approved admin command through root's helper, which checks that this
    // plugin asks and that its level covers the command.
    #[cfg(target_os = "macos")]
    if elevate {
        let mut helper = Command::new("/usr/bin/sudo");

        helper.args(["-n", krabb_process::caller::HELPER, krabb_process::caller::SUDO]);
        helper.current_dir(root);

        return elevated(helper, Some(command.as_bytes()), limit).await;
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    let _ = elevate;

    Box::pin(contained(process, None, limit)).await
}

/// Runs an approved admin command without the no-new-privileges lock or the macOS sudo guard.
/// Its own session has no terminal and stdin is empty, so sudo fails at once instead of waiting
/// for a password, and the session's process group still lets a timeout stop the whole command.
/// Messages are in English, whatever the system's language, so that refusal is recognized. The
/// order of text, numbers, and the character set stay the system's.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) async fn elevated(
    mut command: Command,
    input: Option<&[u8]>,
    limit: Duration,
) -> std::io::Result<std::process::Output> {
    command.env_remove("SUDO_ASKPASS");
    command.env_remove("LANGUAGE");
    command.env("LC_MESSAGES", "C");

    // It would win over the message language, so its value moves to the variables below it,
    // over any value they had while it hid them.
    if let Some(language) = std::env::var_os("LC_ALL").filter(|value| !value.is_empty()) {
        for name in ["LANG", "LC_CTYPE", "LC_COLLATE", "LC_NUMERIC", "LC_TIME", "LC_MONETARY"] {
            command.env(name, &language);
        }
    }

    command.env_remove("LC_ALL");
    krabb_process::isolate_session(command.as_std_mut());

    capture(command, input, Group::Session, limit).await
}

/// Whether sudo refused because it would have needed a password.
pub(super) fn refused_password(output: &std::process::Output) -> bool {
    let stderr = String::from_utf8_lossy(&output.stderr);

    !output.status.success()
        && stderr.contains("sudo")
        && (stderr.contains("password") || stderr.contains("terminal is required"))
}

pub(super) fn sudo_note(command: &str) -> String {
    format!(
        "sudo has no rule that lets Krabb run this without a password, so it did not run. Tell \
         the owner to run it themselves: `{command}`. To let Krabb run such commands after \
         approval, the owner can add the rule with `krabb init preset`."
    )
}

/// cmd refuses a `\\?\` verbatim path as its current directory, as it does a UNC path, and
/// starts in the Windows directory instead, so a drive path drops the prefix.
#[cfg(any(windows, test))]
pub(super) fn shell_directory(root: &Path) -> PathBuf {
    let drive = root
        .to_str()
        .and_then(|text| text.strip_prefix(r"\\?\"))
        .filter(|rest| rest.as_bytes().get(1) == Some(&b':'));

    drive.map_or_else(|| root.to_owned(), PathBuf::from)
}

#[cfg(any(windows, test))]
pub(super) fn windows_shell(mut process: Command, command: &str) -> Command {
    // cmd never undoes the quoting Rust adds around an argument, so the script goes as written.
    #[cfg(windows)]
    process.raw_arg(krabb_process::cmd_arguments(command));

    #[cfg(not(windows))]
    process.args(["/C", command]);

    process.env("NoDefaultCurrentDirectoryInExePath", "1");
    process
}

pub(super) async fn sandbox_shell(
    command: &str,
    root: &Path,
    sandbox: &Sandbox,
    limit: Duration,
) -> std::io::Result<std::process::Output> {
    let cid_dir = cid_dir()?;

    let cidfile = cid_dir.join("id");

    let process = match sandbox.process(command, root, &cidfile) {
        Ok(process) => process,

        Err(error) => {
            let _ = std::fs::remove_dir_all(&cid_dir);
            return Err(error);
        }
    };

    // Creation cannot execute workspace code. The ID is recorded before start, so
    // the host can remove a running container after terminating this plugin.
    let result = async {
        let created = capture(process, None, Group::Own, COMMAND_LIMIT).await?;

        if !created.status.success() {
            return Ok(created);
        }

        let id = std::fs::read_to_string(&cidfile)?;
        let id = id.trim();

        if !(12..=128).contains(&id.len()) || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(invalid("Container runtime returned an invalid container ID."));
        }

        let mut start = Command::new(&sandbox.runtime);
        start.args(["start", "--attach", id]).current_dir(root);
        capture(start, None, Group::Own, limit).await
    }
    .await;

    let cleanup = sandbox.remove(&cidfile).await;
    let remove_dir = if cleanup.is_ok() { std::fs::remove_dir_all(&cid_dir) } else { Ok(()) };

    match (result, cleanup, remove_dir) {
        (Ok(output), Ok(()), Ok(())) => Ok(output),
        (Err(error), Ok(()), Ok(())) => Err(error),

        (result, cleanup, remove_dir) => {
            let message = [
                result.err().map(|error| error.to_string()),
                cleanup.err().map(|error| format!("container cleanup failed: {error}")),
                remove_dir.err().map(|error| format!("temporary cleanup failed: {error}")),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("; ");

            Err(std::io::Error::other(message))
        }
    }
}

pub(super) fn cid_dir() -> std::io::Result<std::path::PathBuf> {
    let parent = std::env::var_os("KRABB_SANDBOX_TRACKING")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);

    for _ in 0..16 {
        let nonce = TEMP_FILES.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!("krabb-container-{}-{nonce}", std::process::id()));

        match std::fs::create_dir(&path) {
            Ok(()) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))?;
                }

                return Ok(path);
            }

            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }

    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "Could not allocate a private container ID file.",
    ))
}

pub(super) fn invalid(message: &str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidInput, message)
}

#[cfg(test)]
mod windows_shell_environment {
    #[test]
    fn cmd_never_runs_programs_from_the_workspace_directory() {
        let process = super::windows_shell(tokio::process::Command::new("cmd"), "findstr x");

        let found = process.as_std().get_envs().any(|(name, value)| {
            name == "NoDefaultCurrentDirectoryInExePath" && value == Some("1".as_ref())
        });

        assert!(found);
        assert_eq!(process.as_std().get_program(), "cmd");
    }

    #[test]
    fn cmd_starts_in_a_drive_path_without_the_verbatim_prefix() {
        use std::path::Path;

        let directory = |path: &str| super::shell_directory(Path::new(path));

        assert_eq!(directory(r"\\?\C:\work"), Path::new(r"C:\work"));
        assert_eq!(directory(r"\\?\UNC\server\share"), Path::new(r"\\?\UNC\server\share"));
        assert_eq!(directory("/tmp/work"), Path::new("/tmp/work"));
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn cmd_receives_quoted_words_unchanged() {
        let line = r#"echo "a & b" "c\d""#;

        let output =
            super::windows_shell(tokio::process::Command::new("cmd"), line).output().await.unwrap();

        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), r#""a & b" "c\d""#);
    }
}
