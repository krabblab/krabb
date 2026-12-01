//! A Remote Framebuffer client for macOS Screen Sharing on this machine.
//!
//! Screen Sharing starts a login session of its own for an account other than the one at the
//! console, so the plugin drives that account's desktop while the person keeps theirs. Apple's
//! login (security type 30) agrees on a key with Diffie-Hellman and sends the account name and
//! password encrypted with it, so neither crosses the connection in the clear.

use std::{
    io::{self, Read, Write},
    net::{TcpStream, ToSocketAddrs},
    thread,
    time::{Duration, Instant},
};

use aes::{
    Aes128,
    cipher::{BlockEncrypt, KeyInit, generic_array::GenericArray},
};

use md5::{Digest, Md5};
use num_bigint::BigUint;

use crate::{Button, Frame};

const VERSION: &[u8; 12] = b"RFB 003.889\n";
const APPLE_LOGIN: u8 = 30;
const SHARED: u8 = 1;

const SET_PIXEL_FORMAT: u8 = 0;
const SET_ENCODINGS: u8 = 2;
const UPDATE_REQUEST: u8 = 3;
const KEY_EVENT: u8 = 4;
const POINTER_EVENT: u8 = 5;

const UPDATE: u8 = 0;
const COLOUR_MAP: u8 = 1;
const BELL: u8 = 2;
const CUT_TEXT: u8 = 3;

const RAW: i32 = 0;
const DESKTOP_SIZE: i32 = -223;

const LEFT: u8 = 1;
const RIGHT: u8 = 4;
const WHEEL_UP: u8 = 8;
const WHEEL_DOWN: u8 = 16;

/// The largest picture accepted, so a misbehaving server cannot make the plugin allocate
/// without bound.
const PICTURE_LIMIT: usize = 64 * 1024 * 1024;

/// The largest Diffie-Hellman prime accepted, in bytes.
const KEY_LIMIT: usize = 512;

/// The longest name or clipboard text read from the server and thrown away.
const TEXT_LIMIT: usize = 1024 * 1024;

/// The most notches one scroll sends, so one call cannot flood the session.
const SCROLL_LIMIT: u32 = 50;

/// How often one picture may restart because the screen changed size meanwhile.
const RESIZE_LIMIT: usize = 3;

const TIMEOUT: Duration = Duration::from_secs(30);
const PAUSE: Duration = Duration::from_millis(30);

/// A connection to Screen Sharing, logged in as one account and showing its session.
pub struct Viewer {
    stream: TcpStream,
    width: u16,
    height: u16,
}

impl Viewer {
    /// Connects to Screen Sharing at ADDRESS and logs in as USER, which starts that account's
    /// own session when it has none yet.
    pub fn connect(address: impl ToSocketAddrs, user: &str, password: &str) -> io::Result<Self> {
        let stream = TcpStream::connect(address)?;

        stream.set_read_timeout(Some(TIMEOUT))?;
        stream.set_write_timeout(Some(TIMEOUT))?;
        stream.set_nodelay(true)?;

        let mut viewer = Self { stream, width: 0, height: 0 };

        viewer.handshake(user, password)?;

        Ok(viewer)
    }

    /// The size of the session's screen in pixels.
    pub fn size(&self) -> (u32, u32) {
        (u32::from(self.width), u32::from(self.height))
    }

    /// Takes a full picture of the session's screen.
    pub fn capture(&mut self) -> io::Result<Frame> {
        let deadline = Instant::now() + TIMEOUT;

        for _ in 0..=RESIZE_LIMIT {
            self.request()?;

            let mut frame = self.blank();

            while Instant::now() < deadline {
                match self.byte()? {
                    UPDATE => {
                        if self.update(&mut frame)? {
                            break;
                        }

                        return Ok(frame);
                    }

                    COLOUR_MAP => {
                        self.skip(3)?;

                        let count = usize::from(self.short()?);

                        self.skip(count * 6)?;
                    }

                    BELL => {}

                    CUT_TEXT => {
                        self.skip(3)?;

                        let length = self.long()? as usize;

                        if length > TEXT_LIMIT {
                            return Err(invalid("Screen Sharing sent too much clipboard text."));
                        }

                        self.skip(length)?;
                    }

                    kind => {
                        return Err(invalid(format!(
                            "Screen Sharing sent unknown message {kind}."
                        )));
                    }
                }
            }
        }

        Err(io::Error::new(io::ErrorKind::TimedOut, "Screen Sharing sent no complete picture."))
    }

    pub fn hover(&mut self, x: i32, y: i32) -> io::Result<()> {
        self.pointer(x, y, 0)
    }

    pub fn click(&mut self, x: i32, y: i32, button: Button, double: bool) -> io::Result<()> {
        let mask = match button {
            Button::Left => LEFT,
            Button::Right => RIGHT,
        };

        self.pointer(x, y, 0)?;

        for _ in 0..if double { 2 } else { 1 } {
            self.pointer(x, y, mask)?;
            self.pointer(x, y, 0)?;
        }

        Ok(())
    }

    pub fn drag(&mut self, x: i32, y: i32, to_x: i32, to_y: i32) -> io::Result<()> {
        const STEPS: i64 = 10;

        // Both ends are checked first, so the button is never left down at a refused point.
        self.place(to_x, to_y)?;
        self.pointer(x, y, 0)?;
        self.pointer(x, y, LEFT)?;

        let mut result = Ok(());

        for step in 1..=STEPS {
            let along = |from: i32, to: i32| {
                (i64::from(from) + (i64::from(to) - i64::from(from)) * step / STEPS) as i32
            };

            result = self.pointer(along(x, to_x), along(y, to_y), LEFT);

            if result.is_err() {
                break;
            }

            thread::sleep(PAUSE);
        }

        let released = self.pointer(to_x, to_y, 0);

        result.and(released)
    }

    /// Scrolls by AMOUNT notches at the point: down when positive, up when negative.
    pub fn scroll(&mut self, x: i32, y: i32, amount: i32) -> io::Result<()> {
        let mask = if amount > 0 { WHEEL_DOWN } else { WHEEL_UP };

        for _ in 0..amount.unsigned_abs().min(SCROLL_LIMIT) {
            self.pointer(x, y, mask)?;
            self.pointer(x, y, 0)?;
        }

        Ok(())
    }

    /// Holds down each key in KEYS in order, then lets them go in reverse, so modifiers wrap
    /// the last key the way a person presses a combination.
    pub fn press(&mut self, keys: &[u32]) -> io::Result<()> {
        let mut held = Vec::with_capacity(keys.len());
        let mut result = Ok(());

        for &key in keys {
            result = self.key(key, true);

            if result.is_err() {
                break;
            }

            held.push(key);
        }

        for key in held.into_iter().rev() {
            let released = self.key(key, false);

            if result.is_ok() {
                result = released;
            }
        }

        result
    }

    pub fn type_text(&mut self, text: &str) -> io::Result<()> {
        for character in text.chars() {
            self.press(&[character_keysym(character)])?;
        }

        Ok(())
    }

    fn handshake(&mut self, user: &str, password: &str) -> io::Result<()> {
        let mut version = [0; 12];

        self.stream.read_exact(&mut version)?;

        if !version.starts_with(b"RFB 003.") {
            return Err(invalid("The server does not speak the Remote Framebuffer protocol."));
        }

        self.stream.write_all(VERSION)?;

        let count = usize::from(self.byte()?);

        if count == 0 {
            return Err(refused("Screen Sharing refused the connection."));
        }

        let mut kinds = vec![0; count];

        self.stream.read_exact(&mut kinds)?;

        if !kinds.contains(&APPLE_LOGIN) {
            return Err(refused("Screen Sharing does not offer an account login."));
        }

        self.stream.write_all(&[APPLE_LOGIN])?;
        self.login(user, password)?;

        // Apple's server sends no reason after a refused login, so waiting for one would only
        // stall until the timeout.
        if self.long()? != 0 {
            return Err(refused("Screen Sharing refused the account name or password."));
        }

        self.stream.write_all(&[SHARED])?;

        self.width = self.short()?;
        self.height = self.short()?;
        self.skip(16)?;

        let name = self.long()? as usize;

        if name > TEXT_LIMIT {
            return Err(invalid("Screen Sharing sent too long a desktop name."));
        }

        self.skip(name)?;
        self.check_size()?;

        // 32-bit true colour with red, green, and blue at shifts 16, 8, and 0, little-endian,
        // so each pixel arrives as BGRA bytes like a Windows picture.
        let format =
            [SET_PIXEL_FORMAT, 0, 0, 0, 32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0];

        let encodings = [
            &[SET_ENCODINGS, 0][..],
            &2u16.to_be_bytes(),
            &RAW.to_be_bytes(),
            &DESKTOP_SIZE.to_be_bytes(),
        ]
        .concat();

        self.stream.write_all(&[&format[..], &encodings].concat())
    }

    fn login(&mut self, user: &str, password: &str) -> io::Result<()> {
        let generator = BigUint::from(self.short()?);
        let length = usize::from(self.short()?);

        if length == 0 || length > KEY_LIMIT {
            return Err(invalid("Screen Sharing sent an unusable key size."));
        }

        let prime = BigUint::from_bytes_be(&self.bytes(length)?);
        let peer = BigUint::from_bytes_be(&self.bytes(length)?);
        let one = BigUint::from(1u8);

        if prime <= one || peer <= one || peer >= &prime - &one {
            return Err(invalid("Screen Sharing sent an unusable key."));
        }

        let secret = BigUint::from_bytes_be(&random(length)?) % &prime;
        let public = generator.modpow(&secret, &prime);
        let shared = peer.modpow(&secret, &prime);

        let key = Md5::digest(padded(&shared, length));
        let cipher = Aes128::new(GenericArray::from_slice(&key));

        let mut credentials = random(128)?;

        place(&mut credentials[..64], user)?;
        place(&mut credentials[64..], password)?;

        for block in credentials.as_chunks_mut::<16>().0 {
            cipher.encrypt_block(GenericArray::from_mut_slice(block.as_mut_slice()));
        }

        let mut message = [credentials, padded(&public, length)].concat();
        let sent = self.stream.write_all(&message);

        message.fill(0);

        sent
    }

    fn request(&mut self) -> io::Result<()> {
        let mut message = vec![UPDATE_REQUEST, 0];

        for value in [0, 0, self.width, self.height] {
            message.extend_from_slice(&value.to_be_bytes());
        }

        self.stream.write_all(&message)
    }

    /// Reads one update into FRAME, and reports whether the screen changed size, which makes
    /// the picture stale.
    fn update(&mut self, frame: &mut Frame) -> io::Result<bool> {
        self.skip(1)?;

        let count = self.short()?;
        let mut resized = false;

        for _ in 0..count {
            let x = usize::from(self.short()?);
            let y = usize::from(self.short()?);
            let width = usize::from(self.short()?);
            let height = usize::from(self.short()?);
            let encoding = self.long()? as i32;

            match encoding {
                RAW => self.rectangle(frame, x, y, width, height)?,

                DESKTOP_SIZE => {
                    self.width = width as u16;
                    self.height = height as u16;
                    self.check_size()?;

                    *frame = self.blank();
                    resized = true;
                }

                other => {
                    return Err(invalid(format!("Screen Sharing sent unknown encoding {other}.")));
                }
            }
        }

        Ok(resized)
    }

    fn rectangle(
        &mut self,
        frame: &mut Frame,
        x: usize,
        y: usize,
        width: usize,
        height: usize,
    ) -> io::Result<()> {
        let frame_width = frame.width as usize;

        if x + width > frame_width || y + height > frame.height as usize {
            return Err(invalid("Screen Sharing sent a rectangle outside the screen."));
        }

        let row = width * 4;

        for line in y..y + height {
            let start = (line * frame_width + x) * 4;

            self.stream.read_exact(&mut frame.pixels[start..start + row])?;
        }

        Ok(())
    }

    fn pointer(&mut self, x: i32, y: i32, mask: u8) -> io::Result<()> {
        let (x, y) = self.place(x, y)?;
        let message = [&[POINTER_EVENT, mask][..], &x.to_be_bytes(), &y.to_be_bytes()].concat();

        self.stream.write_all(&message)
    }

    /// The point as screen coordinates, or an error when it is off the screen.
    fn place(&self, x: i32, y: i32) -> io::Result<(u16, u16)> {
        let inside = |value: i32, limit: u16| u16::try_from(value).ok().filter(|&v| v < limit);

        match (inside(x, self.width), inside(y, self.height)) {
            (Some(x), Some(y)) => Ok((x, y)),

            _ => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "The point is outside the isolated desktop.",
            )),
        }
    }

    fn key(&mut self, key: u32, down: bool) -> io::Result<()> {
        let message = [&[KEY_EVENT, u8::from(down), 0, 0][..], &key.to_be_bytes()].concat();

        self.stream.write_all(&message)
    }

    fn check_size(&self) -> io::Result<()> {
        let bytes = usize::from(self.width) * usize::from(self.height) * 4;

        if bytes == 0 || bytes > PICTURE_LIMIT {
            return Err(invalid("Screen Sharing reported an unusable screen size."));
        }

        Ok(())
    }

    fn blank(&self) -> Frame {
        let (width, height) = self.size();

        Frame { width, height, pixels: vec![0; width as usize * height as usize * 4] }
    }

    fn byte(&mut self) -> io::Result<u8> {
        Ok(self.bytes(1)?[0])
    }

    fn short(&mut self) -> io::Result<u16> {
        let bytes = self.bytes(2)?;

        Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn long(&mut self) -> io::Result<u32> {
        let bytes = self.bytes(4)?;

        Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn bytes(&mut self, length: usize) -> io::Result<Vec<u8>> {
        let mut bytes = vec![0; length];

        self.stream.read_exact(&mut bytes)?;

        Ok(bytes)
    }

    fn skip(&mut self, length: usize) -> io::Result<()> {
        let copied = io::copy(&mut (&self.stream).take(length as u64), &mut io::sink())?;

        if copied as usize != length {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
        }

        Ok(())
    }
}

/// The X11 key symbol for a key NAME, such as `Return`, `F5`, `Cmd`, or one character.
pub fn keysym(name: &str) -> Option<u32> {
    let key = match name.to_ascii_uppercase().as_str() {
        "ENTER" | "RETURN" => 0xff0d,
        "ESC" | "ESCAPE" => 0xff1b,
        "BACKSPACE" => 0xff08,
        "DELETE" => 0xffff,
        "TAB" => 0xff09,
        "SPACE" => 0x20,
        "HOME" => 0xff50,
        "END" => 0xff57,
        "PAGEUP" => 0xff55,
        "PAGEDOWN" => 0xff56,
        "LEFT" | "LEFTARROW" => 0xff51,
        "UP" | "UPARROW" => 0xff52,
        "RIGHT" | "RIGHTARROW" => 0xff53,
        "DOWN" | "DOWNARROW" => 0xff54,
        "SHIFT" => 0xffe1,
        "CTRL" | "CONTROL" => 0xffe3,
        "ALT" | "OPTION" => 0xffe9,
        // Apple's server takes Super, not Meta, as Command.
        "META" | "CMD" | "COMMAND" | "SUPER" => 0xffeb,

        upper => {
            if let Some(number) = upper.strip_prefix('F').and_then(|n| n.parse::<u32>().ok()) {
                return (1..=12).contains(&number).then_some(0xffbe + number - 1);
            }

            let mut characters = name.chars();

            return match (characters.next(), characters.next()) {
                (Some(character), None) => Some(character_keysym(character)),
                _ => None,
            };
        }
    };

    Some(key)
}

fn character_keysym(character: char) -> u32 {
    match character {
        '\n' | '\r' => 0xff0d,
        '\t' => 0xff09,
        ' '..='~' | '\u{a0}'..='\u{ff}' => character as u32,
        other => 0x0100_0000 + other as u32,
    }
}

/// Writes TEXT and a closing zero at the start of FIELD, refusing text that does not fit.
fn place(field: &mut [u8], text: &str) -> io::Result<()> {
    let bytes = text.as_bytes();

    if bytes.len() >= field.len() || bytes.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "The account name and password must each be under 64 bytes.",
        ));
    }

    field[..bytes.len()].copy_from_slice(bytes);
    field[bytes.len()] = 0;

    Ok(())
}

fn padded(number: &BigUint, length: usize) -> Vec<u8> {
    let bytes = number.to_bytes_be();
    let mut padded = vec![0; length.saturating_sub(bytes.len())];

    padded.extend_from_slice(&bytes[bytes.len().saturating_sub(length)..]);

    padded
}

fn random(length: usize) -> io::Result<Vec<u8>> {
    let mut bytes = vec![0; length];

    getrandom::fill(&mut bytes).map_err(|error| io::Error::other(error.to_string()))?;

    Ok(bytes)
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn refused(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, message.into())
}
