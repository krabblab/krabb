//! The Windows task that runs approved admin commands, which takes the place of the sudoers
//! rule on Linux and macOS: an administrator registers it once with `krabb init preset`, and it
//! runs only the admin commands its level allows.

use std::path::Path;

use krabb_process::elevation::{
    Folders, SERVE, SHIM, SHIMS, account, administered, answers, programs, requests, root, system,
    task,
};

use super::{Elevation, sudo::Status};
use crate::PluginError;

/// The copy of Krabb the task runs, kept where only administrators can write.
const PROGRAM: &str = "krabb-elevation.exe";

/// Full control for SYSTEM and Administrators over a folder and all it holds, in SDDL.
pub(crate) const ADMINISTERED: &str = "(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";

/// Listing the folder itself, for every user, so they reach the folders below it.
const LISTED: &str = "(A;;0x1200a9;;;BU)";

/// Reading and running what a folder holds, for every user.
const READABLE: &str = "(A;OICI;0x1200a9;;;BU)";

/// The access entry that lets SID read and change what a folder holds.
pub(crate) fn modifiable(sid: &str) -> String {
    format!("(A;OICI;0x1301bf;;;{sid})")
}

/// Runs the requests waiting for the task and exits when this process started as the task, as
/// `krabb` checks first thing in `main`.
pub(crate) fn serve_if_asked() {
    let mut args = std::env::args_os().skip(1);

    if args.next().as_deref() != Some(SERVE.as_ref()) {
        return;
    }

    let level = args.next().and_then(|level| {
        serde_json::from_value::<Elevation>(serde_json::json!(level.to_string_lossy())).ok()
    });

    let sid = args.next().map(|sid| sid.to_string_lossy().into_owned());

    // A task registered before Krabb recorded its folder checks names alone, and one registered
    // before it pinned programs checks paths alone, until `krabb init preset` registers it again.
    let programs = args.next().map(std::path::PathBuf::from);
    let pins = args.map(|pin| pin.to_string_lossy().into_owned()).collect();
    let grant = krabb_process::caller::Grant::new(programs, pins);

    let digest = super::pins::digest;

    let verified = |pid| {
        grant.as_ref().map_or(krabb_process::caller::Verdict::Refused, |grant| {
            krabb_process::caller::verified(pid, grant, &digest)
        })
    };

    let served = match (level, sid, &grant) {
        (Some(level), Some(sid), Some(_)) => folders(&sid).and_then(|folders| {
            krabb_process::elevation::serve(&folders, verified, |command| {
                super::admin::permitted(command, level)
            })
        }),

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

fn folders(sid: &str) -> std::io::Result<Folders> {
    Ok(Folders { requests: requests(sid)?, answers: answers(sid)?, programs: programs()? })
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
/// account. Every folder it uses must belong to administrators, and its program and shims are
/// copied into a fresh folder, so nothing another account placed there runs as SYSTEM.
pub(crate) fn install(level: Elevation, pins: &[String]) -> Result<(), PluginError> {
    if !krabb_process::elevation::elevated() {
        return Err("Registering the admin task needs an administrator terminal.".into());
    }

    let sid = account()?;
    let root = root()?;
    let programs = programs()?;
    let (requests, answers) = (requests(&sid)?, answers(&sid)?);

    folder(&root, &format!("{ADMINISTERED}{LISTED}"))?;

    if programs.exists() {
        std::fs::remove_dir_all(&programs)?;
    }

    folder(&programs, &format!("{ADMINISTERED}{READABLE}"))?;

    for parent in [&requests, &answers].map(|folder| folder.parent().unwrap_or(&root).to_path_buf())
    {
        folder(&parent, &format!("{ADMINISTERED}{LISTED}"))?;
    }

    // The owner only lists and adds requests, so the folder cannot become a link, changes only
    // the requests it added, and reads answers that only SYSTEM writes.
    folder(&requests, &format!("{ADMINISTERED}(A;;0x1200ab;;;{sid})(A;OIIO;0x1301bf;;;{sid})"))?;
    folder(&answers, &format!("{ADMINISTERED}(A;OICI;0x1200a9;;;{sid})"))?;

    let program = programs.join(PROGRAM);
    let executable = std::env::current_exe()?;

    // The task accepts only a daemon or CLI from this folder, as the process reports its path.
    let canonical = std::fs::canonicalize(&executable)?;
    let installed = canonical.parent().ok_or("Krabb's own folder could not be found.")?;

    std::fs::copy(&executable, &program)?;

    for name in SHIMS {
        std::fs::write(programs.join(format!("{name}.cmd")), SHIM)?;
    }

    register(&root, &program, level, &sid, installed, pins, &task(&sid))
}

/// Makes FOLDER, or keeps it when administrators already own it, and gives it only the access
/// entries in ACES, refusing a folder another account made, which it could still change.
pub(crate) fn folder(folder: &Path, aces: &str) -> Result<(), PluginError> {
    match std::fs::create_dir(folder) {
        Ok(()) => {}

        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }

    if !administered(folder)? {
        return Err(format!(
            "{} was made by another account. An administrator should remove it, then try \
             again.",
            folder.display()
        )
        .into());
    }

    krabb_process::elevation::protect(folder, aces)
        .map_err(|error| format!("Could not protect {}: {error}", folder.display()).into())
}

/// Registers the task from a definition staged in STAGING, a folder only administrators can
/// write: one staged where the account could swap it would register a task of its choosing.
fn register(
    staging: &Path,
    program: &Path,
    level: Elevation,
    sid: &str,
    installed: &Path,
    pins: &[String],
    name: &str,
) -> Result<(), PluginError> {
    let definition = definition(program, level, sid, installed, pins);
    let file = staging.join(format!("krabb-elevation-{}.xml", std::process::id()));

    std::fs::write(&file, crate::logon::utf16(&definition))?;

    let file_name = file.display().to_string();
    let registered = schtasks(&["/Create", "/TN", name, "/XML", &file_name, "/F"]);

    let _ = std::fs::remove_file(&file);

    registered.map_err(|error| format!("Could not register the admin task. {error}").into())
}

/// The task definition: SYSTEM runs PROGRAM on the requests of the account with SID up to
/// LEVEL, started on demand by that account alone, from a daemon or CLI in INSTALLED, each
/// process running a program PINS names.
pub(crate) fn definition(
    program: &Path,
    level: Elevation,
    sid: &str,
    installed: &Path,
    pins: &[String],
) -> String {
    let escape = |value: &str| {
        value.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
    };

    // A closing backslash would escape the quote that ends the argument.
    let installed = installed.display().to_string();
    let installed = installed.trim_end_matches('\\');

    let program = escape(&program.display().to_string());
    let pins = pins.iter().map(|pin| format!(" {pin}")).collect::<String>();
    let arguments = escape(&format!("{SERVE} {level} {sid} \"{installed}\"{pins}"));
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

fn schtasks(args: &[&str]) -> Result<(), PluginError> {
    let output =
        crate::command_output(std::process::Command::new(system("schtasks.exe")).args(args))?;

    match output.status.success() {
        true => Ok(()),
        false => Err(crate::windows_command_detail(&output).into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_task_runs_as_system_and_only_its_account_may_start_it() {
        let definition = definition(
            Path::new(r"C:\ProgramData\krabb-elevation\bin\krabb-elevation.exe"),
            Elevation::Packages,
            "S-1-5-21-1",
            Path::new(r"C:\Program Files\Krabb\"),
            &["ab".repeat(32)],
        );

        assert!(definition.contains("<UserId>S-1-5-18</UserId>"));
        assert!(definition.contains("(A;;GRGX;;;S-1-5-21-1)</SecurityDescriptor>"));

        assert!(definition.contains(&format!(
            "<Arguments>--krabb-elevation packages S-1-5-21-1 &quot;C:\\Program \
             Files\\Krabb&quot; {}</Arguments>",
            "ab".repeat(32)
        )));

        assert!(!definition.contains("Trigger"));
    }

    #[test]
    fn windows_keeps_who_may_start_the_task() {
        // Registering a task that runs as SYSTEM needs an administrator, as on the CI runners.
        if !krabb_process::elevation::elevated() {
            return;
        }

        let sid = account().unwrap();
        let name = format!("Krabb Elevation Test {}", std::process::id());

        let staging = std::env::temp_dir();

        let installed = system("");

        register(&staging, &system("cmd.exe"), Elevation::Packages, &sid, &installed, &[], &name)
            .unwrap();

        let output = crate::command_output(
            std::process::Command::new(system("schtasks.exe"))
                .args(["/Query", "/TN", &name, "/XML"]),
        )
        .unwrap();

        let _ = schtasks(&["/Delete", "/TN", &name, "/F"]);

        let units =
            output.stdout.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]]));
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf16_lossy(&units.collect::<Vec<_>>())
        );

        assert!(text.contains(&format!("GRGX;;;{sid}")), "{text}");
    }
}
