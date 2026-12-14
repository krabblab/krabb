//! One webhook listener for channel plugins that receive messages over HTTPS: a local listen
//! address, bounded requests, per-provider signatures and handshakes, and a crash-safe inbox of
//! verified events the host polls and acknowledges.

#![forbid(unsafe_code)]

mod http;
mod inbox;
mod listener;
pub mod signature;

pub use http::{Limits, Rejection, Request, read};
pub use inbox::{BYTES_LIMIT, Inbox, MESSAGE_ID_LIMIT, QUEUE_LIMIT, StageError};
pub use listener::{Provider, handle, serve};

/// A status code and a short plain-text body.
pub type Answer = (u16, String);

#[cfg(test)]
mod tests;
