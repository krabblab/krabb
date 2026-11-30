//! The Windows task that runs approved admin commands, which takes the place of the sudoers
//! rule on Linux and macOS: an administrator registers it once with `krabb init preset`, and it
//! runs only the admin commands its level allows.

use std::path::Path;

use krabb_process::elevation::{SERVE, SHIM, SHIMS, account, programs, requests, task};

use super::{Elevation, sudo::Status};
use crate::PluginError;

/// The copy of Krabb the task runs, kept where only administrators can write.
const PROGRAM: &str = "krabb-elevation.exe";

/// Runs the requests waiting for the task and exits when this process started as the task;
/// `krabb` calls it first thing in `main`.
pub(crate) fn serve_if_asked() {
    let mut args = std::env::args_os().skip(1);

    if args.next().as_deref() != Some(SERVE.as_ref()) {
        return;
    }

    let level = args.next().and_then(|level| {
        serde_json::from_value::<Elevation>(serde_json::json!(level.to_string_lossy())).ok()
    });

    let served = match (level, args.next(), programs()) {
        (Some(level), Some(folder), Ok(programs)) => {
            krabb_process::elevation::serve(Path::new(&folder), &programs, |command| {
                allowed(command, level)
            })
        }

        _ => Err(std::io::Error::other("the admin task was registered with bad arguments")),
    };

    std::process::exit(match served {
        Ok(()) => 0,

        Err(error) => {
            eprintln!("Could not run the waiting admin commands: {error}");
            1
        }
    });
}

/// Whether COMMAND is an admin command LEVEL covers, as a sudoers rule names only the programs
/// its level covers.
fn allowed(command: &str, level: Elevation) -> bool {
    super::needs(command).is_some_and(|needed| needed <= level)
}

/// Whether the task for this account is registered.
pub(crate) fn status() -> Status {
    let Ok(sid) = account() else {
        return Status::Missing;
    };

    match schtasks(&["/Query", "/TN", &task(&sid)]) {
        Ok(()) => Status::Rule,
        Err(_) => Status::Missing,
    }
}

/// Registers, or registers again, the task that runs admin commands up to LEVEL for this
/// account: it copies this program and the shims where only administrators write, opens a
/// request folder to this account alone, and lets only this account start the task.
pub(crate) fn install(level: Elevation) -> Result<(), PluginError> {
    if !krabb_process::elevation::elevated() {
        return Err("Registering the admin task needs an administrator terminal.".into());
    }

    let sid = account()?;
    let programs = programs()?;
    let folder = requests(&sid)?;

    std::fs::create_dir_all(&programs)?;
    std::fs::create_dir_all(&folder)?;

    // Only administrators may change what the task runs, or a person could run anything as
    // SYSTEM by replacing it.
    icacls(
        &programs,
        &["*S-1-5-18:(OI)(CI)F", "*S-1-5-32-544:(OI)(CI)F", "*S-1-5-32-545:(OI)(CI)RX"],
    )?;
    icacls(
        &folder,
        &["*S-1-5-18:(OI)(CI)F", "*S-1-5-32-544:(OI)(CI)F", &format!("*{sid}:(OI)(CI)M")],
    )?;

    let program = programs.join(PROGRAM);

    std::fs::copy(std::env::current_exe()?, &program)?;

    for name in SHIMS {
        std::fs::write(programs.join(format!("{name}.cmd")), SHIM)?;
    }

    let definition = definition(&program, &folder, level, &sid);
    let file = std::env::temp_dir().join(format!("krabb-elevation-{}.xml", std::process::id()));

    std::fs::write(&file, crate::logon::utf16(&definition))?;

    let file_name = file.display().to_string();
    let registered = schtasks(&["/Create", "/TN", &task(&sid), "/XML", &file_name, "/F"]);

    let _ = std::fs::remove_file(&file);

    registered.map_err(|error| format!("Could not register the admin task. {error}").into())
}

/// The task definition: SYSTEM runs PROGRAM on the requests in FOLDER up to LEVEL, started on
/// demand by the account with SID alone.
pub(crate) fn definition(program: &Path, folder: &Path, level: Elevation, sid: &str) -> String {
    let escape = |value: &str| {
        value.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
    };

    let program = escape(&program.display().to_string());
    let arguments = escape(&format!("{SERVE} {level} \"{}\"", folder.display()));
    let sid = escape(sid);

    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Runs the admin commands Krabb's owner approved, up to the {level} admin level.</Description>
    <SecurityDescriptor>D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;GRGX;;;{sid})</SecurityDescriptor>
  </RegistrationInfo>
  <Principals>
    <Principal id="System">
      <UserId>S-1-5-18</UserId>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>Parallel</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>true</Hidden>
    <ExecutionTimeLimit>PT10M</ExecutionTimeLimit>
  </Settings>
  <Actions Context="System">
    <Exec>
      <Command>{program}</Command>
      <Arguments>{arguments}</Arguments>
    </Exec>
  </Actions>
</Task>
"#
    )
}

/// Replaces FOLDER's access list with GRANTS, inherited by everything in it.
fn icacls(folder: &Path, grants: &[&str]) -> Result<(), PluginError> {
    let mut args = vec![folder.display().to_string(), "/inheritance:r".into()];

    for grant in grants {
        args.extend(["/grant:r".into(), (*grant).to_owned()]);
    }

    let output =
        crate::command_output(std::process::Command::new(system("icacls.exe")).args(&args))?;

    match output.status.success() {
        true => Ok(()),
        false => Err(format!(
            "Could not protect {}. {}",
            folder.display(),
            crate::windows_command_detail(&output)
        )
        .into()),
    }
}

fn schtasks(args: &[&str]) -> Result<(), PluginError> {
    let output =
        crate::command_output(std::process::Command::new(system("schtasks.exe")).args(args))?;

    match output.status.success() {
        true => Ok(()),
        false => Err(crate::windows_command_detail(&output).into()),
    }
}

fn system(program: &str) -> std::path::PathBuf {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());

    Path::new(&root).join("System32").join(program)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_task_runs_as_system_and_only_its_account_may_start_it() {
        let definition = definition(
            Path::new(r"C:\ProgramData\Krabb\elevation\bin\krabb-elevation.exe"),
            Path::new(r"C:\ProgramData\Krabb\elevation\S-1-5-21-1"),
            Elevation::Packages,
            "S-1-5-21-1",
        );

        assert!(definition.contains("<UserId>S-1-5-18</UserId>"));
        assert!(definition.contains("(A;;GRGX;;;S-1-5-21-1)</SecurityDescriptor>"));
        assert!(definition.contains("--krabb-elevation packages &quot;C:\\ProgramData"));
        assert!(!definition.contains("Trigger"));
    }

    #[test]
    fn the_task_runs_only_what_its_level_covers() {
        assert!(allowed("sudo choco install git", Elevation::Packages));
        assert!(!allowed("sudo sc stop spooler", Elevation::Packages));
        assert!(allowed("sudo sc stop spooler", Elevation::Services));
        assert!(!allowed("sudo del C:\\Windows\\x", Elevation::Services));
        assert!(allowed("sudo del C:\\Windows\\x", Elevation::Full));
        assert!(!allowed("dir", Elevation::Full));
    }
}
