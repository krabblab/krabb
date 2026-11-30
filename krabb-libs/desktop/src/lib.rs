//! A hidden Windows desktop the computer plugin owns, the Windows counterpart of Linux's Xvfb.
//!
//! Windows shows and sends input only to the desktop on screen, so programs Krabb starts here
//! stay out of the person's sight and reach. Screenshots draw each window with `PrintWindow`
//! into one picture, and input goes to the window under the point as window messages. Most
//! ordinary programs work; ones that read raw input or draw only through the GPU may not.

#![allow(unsafe_code)]

#[cfg(windows)]
mod hidden;

#[cfg(windows)]
pub use hidden::{Button, Desktop, Frame, Window};
