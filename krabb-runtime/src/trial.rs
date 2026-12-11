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
    if !crate::system::executes_account_files() {
        #[cfg(unix)]
        return delegate(root, &path, id);

        #[cfg(not(unix))]
        return skipped(id);
    }

    local(root, path, id, config)
}

/// Leaves the check to the service, which no process here can run as on Windows.
#[cfg(not(unix))]
fn skipped(id: &str) -> Result<(), PluginError> {
    eprintln!(
        "Plugin {id} is checked when the service starts it, since an administrator does not run \
         plugins on a system install."
    );

    Ok(())
}

/// Runs the start check in this process.
fn local(root: &Path, path: PathBuf, id: &str, config: &Config) -> Result<(), PluginError> {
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

/// The most a check run as the service account may print: one short verdict.
#[cfg(unix)]
const VERDICT_LIMIT: usize = 16 * 1024;

/// The longest reason from that check that root repeats.
#[cfg(unix)]
const REASON_LIMIT: usize = 1000;

/// What `krabb plugin trial` prints: why the start check failed, or nothing when it passed.
#[derive(Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Verdict {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

/// Runs the start check of the staged image at PATH as the service account: this executable,
/// dropped to that account, receives the image's bytes on stdin, so root opens only files it
/// wrote itself and acts on nothing but the verdict.
#[cfg(unix)]
fn delegate(root: &Path, path: &Path, id: &str) -> Result<(), PluginError> {
    use std::io::Read;

    let (manifest, binary) = staged(path)?;

    let home = root.as_os_str().to_owned();
    let mut command = crate::system::account_command([
        "plugin".as_ref(),
        "trial".as_ref(),
        id.as_ref(),
        "--home".as_ref(),
        home.as_os_str(),
    ])?;

    let mut child = contain(&mut command).spawn()?;
    let mut input = child.stdin.take().ok_or("The start check took no input.")?;
    let output = child.stdout.take().ok_or("The start check gave no output.")?;

    // Each pipe has its own thread, so a check that stops reading or never exits cannot hold
    // root past the deadline.
    std::thread::spawn(move || send(&mut input, &manifest, binary));

    let (sender, receiver) = std::sync::mpsc::channel();

    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let read = output.take(VERDICT_LIMIT as u64 + 1).read_to_end(&mut bytes);

        let _ = sender.send(read.map(|_| bytes));
    });

    let Some(status) = finish(&mut child, LIMIT * 2)? else {
        return Err(format!(
            "Plugin {id} did not finish its start check within {} seconds.",
            (LIMIT * 2).as_secs()
        )
        .into());
    };

    let bytes =
        receiver.recv_timeout(Duration::from_secs(1)).ok().and_then(Result::ok).unwrap_or_default();

    verdict(id, status.success(), &bytes)
}

/// COMMAND set up for a check run as the service account: in a session of its own, so neither
/// it nor the plugin it starts holds root's terminal, with only the verdict on stdout read back
/// and its stderr dropped, since that account controls what it prints.
#[cfg(unix)]
fn contain(command: &mut std::process::Command) -> &mut std::process::Command {
    krabb_process::isolate_session(command)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
}

/// Waits up to LIMIT for CHILD, a session leader from `contain`; past it, ends its whole
/// process group, so a plugin the check started does not outlive it, and returns `None`.
#[cfg(unix)]
fn finish(
    child: &mut std::process::Child,
    limit: Duration,
) -> std::io::Result<Option<std::process::ExitStatus>> {
    let deadline = std::time::Instant::now() + limit;

    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }

        if std::time::Instant::now() >= deadline {
            if let Some(group) = rustix::process::Pid::from_raw(child.id() as i32) {
                let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
            }

            let _ = child.kill();
            let _ = child.wait();

            return Ok(None);
        }

        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The staged manifest and binary beside PATH, opened without following a link and only when
/// this process owns each step and each file has a single name, so the account that owns the
/// plugin folder cannot point root at another file.
#[cfg(unix)]
fn staged(path: &Path) -> Result<(Vec<u8>, std::fs::File), PluginError> {
    use rustix::fs::{Mode, OFlags};

    let unreadable = || -> PluginError { "The staged plugin could not be read.".into() };

    let name = path.file_name().ok_or_else(unreadable)?;
    let stage = path.parent().and_then(Path::parent).ok_or_else(unreadable)?;
    let owner = rustix::process::geteuid().as_raw();

    let directory = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let file = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;

    let own = |opened: rustix::fd::OwnedFd, folder: bool| -> Result<_, PluginError> {
        let stat = rustix::fs::fstat(&opened).map_err(|_| unreadable())?;
        let kind = rustix::fs::FileType::from_raw_mode(stat.st_mode);

        let expected = if folder {
            kind == rustix::fs::FileType::Directory
        } else {
            kind == rustix::fs::FileType::RegularFile && stat.st_nlink == 1
        };

        if !expected || stat.st_uid != owner {
            return Err(unreadable());
        }

        Ok(opened)
    };

    let stage = own(rustix::fs::open(stage, directory, Mode::empty())?, true)?;
    let bin = own(rustix::fs::openat(&stage, "bin", directory, Mode::empty())?, true)?;
    let binary = own(rustix::fs::openat(&bin, name, file, Mode::empty())?, false)?;
    let manifest =
        own(rustix::fs::openat(&stage, "krabb-plugin.toml", file, Mode::empty())?, false)?;

    let mut bytes = Vec::new();

    std::io::Read::read_to_end(
        &mut std::io::Read::take(std::fs::File::from(manifest), MANIFEST_LIMIT + 1),
        &mut bytes,
    )?;

    if bytes.len() as u64 > MANIFEST_LIMIT {
        return Err("The staged plugin manifest is too large.".into());
    }

    Ok((bytes, std::fs::File::from(binary)))
}

/// Writes a plugin image as `krabb plugin trial` reads it: the manifest's length as eight
/// little-endian bytes, the manifest, then the binary up to the end.
#[cfg(unix)]
fn send(
    output: &mut impl std::io::Write,
    manifest: &[u8],
    mut binary: impl std::io::Read,
) -> std::io::Result<()> {
    output.write_all(&(manifest.len() as u64).to_le_bytes())?;
    output.write_all(manifest)?;
    std::io::copy(&mut binary, output)?;
    output.flush()
}

/// Reads a plugin image `send` wrote into FOLDER as its manifest and `bin/NAME`, refusing one
/// beyond the manifest or archive limits.
fn receive(input: &mut impl std::io::Read, folder: &Path, name: &str) -> Result<(), PluginError> {
    use std::io::{Read, Write};

    let mut length = [0_u8; 8];

    input.read_exact(&mut length)?;

    let length = u64::from_le_bytes(length);

    if length > MANIFEST_LIMIT {
        return Err("The plugin manifest is too large.".into());
    }

    let mut manifest = Vec::new();

    input.take(length).read_to_end(&mut manifest)?;

    if manifest.len() as u64 != length {
        return Err("The plugin manifest ended early.".into());
    }

    std::fs::write(folder.join("krabb-plugin.toml"), manifest)?;
    std::fs::create_dir(folder.join("bin"))?;

    let mut options = std::fs::OpenOptions::new();

    options.write(true).create_new(true);

    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o700);

    let mut binary = options.open(folder.join("bin").join(name))?;
    let copied = std::io::copy(&mut input.take(ARCHIVE_EXPANDED + 1), &mut binary)?;

    if copied > ARCHIVE_EXPANDED {
        return Err("The plugin binary is too large.".into());
    }

    binary.flush()?;

    Ok(())
}

/// The start check `krabb plugin trial` runs as the service account on the image it receives
/// on stdin, inside ROOT's plugin folder.
pub(crate) fn answer(root: &Path, id: &str) -> Verdict {
    let checked = (|| {
        if !valid(id) {
            return Err(PluginError::from(format!("Invalid plugin ID: {id}.")));
        }

        let config = load_config_at(root)?;
        let image = Scratch::new(root, id)?;
        let name = plugin_name(id);

        receive(&mut std::io::stdin().lock(), &image.path, &name)?;

        local(root, image.path.join("bin").join(name), id, &config)
    })();

    Verdict { error: checked.err().map(|error| sentence(error.to_string())) }
}

/// What root concludes from the check it ran as the service account: that account can change
/// its own processes, so BYTES are read as untrusted text and only ever decide pass or fail.
#[cfg(unix)]
fn verdict(id: &str, exited: bool, bytes: &[u8]) -> Result<(), PluginError> {
    let failed = || -> PluginError {
        format!("Plugin {id}'s start check did not run as the {} account.", crate::system::ACCOUNT)
            .into()
    };

    if !exited || bytes.len() > VERDICT_LIMIT {
        return Err(failed());
    }

    let verdict = serde_json::from_slice::<Verdict>(bytes).map_err(|_| failed())?;

    let Some(reason) = verdict.error else {
        return Ok(());
    };

    let reason = crate::terminal::printable(&reason).replace(['\n', '\t'], " ");
    let reason = reason.chars().take(REASON_LIMIT).collect::<String>();

    Err(sentence(reason).into())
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
    fn an_image_sent_to_the_account_arrives_whole() {
        let folder = crate::tests::test_root("trial-receive");

        std::fs::create_dir_all(&folder).unwrap();

        let mut sent = Vec::new();

        send(&mut sent, b"id = \"memory\"\n", &b"binary"[..]).unwrap();
        receive(&mut sent.as_slice(), &folder, "krabb-plugin-memory").unwrap();

        let manifest = std::fs::read(folder.join("krabb-plugin.toml")).unwrap();
        let binary = std::fs::read(folder.join("bin").join("krabb-plugin-memory")).unwrap();

        assert_eq!(manifest, b"id = \"memory\"\n");
        assert_eq!(binary, b"binary");

        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn an_image_with_an_oversized_or_short_manifest_is_refused() {
        let folder = crate::tests::test_root("trial-refuse");

        std::fs::create_dir_all(&folder).unwrap();

        let oversized = (MANIFEST_LIMIT + 1).to_le_bytes();

        assert!(receive(&mut oversized.as_slice(), &folder, "plugin").is_err());

        let mut short = 10_u64.to_le_bytes().to_vec();

        short.extend_from_slice(b"id");

        assert!(receive(&mut short.as_slice(), &folder, "plugin").is_err());
        assert!(!folder.join("bin").exists());

        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn root_acts_only_on_a_strict_verdict() {
        assert!(verdict("memory", true, b"{}").is_ok());

        let failed = verdict("memory", true, br#"{"error":"Bad\u001b[2J handshake.\nAgain"}"#)
            .unwrap_err()
            .to_string();

        assert!(!failed.contains('\u{1b}') && !failed.contains('\n'), "{failed}");
        assert!(failed.contains("handshake"), "{failed}");

        for bytes in [&b"{}"[..], b"{\"error\":null,\"keep\":[\"memory\"]}", b"passed", b""] {
            let exited = bytes != b"{}";

            assert!(verdict("memory", exited, bytes).is_err(), "{bytes:?}");
        }

        let oversized = format!("{{\"error\":\"{}\"}}", "x".repeat(VERDICT_LIMIT));

        assert!(verdict("memory", true, oversized.as_bytes()).is_err());

        let long = format!("{{\"error\":\"{}\"}}", "x".repeat(REASON_LIMIT * 2));
        let reason = verdict("memory", true, long.as_bytes()).unwrap_err().to_string();

        assert!(reason.chars().count() <= REASON_LIMIT + 1, "{}", reason.len());
    }

    #[cfg(unix)]
    #[test]
    fn a_check_as_the_account_has_its_own_session_and_no_stderr() {
        let mut command = std::process::Command::new("sleep");

        command.arg("30");

        let mut child = contain(&mut command).spawn().unwrap();

        assert!(child.stderr.is_none() && child.stdout.is_some() && child.stdin.is_some());

        #[cfg(target_os = "linux")]

        assert_eq!(
            std::fs::read_link(format!("/proc/{}/fd/2", child.id())).unwrap(),
            Path::new("/dev/null")
        );

        let id = rustix::process::Pid::from_raw(child.id() as i32).unwrap();
        let session = rustix::process::getsid(Some(id)).unwrap();

        assert_eq!(session, id);
        assert_ne!(session, rustix::process::getsid(None).unwrap());

        assert!(finish(&mut child, Duration::ZERO).unwrap().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_check_past_its_deadline_ends_with_what_it_started() {
        let marker = crate::tests::test_root("trial-grandchild");
        let script = format!("(sleep 1; touch '{}') & sleep 30", marker.display());

        let mut command = std::process::Command::new("sh");

        command.args(["-c", &script]);

        let mut child = contain(&mut command).spawn().unwrap();

        std::thread::sleep(Duration::from_millis(200));

        assert!(finish(&mut child, Duration::from_millis(100)).unwrap().is_none());

        std::thread::sleep(Duration::from_millis(1500));

        assert!(!marker.exists(), "a process the check started outlived it");

        let mut quick = std::process::Command::new("sh");

        quick.args(["-c", "exit 0"]);

        let mut child = contain(&mut quick).spawn().unwrap();

        assert!(finish(&mut child, LIMIT).unwrap().is_some_and(|status| status.success()));
    }

    #[cfg(unix)]
    #[test]
    fn root_reads_only_its_own_staged_files() {
        let stage = crate::tests::test_root("trial-staged");
        let binary = stage.join("bin").join("krabb-plugin-memory");

        std::fs::create_dir_all(stage.join("bin")).unwrap();
        std::fs::write(stage.join("krabb-plugin.toml"), "id = \"memory\"\n").unwrap();
        std::fs::write(&binary, "binary").unwrap();

        let (manifest, _) = staged(&binary).unwrap();

        assert_eq!(manifest, b"id = \"memory\"\n");

        let elsewhere = stage.join("elsewhere");

        std::fs::rename(&binary, &elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &binary).unwrap();

        assert!(staged(&binary).is_err());

        std::fs::remove_file(&binary).unwrap();
        std::fs::hard_link(&elsewhere, &binary).unwrap();

        assert!(staged(&binary).is_err());

        let linked = crate::tests::test_root("trial-linked");

        std::os::unix::fs::symlink(&stage, &linked).unwrap();

        assert!(staged(&linked.join("bin").join("krabb-plugin-memory")).is_err());

        std::fs::remove_file(&linked).unwrap();
        std::fs::remove_dir_all(&stage).unwrap();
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
