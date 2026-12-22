//! The per-user service on Windows: a Task Scheduler task that starts Krabb when its person signs
//! in, since a Windows Service needs an administrator and runs apart from the person's session.
//!
//! A scheduled task cannot set variables and shows a console program's window, so the task runs
//! `krabb-launcher`, a windowless program, with `--task`. The launcher starts the daemon with the
//! service's variables and a hidden console of its own, inside a job that ends with it, starting
//! it again whenever it ends unless a stop asked it to. Tasks earlier releases registered run
//! `krabb-daemon --task` through `conhost --headless` until an update registers them again.

#[cfg(target_os = "windows")]
mod transfer;

#[cfg(target_os = "windows")]
pub(crate) use transfer::{MOVED, Moved, during_update, pending, transfer};

#[cfg(any(target_os = "windows", test))]
use std::path::{Path, PathBuf};

#[cfg(target_os = "windows")]
use crate::*;

/// The task's name in the person's Task Scheduler library.
#[cfg(target_os = "windows")]
pub(crate) const TASK: &str = "Krabb";

/// How long the daemon may take to answer a request to end.
#[cfg(target_os = "windows")]
const SHUTDOWN_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// How long a start waits for the launcher, so a command right after it finds the service running.
#[cfg(target_os = "windows")]
const START_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// How long a start waits before it asks Task Scheduler again.
#[cfg(target_os = "windows")]
const START_RETRY: std::time::Duration = std::time::Duration::from_secs(2);

/// How long a launcher retries its lock, which a command that checks for one holds for a moment.
#[cfg(target_os = "windows")]
const LAUNCHER_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// How long a stop waits for the daemon to end on its own before ending the task.
#[cfg(target_os = "windows")]
const STOP_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// The longest pause before the launcher starts a failed daemon again.
#[cfg(target_os = "windows")]
const RESTART_CAP: std::time::Duration = std::time::Duration::from_secs(60);

/// What the launcher needs, saved beside the task definition because a task holds neither.
#[cfg(target_os = "windows")]
#[derive(Debug, serde::Deserialize, serde::Serialize)]
pub(crate) struct Saved {
    pub daemon: PathBuf,
    pub variables: std::collections::BTreeMap<String, String>,
}

/// Where the launcher's settings for the task definition at PATH live.
#[cfg(target_os = "windows")]
pub(crate) fn saved_path(path: &Path) -> PathBuf {
    path.with_file_name("service-environment.json")
}

/// The marker a stop leaves beside the settings, so the launcher ends with the daemon instead
/// of starting it again.
#[cfg(target_os = "windows")]
fn stop_path(path: &Path) -> PathBuf {
    path.with_file_name("service-stop")
}

/// The lock a running launcher holds beside the settings at PATH.
#[cfg(target_os = "windows")]
const LAUNCHER: &str = ".logon.lock";

/// The running launcher's process ID, for a stop it does not answer.
#[cfg(target_os = "windows")]
fn launcher_path(path: &Path) -> PathBuf {
    path.with_file_name("service-launcher.pid")
}

/// Whether a launcher for the task at PATH runs, which Task Scheduler may no longer show after
/// ending the task.
#[cfg(target_os = "windows")]
fn launching(path: &Path) -> std::io::Result<bool> {
    crate::held(path.parent().unwrap_or(Path::new(".")), LAUNCHER)
}

/// The launcher beside the daemon at DAEMON.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn launcher(daemon: &Path) -> PathBuf {
    daemon.with_file_name("krabb-launcher.exe")
}

/// The task definition for the account SID that runs LAUNCHER with the settings at SAVED.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn definition(launcher: &Path, saved: &Path, sid: &str) -> String {
    let arguments = format!("--task \"{}\"", saved.display());

    let escape = |value: &str| {
        value.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
    };

    let (sid, command, arguments) =
        (escape(sid), escape(&launcher.display().to_string()), escape(&arguments));

    // The launcher restarts a failed daemon itself; Task Scheduler only retries a failed launch.
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Runs Krabb while its person is signed in.</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{sid}</UserId>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{sid}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>true</StartWhenAvailable>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>true</Hidden>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <RestartOnFailure>
      <Interval>PT1M</Interval>
      <Count>999</Count>
    </RestartOnFailure>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{command}</Command>
      <Arguments>{arguments}</Arguments>
    </Exec>
  </Actions>
</Task>
"#
    )
}

/// TEXT as UTF-16 with a byte order mark, which Task Scheduler expects for an imported task.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn utf16(text: &str) -> Vec<u8> {
    let mut bytes = vec![0xFF, 0xFE];

    bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    bytes
}

/// The account SID in a line of `whoami /user /fo csv /nh`.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn sid(line: &str) -> Option<String> {
    let sid = line.trim().rsplit(',').next()?.trim().trim_matches('"');

    sid.starts_with("S-1-").then(|| sid.to_owned())
}

/// Whether this Windows install runs as a logon task: not a system install, and not one an
/// earlier release installed as a Windows Service, which keeps working until it moves. A moved
/// service can linger, marked for deletion, while a program still holds it open.
#[cfg(target_os = "windows")]
pub(crate) fn chosen() -> bool {
    !krabb_file::system() && (installed(&crate::service_path()) || !windows_service_present())
}

#[cfg(target_os = "windows")]
fn windows_service_present() -> bool {
    std::process::Command::new("sc.exe")
        .args(["query", "Krabb"])
        .output()
        .is_ok_and(|output| output.status.success())
}

/// Whether the definition at PATH is a logon task Krabb registered. Settings beside a Windows
/// Service record are left from a task that an older release's rollback replaced.
#[cfg(target_os = "windows")]
pub(crate) fn installed(path: &Path) -> bool {
    use std::io::Read;

    let mut start = [0; 2];

    let read = std::fs::File::open(path).and_then(|mut file| file.read_exact(&mut start));

    saved_path(path).is_file() && read.is_ok() && task_text(&start)
}

/// Whether a definition starting with START is a task definition, which Krabb writes as UTF-16.
#[cfg(any(target_os = "windows", test))]
fn task_text(start: &[u8]) -> bool {
    start.starts_with(&[0xFF, 0xFE])
}

/// Removes a task left beside the Windows Service record at PATH, so only the service runs.
#[cfg(target_os = "windows")]
pub(crate) fn retire(path: &Path) -> Result<(), PluginError> {
    if saved_path(path).is_file() && !installed(path) {
        remove(path)?;
    }

    Ok(())
}

#[cfg(target_os = "windows")]
pub(crate) fn load(path: &Path) -> Result<Saved, PluginError> {
    read(&saved_path(path))
}

/// The settings saved at SAVED.
#[cfg(target_os = "windows")]
fn read(saved: &Path) -> Result<Saved, PluginError> {
    let bytes = krabb_file::load(saved, 1024 * 1024)?.ok_or(
        "The logon task's settings are missing, so reinstall it with `krabb service install --force`.",
    )?;

    Ok(serde_json::from_slice(&bytes).map_err(|_| "The logon task's settings are invalid.")?)
}

/// The variables the logon task at PATH runs the daemon with.
#[cfg(target_os = "windows")]
pub(crate) fn environment(path: &Path) -> Option<Vec<(String, String)>> {
    load(path).ok().map(|saved| saved.variables.into_iter().collect())
}

/// The signed-in account's SID, which names the person to Task Scheduler for local, Microsoft,
/// and work accounts alike.
#[cfg(target_os = "windows")]
fn account() -> Result<String, PluginError> {
    let output =
        command_output(std::process::Command::new("whoami").args(["/user", "/fo", "csv", "/nh"]))?;

    sid(&String::from_utf8_lossy(&output.stdout))
        .ok_or_else(|| "Could not tell which account is signed in.".into())
}

/// Saves the settings and definition at PATH and registers the task, putting the previous files
/// back when anything fails. Like the other systems' definitions, this never restarts a running
/// daemon: its callers start, stop, or restart it, and the daemon may be one of them.
#[cfg(target_os = "windows")]
pub(crate) fn install(
    daemon: &Path,
    environment: &[(String, String)],
    path: &Path,
) -> Result<(), PluginError> {
    let saved = saved_path(path);
    let account = account()?;
    let launcher = launcher(daemon);

    if !launcher.is_file() {
        return Err(format!(
            "{} is missing, so the logon task cannot start Krabb.\nReinstall Krabb to restore it.",
            launcher.display()
        )
        .into());
    }

    let settings =
        Saved { daemon: daemon.to_path_buf(), variables: environment.iter().cloned().collect() };

    let previous = [&saved, path].map(|file| std::fs::read(file).ok());

    let registered = (|| -> Result<(), PluginError> {
        krabb_file::save(&saved, serde_json::to_vec(&settings)?)?;
        krabb_file::private(&saved)?;
        krabb_file::save(path, utf16(&definition(&launcher, &saved, &account)))?;

        let file = path.display().to_string();

        schtasks(&["/Create", "/TN", TASK, "/XML", &file, "/F"], "register the logon task")
    })();

    if registered.is_err() {
        for (file, bytes) in [&saved, path].into_iter().zip(previous) {
            let _ = match bytes {
                Some(bytes) => krabb_file::save(file, bytes),
                None => std::fs::remove_file(file),
            };
        }
    }

    registered
}

/// Registers the task at PATH again from its saved settings, with ENVIRONMENT when given.
#[cfg(target_os = "windows")]
pub(crate) fn reinstall(
    path: &Path,
    environment: Option<&[(String, String)]>,
) -> Result<(), PluginError> {
    let saved = load(path)?;
    let current = saved.variables.into_iter().collect::<Vec<_>>();

    install(&saved.daemon, environment.unwrap_or(&current), path)
}

/// Places the launcher from STAGED beside the daemon the task at PATH runs, or else this
/// installation's, then registers the task again when an earlier release registered it to run
/// through `conhost`. Returns whether it registered the task. The update stopped the task, so
/// no launcher runs and its file can be replaced.
#[cfg(target_os = "windows")]
pub(crate) fn upgrade(path: &Path, staged: &Path) -> Result<bool, PluginError> {
    let saved = installed(path).then(|| load(path).ok()).flatten();

    let daemon = match saved {
        Some(saved) => saved.daemon,
        None => crate::service::daemon_executable()?,
    };

    let target = launcher(&daemon);
    let temporary = target.with_file_name(".krabb-launcher.exe.tmp");

    std::fs::copy(staged, &temporary)?;
    std::fs::rename(&temporary, &target)?;

    if !installed(path) {
        return Ok(false);
    }

    let registered = std::fs::read(path)?;

    if !String::from_utf16_lossy(&utf16_units(&registered)).contains("<Command>conhost.exe") {
        return Ok(false);
    }

    reinstall(path, None)?;
    Ok(true)
}

/// The UTF-16 units of BYTES written by `utf16`, without the byte order mark.
#[cfg(any(target_os = "windows", test))]
fn utf16_units(bytes: &[u8]) -> Vec<u16> {
    bytes
        .get(2..)
        .unwrap_or_default()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect()
}

/// Stops the task and removes it with its saved settings.
#[cfg(target_os = "windows")]
pub(crate) fn remove(path: &Path) -> Result<(), PluginError> {
    act(path, ServiceAction::Stop)?;

    // A task already deleted by hand leaves only its files to remove.
    if state()? != ServiceState::NotInstalled {
        schtasks(&["/Delete", "/TN", TASK, "/F"], "remove the logon task")?;
    }

    match std::fs::remove_file(saved_path(path)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// Starts, stops, or restarts the task defined at PATH. A stop marks itself and asks the daemon
/// to end, so the launcher ends with it, and ends the launcher only when it does not. A restart
/// only asks the daemon to end: the launcher starts it again, which works when the daemon asks
/// for it too.
#[cfg(target_os = "windows")]
pub(crate) fn act(path: &Path, action: ServiceAction) -> Result<(), PluginError> {
    let state = state()?;

    if state == ServiceState::NotInstalled && action != ServiceAction::Stop {
        return Err(
            "The logon task is missing, so reinstall it with `krabb service install --force`."
                .into(),
        );
    }

    let running = state == ServiceState::Active || launching(path)?;

    match action {
        ServiceAction::Start if running => Ok(()),
        ServiceAction::Stop if !running => Ok(()),
        ServiceAction::Restart if running => shutdown(path),

        ServiceAction::Start | ServiceAction::Restart => {
            let _ = std::fs::remove_file(stop_path(path));

            start(path)
        }

        ServiceAction::Stop => stop(path),
    }
}

/// Starts the task at PATH and waits until its launcher runs.
///
/// Task Scheduler ignores a start while it still counts the last run, which it does for a moment
/// after a stop, so the start is asked for again until a launcher holds its lock.
#[cfg(target_os = "windows")]
fn start(path: &Path) -> Result<(), PluginError> {
    let deadline = std::time::Instant::now() + START_WAIT;

    while std::time::Instant::now() < deadline {
        schtasks(&["/Run", "/TN", TASK], "start the logon task")?;

        let retry = std::time::Instant::now() + START_RETRY;

        while std::time::Instant::now() < retry {
            if launching(path)? {
                return Ok(());
            }

            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }

    Err("The logon task did not start, so find the cause with `krabb doctor`.".into())
}

/// Stops the launcher of the task at PATH and the daemon it runs, waiting until the launcher
/// lets go of its lock, so no process holds the binaries an update replaces.
#[cfg(target_os = "windows")]
fn stop(path: &Path) -> Result<(), PluginError> {
    krabb_file::save(stop_path(path), b"")?;
    shutdown(path)?;

    let released = || {
        let deadline = std::time::Instant::now() + STOP_WAIT;

        while std::time::Instant::now() < deadline {
            if matches!(launching(path), Ok(false)) {
                return true;
            }

            std::thread::sleep(std::time::Duration::from_secs(1));
        }

        false
    };

    if released() {
        return Ok(());
    }

    // The job ends the daemon with its launcher, so ending the launcher's tree ends both.
    let _ = schtasks(&["/End", "/TN", TASK], "stop the logon task");

    if let Ok(id) = std::fs::read_to_string(launcher_path(path)) {
        let _ = command_output(std::process::Command::new("taskkill.exe").args([
            "/PID",
            id.trim(),
            "/T",
            "/F",
        ]));
    }

    if released() {
        Ok(())
    } else {
        Err("The logon task did not stop, so end krabb-launcher.exe and krabb-daemon.exe in Task \
             Manager."
            .into())
    }
}

/// Asks the daemon of the task at PATH to end, through its own home, giving up after a while
/// when it does not answer.
#[cfg(target_os = "windows")]
fn shutdown(path: &Path) -> Result<(), PluginError> {
    let home = load(path)?
        .variables
        .get("KRABB_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(crate::home::home);

    let _ = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().ok()?;
        let call = crate::ipc::call(&home, "shutdown", serde_json::json!({}));

        // A timeout needs the runtime's timer when it is made, so it is made inside the runtime.
        runtime.block_on(async { tokio::time::timeout(SHUTDOWN_WAIT, call).await }).ok()
    })
    .join();

    Ok(())
}

/// The task's state. Only whether the task exists comes from Task Scheduler, through the exit
/// status, since `schtasks` translates the state it prints. PowerShell reports it in English, but
/// loading its module for each command is slow. The launcher's lock tells whether it runs.
#[cfg(target_os = "windows")]
pub(crate) fn state() -> Result<ServiceState, PluginError> {
    let program = krabb_process::elevation::system("schtasks.exe");
    let query = command_output(std::process::Command::new(program).args(["/Query", "/TN", TASK]))?;

    if !query.status.success() {
        return Ok(ServiceState::NotInstalled);
    }

    Ok(if launching(&crate::service_path())? {
        ServiceState::Active
    } else {
        ServiceState::Inactive
    })
}

#[cfg(target_os = "windows")]
fn schtasks(args: &[&str], what: &str) -> Result<(), PluginError> {
    let program = krabb_process::elevation::system("schtasks.exe");
    let output = command_output(std::process::Command::new(program).args(args))?;

    if output.status.success() {
        return Ok(());
    }

    Err(format!("Could not {what}. {}", windows_command_detail(&output)).into())
}

/// Runs the daemon with the settings saved at SAVED, starting it again whenever it ends: at
/// once after it ends cleanly, as a restart does, and after a pause that grows up to
/// `RESTART_CAP` after a failure. It ends when a stop made after it started asks it to, and
/// leaves the work to a launcher that already runs, such as one a forced end left behind.
#[cfg(target_os = "windows")]
pub async fn task(saved: PathBuf) -> Result<(), PluginError> {
    let settings = read(&saved)?;
    let folder = saved.parent().ok_or("The logon task's settings have no folder.")?;

    let _launcher = match crate::lock_at_timeout(folder, LAUNCHER, LAUNCHER_WAIT) {
        Ok(lock) => lock,
        Err(error) if error.kind() == std::io::ErrorKind::TimedOut => return Ok(()),
        Err(error) => return Err(error.into()),
    };

    krabb_file::save(launcher_path(&saved), std::process::id().to_string())?;

    let stop = stop_path(&saved);
    let launched = std::time::SystemTime::now();

    // A stop before this sign-in no longer applies; one made after it starts does.
    let stopped = || {
        let made = std::fs::metadata(&stop).and_then(|metadata| metadata.modified());

        match made {
            Ok(made) if made >= launched => true,

            Ok(_) => {
                let _ = std::fs::remove_file(&stop);
                false
            }

            Err(_) => false,
        }
    };

    let mut pause = std::time::Duration::from_secs(1);

    while !stopped() {
        let started = std::time::Instant::now();
        let status = run(&settings).await?;

        // A daemon that ran a while, or ended on purpose, starts again quickly.
        if status.success() || started.elapsed() > RESTART_CAP * 5 {
            pause = std::time::Duration::from_secs(1);
        }

        let resume = std::time::Instant::now() + pause;

        while std::time::Instant::now() < resume && !stopped() {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }

        if !status.success() {
            pause = (pause * 2).min(RESTART_CAP);
        }
    }

    let _ = std::fs::remove_file(&stop);

    Ok(())
}

/// Runs the daemon SETTINGS name once, with their variables, inside a job that ends it when
/// this launcher ends. Its hidden console is shared by the plugins and commands it starts, so
/// none of them opens a window.
#[cfg(target_os = "windows")]
async fn run(settings: &Saved) -> Result<std::process::ExitStatus, PluginError> {
    use std::os::windows::process::CommandExt;

    let job = krabb_process::TerminalJob::new()?;
    let flags = krabb_process::CREATE_SUSPENDED | krabb_process::HIDDEN;

    let mut child = std::process::Command::new(&settings.daemon)
        .envs(&settings.variables)
        .creation_flags(flags)
        .spawn()?;

    if let Err(error) = job.assign_and_resume(child.id()) {
        let _ = child.kill();

        return Err(error.into());
    }

    let status = tokio::task::spawn_blocking(move || child.wait()).await??;

    drop(job);
    Ok(status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_logon_task_runs_the_windowless_launcher_for_its_person() {
        let launcher = Path::new(r"C:\Users\A&B\AppData\Local\Krabb\bin\krabb-launcher.exe");

        // Only Windows reads a backslash as a separator.
        if cfg!(windows) {
            assert_eq!(super::launcher(&launcher.with_file_name("krabb-daemon.exe")), launcher);
        }

        let task = definition(
            launcher,
            Path::new(r"C:\Users\Ada\AppData\Roaming\Krabb\service-environment.json"),
            "S-1-5-21-1&2",
        );

        assert!(task.contains("<UserId>S-1-5-21-1&amp;2</UserId>"));
        assert!(task.contains("<LogonType>InteractiveToken</LogonType>"));
        assert!(task.contains(
            r"<Command>C:\Users\A&amp;B\AppData\Local\Krabb\bin\krabb-launcher.exe</Command>"
        ));

        assert!(task.contains(r"<Arguments>--task &quot;C:\Users\Ada\AppData\Roaming\Krabb\service-environment.json&quot;</Arguments>"));
        assert!(!task.contains("conhost"));
        assert!(task.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"));

        let bytes = utf16("<T/>");

        assert_eq!(&bytes[..4], &[0xFF, 0xFE, b'<', 0]);
        assert_eq!(String::from_utf16_lossy(&utf16_units(&bytes)), "<T/>");
        assert!(utf16_units(&[0xFF]).is_empty());
        assert!(task_text(&bytes));
        assert!(!task_text(b"<service>"));
        assert_eq!(
            sid("\"desk\\ada\",\"S-1-5-21-7-8-9-1001\"\r\n").as_deref(),
            Some("S-1-5-21-7-8-9-1001")
        );

        assert_eq!(sid("\"desk\\ada\",\"\""), None);
    }
}
