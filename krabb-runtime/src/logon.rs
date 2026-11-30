//! The per-user service on Windows: a Task Scheduler task that starts Krabb when its person signs
//! in, since a Windows Service needs an administrator and runs apart from the person's session.
//!
//! A scheduled task cannot set variables and shows a console program's window, so the task starts
//! the daemon through a headless console with `--task`, and the daemon starts itself again with
//! the service's variables inside a job that ends with it.

#[cfg(any(target_os = "windows", test))]
use std::path::Path;

#[cfg(target_os = "windows")]
use std::path::PathBuf;

#[cfg(any(target_os = "windows", test))]
use crate::*;

/// The task's name in the person's Task Scheduler library.
#[cfg(target_os = "windows")]
pub(crate) const TASK: &str = "Krabb";

/// The service's variables beside the task definition at PATH, which `--task` reads.
#[cfg(target_os = "windows")]
pub(crate) fn environment_path(path: &Path) -> PathBuf {
    path.with_file_name("service-environment.json")
}

/// The task definition for USER that runs DAEMON with the variables saved at ENVIRONMENT.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn definition(daemon: &Path, environment: &Path, user: &str) -> String {
    let arguments =
        format!("--headless \"{}\" --task \"{}\"", daemon.display(), environment.display());

    let escape = |value: &str| {
        value.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
    };

    let (user, arguments) = (escape(user), escape(&arguments));

    // A failed daemon starts again after a minute, and the task never times out.
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Runs Krabb while its person is signed in.</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{user}</UserId>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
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
      <Command>conhost.exe</Command>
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

/// Whether this Windows install runs as a logon task: not a system install, and not one an
/// earlier release installed as a Windows Service, which keeps working as it was.
#[cfg(target_os = "windows")]
pub(crate) fn chosen() -> bool {
    !krabb_file::system() && !windows_service_present()
}

#[cfg(target_os = "windows")]
fn windows_service_present() -> bool {
    std::process::Command::new("sc.exe")
        .args(["query", "Krabb"])
        .output()
        .is_ok_and(|output| output.status.success())
}

/// The person the task runs for, as Task Scheduler names them.
#[cfg(target_os = "windows")]
fn user() -> Result<String, PluginError> {
    let name = std::env::var("USERNAME").map_err(|_| "Could not tell who is signed in.")?;

    Ok(match std::env::var("USERDOMAIN") {
        Ok(domain) if !domain.is_empty() => format!("{domain}\\{name}"),
        _ => name,
    })
}

/// Saves the definition at PATH and the variables beside it, then registers the task.
#[cfg(target_os = "windows")]
pub(crate) fn install(
    daemon: &Path,
    environment: &[(String, String)],
    path: &Path,
) -> Result<(), PluginError> {
    let saved = environment_path(path);
    let variables = environment.iter().cloned().collect::<std::collections::BTreeMap<_, _>>();

    krabb_file::save(&saved, serde_json::to_vec(&variables)?)?;
    krabb_file::private(&saved)?;
    krabb_file::save(path, utf16(&definition(daemon, &saved, &user()?)))?;

    let path = path.display().to_string();

    schtasks(&["/Create", "/TN", TASK, "/XML", &path, "/F"], "register the logon task")
}

/// Ends the task and removes it with its saved variables.
#[cfg(target_os = "windows")]
pub(crate) fn remove(path: &Path) -> Result<(), PluginError> {
    let _ = schtasks(&["/End", "/TN", TASK], "stop the logon task");

    schtasks(&["/Delete", "/TN", TASK, "/F"], "remove the logon task")?;

    match std::fs::remove_file(environment_path(path)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// Starts, stops, or restarts the task.
#[cfg(target_os = "windows")]
pub(crate) fn act(action: ServiceAction) -> Result<(), PluginError> {
    match action {
        ServiceAction::Start => schtasks(&["/Run", "/TN", TASK], "start the logon task"),
        ServiceAction::Stop => schtasks(&["/End", "/TN", TASK], "stop the logon task"),

        ServiceAction::Restart => {
            let _ = schtasks(&["/End", "/TN", TASK], "stop the logon task");

            schtasks(&["/Run", "/TN", TASK], "start the logon task")
        }
    }
}

/// The task's state. PowerShell reports it in English whatever the system's language, unlike
/// `schtasks /Query`.
#[cfg(target_os = "windows")]
pub(crate) fn state() -> Result<ServiceState, PluginError> {
    let query = format!("(Get-ScheduledTask -TaskName '{TASK}' -ErrorAction Stop).State");

    let output = command_output(std::process::Command::new("powershell.exe").args([
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        &query,
    ]))?;

    if !output.status.success() {
        return Ok(ServiceState::NotInstalled);
    }

    Ok(task_state(&String::from_utf8_lossy(&output.stdout)))
}

/// The service state for a task STATE as PowerShell names it.
#[cfg(any(target_os = "windows", test))]
pub(crate) fn task_state(state: &str) -> ServiceState {
    match state.trim() {
        "Running" => ServiceState::Active,
        "Queued" => ServiceState::Starting,
        _ => ServiceState::Inactive,
    }
}

#[cfg(target_os = "windows")]
fn schtasks(args: &[&str], what: &str) -> Result<(), PluginError> {
    let output = command_output(std::process::Command::new("schtasks.exe").args(args))?;

    if output.status.success() {
        return Ok(());
    }

    Err(format!("Could not {what}. {}", windows_command_detail(&output)).into())
}

/// Runs the daemon with the variables saved at ENVIRONMENT, inside a job that ends it when this
/// launcher ends, so stopping the task stops the daemon too.
#[cfg(target_os = "windows")]
pub async fn task(environment: PathBuf) -> Result<(), PluginError> {
    use std::os::windows::process::CommandExt;

    let bytes = krabb_file::load(&environment, 1024 * 1024)?
        .ok_or("The logon task's variables are missing, so reinstall it with `krabb service install --force`.")?;

    let variables: std::collections::BTreeMap<String, String> =
        serde_json::from_slice(&bytes).map_err(|_| "The logon task's variables are invalid.")?;

    let job = krabb_process::TerminalJob::new()?;

    let mut child = std::process::Command::new(std::env::current_exe()?)
        .envs(variables)
        .creation_flags(krabb_process::CREATE_SUSPENDED)
        .spawn()?;

    if let Err(error) = job.assign_and_resume(child.id()) {
        let _ = child.kill();

        return Err(error.into());
    }

    let status = tokio::task::spawn_blocking(move || child.wait()).await??;

    if status.success() { Ok(()) } else { Err(format!("The daemon stopped with {status}.").into()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_logon_task_starts_the_daemon_headless_for_its_person() {
        let task = definition(
            Path::new(r"C:\Users\Ada\AppData\Local\Programs\Krabb\krabb-daemon.exe"),
            Path::new(r"C:\Users\Ada\AppData\Roaming\Krabb\service-environment.json"),
            r"DESK\Ada & Co",
        );

        assert!(task.contains("<UserId>DESK\\Ada &amp; Co</UserId>"));
        assert!(task.contains("<LogonType>InteractiveToken</LogonType>"));
        assert!(task.contains("<Command>conhost.exe</Command>"));
        assert!(task.contains("--headless &quot;C:\\Users\\Ada\\AppData\\Local\\Programs\\Krabb\\krabb-daemon.exe&quot; --task"));
        assert!(task.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"));

        let bytes = utf16("<T/>");

        assert_eq!(&bytes[..4], &[0xFF, 0xFE, b'<', 0]);
        assert_eq!(task_state("Running\r\n"), ServiceState::Active);
        assert_eq!(task_state("Ready"), ServiceState::Inactive);
    }
}
