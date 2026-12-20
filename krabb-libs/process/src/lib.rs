#![deny(unsafe_op_in_unsafe_fn)]

mod confinement;
pub use confinement::{Confinement, Mechanism, SANDBOX_KEY, roots, supports};

pub mod environment;
mod program;
pub use program::{program, starts};

pub mod caller;

pub mod memory;

/// The variable that marks a command an agent's shell tool runs, so Krabb's own commands can
/// refuse what only a person or the daemon may start, such as an update that stops the agent.
pub const AGENT: &str = "KRABB_AGENT";

/// Whether starting a program failed only because something is still writing it, such as an
/// update replacing it, so a moment later it starts: Unix reports the file busy, and Windows a
/// sharing or lock violation.
pub fn busy(error: &std::io::Error) -> bool {
    const SHARING_VIOLATION: i32 = 32;
    const LOCK_VIOLATION: i32 = 33;

    error.kind() == std::io::ErrorKind::ExecutableFileBusy
        || cfg!(windows) && matches!(error.raw_os_error(), Some(SHARING_VIOLATION | LOCK_VIOLATION))
}

/// The arguments that make `cmd.exe` run COMMAND exactly as written. Without `/S` cmd strips the
/// first and last quote of a script that starts with one, which can turn a quoted `&` into a
/// second command the approval check never saw. `/D` leaves out the AutoRun commands of the
/// registry, which would run before every command, with admin rights for an admin command.
pub fn cmd_arguments(command: &str) -> String {
    format!("/D /S /C \"{command}\"")
}

#[cfg(target_os = "linux")]
mod landlock;

#[cfg(target_os = "macos")]
mod seatbelt;

/// A command for PROGRAM that does anything but start sudo, for commands that run outside the
/// sandbox without being approved as admin commands; Linux refuses privileges instead.
#[cfg(target_os = "macos")]
pub fn unprivileged(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    static AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

    // Inside another sandbox no profile applies, and that sandbox already confines the command.
    if !*AVAILABLE.get_or_init(seatbelt::available) {
        return std::process::Command::new(program);
    }

    let mut command = std::process::Command::new(seatbelt::PROGRAM);

    command.arg("-p").arg(seatbelt::unprivileged()).arg(program);
    command
}

#[cfg(unix)]
mod session;
#[cfg(unix)]
pub use session::isolate_session;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{forbid_privileges, restrict_process_group};

#[cfg(windows)]
pub mod elevation;

#[cfg(windows)]
mod appcontainer;
#[cfg(windows)]
pub use appcontainer::{helper as confined, sandbox_key};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{CREATE_SUSPENDED, DETACHED, HIDDEN, TerminalJob, UNBOUND, Utf8Console, contain};

#[cfg(windows)]
pub mod service;

#[cfg(test)]
mod tests {
    #[test]
    fn cmd_keeps_a_quoted_script_whole() {
        let arguments = super::cmd_arguments(r#""sudo" choco install "x & calc""#);

        assert_eq!(arguments, r#"/D /S /C ""sudo" choco install "x & calc"""#);
    }
}
