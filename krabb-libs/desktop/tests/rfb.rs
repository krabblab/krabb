#![cfg(unix)]

use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    thread,
};

use aes::{
    Aes128,
    cipher::{BlockCipherDecrypt, KeyInit},
};

use krabb_desktop::{Button, Viewer, keysym};
use md5::{Digest, Md5};
use num_bigint::BigUint;

const WIDTH: u16 = 4;
const HEIGHT: u16 = 2;

/// 2^128 - 159, a prime that keeps the fake server's key small.
const PRIME: u128 = u128::MAX - 158;

/// What the fake server learned from the client.
struct Seen {
    user: String,
    password: String,
    setup: Vec<u8>,
    after: Vec<u8>,
}

/// Runs a fake Screen Sharing server for one client. It logs the client in when ACCEPT is
/// true, then answers each picture request with the next of REPLIES and records everything
/// else the client sends.
fn serve(accept: bool, replies: Vec<Vec<u8>>) -> (u16, thread::JoinHandle<Seen>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();

    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();

        stream.write_all(b"RFB 003.889\n").unwrap();
        read(&mut stream, 12);
        stream.write_all(&[2, 2, 30]).unwrap();

        assert_eq!(read(&mut stream, 1), [30]);

        let (user, password) = login(&mut stream);

        stream.write_all(&u32::from(!accept).to_be_bytes()).unwrap();

        if !accept {
            return Seen { user, password, setup: Vec::new(), after: Vec::new() };
        }

        assert_eq!(read(&mut stream, 1), [1]);

        let mut init = [WIDTH.to_be_bytes(), HEIGHT.to_be_bytes()].concat();

        init.extend_from_slice(&[0; 16]);
        init.extend_from_slice(&4u32.to_be_bytes());
        init.extend_from_slice(b"test");
        stream.write_all(&init).unwrap();

        let setup = read(&mut stream, 20 + 12);
        let mut after = Vec::new();
        let mut replies = replies.into_iter();

        loop {
            let mut kind = [0];

            if stream.read(&mut kind).unwrap() == 0 {
                break;
            }

            if kind[0] != 3 {
                after.push(kind[0]);
                after.extend(read(&mut stream, if kind[0] == 5 { 5 } else { 7 }));
                continue;
            }

            after.push(kind[0]);
            after.extend(read(&mut stream, 9));
            stream.write_all(&replies.next().unwrap()).unwrap();
        }

        Seen { user, password, setup, after }
    });

    (port, server)
}

/// Plays the server's side of Apple's login and returns the account name and password.
fn login(stream: &mut TcpStream) -> (String, String) {
    let prime = BigUint::from(PRIME);
    let secret = BigUint::from(0x1234_5678_9abc_def0u64);
    let public = BigUint::from(2u8).modpow(&secret, &prime);

    let mut offer = [2u16.to_be_bytes(), 16u16.to_be_bytes()].concat();

    offer.extend(PRIME.to_be_bytes());
    offer.extend(padded(&public));
    stream.write_all(&offer).unwrap();

    let mut credentials = read(stream, 128);

    // The credentials must cross the wire encrypted: a cipher that changed only a copy would
    // send the account name as it is and still pass the round trip below.

    assert!(!credentials.windows(13).any(|window| window == b"krabb-desktop"));

    let theirs = BigUint::from_bytes_be(&read(stream, 16));
    let shared = theirs.modpow(&secret, &prime);

    let key = Md5::digest(padded(&shared));
    let cipher = Aes128::new(&key);

    for block in credentials.as_chunks_mut::<16>().0 {
        cipher.decrypt_block(block.into());
    }

    (text(&credentials[..64]), text(&credentials[64..]))
}

fn padded(number: &BigUint) -> Vec<u8> {
    let bytes = number.to_bytes_be();

    [vec![0; 16 - bytes.len()], bytes].concat()
}

fn text(field: &[u8]) -> String {
    let end = field.iter().position(|&byte| byte == 0).unwrap();

    String::from_utf8(field[..end].to_vec()).unwrap()
}

fn read(stream: &mut TcpStream, length: usize) -> Vec<u8> {
    let mut bytes = vec![0; length];

    stream.read_exact(&mut bytes).unwrap();

    bytes
}

fn picture() -> Vec<u8> {
    (0..u8::try_from(WIDTH * HEIGHT * 4).unwrap()).collect()
}

/// One rectangle of an update: x, y, width, height, encoding, and its pixels.
type Rectangle = (u16, u16, u16, u16, i32, Vec<u8>);

/// A bell, then one update holding RECTANGLES.
fn update(rectangles: &[Rectangle]) -> Vec<u8> {
    let mut message = vec![2, 0, 0];

    message.extend(u16::try_from(rectangles.len()).unwrap().to_be_bytes());

    for (x, y, width, height, encoding, pixels) in rectangles {
        message.extend([x, y, width, height].iter().flat_map(|value| value.to_be_bytes()));
        message.extend(encoding.to_be_bytes());
        message.extend(pixels);
    }

    message
}

fn full() -> Vec<u8> {
    update(&[(0, 0, WIDTH, HEIGHT, 0, picture())])
}

/// The picture requests the client sent, as (width, height), among the other messages.
fn requests(after: &[u8]) -> Vec<(u16, u16)> {
    let mut found = Vec::new();
    let mut index = 0;

    while index < after.len() {
        let length = match after[index] {
            3 => 10,
            4 => 8,
            _ => 6,
        };

        if after[index] == 3 {
            let field = |at: usize| u16::from_be_bytes([after[index + at], after[index + at + 1]]);

            found.push((field(6), field(8)));
        }

        index += length;
    }

    found
}

#[test]
fn logs_in_with_encrypted_credentials_and_captures_the_session() {
    let (port, server) = serve(true, vec![full()]);

    let mut viewer = Viewer::connect(("127.0.0.1", port), "krabb-desktop", "pass word").unwrap();
    let frame = viewer.capture().unwrap();

    assert_eq!(viewer.size(), (4, 2));
    assert_eq!((frame.width, frame.height), (4, 2));
    assert_eq!(frame.pixels, picture());

    drop(viewer);

    let seen = server.join().unwrap();

    assert_eq!(seen.user, "krabb-desktop");
    assert_eq!(seen.password, "pass word");

    // 32-bit little-endian true colour with red, green, and blue at shifts 16, 8, and 0.

    assert_eq!(&seen.setup[4..20], &[32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0]);
}

#[test]
fn a_refused_login_is_an_error() {
    let (port, server) = serve(false, Vec::new());

    let error = Viewer::connect(("127.0.0.1", port), "krabb-desktop", "wrong")
        .err()
        .expect("the login should fail");

    assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
    assert_eq!(server.join().unwrap().password, "wrong");
}

#[test]
fn input_arrives_as_pointer_and_key_events() {
    let (port, server) = serve(true, vec![full()]);

    let mut viewer = Viewer::connect(("127.0.0.1", port), "krabb-desktop", "secret").unwrap();

    viewer.click(3, 1, Button::Right, false).unwrap();
    viewer.press(&[keysym("cmd").unwrap(), keysym("space").unwrap()]).unwrap();

    drop(viewer);

    let after = server.join().unwrap().after;

    let expected = [
        vec![5, 0, 0, 3, 0, 1],
        vec![5, 4, 0, 3, 0, 1],
        vec![5, 0, 0, 3, 0, 1],
        vec![4, 1, 0, 0, 0, 0, 0xff, 0xeb],
        vec![4, 1, 0, 0, 0, 0, 0, 0x20],
        vec![4, 0, 0, 0, 0, 0, 0, 0x20],
        vec![4, 0, 0, 0, 0, 0, 0xff, 0xeb],
    ]
    .concat();

    assert_eq!(after, expected);
}

#[test]
fn a_point_outside_the_screen_is_refused_before_sending() {
    let (port, server) = serve(true, vec![full()]);

    let mut viewer = Viewer::connect(("127.0.0.1", port), "krabb-desktop", "secret").unwrap();

    assert!(viewer.hover(4, 0).is_err());
    assert!(viewer.click(-1, 0, Button::Left, true).is_err());

    drop(viewer);

    assert!(server.join().unwrap().after.is_empty());
}

#[test]
fn credentials_that_do_not_fit_are_refused() {
    let (port, _server) = serve(true, vec![full()]);

    let error = Viewer::connect(("127.0.0.1", port), &"x".repeat(64), "secret")
        .err()
        .expect("a 64-byte name cannot fit");

    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
}

#[test]
fn key_names_map_to_x11_symbols() {
    assert_eq!(keysym("Return"), Some(0xff0d));
    assert_eq!(keysym("f12"), Some(0xffc9));
    assert_eq!(keysym("F13"), None);
    assert_eq!(keysym("a"), Some(u32::from('a')));
    assert_eq!(keysym("é"), Some(0xe9));
    assert_eq!(keysym("€"), Some(0x0100_20ac));
    assert_eq!(keysym("Option"), Some(0xffe9));
    assert_eq!(keysym("nonsense"), None);
}

#[test]
fn a_resized_screen_is_captured_again_at_its_new_size() {
    let resize = update(&[(0, 0, 2, 1, -223, Vec::new())]);
    let small = update(&[(0, 0, 2, 1, 0, vec![7; 8])]);
    let (port, server) = serve(true, vec![resize, small]);

    let mut viewer = Viewer::connect(("127.0.0.1", port), "krabb-desktop", "secret").unwrap();
    let frame = viewer.capture().unwrap();

    assert_eq!((frame.width, frame.height), (2, 1));
    assert_eq!(frame.pixels, vec![7; 8]);
    assert_eq!(viewer.size(), (2, 1));

    drop(viewer);

    assert_eq!(requests(&server.join().unwrap().after), [(4, 2), (2, 1)]);
}

#[test]
fn a_rectangle_outside_the_screen_is_an_error() {
    let outside = update(&[(3, 0, 2, 1, 0, vec![0; 8])]);
    let (port, _server) = serve(true, vec![outside]);

    let mut viewer = Viewer::connect(("127.0.0.1", port), "krabb-desktop", "secret").unwrap();

    assert_eq!(viewer.capture().err().unwrap().kind(), std::io::ErrorKind::InvalidData);
}

#[test]
fn a_drag_to_a_refused_point_never_presses_the_button() {
    let (port, server) = serve(true, vec![full()]);

    let mut viewer = Viewer::connect(("127.0.0.1", port), "krabb-desktop", "secret").unwrap();

    assert!(viewer.drag(0, 0, i32::MAX, 1).is_err());

    viewer.drag(0, 0, 3, 1).unwrap();

    drop(viewer);

    let after = server.join().unwrap().after;
    let pointer = after.as_chunks::<6>().0;

    assert_eq!(pointer[0], [5, 0, 0, 0, 0, 0]);
    assert_eq!(pointer[1], [5, 1, 0, 0, 0, 0]);
    assert_eq!(pointer.last().unwrap(), &[5, 0, 0, 3, 0, 1]);
    assert!(pointer[2..pointer.len() - 1].iter().all(|event| event[1] == 1));
}
