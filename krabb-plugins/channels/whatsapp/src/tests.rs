mod persistence;

mod replies;

use super::{
    App, BODY_LIMIT, HEADER_LIMIT, INBOX_BYTES_LIMIT, Inbox, MEDIA_LIMIT, MEDIA_TTL, QUEUE_LIMIT,
    Request, allowed_url, call, challenge_with, chunks, cleanup_media, cleanup_media_with_limits,
    collect, constant_time, env, graph, graph_url, handle_http_with, http_error_response, media_at,
    media_ref, media_root, normalize, phone, send_media_at, token, validate_graph_url, verify_with,
};

use futures_util::stream;
use ring::hmac;
use serde_json::json;
use std::{fs, time::SystemTime};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::Duration;

async fn loopback_listener() -> Option<tokio::net::TcpListener> {
    match tokio::net::TcpListener::bind("127.0.0.1:0").await {
        Ok(listener) => Some(listener),
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => None,
        Err(error) => panic!("Could not bind the WhatsApp test listener: {error}."),
    }
}

fn test_client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .pool_max_idle_per_host(0)
        .build()
        .expect("the WhatsApp test client should build")
}

#[test]
fn normalizes_supported_messages() {
    let value = json!({"entry":[{"changes":[{"value":{"messages":[{"id":"m1","from":"1","type":"text","text":{"body":"hello"}},{"id":"m2","from":"1","type":"audio","audio":{"id":"a1","mime_type":"audio/ogg"}},{"id":"m3","from":"1","type":"image","image":{"id":"i1","caption":"diagram"}},{"id":"m4","from":"1","type":"document","document":{"id":"d1","filename":"note.txt","mime_type":"text/plain","caption":"note"}}]}}]}]});

    let events = normalize(&value);

    assert_eq!(events.len(), 4);
    assert_eq!(events[1]["content"][0]["kind"], "audio");
    assert_eq!(events[2]["content"][0]["kind"], "image");
    assert_eq!(events[3]["content"][0]["kind"], "text");

    let media = json!({"entry":[{"changes":[{"value":{"messages":[{"id":"s1","from":"1","type":"sticker","sticker":{"id":"k1","mime_type":"image/webp"}},{"id":"s2","from":"1","type":"sticker","sticker":{"id":"k2","animated":true}},{"id":"v1","from":"1","type":"video","video":{"id":"c1","mime_type":"video/mp4","caption":"so peak"}}]}}]}]});

    let events = normalize(&media);

    assert_eq!(events.len(), 3);

    assert_eq!(
        events[0]["content"][0],
        json!({"kind":"image","uri":"whatsapp://media/k1","alt":"Sticker"})
    );

    assert_eq!(events[1]["content"][0]["uri"], "whatsapp://media/k2");

    assert_eq!(
        events[2]["content"],
        json!([
            {"kind":"text","text":"so peak"},
            {"kind":"file","uri":"whatsapp://media/c1","name":"video","mime":"video/mp4"}
        ])
    );
}

#[test]
fn compares_signatures_without_early_success() {
    assert!(constant_time(b"abc", b"abc"));
    assert!(!constant_time(b"abc", b"abd"));
    assert!(!constant_time(b"abc", b"ab"));
}

#[test]
fn validates_media_urls_and_references() {
    assert!(allowed_url("https://lookaside.fbsbx.com/media"));
    assert!(allowed_url("https://cdn.fbcdn.net/media"));
    assert!(!allowed_url("https://evilfbsbx.com/media"));
    assert!(!allowed_url("http://lookaside.fbsbx.com/media"));
    assert_eq!(media_ref(&json!("media-1")).as_deref(), Some("whatsapp://media/media-1"));
    assert!(media_ref(&json!("../outside")).is_none());
    assert_eq!(chunks("abcdef", 2), vec!["ab", "cd", "ef"]);
}

#[test]
fn validates_graph_api_urls() {
    assert!(validate_graph_url("https://graph.facebook.com/v20.0").is_ok());
    assert!(validate_graph_url("http://127.0.0.1:8080").is_ok());
    assert!(validate_graph_url("http://[::1]:8080").is_ok());
    assert!(validate_graph_url("http://localhost:8080").is_ok());
    assert!(validate_graph_url("http://graph.facebook.com").is_err());
    assert!(validate_graph_url("https://user:pass@graph.facebook.com").is_err());
    assert!(validate_graph_url("not-a-url").is_err());
}

#[test]
fn validates_webhook_challenges_and_signatures() {
    assert_eq!(
        challenge_with(
            "GET /hook?hub.mode=subscribe&hub.verify_token=secret&hub.challenge=42 HTTP/1.1",
            "secret"
        )
        .unwrap(),
        (200, "42".into())
    );

    assert_eq!(
        challenge_with(
            "GET /hook?hub.mode=subscribe&hub.verify_token=s%65cret&hub.challenge=a%2Bb%20c HTTP/1.1",
            "secret"
        )
        .unwrap(),
        (200, "a+b c".into())
    );

    assert!(challenge_with("GET /hook?hub.mode=subscribe&hub.verify_token=bad", "secret").is_err());

    let body = b"payload";
    let key = hmac::Key::new(hmac::HMAC_SHA256, b"secret");
    let signature = format!("sha256={}", super::hex(hmac::sign(&key, body).as_ref()));

    assert!(verify_with(body, Some(&signature), "secret").is_ok());
    assert!(verify_with(body, Some("sha256=bad"), "secret").is_err());
    assert!(verify_with(body, None, "secret").is_err());
}

#[test]
fn ignores_unsupported_messages() {
    assert!(normalize(&json!({"entry": [{"changes": [{"value": {"messages": [{"id": "x", "from": "1", "type": "sticker"}]}}]}]})).is_empty());
    assert!(normalize(&json!({})).is_empty());
    assert_eq!(chunks("", 2), vec![String::new()]);
}

#[test]
fn validates_environment_and_message_shape_bounds() {
    assert!(token().is_err());
    assert!(phone().is_err());
    assert!(graph_url().is_err());
    assert!(env("KRABB_MISSING").is_err());
    assert!(media_root().is_err());

    assert!(
        normalize(&json!({"entry":[{"changes":[{"value":{"messages":[
            {"id":"","from":"1","type":"text"},
            {"id":"m","from":"","type":"text"},
            {"id":"m2","from":"1","type":"image","image":{"id":""}}
        ]}}]}]}))
        .is_empty()
    );
}

#[test]
fn rejects_inboxes_over_the_persistence_limit() {
    let mut inbox = Inbox::default();
    let event = json!({"text": "x".repeat(INBOX_BYTES_LIMIT)});

    assert!(inbox.stage([event]).is_err());
    assert!(inbox.pending.is_empty());
}

#[test]
fn rejects_events_over_the_frame_limit_during_staging() {
    let mut inbox = Inbox::default();

    assert!(inbox.stage([json!({"text": "x".repeat(krabb_core::jsonl::MAX)})]).is_err());
    assert!(inbox.pending.is_empty());
}

#[test]
fn stages_message_ids_idempotently_before_capacity_checks() {
    let mut inbox =
        Inbox::with_events((0..QUEUE_LIMIT).map(|id| json!({"id": format!("message-{id}")})));

    inbox.stage([json!({"id": "message-1"})]).unwrap();

    assert_eq!(inbox.pending.len(), QUEUE_LIMIT);
    assert!(inbox.stage([json!({"id": "new-message"})]).is_err());
}

#[test]
fn retains_message_ids_after_acknowledgement() {
    let mut inbox = Inbox::default();
    let event = json!({"id": "message"});

    inbox.stage([event.clone()]).unwrap();
    inbox.acknowledge(1).unwrap();
    inbox.stage([event]).unwrap();

    assert!(inbox.pending.is_empty());
}

#[tokio::test]
async fn bounds_media_downloads() {
    let small = stream::iter(vec![Ok::<_, reqwest::Error>(b"ok".to_vec())]);

    assert_eq!(collect(small, MEDIA_LIMIT, "media").await.unwrap(), b"ok");

    let large = stream::iter(vec![Ok::<_, reqwest::Error>(vec![b'x'; MEDIA_LIMIT + 1])]);

    assert!(collect(large, MEDIA_LIMIT, "media").await.is_err());

    let body = stream::iter(vec![Ok::<_, reqwest::Error>(vec![b'x'; BODY_LIMIT + 1])]);

    assert!(collect(body, BODY_LIMIT, "response").await.is_err());
}

#[test]
fn cleans_expired_media_without_touching_pinned() {
    let root = std::env::temp_dir().join(format!("krabb-whatsapp-cleanup-{}", std::process::id()));

    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(root.join("pinned")).unwrap();

    let expired = root.join("expired.bin");
    let current = root.join("current.bin");
    let pinned = root.join("pinned").join("image.bin");

    fs::write(&expired, b"expired").unwrap();
    fs::write(&current, b"current").unwrap();
    fs::write(&pinned, b"pinned").unwrap();

    let modified = SystemTime::now().checked_sub(MEDIA_TTL + Duration::from_secs(1)).unwrap();

    fs::File::options()
        .write(true)
        .open(&expired)
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(modified))
        .unwrap();

    cleanup_media(&root).unwrap();

    assert!(!expired.exists());
    assert!(current.exists());
    assert!(pinned.exists());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn bounds_media_cache_without_removing_pinned_files() {
    let root = std::env::temp_dir().join(format!("krabb-whatsapp-quota-{}", std::process::id()));

    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(root.join("pinned")).unwrap();

    let oldest = root.join("oldest.bin");
    let current = root.join("current.bin");
    let newest = root.join("newest.bin");

    fs::write(&oldest, b"old").unwrap();
    fs::write(&current, b"now").unwrap();
    fs::write(&newest, b"n").unwrap();
    fs::write(root.join("pinned/image.bin"), vec![b'x'; 100]).unwrap();

    let now = SystemTime::now();

    fs::File::options()
        .write(true)
        .open(&oldest)
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(now - Duration::from_secs(3)))
        .unwrap();

    fs::File::options()
        .write(true)
        .open(&current)
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(now - Duration::from_secs(2)))
        .unwrap();

    fs::File::options()
        .write(true)
        .open(&newest)
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(now - Duration::from_secs(1)))
        .unwrap();

    cleanup_media_with_limits(&root, 5, 10).unwrap();

    assert!(!oldest.exists());
    assert!(current.exists());
    assert!(newest.exists());

    cleanup_media_with_limits(&root, u64::MAX, 1).unwrap();

    assert!(!current.exists());
    assert!(newest.exists());
    assert!(root.join("pinned/image.bin").exists());

    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn accepts_authenticated_webhooks_and_rejects_bad_methods() {
    let Some(listener) = loopback_listener().await else {
        return;
    };

    let address = listener.local_addr().unwrap();

    let app = App {
        client: test_client(),
        queue: std::sync::Arc::new(tokio::sync::Mutex::new(Inbox::default())),
    };

    let body = br#"{"entry":[{"changes":[{"value":{"messages":[{"id":"m","from":"1","type":"text","text":{"body":"hi"}}]}}]}]}"#;
    let key = hmac::Key::new(hmac::HMAC_SHA256, b"secret");
    let signature = format!("sha256={}", super::hex(hmac::sign(&key, body).as_ref()));
    let server_app = app.clone();

    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        handle_http_with(&mut stream, &server_app, Some("secret"), Some("verify")).await.unwrap()
    });

    let mut client = tokio::net::TcpStream::connect(address).await.unwrap();

    let request = format!(
        "POST /webhook HTTP/1.1\r\ncontent-length: {}\r\nx-hub-signature-256: {}\r\n\r\n",
        body.len(),
        signature
    );

    client.write_all(request.as_bytes()).await.unwrap();
    client.write_all(body).await.unwrap();

    assert_eq!(server.await.unwrap(), (200, "OK".into()));
    assert_eq!(app.queue.lock().await.pending.len(), 1);

    let Some(listener) = loopback_listener().await else {
        return;
    };

    let address = listener.local_addr().unwrap();
    let app = app.clone();

    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        handle_http_with(&mut stream, &app, Some("secret"), Some("verify")).await
    });

    let mut client = tokio::net::TcpStream::connect(address).await.unwrap();

    client.write_all(b"PUT / HTTP/1.1\r\nContent-Length: 0\r\n\r\n").await.unwrap();

    assert!(server.await.unwrap().is_err());
}

#[tokio::test]
async fn bounds_webhook_headers_and_total_request_size() {
    let Some(listener) = loopback_listener().await else {
        return;
    };

    let address = listener.local_addr().unwrap();

    let app = App {
        client: test_client(),
        queue: std::sync::Arc::new(tokio::sync::Mutex::new(Inbox::default())),
    };

    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        handle_http_with(&mut stream, &app, Some("secret"), Some("verify")).await
    });

    let mut client = tokio::net::TcpStream::connect(address).await.unwrap();

    let request =
        format!("POST /webhook HTTP/1.1\r\nX-Filler: {}\r\n\r\n", "x".repeat(HEADER_LIMIT));

    client.write_all(request.as_bytes()).await.unwrap();

    assert_eq!(http_error_response(server.await.unwrap().unwrap_err()).0, 400);

    let Some(listener) = loopback_listener().await else {
        return;
    };

    let address = listener.local_addr().unwrap();

    let app = App {
        client: test_client(),
        queue: std::sync::Arc::new(tokio::sync::Mutex::new(Inbox::default())),
    };

    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        handle_http_with(&mut stream, &app, Some("secret"), Some("verify")).await
    });

    let mut client = tokio::net::TcpStream::connect(address).await.unwrap();
    let request = format!("POST /webhook HTTP/1.1\r\nContent-Length: {}\r\n\r\n", BODY_LIMIT);

    client.write_all(request.as_bytes()).await.unwrap();

    assert_eq!(http_error_response(server.await.unwrap().unwrap_err()).0, 400);
}

#[tokio::test]
async fn reports_full_webhook_queue_as_retryable() {
    let Some(listener) = loopback_listener().await else {
        return;
    };

    let address = listener.local_addr().unwrap();

    let app = App {
        client: test_client(),
        queue: std::sync::Arc::new(tokio::sync::Mutex::new(Inbox::with_events(
            (0..QUEUE_LIMIT).map(|id| json!({"id": id})),
        ))),
    };

    let body = br#"{"entry":[{"changes":[{"value":{"messages":[{"id":"m","from":"1","type":"text","text":{"body":"hi"}}]}}]}]}"#;
    let key = hmac::Key::new(hmac::HMAC_SHA256, b"secret");
    let signature = format!("sha256={}", super::hex(hmac::sign(&key, body).as_ref()));
    let server_app = app.clone();

    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        handle_http_with(&mut stream, &server_app, Some("secret"), Some("verify")).await
    });

    let mut client = tokio::net::TcpStream::connect(address).await.unwrap();

    let request = format!(
        "POST /webhook HTTP/1.1\r\nContent-Length: {}\r\nX-Hub-Signature-256: {}\r\n\r\n",
        body.len(),
        signature
    );

    client.write_all(request.as_bytes()).await.unwrap();
    client.write_all(body).await.unwrap();

    let response = server.await.unwrap().unwrap_err();

    assert_eq!(http_error_response(response).0, 503);
}

#[tokio::test]
async fn polls_and_reports_unknown_channel_methods() {
    let app = App {
        client: test_client(),
        queue: std::sync::Arc::new(tokio::sync::Mutex::new(Inbox::with_events([
            json!({"id":"m1"}),
        ]))),
    };

    let poll = call(&app, Request::call(1, "poll", json!({}))).await.unwrap().unwrap();

    assert_eq!(poll.result.unwrap()["events"][0]["id"], "m1");
    assert!(call(&app, Request::call(2, "unknown", json!({}))).await.unwrap().is_none());
}

#[test]
fn retains_events_until_host_acknowledgement() {
    let mut inbox = Inbox::with_events([json!({"id": "m1"})]);

    assert_eq!(inbox.events(1).unwrap()[0]["gateway_sequence"], 1);

    inbox.acknowledge(1).unwrap();
    inbox.acknowledge(1).unwrap();

    assert!(inbox.events(1).unwrap().is_empty());
}

#[tokio::test]
async fn bounds_poll_responses_and_retains_unframeable_events() {
    let app = App {
        client: test_client(),
        queue: std::sync::Arc::new(tokio::sync::Mutex::new(Inbox::with_events([
            json!({"text": "x".repeat(krabb_core::jsonl::MAX / 2)}),
            json!({"text": "x".repeat(krabb_core::jsonl::MAX / 2)}),
        ]))),
    };

    let response = call(&app, Request::call(1, "poll", json!({}))).await.unwrap().unwrap();

    assert!(serde_json::to_vec(&response).unwrap().len() < krabb_core::jsonl::MAX);
    assert_eq!(response.result.unwrap()["events"].as_array().unwrap().len(), 1);
    assert_eq!(app.queue.lock().await.pending.len(), 2);

    let app = App {
        client: test_client(),
        queue: std::sync::Arc::new(tokio::sync::Mutex::new(Inbox::with_events([
            json!({"text": "x".repeat(krabb_core::jsonl::MAX)}),
            json!({"id": "next"}),
        ]))),
    };

    let error = call(&app, Request::call(1, "poll", json!({}))).await.unwrap_err();

    assert!(error.to_string().contains("frame limit"));
    assert_eq!(app.queue.lock().await.pending.len(), 2);
}

#[tokio::test]
async fn posts_graph_requests_and_rejects_provider_errors() {
    let Some(listener) = loopback_listener().await else {
        return;
    };

    let address = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = [0_u8; 4096];
        let _ = stream.read(&mut request).await.unwrap();
        let body = br#"{"messages":[{"id":"1"}]}"#;
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        stream.write_all(header.as_bytes()).await.unwrap();
        stream.write_all(body).await.unwrap();
    });

    let app = App {
        client: test_client(),
        queue: std::sync::Arc::new(tokio::sync::Mutex::new(Inbox::default())),
    };

    let value =
        graph(&app, &format!("http://{address}"), "token", json!({"type":"text"})).await.unwrap();

    assert_eq!(value["messages"][0]["id"], "1");

    server.await.unwrap();
}

#[tokio::test]
async fn rejects_invalid_send_and_media_requests_before_network_access() {
    let app = App {
        client: test_client(),
        queue: std::sync::Arc::new(tokio::sync::Mutex::new(Inbox::default())),
    };

    assert!(call(&app, Request::call(1, "send", json!({}))).await.is_err());
    assert!(call(&app, Request::call(2, "send", json!({"chat":"1"}))).await.is_err());
    assert!(call(&app, Request::call(3, "media", json!({"uri":"file://bad"}))).await.is_err());
    assert!(call(&app, Request::call(4, "media", json!({}))).await.is_err());
}

#[test]
fn translates_common_markdown_to_whatsapp_formatting() {
    let source = "**bold** *italic* ~~old~~ `code` [repo](https://example.com)";

    assert_eq!(
        super::formatted_parts(source),
        ["*bold* _italic_ ~old~ `code` repo (https://example.com)"]
    );

    let parts = super::formatted_parts(&format!("**{}**", "🦀".repeat(5000)));

    assert!(parts.len() > 1);

    assert!(
        parts.iter().all(|part| part.chars().count() <= 4000
            && part.starts_with('*')
            && part.ends_with('*'))
    );
}

#[test]
fn rejects_malformed_challenges_and_urls() {
    assert!(challenge_with("GET / HTTP/1.1", "secret").is_err());

    assert!(challenge_with("GET /?hub.mode=subscribe&hub.verify_token=secret", "secret").is_ok());

    assert!(verify_with(b"body", Some("md5=bad"), "secret").is_err());
    assert!(!allowed_url("https://example.com/media"));
    assert!(media_ref(&json!("bad id")).is_none());
}

#[tokio::test]
async fn a_send_lost_after_connecting_is_uncertain_and_a_refused_one_is_not() {
    let Some(listener) = loopback_listener().await else {
        return;
    };

    let address = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = [0_u8; 4096];
        let _ = stream.read(&mut request).await.unwrap();
    });

    let app = App {
        client: test_client(),
        queue: std::sync::Arc::new(tokio::sync::Mutex::new(Inbox::default())),
    };

    let lost = graph(&app, &format!("http://{address}"), "token", json!({})).await;

    server.await.unwrap();

    assert!(matches!(lost, Err(krabb_core::Error::Failed { failure, .. })
        if failure.kind == krabb_core::failure::Kind::Uncertain));

    let refused = graph(&app, &format!("http://{address}"), "token", json!({})).await;

    assert!(matches!(refused, Err(krabb_core::Error::Failed { failure, .. })
        if failure.kind != krabb_core::failure::Kind::Uncertain));
}

#[tokio::test]
async fn rejects_failed_graph_responses() {
    let Some(listener) = loopback_listener().await else {
        return;
    };

    let address = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let body = br#"{"error":"nope"}"#;
        let header = format!(
            "HTTP/1.1 403 Forbidden\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        stream.write_all(header.as_bytes()).await.unwrap();
        stream.write_all(body).await.unwrap();
    });

    let app = App {
        client: test_client(),
        queue: std::sync::Arc::new(tokio::sync::Mutex::new(Inbox::default())),
    };

    assert!(graph(&app, &format!("http://{address}"), "token", json!({})).await.is_err());

    server.await.unwrap();
}

#[tokio::test]
async fn uploads_a_local_attachment_and_sends_it() {
    let root = std::env::temp_dir().join(format!("krabb-whatsapp-media-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(&root).unwrap();

    let path = root.join("note.txt");

    std::fs::write(&path, b"note").unwrap();

    let Some(listener) = loopback_listener().await else {
        return;
    };

    let address = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        for body in
            [br#"{"id":"media-1"}"#.as_slice(), br#"{"messages":[{"id":"sent"}]}"#.as_slice()]
        {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 8192];
            let _ = stream.read(&mut request).await.unwrap();
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(header.as_bytes()).await.unwrap();
            stream.write_all(body).await.unwrap();
        }
    });

    let app = App {
        client: test_client(),
        queue: std::sync::Arc::new(tokio::sync::Mutex::new(Inbox::default())),
    };

    let value = send_media_at(
        &app,
        &format!("http://{address}"),
        "token",
        "123",
        &format!("file://{}", path.display()),
        "document",
        Some("text/plain"),
        Some("note.txt"),
        "phone",
        &root,
    )
    .await
    .unwrap();

    assert_eq!(value["messages"][0]["id"], "sent");

    server.await.unwrap();

    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn downloads_media_into_the_private_root() {
    let root = std::env::temp_dir().join(format!("krabb-whatsapp-download-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(&root).unwrap();

    let Some(graph_listener) = loopback_listener().await else {
        return;
    };

    let Some(media_listener) = loopback_listener().await else {
        return;
    };

    let graph_address = graph_listener.local_addr().unwrap();
    let media_address = media_listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let (mut response, _) = graph_listener.accept().await.unwrap();
        let mut request = [0_u8; 4096];
        let _ = response.read(&mut request).await.unwrap();
        let body = format!(r#"{{"url":"http://{media_address}/file"}}"#);

        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );

        response.write_all(header.as_bytes()).await.unwrap();
        response.write_all(body.as_bytes()).await.unwrap();
        drop(response);
        let (mut response, _) = media_listener.accept().await.unwrap();
        let mut request = [0_u8; 4096];
        let _ = response.read(&mut request).await.unwrap();
        let body = b"voice";

        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );

        response.write_all(header.as_bytes()).await.unwrap();
        response.write_all(body).await.unwrap();
        drop(response);
    });

    let app = App {
        client: test_client(),
        queue: std::sync::Arc::new(tokio::sync::Mutex::new(Inbox::default())),
    };

    let value =
        media_at(&app, "media-1", "token", &format!("http://{graph_address}"), &root, |_| true)
            .await
            .unwrap();

    let path = value["uri"].as_str().unwrap().strip_prefix("file://").unwrap();

    assert_eq!(std::fs::read(path).unwrap(), b"voice");

    server.await.unwrap();

    let _ = std::fs::remove_dir_all(root);
}

/// Answers one request with STATUS and returns the request it read.
async fn answer_once(status: &str) -> (String, tokio::task::JoinHandle<String>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let status = status.to_owned();

    let served = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buffer = Vec::new();
        let mut chunk = [0; 1024];

        // Headers may arrive in more than one read, so read until the blank line.
        while !buffer.windows(4).any(|window| window == b"\r\n\r\n") {
            let read = socket.read(&mut chunk).await.unwrap();

            if read == 0 {
                break;
            }

            buffer.extend_from_slice(&chunk[..read]);
        }

        let reply =
            format!("HTTP/1.1 {status}\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{{}}");

        socket.write_all(reply.as_bytes()).await.unwrap();

        String::from_utf8_lossy(&buffer).into_owned()
    });

    (address, served)
}

#[tokio::test]
async fn the_connection_test_reads_the_phone_number_with_the_token() {
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let (graph, served) = answer_once("200 OK").await;

    super::check_with(&client, &format!("{graph}/v20.0/"), "1234", "token-1").await.unwrap();

    let request = served.await.unwrap().to_ascii_lowercase();

    assert!(request.starts_with("get /v20.0/1234?fields=id "), "{request}");
    assert!(request.contains("authorization: bearer token-1"), "{request}");

    let (graph, _) = answer_once("400 Bad Request").await;

    assert!(super::check_with(&client, &graph, "1234", "bad").await.is_err());
}

fn test_app() -> App {
    App {
        client: test_client(),
        queue: std::sync::Arc::new(tokio::sync::Mutex::new(Inbox::default())),
    }
}

fn media_root_for(name: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("krabb-whatsapp-{name}-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(&root).unwrap();

    root
}

/// An address that refuses connections, because its listener is already gone.
async fn refused_address() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();

    format!("http://{}", listener.local_addr().unwrap())
}

/// Answers one connection per RESPONSE in turn and returns every request it read.
async fn serve(
    responses: Vec<(&'static str, Vec<u8>)>,
) -> (String, tokio::task::JoinHandle<Vec<String>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());

    let served = tokio::spawn(async move {
        let mut requests = Vec::new();

        for (status, body) in responses {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buffer = Vec::new();
            let mut chunk = [0; 8192];

            // The body follows the headers, so read until Content-Length bytes have arrived.
            loop {
                let read = socket.read(&mut chunk).await.unwrap();

                buffer.extend_from_slice(&chunk[..read]);

                let text = String::from_utf8_lossy(&buffer).to_ascii_lowercase();

                let Some(end) = text.find("\r\n\r\n") else {
                    if read == 0 {
                        break;
                    }

                    continue;
                };

                let length = text
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length: "))
                    .and_then(|value| value.trim().parse::<usize>().ok())
                    .unwrap_or(0);

                if read == 0 || buffer.len() >= end + 4 + length {
                    break;
                }
            }

            let header = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );

            socket.write_all(header.as_bytes()).await.unwrap();
            socket.write_all(&body).await.unwrap();
            requests.push(String::from_utf8_lossy(&buffer).into_owned());
        }

        requests
    });

    (address, served)
}

fn media_files(root: &std::path::Path) -> usize {
    std::fs::read_dir(root).unwrap().count()
}

#[tokio::test]
async fn media_uris_must_name_a_plain_media_id() {
    let app = test_app();

    for uri in [
        "whatsapp://media/".to_owned(),
        "whatsapp://media/../secret".to_owned(),
        "whatsapp://media/id with space".to_owned(),
        format!("whatsapp://media/{}", "a".repeat(257)),
    ] {
        let error = call(&app, Request::call(1, "media", json!({"uri": uri}))).await.unwrap_err();

        assert!(error.to_string().contains("WhatsApp media URI is invalid"), "{uri}: {error}");
    }
}

#[tokio::test]
async fn media_downloads_report_each_provider_failure_without_storing_a_file() {
    let root = media_root_for("media-failures");

    let app = test_app();

    let refused = refused_address().await;

    let error = media_at(&app, "media-1", "token", &refused, &root, |_| true).await.unwrap_err();

    assert!(error.to_string().contains("WhatsApp media lookup failed: "), "{error}");

    let (missing, _) = serve(vec![("404 Not Found", b"{}".to_vec())]).await;

    let error = media_at(&app, "media-1", "token", &missing, &root, |_| true).await.unwrap_err();

    assert!(error.to_string().ends_with("WhatsApp media lookup failed."), "{error}");

    let (garbled, _) = serve(vec![("200 OK", b"not json".to_vec())]).await;

    let error = media_at(&app, "media-1", "token", &garbled, &root, |_| true).await.unwrap_err();

    assert!(error.to_string().contains("WhatsApp media response failed"), "{error}");

    let (foreign, _) =
        serve(vec![("200 OK", br#"{"url":"https://example.com/file"}"#.to_vec())]).await;

    let error = media_at(&app, "media-1", "token", &foreign, &root, allowed_url).await.unwrap_err();

    assert!(error.to_string().contains("WhatsApp media URL is invalid"), "{error}");

    let gone = refused_address().await;

    let (lookup, _) =
        serve(vec![("200 OK", format!(r#"{{"url":"{gone}/file"}}"#).into_bytes())]).await;

    let error = media_at(&app, "media-1", "token", &lookup, &root, |_| true).await.unwrap_err();

    assert!(error.to_string().contains("WhatsApp media download failed: "), "{error}");

    let (download, _) = serve(vec![("500 Internal Server Error", b"{}".to_vec())]).await;

    let (lookup, _) =
        serve(vec![("200 OK", format!(r#"{{"url":"{download}/file"}}"#).into_bytes())]).await;

    let error = media_at(&app, "media-1", "token", &lookup, &root, |_| true).await.unwrap_err();

    assert!(error.to_string().ends_with("WhatsApp media download failed."), "{error}");
    assert_eq!(media_files(&root), 0);

    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn attachments_must_be_readable_files_inside_the_media_root() {
    let root = media_root_for("attachment-root");
    let outside = media_root_for("attachment-outside");
    let app = test_app();

    std::fs::write(outside.join("secret.txt"), b"secret").unwrap();
    std::fs::create_dir(root.join("folder")).unwrap();

    let send = |uri: String, root: std::path::PathBuf| {
        let app = &app;

        async move {
            send_media_at(
                app,
                "http://127.0.0.1:9",
                "token",
                "123",
                &uri,
                "document",
                None,
                Some("note.txt"),
                "phone",
                &root,
            )
            .await
            .unwrap_err()
            .to_string()
        }
    };

    let cases = [
        ("https://example.com/note.txt".to_owned(), root.clone(), "attachment URI is invalid"),
        (
            format!("file://{}", root.join("note.txt").display()),
            root.join("missing"),
            "media root is unavailable",
        ),
        (
            format!("file://{}", root.join("note.txt").display()),
            root.clone(),
            "attachment is unavailable",
        ),
        (
            format!("file://{}", outside.join("secret.txt").display()),
            root.clone(),
            "leaves the media root",
        ),
        (
            format!(
                "file://{}/../{}/secret.txt",
                root.display(),
                outside.file_name().unwrap().to_str().unwrap()
            ),
            root.clone(),
            "leaves the media root",
        ),
        (format!("file://{}", root.join("folder").display()), root.clone(), "could not be read"),
    ];

    for (uri, media_root, expected) in cases {
        let error = send(uri.clone(), media_root).await;

        assert!(error.contains(expected), "{uri}: {error}");
    }

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(outside.join("secret.txt"), root.join("link.txt")).unwrap();

        let error = send(format!("file://{}", root.join("link.txt").display()), root.clone()).await;

        assert!(error.contains("leaves the media root"), "{error}");
    }

    let _ = std::fs::remove_dir_all(root);

    let _ = std::fs::remove_dir_all(outside);
}

#[tokio::test]
async fn oversized_or_mistyped_attachments_are_refused_before_upload() {
    let root = media_root_for("attachment-limits");
    let app = test_app();
    let large = root.join("large.bin");
    let small = root.join("small.txt");

    std::fs::File::create(&large).unwrap().set_len(MEDIA_LIMIT as u64 + 1).unwrap();
    std::fs::write(&small, b"note").unwrap();

    let error = send_media_at(
        &app,
        "http://127.0.0.1:9",
        "token",
        "123",
        &format!("file://{}", large.display()),
        "document",
        None,
        None,
        "phone",
        &root,
    )
    .await
    .unwrap_err();

    assert!(error.to_string().contains("attachment is too large"), "{error}");

    let error = send_media_at(
        &app,
        "http://127.0.0.1:9",
        "token",
        "123",
        &format!("file://{}", small.display()),
        "document",
        Some("not a mime type"),
        None,
        "phone",
        &root,
    )
    .await
    .unwrap_err();

    assert!(error.to_string().contains("MIME type is invalid"), "{error}");

    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn uploads_report_provider_failures_and_send_images_and_audio_by_media_id() {
    let root = media_root_for("upload-failures");
    let app = test_app();
    let path = root.join("photo");

    std::fs::write(&path, b"pixels").unwrap();

    let uri = format!("file://{}", path.display());

    let upload = |base: String, kind: &'static str| {
        let app = &app;
        let uri = uri.clone();
        let root = root.clone();

        async move {
            send_media_at(app, &base, "token", "123", &uri, kind, None, None, "phone", &root).await
        }
    };

    let error = upload(refused_address().await, "image").await.unwrap_err();

    assert!(error.to_string().contains("WhatsApp upload failed: "), "{error}");

    let (garbled, _) = serve(vec![("200 OK", b"not json".to_vec())]).await;
    let error = upload(garbled, "image").await.unwrap_err();

    assert!(error.to_string().contains("WhatsApp upload response failed"), "{error}");

    let (anonymous, _) = serve(vec![("200 OK", b"{}".to_vec())]).await;
    let error = upload(anonymous, "image").await.unwrap_err();

    assert!(error.to_string().contains("returned no media ID"), "{error}");

    for kind in ["image", "audio"] {
        let (base, served) = serve(vec![
            ("200 OK", br#"{"id":"media-9"}"#.to_vec()),
            ("200 OK", br#"{"messages":[{"id":"sent"}]}"#.to_vec()),
        ])
        .await;

        let sent = upload(base, kind).await.unwrap();

        assert_eq!(sent["messages"][0]["id"], "sent");

        let requests = served.await.unwrap();

        assert!(requests[0].starts_with("POST /phone/media "), "{}", requests[0]);
        assert!(requests[0].contains("filename=\"attachment.bin\""), "{}", requests[0]);

        let message = requests[1].split("\r\n\r\n").nth(1).unwrap();
        let message: serde_json::Value = serde_json::from_str(message).unwrap();

        assert_eq!(message["type"], kind);
        assert_eq!(message[kind]["id"], "media-9");
        assert_eq!(message["to"], "123");
    }

    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn a_successful_graph_reply_that_is_not_json_is_an_error() {
    let app = test_app();
    let (base, _) = serve(vec![("200 OK", b"<html>".to_vec())]).await;

    let error = graph(&app, &base, "token", json!({})).await.unwrap_err();

    assert!(error.to_string().contains("WhatsApp response failed"), "{error}");
}
