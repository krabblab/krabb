//! Private desktops for Krabb's computer plugin, the counterparts of Linux's Xvfb.
//!
//! On Windows, a hidden desktop keeps the programs Krabb starts out of the person's sight and
//! reach. Screenshots draw each window with `PrintWindow` into one picture, and input goes to
//! the window under the point as window messages, with modifiers held in the keyboard state. Most ordinary programs work; ones that read
//! raw input or draw only through the GPU may not.
//!
//! On macOS, a dedicated account's own login session plays that part. The plugin reaches it
//! through Screen Sharing on this machine with the Remote Framebuffer protocol, so the person's
//! session never shows it or receives its input. Screen Sharing sends only pixels, so a helper
//! running inside that session lists its windows and starts programs there.

#![allow(unsafe_code)]

#[cfg(windows)]
mod hidden;

// Only macOS has Screen Sharing, but the client builds on every Unix system so its tests run
// against a fake server on Linux too.
#[cfg(unix)]
mod rfb;

#[cfg(target_os = "macos")]
mod quartz;

#[cfg(unix)]
pub mod session;

#[cfg(windows)]
pub use hidden::{ALT, CONTROL, Desktop, SHIFT, Window, key_for};

#[cfg(unix)]
pub use rfb::{Viewer, keysym};

#[cfg(target_os = "macos")]
pub use quartz::windows;

/// A picture of the desktop, as rows of BGRA pixels from the top.
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// A window on the desktop, where it is on screen.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Window {
    pub title: String,
    /// The program that owns the window, where the system names it.
    #[serde(default)]
    pub app: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// The mouse button a click uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
}
