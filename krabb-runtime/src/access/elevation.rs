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

pub(crate) const SYSTEM: &str = "*S-1-5-18";
pub(crate) const ADMINISTRATORS: &str = "*S-1-5-32-544";
const USERS: &str = "*S-1-5-32-545";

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

    let sid = args.next().map(|sid| sid.to_string_lossy().into_owned());

    let served = match (level, sid) {
        (Some(level), Some(sid)) => folders(&sid).and_then(|folders| {
            krabb_process::elevation::serve(&folders, |command| allowed(command, level))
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

/// Whether COMMAND is an admin command LEVEL covers. As a sudoers rule names only the programs
/// its level covers, `packages` runs only Chocolatey and `services` also only starts and stops
/// services: changing a service's program would run anything as SYSTEM.
fn allowed(command: &str, level: Elevation) -> bool {
    let Some(needed) = super::needs(command) else {
        return false;
    };

    if needed > level {
        return false;
    }

    if level == Elevation::Full {
        return true;
    }

    // A path would name a program or a package source of the owner's own, which would then run
    // as SYSTEM; cmd reads a `/` as a switch, so no program is named by path without these.
    if command.contains(['\\', ':']) || command.contains("//") {
        return false;
    }

    let parsed = krabb_core::command::parse(command, super::dialect());

    parsed.segments.iter().filter(|segment| segment.elevated).all(|segment| {
        let program = segment.program.to_ascii_lowercase();
        let program = program.strip_suffix(".exe").unwrap_or(&program);
        let action = segment.args.first().map(|action| action.to_ascii_lowercase());

        match program {
            "choco" => plain(&segment.args),

            "sc" => {
                level >= Elevation::Services
                    && segment.args.len() == 2
                    && matches!(action.as_deref(), Some("start" | "stop"))
            }

            _ => false,
        }
    })
}

/// Whether ARGS ask Chocolatey only for a package change or query by name. Its options have many
/// spellings that point it at other sources or installer arguments, so only these few count.
fn plain(args: &[String]) -> bool {
    const ACTIONS: [&str; 7] =
        ["install", "upgrade", "uninstall", "list", "search", "info", "outdated"];
    const FLAGS: [&str; 6] = ["-y", "--yes", "--confirm", "--no-progress", "--limit-output", "-r"];

    let mut args = args.iter().map(|arg| arg.to_ascii_lowercase());

    if !args.next().is_some_and(|action| ACTIONS.contains(&action.as_str())) {
        return false;
    }

    let mut version = false;

    let known = args.all(|arg| {
        if std::mem::take(&mut version) {
            return !arg.starts_with(['-', '/']);
        }

        version = arg == "--version";

        version
            || FLAGS.contains(&arg.as_str())
            || arg.starts_with("--version=")
            || !arg.starts_with(['-', '/'])
    });

    known && !version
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
pub(crate) fn install(level: Elevation) -> Result<(), PluginError> {
    if !krabb_process::elevation::elevated() {
        return Err("Registering the admin task needs an administrator terminal.".into());
    }

    let sid = account()?;
    let root = root()?;
    let programs = programs()?;
    let (requests, answers) = (requests(&sid)?, answers(&sid)?);
    folder(&root, &[(SYSTEM, "(OI)(CI)F"), (ADMINISTRATORS, "(OI)(CI)F"), (USERS, "(RX)")])?;

    if programs.exists() {
        std::fs::remove_dir_all(&programs)?;
    }

    folder(
        &programs,
        &[(SYSTEM, "(OI)(CI)F"), (ADMINISTRATORS, "(OI)(CI)F"), (USERS, "(OI)(CI)RX")],
    )?;

    for parent in [&requests, &answers].map(|folder| folder.parent().unwrap_or(&root).to_path_buf())
    {
        folder(&parent, &[(SYSTEM, "(OI)(CI)F"), (ADMINISTRATORS, "(OI)(CI)F"), (USERS, "(RX)")])?;
    }

    let owner = format!("*{sid}");

    // The owner only lists and adds requests, so the folder cannot become a link, and reads
    // answers that only SYSTEM writes.
    folder(
        &requests,
        &[(SYSTEM, "(OI)(CI)F"), (ADMINISTRATORS, "(OI)(CI)F"), (&owner, "(RX,WD)")],
    )?;
    icacls(&requests, &["/grant", &format!("{owner}:(OI)(IO)(M)")])?;
    folder(
        &answers,
        &[(SYSTEM, "(OI)(CI)F"), (ADMINISTRATORS, "(OI)(CI)F"), (&owner, "(OI)(CI)(RX)")],
    )?;

    let program = programs.join(PROGRAM);

    std::fs::copy(std::env::current_exe()?, &program)?;

    for name in SHIMS {
        std::fs::write(programs.join(format!("{name}.cmd")), SHIM)?;
    }

    register(&program, level, &sid, &task(&sid))
}

/// Makes FOLDER, or keeps it when administrators already own it, and gives it only GRANTS,
/// refusing a folder another account made, which it could still change.
pub(crate) fn folder(folder: &Path, grants: &[(&str, &str)]) -> Result<(), PluginError> {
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

    let mut args = vec!["/inheritance:r".to_owned()];

    for (index, (who, rights)) in grants.iter().enumerate() {
        args.push(if index == 0 { "/grant:r" } else { "/grant" }.to_owned());
        args.push(format!("{who}:{rights}"));
    }

    let args = args.iter().map(String::as_str).collect::<Vec<_>>();

    icacls(folder, &args)
}

fn register(program: &Path, level: Elevation, sid: &str, name: &str) -> Result<(), PluginError> {
    let definition = definition(program, level, sid);
    let file = std::env::temp_dir().join(format!("krabb-elevation-{}.xml", std::process::id()));

    std::fs::write(&file, crate::logon::utf16(&definition))?;

    let file_name = file.display().to_string();
    let registered = schtasks(&["/Create", "/TN", name, "/XML", &file_name, "/F"]);

    let _ = std::fs::remove_file(&file);

    registered.map_err(|error| format!("Could not register the admin task. {error}").into())
}

/// The task definition: SYSTEM runs PROGRAM on the requests of the account with SID up to
/// LEVEL, started on demand by that account alone.
pub(crate) fn definition(program: &Path, level: Elevation, sid: &str) -> String {
    let escape = |value: &str| {
        value.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
    };

    let program = escape(&program.display().to_string());
    let arguments = escape(&format!("{SERVE} {level} {sid}"));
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

fn icacls(folder: &Path, args: &[&str]) -> Result<(), PluginError> {
    let output = crate::command_output(
        std::process::Command::new(system("icacls.exe")).arg(folder).args(args),
    )?;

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_task_runs_as_system_and_only_its_account_may_start_it() {
        let definition = definition(
            Path::new(r"C:\ProgramData\krabb-elevation\bin\krabb-elevation.exe"),
            Elevation::Packages,
            "S-1-5-21-1",
        );

        assert!(definition.contains("<UserId>S-1-5-18</UserId>"));
        assert!(definition.contains("(A;;GRGX;;;S-1-5-21-1)</SecurityDescriptor>"));
        assert!(
            definition.contains("<Arguments>--krabb-elevation packages S-1-5-21-1</Arguments>")
        );

        assert!(!definition.contains("Trigger"));
    }

    #[test]
    fn each_level_runs_only_the_programs_it_names() {
        assert!(allowed("sudo choco install git", Elevation::Packages));
        assert!(!allowed("sudo msiexec /i x.msi", Elevation::Services));
        assert!(!allowed("sudo sc stop spooler", Elevation::Packages));
        assert!(allowed("sudo sc stop spooler", Elevation::Services));
        assert!(!allowed("sudo sc config spooler binPath= x.exe", Elevation::Services));
        assert!(!allowed("sudo del C:\\Windows\\x", Elevation::Services));
        assert!(allowed("sudo del C:\\Windows\\x", Elevation::Full));
        assert!(!allowed("dir", Elevation::Full));
        assert!(!allowed(r"sudo C:\Users\owner\choco.exe install git", Elevation::Packages));
        assert!(!allowed(r"sudo .\sc.exe start x", Elevation::Services));
        assert!(!allowed(r"sudo choco install evil -s C:\feed", Elevation::Packages));
        assert!(!allowed("sudo choco install evil --source=//host/feed", Elevation::Packages));
        assert!(!allowed("sudo choco install x --install-arguments=y", Elevation::Packages));
        assert!(!allowed("sudo choco install git --installargs=x", Elevation::Packages));
        assert!(!allowed("sudo choco install git /ia x", Elevation::Packages));
        assert!(allowed("sudo choco upgrade git -y --version 2.4.0", Elevation::Packages));
        assert!(!allowed("sudo sc start x extra", Elevation::Services));
        assert!(!allowed("sudo choco install git --version", Elevation::Packages));
    }

    #[test]
    fn windows_keeps_who_may_start_the_task() {
        // Registering a task that runs as SYSTEM needs an administrator, as on the CI runners.
        if !krabb_process::elevation::elevated() {
            return;
        }

        let sid = account().unwrap();
        let name = format!("Krabb Elevation Test {}", std::process::id());

        register(&system("cmd.exe"), Elevation::Packages, &sid, &name).unwrap();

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
