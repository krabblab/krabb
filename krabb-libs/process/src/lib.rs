#![deny(unsafe_op_in_unsafe_fn)]

mod program;
pub use program::program;

#[cfg(unix)]
mod session;
#[cfg(unix)]
pub use session::isolate_session;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{forbid_privileges, restrict_process_group};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{CREATE_SUSPENDED, TerminalJob};

#[cfg(windows)]
pub mod service;
