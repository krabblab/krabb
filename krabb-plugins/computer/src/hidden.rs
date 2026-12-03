//! The isolated desktop on Windows and macOS: programs Krabb drives run where the person never
//! sees them and their input never reaches, as Xvfb keeps them apart on Linux. Windows uses a
//! hidden desktop; macOS uses a dedicated account's own session through Screen Sharing.

use std::{io::Cursor, sync::Mutex};

use base64::Engine;
use image::{DynamicImage, ImageFormat, RgbaImage};
use krabb_desktop::Button;
#[cfg(target_os = "windows")]
use krabb_desktop::Desktop;
#[cfg(target_os = "macos")]
use krabb_desktop::{Viewer as Desktop, keysym};
use serde_json::{Value, json};

use crate::{IMAGE_LIMIT, denied};

/// The one hidden desktop a session holds, since the plugin serves one session at a time.
static HIDDEN: Mutex<Option<Desktop>> = Mutex::new(None);

/// The account Screen Sharing logged in as, so a connection left on a dead screen can log in
/// again; when it last did; and whether the desktop has shown anything since it opened.
#[cfg(target_os = "macos")]
struct Login {
    user: String,
    password: String,
    renewed: Option<std::time::Instant>,
    lit: bool,
}

#[cfg(target_os = "macos")]
static LOGIN: Mutex<Option<Login>> = Mutex::new(None);

/// The shortest time between two logins for a black screen, so a session that is still
/// drawing its first desktop is not logged in to over and over.
#[cfg(target_os = "macos")]
const RENEWAL: std::time::Duration = std::time::Duration::from_secs(15);

/// Makes the hidden desktop NAME and starts STARTUP on it, when given.
#[cfg(target_os = "windows")]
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

/// Logs in to Screen Sharing on this Mac as the dedicated account USER, which shows that
/// account's own session, and starts STARTUP there through the session's helper once it runs.
#[cfg(target_os = "macos")]
pub(super) fn open(
    user: &str,
    password: &str,
    startup: Option<(String, Vec<String>)>,
) -> krabb_core::Result<Value> {
    // Apple's login does not prove who answers, and any local user may listen on the port while
    // Screen Sharing is off. While its launchd job holds the port, macOS lets no other account
    // take it, so the password goes only to the system's own server.
    if !screen_sharing() {
        return Err(denied(
            "Screen Sharing is off, so the isolated desktop cannot open. Turn it on in System \
             Settings, General, Sharing.",
        ));
    }

    let desktop = Desktop::connect(("127.0.0.1", 5900), user, password).map_err(|error| {
        denied(format!(
            "Could not log in to the isolated desktop through Screen Sharing: {error} \
             Check that Screen Sharing is on and allows the account {user}."
        ))
    })?;

    let (width, height) = desktop.size();

    *slot() = Some(desktop);
    *login() = Some(Login {
        user: user.to_owned(),
        password: password.to_owned(),
        renewed: None,
        lit: false,
    });

    if let Some((program, arguments)) = startup {
        let helper = helper(user)?;

        // The helper starts with the session the login above has only just opened, which can
        // take minutes; the desktop is usable meanwhile, so the program starts in the background.
        std::thread::spawn(move || {
            let started = helper
                .wait(HELPER_START)
                .and_then(|()| helper.start(&program, &arguments).map(|_| ()));

            if let Err(error) = started {
                eprintln!("Could not start the configured desktop application: {error}");
            }
        });
    }

    Ok(json!({"width": width, "height": height}))
}

/// How long a new session may take to start its helper; CI runners take over a minute.
#[cfg(target_os = "macos")]
const HELPER_START: std::time::Duration = std::time::Duration::from_secs(300);

/// The helper inside the session of the desktop account USER.
#[cfg(target_os = "macos")]
fn helper(user: &str) -> krabb_core::Result<krabb_desktop::session::Helper> {
    let (account, _) = krabb_desktop::session::account(user)
        .map_err(|_| denied(format!("There is no account named {user} on this Mac.")))?;

    Ok(krabb_desktop::session::Helper::new(krabb_desktop::session::socket(user), account))
}

#[cfg(target_os = "macos")]
fn unreachable(error: std::io::Error) -> krabb_core::Error {
    if error.kind() == std::io::ErrorKind::PermissionDenied {
        return denied(error.to_string());
    }

    denied(format!(
        "The isolated desktop's helper does not answer ({error}). Run the desktop setup from \
         the computer plugin's README, then open the desktop again."
    ))
}

#[cfg(target_os = "macos")]
fn screen_sharing() -> bool {
    std::process::Command::new("/bin/launchctl")
        .args(["print", "system/com.apple.screensharing"])
        .env_clear()
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// Ends the hidden desktop and the session's hold on it.
pub(super) fn close() {
    slot().take();

    #[cfg(target_os = "macos")]
    login().take();
}

/// Whether a session holds a hidden desktop, so the tools act there.
pub(super) fn active() -> bool {
    slot().is_some()
}

#[cfg(target_os = "macos")]
fn login() -> std::sync::MutexGuard<'static, Option<Login>> {
    LOGIN.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// FRAME, or a new one from a fresh login while the desktop has shown only black since it
/// opened. Logging in is what starts the account's session, so the first connection can stay on
/// the placeholder screen shown before the session's desktop existed and keep sending black
/// frames while the session runs behind it; a login made once the session exists reaches its
/// live desktop. After the first lit frame nothing logs in again, since a running desktop can
/// legitimately be black, as a full-screen dark app or a sleeping display shows.
#[cfg(target_os = "macos")]
fn live(frame: krabb_desktop::Frame) -> krabb_core::Result<krabb_desktop::Frame> {
    let lit = frame.pixels.as_chunks::<4>().0.iter().any(|pixel| pixel[..3] != [0, 0, 0]);
    let mut held = login();

    let Some(account) = held.as_mut() else {
        return Ok(frame);
    };

    if lit || account.lit {
        account.lit |= lit;
        return Ok(frame);
    }

    if account.renewed.is_some_and(|renewed| renewed.elapsed() < RENEWAL) {
        return Ok(frame);
    }

    account.renewed = Some(std::time::Instant::now());

    // A failed login leaves the working connection in place, so the screenshot still answers.
    let desktop = match Desktop::connect(("127.0.0.1", 5900), &account.user, &account.password) {
        Ok(desktop) => desktop,

        Err(error) => {
            eprintln!("Could not log in to the isolated desktop again: {error}");
            return Ok(frame);
        }
    };

    drop(held);

    *slot() = Some(desktop);

    with(|desktop| desktop.capture())
}

fn slot() -> std::sync::MutexGuard<'static, Option<Desktop>> {
    HIDDEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn with<T>(work: impl FnOnce(&mut Desktop) -> std::io::Result<T>) -> krabb_core::Result<T> {
    let mut guard = slot();
    let desktop = guard.as_mut().ok_or_else(|| denied("The isolated desktop is closed."))?;

    work(desktop).map_err(|error| {
        if error.kind() == std::io::ErrorKind::InvalidInput {
            return denied(error.to_string());
        }

        // A failed read can stop partway through a message, so the connection cannot be
        // trusted for the next one.
        #[cfg(target_os = "macos")]
        guard.take();

        denied(format!("The isolated desktop failed and must be opened again: {error}"))
    })
}

fn coordinate(value: i64) -> krabb_core::Result<i32> {
    i32::try_from(value).map_err(|_| denied("The point is outside the isolated desktop."))
}

pub(super) fn display_info() -> krabb_core::Result<Value> {
    let (width, height) = with(|desktop| Ok(desktop.size()))?;

    Ok(json!({"display": "isolated", "width": width, "height": height}))
}

/// The windows of the dedicated account's session, as its helper sees them.
#[cfg(target_os = "macos")]
pub(super) fn list_windows() -> krabb_core::Result<Value> {
    // The helper outlives a closed desktop, so only an open one may be asked.
    if !active() {
        return Err(denied("The isolated desktop is closed."));
    }

    let user = std::env::var("KRABB_COMPUTER_DESKTOP_USER").unwrap_or_default();

    let windows = helper(&user)?.windows().map_err(unreachable)?;

    Ok(listing(windows))
}

#[cfg(target_os = "windows")]
pub(super) fn list_windows() -> krabb_core::Result<Value> {
    let windows = with(|desktop| desktop.windows())?;

    Ok(listing(windows))
}

fn listing(windows: Vec<krabb_desktop::Window>) -> Value {
    let truncated = windows.len() > 64;

    let windows = windows
        .into_iter()
        .filter(|window| !window.title.trim().is_empty())
        .take(64)
        .map(|window| {
            let mut entry = json!({
                "title": window.title.trim().chars().take(512).collect::<String>(),
                "x": window.x,
                "y": window.y,
                "width": window.width,
                "height": window.height
            });

            if !window.app.is_empty() {
                entry["app"] = json!(window.app.chars().take(256).collect::<String>());
            }

            entry
        })
        .collect::<Vec<_>>();

    json!({"windows": windows, "truncated": truncated})
}

pub(super) fn capture_screen(format: &str) -> krabb_core::Result<Value> {
    let (image_format, mime) = match format {
        "png" => (ImageFormat::Png, "image/png"),
        "jpeg" => (ImageFormat::Jpeg, "image/jpeg"),
        _ => return Err(denied("format must be png or jpeg.")),
    };

    let frame = with(|desktop| desktop.capture())?;

    #[cfg(target_os = "macos")]
    let frame = live(frame)?;

    let (width, height) = (frame.width, frame.height);

    // Both desktops draw BGRA, and images hold RGBA.
    let mut pixels = frame.pixels;

    for pixel in pixels.as_chunks_mut::<4>().0 {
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
    let (x, y) = (coordinate(x)?, coordinate(y)?);

    with(|desktop| desktop.hover(x, y))
}

pub(super) fn click_pointer(x: i64, y: i64, button: &str, double: bool) -> krabb_core::Result<()> {
    let button = match button {
        "left" => Button::Left,
        "right" => Button::Right,
        _ => return Err(denied("The isolated desktop clicks with the left or right button.")),
    };

    let (x, y) = (coordinate(x)?, coordinate(y)?);

    with(|desktop| desktop.click(x, y, button, double))
}

pub(super) fn drag_pointer(x: i64, y: i64, to_x: i64, to_y: i64) -> krabb_core::Result<()> {
    let (x, y) = (coordinate(x)?, coordinate(y)?);
    let (to_x, to_y) = (coordinate(to_x)?, coordinate(to_y)?);

    with(|desktop| desktop.drag(x, y, to_x, to_y))
}

pub(super) fn scroll_pointer(x: i64, y: i64, amount: i64) -> krabb_core::Result<()> {
    // A positive amount scrolls down; the Windows wheel counts up as positive.
    #[cfg(target_os = "windows")]
    let amount = -amount;

    let (x, y) = (coordinate(x)?, coordinate(y)?);
    let amount = amount.clamp(-1000, 1000) as i32;

    with(|desktop| desktop.scroll(x, y, amount))
}

/// Presses a key or a combination such as `cmd+space`, holding the modifiers around the key.
#[cfg(target_os = "macos")]
pub(super) fn press_key(value: &str) -> krabb_core::Result<()> {
    let keys = value
        .split('+')
        .map(|name| keysym(name).ok_or_else(|| denied("key must be a supported key name.")))
        .collect::<krabb_core::Result<Vec<_>>>()?;

    with(|desktop| desktop.press(&keys))
}

/// Presses a key or a combination such as `ctrl+s`, holding the modifiers around the key.
#[cfg(target_os = "windows")]
pub(super) fn press_key(value: &str) -> krabb_core::Result<()> {
    let mut names = value.split('+').collect::<Vec<_>>();
    let name = names.pop().unwrap_or_default();

    let mut modifiers = names.into_iter().map(modifier).collect::<krabb_core::Result<Vec<_>>>()?;

    let key = match virtual_key(name) {
        Some(key) => key,

        // Alone, a character is typed as itself, whatever key the layout puts it on.
        None if modifiers.is_empty() => return type_character(name),

        None => {
            // `ctrl+A` means the A key, as people write shortcuts, not Ctrl+Shift+A.
            let character = single(name).map(|character| character.to_ascii_lowercase());

            let (key, needed) = character.and_then(krabb_desktop::key_for).ok_or_else(|| {
                denied("key must be a supported key name or a character on this keyboard.")
            })?;

            modifiers.extend(needed);
            key
        }
    };

    modifiers.sort_unstable();
    modifiers.dedup();

    with(|desktop| desktop.key(key, &modifiers))
}

#[cfg(target_os = "windows")]
fn type_character(name: &str) -> krabb_core::Result<()> {
    let character = single(name).ok_or_else(|| denied("key must be a supported key name."))?;

    with(|desktop| desktop.type_text(&character.to_string()))
}

#[cfg(target_os = "windows")]
fn single(name: &str) -> Option<char> {
    let mut characters = name.chars();

    match (characters.next(), characters.next()) {
        (Some(character), None) => Some(character),
        _ => None,
    }
}

#[cfg(target_os = "windows")]
fn modifier(name: &str) -> krabb_core::Result<u16> {
    match name.to_ascii_uppercase().as_str() {
        "CTRL" | "CONTROL" => Ok(krabb_desktop::CONTROL),
        "SHIFT" => Ok(krabb_desktop::SHIFT),
        "ALT" | "OPTION" => Ok(krabb_desktop::ALT),

        "WIN" | "META" | "CMD" | "COMMAND" | "SUPER" => Err(denied(
            "The Windows key's shortcuts belong to the shell, which the isolated desktop does \
             not run.",
        )),

        _ => Err(denied("key must be a supported key name.")),
    }
}

pub(super) fn type_text(text: &str) -> krabb_core::Result<()> {
    with(|desktop| desktop.type_text(text))
}

#[cfg(target_os = "windows")]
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
