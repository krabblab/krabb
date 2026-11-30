#![deny(unsafe_op_in_unsafe_fn)]

mod confinement;
pub use confinement::{Confinement, Mechanism, roots, supports};

mod program;
pub use program::program;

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
mod windows;
#[cfg(windows)]
pub use windows::{CREATE_SUSPENDED, TerminalJob};

#[cfg(windows)]
pub mod service;
