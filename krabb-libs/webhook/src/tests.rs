use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::sync::Mutex;

use super::*;

const SECRET: &str = "secret";

/// A provider signing like Meta, with a `hub.challenge` handshake.
struct Fixture;

impl Provider for Fixture {
    fn name(&self) -> &str {
        "Fixture"
    }

    fn handshake(&self, request: &Request) -> Option<Result<Answer, Rejection>> {
        (request.method == "GET").then(|| {
            let query = request.query();
            let value = |key: &str| query.iter().find(|(name, _)| name == key).map(|(_, v)| v);

            match value("hub.verify_token") {
                Some(token) if token == "verify" => {
                    Ok((200, value("hub.challenge").cloned().unwrap_or_default()))
                }

                _ => Err("Webhook verification failed.".into()),
            }
        })
    }

    fn verify(&self, request: &Request) -> Result<(), Rejection> {
        let signature = request.header("X-Hub-Signature-256");

        signature::hex_sha256(&request.body, signature, "sha256=", SECRET).map_err(Into::into)
    }

    fn events(&self, payload: &Value) -> Vec<Value> {
        payload["messages"].as_array().cloned().unwrap_or_default()
    }
}

fn signed(body: &str) -> String {
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, SECRET.as_bytes());

    format!("sha256={}", signature::hex(ring::hmac::sign(&key, body.as_bytes()).as_ref()))
}

fn post(body: &str, signature: Option<&str>) -> Vec<u8> {
    let header = signature.map(|value| format!("X-Hub-Signature-256: {value}\r\n"));

    format!(
        "POST /hook HTTP/1.1\r\nContent-Length: {}\r\n{}\r\n{body}",
        body.len(),
        header.unwrap_or_default()
    )
    .into_bytes()
}

async fn answer(request: &[u8], inbox: &Mutex<Inbox>, limits: Limits) -> Answer {
    let (mut client, mut server) = tokio::io::duplex(1 << 20);

    client.write_all(request).await.unwrap();
    drop(client);

    handle(&mut server, &Fixture, inbox, limits).await
}

#[tokio::test]
async fn a_signed_payload_is_saved_once_and_a_replay_is_dropped() {
    let inbox = Mutex::new(Inbox::default());
    let body = r#"{"messages":[{"id":"m1","text":"hi"}]}"#;

    for _ in 0..2 {
        let reply = answer(&post(body, Some(&signed(body))), &inbox, Limits::default()).await;

        assert_eq!(reply, (200, "OK".into()));
    }

    let events = inbox.lock().await.events(1).unwrap();

    assert_eq!(events.len(), 1, "a replayed delivery is acknowledged but not repeated");
    assert_eq!(events[0]["gateway_sequence"], 1);
}

#[tokio::test]
async fn unsigned_and_wrongly_signed_requests_are_refused() {
    let inbox = Mutex::new(Inbox::default());
    let body = r#"{"messages":[{"id":"m1"}]}"#;
    let other = signed(r#"{"messages":[]}"#);

    for signature in [None, Some("sha256=bad"), Some(other.as_str()), Some("md5=abc")] {
        let (status, _) = answer(&post(body, signature), &inbox, Limits::default()).await;

        assert_eq!(status, 400, "{signature:?}");
    }

    assert!(inbox.lock().await.events(1).unwrap().is_empty());
}

#[tokio::test]
async fn malformed_requests_are_refused() {
    let inbox = Mutex::new(Inbox::default());
    let body = "not json";

    let cases: [&[u8]; 5] = [
        b"",
        b"POST /hook HTTP/1.1\r\nContent-Length: ten\r\n\r\n",
        b"POST /hook HTTP/1.1\r\nContent-Length: 20\r\n\r\nshort",
        b"PUT /hook HTTP/1.1\r\n\r\n",
        &post(body, Some(&signed(body))),
    ];

    for request in cases {
        let (status, reason) = answer(request, &inbox, Limits::default()).await;

        assert_eq!(status, 400, "{reason}");
    }
}

#[tokio::test]
async fn oversized_requests_are_refused_before_their_body_is_read() {
    let inbox = Mutex::new(Inbox::default());
    let limits = Limits { header: 64, body: 128, ..Limits::default() };

    let long_header = format!("POST /hook HTTP/1.1\r\nX-Padding: {}\r\n\r\n", "x".repeat(128));
    let (_, reason) = answer(long_header.as_bytes(), &inbox, limits).await;

    assert_eq!(reason, "Webhook headers were too large.");

    let large_body = b"POST /h HTTP/1.1\r\nContent-Length: 4096\r\n\r\n";
    let (_, reason) = answer(large_body, &inbox, limits).await;

    assert_eq!(reason, "Webhook request was too large.");
}

#[tokio::test(start_paused = true)]
async fn a_slow_request_times_out() {
    let inbox = Mutex::new(Inbox::default());
    let (mut client, mut server) = tokio::io::duplex(1024);

    client.write_all(b"POST /hook HTTP/1.1\r\n").await.unwrap();

    let limits = Limits { time: Duration::from_secs(10), ..Limits::default() };
    let (status, reason) = handle(&mut server, &Fixture, &inbox, limits).await;

    assert_eq!((status, reason.as_str()), (400, "Webhook request timed out."));

    drop(client);
}

#[tokio::test]
async fn a_handshake_answers_with_its_challenge() {
    let inbox = Mutex::new(Inbox::default());
    let good = b"GET /hook?hub.mode=subscribe&hub.verify_token=verify&hub.challenge=a+b%21 HTTP/1.1\r\n\r\n";
    let bad = b"GET /hook?hub.verify_token=wrong HTTP/1.1\r\n\r\n";

    assert_eq!(answer(good, &inbox, Limits::default()).await, (200, "a b!".into()));
    assert_eq!(answer(bad, &inbox, Limits::default()).await.0, 400);
}

#[tokio::test]
async fn a_full_inbox_asks_the_provider_to_retry() {
    let events = (0..QUEUE_LIMIT).map(|id| json!({"id": format!("m{id}")}));
    let inbox = Mutex::new(Inbox::with_events(events));
    let body = r#"{"messages":[{"id":"new"}]}"#;

    let (status, reason) =
        answer(&post(body, Some(&signed(body))), &inbox, Limits::default()).await;

    assert_eq!((status, reason.as_str()), (503, "Fixture webhook queue is full."));
}

#[test]
fn base64_signatures_check_like_hex_ones() {
    use base64::Engine;

    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, SECRET.as_bytes());
    let tag = ring::hmac::sign(&key, b"body");
    let encoded = base64::engine::general_purpose::STANDARD.encode(tag.as_ref());

    assert!(signature::base64_sha256(b"body", Some(&encoded), SECRET).is_ok());
    assert!(signature::base64_sha256(b"other", Some(&encoded), SECRET).is_err());
    assert!(signature::base64_sha256(b"body", None, SECRET).is_err());
}

#[test]
fn a_saved_inbox_survives_a_restart_and_keeps_its_ledger() {
    let folder = std::env::temp_dir().join(format!("krabb-webhook-inbox-{}", std::process::id()));
    let path = folder.join("inbox.json");

    let mut inbox = Inbox::load("Fixture", Some(path.clone())).unwrap();

    inbox.stage([json!({"id": "m1"}), json!({"id": "m2"})]).unwrap();
    inbox.acknowledge(1).unwrap();

    let mut restarted = Inbox::load("Fixture", Some(path)).unwrap();
    let events = restarted.events(1).unwrap();

    restarted.stage([json!({"id": "m1"})]).unwrap();

    let after = restarted.events(1).unwrap();
    let _ = std::fs::remove_dir_all(&folder);

    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["id"], "m2");
    assert_eq!(after.len(), 1, "an acknowledged ID stays remembered across a restart");
    assert!(restarted.acknowledge(99).unwrap_err().to_string().contains("Fixture"));
}

#[tokio::test]
async fn the_listener_answers_over_a_socket() {
    use tokio::io::AsyncReadExt;

    let Ok(listener) = tokio::net::TcpListener::bind("127.0.0.1:0").await else {
        return;
    };

    let address = listener.local_addr().unwrap();
    let inbox = std::sync::Arc::new(Mutex::new(Inbox::default()));

    tokio::spawn(serve(listener, std::sync::Arc::new(Fixture), inbox.clone(), Limits::default()));

    let body = r#"{"messages":[{"id":"m1"}]}"#;
    let mut client = tokio::net::TcpStream::connect(address).await.unwrap();

    client.write_all(&post(body, Some(&signed(body)))).await.unwrap();

    let mut response = String::new();

    client.read_to_string(&mut response).await.unwrap();

    assert!(response.starts_with("HTTP/1.1 200\r\n"), "{response}");
    assert!(response.ends_with("\r\n\r\nOK"), "{response}");
    assert_eq!(inbox.lock().await.waiting(), 1);
}

#[test]
fn an_unreadable_inbox_is_refused_by_name() {
    let folder = std::env::temp_dir().join(format!("krabb-webhook-bad-{}", std::process::id()));
    let path = folder.join("inbox.json");

    std::fs::create_dir_all(&folder).unwrap();

    let refused = |text: &str| {
        krabb_file::save(&path, text).unwrap();
        Inbox::load("Fixture", Some(path.clone())).err().map(|error| error.to_string())
    };

    let invalid = refused("not json").unwrap();
    let version = refused(r#"{"version": 9}"#).unwrap();
    let _ = std::fs::remove_dir_all(&folder);

    assert!(invalid.contains("Fixture inbox is invalid"), "{invalid}");
    assert!(version.contains("Fixture inbox version is unsupported."), "{version}");
}

#[test]
fn an_event_too_large_for_one_frame_is_refused() {
    let mut inbox = Inbox::default();
    let large = json!({"id": "big", "text": "x".repeat(krabb_core::jsonl::MAX)});

    assert!(matches!(inbox.stage([large]), Err(StageError::TooLarge)));
    assert_eq!(inbox.waiting(), 0);

    let request = Request { target: "/hook".into(), ..Request::default() };

    assert!(request.query().is_empty());
    assert_eq!(Rejection::Retryable("busy".into()).reply(), (503, "busy".into()));
}
