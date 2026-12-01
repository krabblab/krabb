#![deny(unsafe_op_in_unsafe_fn)]

mod confinement;
pub use confinement::{Confinement, Mechanism, SANDBOX_KEY, roots, supports};

mod program;
pub use program::program;

/// The arguments that make `cmd.exe` run COMMAND exactly as written. Without `/S` cmd strips the
/// first and last quote of a script that starts with one, which can turn a quoted `&` into a
/// second command the approval check never saw.
pub fn cmd_arguments(command: &str) -> String {
    format!("/S /C \"{command}\"")
}

#[cfg(target_os = "linux")]
mod landlock;

#[cfg(target_os = "macos")]
mod seatbelt;

#[cfg(unix)]
mod session;
#[cfg(unix)]
pub use session::isolate_session;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{forbid_privileges, restrict_process_group};

#[cfg(windows)]
mod appcontainer;
#[cfg(windows)]
pub use appcontainer::{helper as confined, sandbox_key};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{CREATE_SUSPENDED, TerminalJob};

#[cfg(windows)]
pub mod service;

#[cfg(test)]
mod tests {
    #[test]
    fn cmd_keeps_a_quoted_script_whole() {
        let arguments = super::cmd_arguments(r#""sudo" choco install "x & calc""#);

        assert_eq!(arguments, r#"/S /C ""sudo" choco install "x & calc"""#);
    }
}
