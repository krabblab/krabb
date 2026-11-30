//! The isolated Windows desktop: programs Krabb starts run on a hidden desktop that the person
//! never sees and that their input never reaches, as Xvfb keeps them apart on Linux.

use std::{io::Cursor, sync::Mutex};

use base64::Engine;
use image::{DynamicImage, ImageFormat, RgbaImage};
use krabb_desktop::{Button, Desktop};
use serde_json::{Value, json};

use crate::{IMAGE_LIMIT, denied};

/// The one hidden desktop a session holds, since the plugin serves one session at a time.
static HIDDEN: Mutex<Option<Desktop>> = Mutex::new(None);

/// Makes the hidden desktop NAME and starts STARTUP on it, when given.
pub(super) fn open(name: &str, startup: Option<String>) -> krabb_core::Result<Value> {
    let desktop = Desktop::create(name)
        .map_err(|error| denied(format!("Could not create the isolated desktop: {error}")))?;

    if let Some(command) = startup {
        desktop.launch(command.as_ref()).map_err(|error| {
            denied(format!("Could not start the configured desktop application: {error}"))
        })?;
    }

    let (width, height) = desktop.size();

    *slot() = Some(desktop);

    Ok(json!({"width": width, "height": height}))
}

/// Ends the hidden desktop and the session's hold on it.
pub(super) fn close() {
    slot().take();
}

/// Whether a session holds a hidden desktop, so the tools act there.
pub(super) fn active() -> bool {
    slot().is_some()
}

fn slot() -> std::sync::MutexGuard<'static, Option<Desktop>> {
    HIDDEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn with<T>(work: impl FnOnce(&Desktop) -> std::io::Result<T>) -> krabb_core::Result<T> {
    let guard = slot();
    let desktop = guard.as_ref().ok_or_else(|| denied("The isolated desktop is closed."))?;

    work(desktop).map_err(|error| denied(format!("The isolated desktop failed: {error}")))
}

pub(super) fn display_info() -> krabb_core::Result<Value> {
    let (width, height) = with(|desktop| Ok(desktop.size()))?;

    Ok(json!({"display": "isolated", "width": width, "height": height}))
}

pub(super) fn list_windows() -> krabb_core::Result<Value> {
    let windows = with(Desktop::windows)?;
    let truncated = windows.len() > 64;

    let windows = windows
        .into_iter()
        .filter(|window| !window.title.trim().is_empty())
        .take(64)
        .map(|window| {
            json!({
                "title": window.title.trim().chars().take(512).collect::<String>(),
                "x": window.x,
                "y": window.y,
                "width": window.width,
                "height": window.height
            })
        })
        .collect::<Vec<_>>();

    Ok(json!({"windows": windows, "truncated": truncated}))
}

pub(super) fn capture_screen(format: &str) -> krabb_core::Result<Value> {
    let (image_format, mime) = match format {
        "png" => (ImageFormat::Png, "image/png"),
        "jpeg" => (ImageFormat::Jpeg, "image/jpeg"),
        _ => return Err(denied("format must be png or jpeg.")),
    };

    let frame = with(Desktop::capture)?;
    let (width, height) = (frame.width, frame.height);

    // Windows draws BGRA, and images hold RGBA.
    let mut pixels = frame.pixels;

    for pixel in pixels.chunks_exact_mut(4) {
        pixel.swap(0, 2);
        pixel[3] = 255;
    }

    let image = RgbaImage::from_raw(width, height, pixels)
        .ok_or_else(|| denied("The isolated desktop's picture has the wrong size."))?;

    let mut output = Cursor::new(Vec::new());

    let encoded = match image_format {
        ImageFormat::Jpeg => {
            DynamicImage::ImageRgba8(image).to_rgb8().write_to(&mut output, image_format)
        }

        _ => DynamicImage::ImageRgba8(image).write_to(&mut output, image_format),
    };

    encoded.map_err(|error| denied(format!("Screen image encoding failed: {error}")))?;

    let bytes = output.into_inner();

    if bytes.len() > IMAGE_LIMIT {
        return Err(denied("Screen capture exceeded the 4 MiB limit."));
    }

    let uri =
        format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes));

    Ok(json!({
        "content": [
            {"kind": "text", "text": "Isolated desktop screenshot captured."},
            {"kind": "image", "uri": uri, "alt": "Isolated desktop screenshot"}
        ],
        "metadata": {
            "width": width,
            "height": height,
            "format": mime,
            "coordinate_space": "display",
            "scale": 1
        }
    }))
}

pub(super) fn move_pointer(x: i64, y: i64) -> krabb_core::Result<()> {
    with(|desktop| desktop.hover(x as i32, y as i32))
}

pub(super) fn click_pointer(x: i64, y: i64, button: &str, double: bool) -> krabb_core::Result<()> {
    let button = match button {
        "left" => Button::Left,
        "right" => Button::Right,
        _ => return Err(denied("The isolated desktop clicks with the left or right button.")),
    };

    with(|desktop| desktop.click(x as i32, y as i32, button, double))
}

pub(super) fn drag_pointer(x: i64, y: i64, to_x: i64, to_y: i64) -> krabb_core::Result<()> {
    with(|desktop| desktop.drag(x as i32, y as i32, to_x as i32, to_y as i32))
}

pub(super) fn scroll_pointer(x: i64, y: i64, amount: i64) -> krabb_core::Result<()> {
    with(|desktop| desktop.scroll(x as i32, y as i32, -(amount as i32)))
}

/// Presses one key. A window message cannot hold a modifier down for the program, so
/// combinations are refused rather than sent wrong.
pub(super) fn press_key(value: &str) -> krabb_core::Result<()> {
    if value.contains('+') {
        return Err(denied("The isolated desktop presses one key at a time, without modifiers."));
    }

    if let Some(key) = virtual_key(value) {
        return with(|desktop| desktop.key(key));
    }

    let mut characters = value.chars();

    match (characters.next(), characters.next()) {
        (Some(character), None) => with(|desktop| desktop.type_text(&character.to_string())),
        _ => Err(denied("key must be a supported key name.")),
    }
}

pub(super) fn type_text(text: &str) -> krabb_core::Result<()> {
    with(|desktop| desktop.type_text(text))
}

fn virtual_key(value: &str) -> Option<u16> {
    let key = match value.to_ascii_uppercase().as_str() {
        "ENTER" | "RETURN" => 0x0D,
        "ESC" | "ESCAPE" => 0x1B,
        "BACKSPACE" => 0x08,
        "DELETE" => 0x2E,
        "TAB" => 0x09,
        "SPACE" => 0x20,
        "HOME" => 0x24,
        "END" => 0x23,
        "PAGEUP" => 0x21,
        "PAGEDOWN" => 0x22,
        "LEFT" | "LEFTARROW" => 0x25,
        "UP" | "UPARROW" => 0x26,
        "RIGHT" | "RIGHTARROW" => 0x27,
        "DOWN" | "DOWNARROW" => 0x28,

        name => {
            let number = name.strip_prefix('F')?.parse::<u16>().ok()?;

            return (1..=12).contains(&number).then_some(0x70 + number - 1);
        }
    };

    Some(key)
}
