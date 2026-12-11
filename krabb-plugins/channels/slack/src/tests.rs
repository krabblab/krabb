mod replies;
use std::time::SystemTime;
mod bots;

mod persistence;

mod logging;

use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[test]
fn root_commands_become_shared_command_text_in_enabled_conversations() {
    let payload = json!({"command": "/krabb", "text": " model list ", "channel_id": "D1",
        "user_id": "U1", "trigger_id": "1.2.abc"});

    let event = command(&payload, "D1,C2").unwrap();

    assert_eq!(event["text"], "/krabb model list");
    assert_eq!(event["id"], "command-1.2.abc");
    assert_eq!((&event["private"], &event["addressed"]), (&json!(true), &json!(true)));

    assert_eq!(
        command(
            &json!({"command": "/krabb", "channel_id": "C2", "user_id": "U1",
        "trigger_id": "t"}),
            "D1,C2"
        )
        .unwrap()["text"],
        "/krabb"
    );

    for invalid in [
        json!({"command": "/status", "channel_id": "D1", "user_id": "U1", "trigger_id": "t"}),
        json!({"command": "/krabb", "channel_id": "C9", "user_id": "U1", "trigger_id": "t"}),
        json!({"command": "/krabb", "channel_id": "D1", "trigger_id": "t"}),
        json!({"command": "/krabb", "channel_id": "D1", "user_id": "U1", "trigger_id": "t", "text": "a\nb"}),
    ] {
        assert!(command(&invalid, "D1,C2").is_none(), "{invalid}");
    }

    let manifest = include_str!("../app.yaml");

    assert!(manifest.contains("command: /krabb") && manifest.contains("- commands"));
}

fn test_client() -> reqwest::Client {
    reqwest::Client::builder().no_proxy().build().unwrap()
}

#[tokio::test]
async fn rejects_non_loopback_http_api_urls() {
    let error = api_at(&test_client(), "token", "auth.test", json!({}), "http://example.com/api")
        .await
        .unwrap_err();

    assert!(error.to_string().contains("require HTTPS"));
}

fn set_modified(path: &Path, modified: SystemTime) {
    std::fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(modified))
        .unwrap();
}

async fn loopback_listener() -> Option<tokio::net::TcpListener> {
    match tokio::net::TcpListener::bind("127.0.0.1:0").await {
        Ok(listener) => Some(listener),
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => None,
        Err(error) => panic!("Could not bind the Slack test listener: {error}."),
    }
}

async fn read_http_request(stream: &mut tokio::net::TcpStream) -> Vec<u8> {
    let mut request = Vec::new();
    let mut buffer = [0; 1024];

    loop {
        let read = stream.read(&mut buffer).await.unwrap();

        assert_ne!(read, 0, "HTTP client closed before sending its request.");

        request.extend_from_slice(&buffer[..read]);

        let Some(headers_end) = request.windows(4).position(|window| window == b"\r\n\r\n") else {
            continue;
        };

        let headers = String::from_utf8_lossy(&request[..headers_end]);

        let content_length = headers
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
            .map(|(_, value)| value.trim().parse::<usize>().unwrap())
            .unwrap_or(0);

        if request.len() >= headers_end + 4 + content_length {
            return request;
        }
    }
}

#[tokio::test]
async fn normalizes_text_and_rich_files() {
    let attachments = Arc::new(Mutex::new(BTreeMap::new()));

    let value = json!({
        "text": "hello",
        "files": [
            {"id": "F1", "name": "diagram.png", "mimetype": "image/png", "url_private_download": "https://files.slack.com/files-pri/F1/download"},
            {"id": "F2", "name": "voice.ogg", "mimetype": "audio/ogg", "url_private": "https://slack-files.com/F2"},
            {"id": "F3", "name": "note.txt", "mimetype": "text/plain", "url_private": "https://files.slack.com/files-pri/F3/download"}
        ]
    });

    let content = remember_files(&value, &attachments).await;

    assert_eq!(content[0]["kind"], "text");
    assert_eq!(content[1]["kind"], "image");
    assert_eq!(content[2]["kind"], "audio");
    assert_eq!(content[3]["kind"], "file");
    assert_eq!(attachments.lock().await.len(), 3);

    let shared = json!({
        "ts": "1700000000.000200",
        "attachments": [
            {"service_name": "GIPHY", "image_url": "https://media2.giphy.com/media/a/giphy.gif"},
            {"image_url": "https://example.com/tracker.gif"}
        ],
        "blocks": [{"type": "image", "image_url": "https://i.giphy.com/b.gif"}]
    });

    let content = remember_files(&shared, &attachments).await;

    assert_eq!(
        content,
        vec![
            json!({"kind": "image", "uri": "slack://file/giphy-1700000000-000200-0", "alt": "GIF, first frame only"}),
            json!({"kind": "image", "uri": "slack://file/giphy-1700000000-000200-1", "alt": "GIF, first frame only"}),
        ]
    );

    assert!(giphy("https://media.giphy.com/a.gif"));
    assert!(!giphy("https://media.giphy.com.evil.com/a.gif"));
    assert!(!giphy("http://i.giphy.com/a.gif"));
    assert!(!allowed_url("https://i.giphy.com/b.gif"));
}

#[test]
fn validates_urls_and_names() {
    assert!(allowed_url("https://files.slack.com/files-pri/F1/download"));
    assert!(allowed_url("https://slack-files.com/F2"));
    assert!(!allowed_url("https://example.com/file"));
    assert_eq!(safe_name("../note.txt").as_deref(), Some("note.txt"));
    assert_eq!(safe_name("report:?.txt").as_deref(), Some("report__.txt"));
    assert_eq!(safe_name("CON.txt").as_deref(), Some("_CON.txt"));
    assert_eq!(safe_name("trail. ").as_deref(), Some("trail"));
    assert!(safe_name("/").is_none());
}

#[test]
fn accepts_file_share_messages_only_with_supported_subtypes() {
    assert!(message_supported(&json!({"type": "message"})));
    assert!(message_supported(&json!({"type": "message", "subtype": "file_share"})));
    assert!(!message_supported(&json!({"type": "message", "subtype": "bot_message"})));
    assert!(!message_supported(&json!({"type": "message", "subtype": "message_changed"})));

    assert!(!message_supported(
        &json!({"type": "message", "subtype": "file_share", "hidden": true})
    ));

    for subtype in [Value::Null, json!("file_share")] {
        assert!(!message_supported(&json!({
            "type":"message", "user":"UBOT", "subtype":subtype, "bot_id":"B1"
        })));

        assert!(!message_supported(&json!({
            "type":"message", "user":"UBOT", "subtype":subtype, "bot_profile":{"id":"B1"}
        })));

        assert!(message_supported(&json!({
            "type":"message", "user":"U1", "subtype":subtype,
            "bot_id":null, "bot_profile":null
        })));
    }
}

#[test]
fn cleans_expired_media_without_touching_pinned() {
    let root = std::env::temp_dir().join(format!("krabb-slack-cleanup-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(root.join("pinned")).unwrap();

    let expired = root.join("expired.bin");
    let current = root.join("current.bin");
    let pinned = root.join("pinned").join("image.bin");

    std::fs::write(&expired, b"expired").unwrap();
    std::fs::write(&current, b"current").unwrap();
    std::fs::write(&pinned, b"pinned").unwrap();

    let modified = SystemTime::now().checked_sub(MEDIA_TTL + Duration::from_secs(1)).unwrap();

    set_modified(&expired, modified);

    cleanup_media(&root).unwrap();

    assert!(!expired.exists());
    assert!(current.exists());
    assert!(pinned.exists());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn bounds_media_cache_without_removing_pinned_files() {
    let root = std::env::temp_dir().join(format!("krabb-slack-quota-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(root.join("pinned")).unwrap();

    let oldest = root.join("oldest.bin");
    let current = root.join("current.bin");
    let newest = root.join("newest.bin");

    std::fs::write(&oldest, b"old").unwrap();
    std::fs::write(&current, b"now").unwrap();
    std::fs::write(&newest, b"n").unwrap();
    std::fs::write(root.join("pinned/image.bin"), vec![b'x'; 100]).unwrap();

    let now = SystemTime::now();

    set_modified(&oldest, now - Duration::from_secs(3));
    set_modified(&current, now - Duration::from_secs(2));
    set_modified(&newest, now - Duration::from_secs(1));

    cleanup_media_with_limits(&root, 5, 10).unwrap();

    assert!(!oldest.exists());
    assert!(current.exists());
    assert!(newest.exists());

    cleanup_media_with_limits(&root, u64::MAX, 1).unwrap();

    assert!(!current.exists());
    assert!(newest.exists());
    assert!(root.join("pinned/image.bin").exists());

    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn reuses_completed_media_cache() {
    let Some(listener) = loopback_listener().await else {
        return;
    };

    let address = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let body = b"complete";
        let mut request = [0_u8; 4096];
        let _ = stream.read(&mut request).await.unwrap();
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        stream.write_all(header.as_bytes()).await.unwrap();
        stream.write_all(body).await.unwrap();
    });

    let root = std::env::temp_dir().join(format!("krabb-slack-media-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);

    let app = App {
        client: test_client(),
        socket: Arc::new(Mutex::new(None)),
        attachments: Arc::new(Mutex::new(BTreeMap::new())),
        inbox: Arc::new(Mutex::new(Inbox::default())),
        history: Arc::new(Mutex::new(HistoryPoll::default())),
    };

    let attachment = Attachment {
        url: format!("http://{address}/media"),
        name: "note.txt".into(),
        mime: Some("text/plain".into()),
        size: None,
    };

    media_at(&app, "token", "F1", &attachment, &root).await.unwrap();
    media_at(&app, "token", "F1", &attachment, &root).await.unwrap();

    assert_eq!(std::fs::read(root.join("slack-F1-note.txt")).unwrap(), b"complete");

    server.await.unwrap();

    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn failed_media_stream_does_not_leave_destination() {
    let Some(listener) = loopback_listener().await else {
        return;
    };

    let address = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let body = b"short";
        let mut request = [0_u8; 4096];
        let _ = stream.read(&mut request).await.unwrap();
        let header = "HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\n";
        stream.write_all(header.as_bytes()).await.unwrap();
        stream.write_all(body).await.unwrap();
        stream.shutdown().await.unwrap();
    });

    let root =
        std::env::temp_dir().join(format!("krabb-slack-media-failed-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);

    let app = App {
        client: test_client(),
        socket: Arc::new(Mutex::new(None)),
        attachments: Arc::new(Mutex::new(BTreeMap::new())),
        inbox: Arc::new(Mutex::new(Inbox::default())),
        history: Arc::new(Mutex::new(HistoryPoll::default())),
    };

    let attachment = Attachment {
        url: format!("http://{address}/media"),
        name: "note.txt".into(),
        mime: Some("text/plain".into()),
        size: None,
    };

    assert!(media_at(&app, "token", "F1", &attachment, &root).await.is_err());
    assert!(!root.join("slack-F1-note.txt").exists());

    server.await.unwrap();

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn applies_the_configured_channel_allowlist() {
    assert!(channel_allowed("C1, D1", "C1"));
    assert!(channel_allowed("C1, D1", "D1"));
    assert!(!channel_allowed("C1, D1", "C2"));
    assert!(!channel_allowed("C1", "D1"));
    assert!(!channel_allowed("", "C1"));
    assert!(!channel_allowed("", "D1"));
}

#[test]
fn retains_events_until_host_acknowledgement() {
    let mut inbox = Inbox::default();

    inbox
        .stage(
            [(json!({"id": "1.2", "chat": "C1"}), Some("C1".into()), Some("1.2".into()), None)],
            &BTreeMap::new(),
            "C1",
            None,
            None,
        )
        .unwrap();

    assert_eq!(inbox.pending_event().unwrap()["gateway_sequence"], 1);

    inbox.acknowledge(1).unwrap();
    inbox.acknowledge(1).unwrap();

    assert!(inbox.pending_event().is_none());
    assert_eq!(inbox.channels["C1"], "1.2");
}

#[test]
fn socket_acknowledgement_persists_exact_history_deduplication_identity() {
    let mut inbox = Inbox::default();

    inbox
        .stage_socket(
            [(json!({"id": "2.0", "chat": "C1"}), Some("C1".into()), Some("2.0".into()), None)],
            &BTreeMap::new(),
            "",
        )
        .unwrap();

    inbox.acknowledge(1).unwrap();

    assert!(!inbox.channels.contains_key("C1"));
    assert!(inbox.socket["C1"].contains("2.0"));
    assert!(!socket_timestamp_seen(&inbox.socket["C1"], "1.0"));
    assert!(socket_timestamp_seen(&inbox.socket["C1"], "2.0"));
}

#[test]
fn socket_identity_set_evicts_old_entries_at_its_bound() {
    let mut inbox = Inbox::default();

    inbox
        .stage_socket(
            [(json!({"id": "1.0", "chat": "C1"}), Some("C1".into()), Some("1.0".into()), None)],
            &BTreeMap::new(),
            "",
        )
        .unwrap();

    inbox.acknowledge(1).unwrap();

    for sequence in 2..=(SOCKET_EVENT_LIMIT + 1) {
        inbox.remember_socket("C1", &format!("{sequence}.0"));
    }

    assert!(!inbox.socket["C1"].contains("1.0"));
    assert!(!socket_timestamp_seen(&inbox.socket["C1"], "1.0"));
    assert!(socket_timestamp_seen(&inbox.socket["C1"], "4097.0"));
}

#[test]
fn fits_history_events_without_persisting_duplicate_text() {
    let text = "x".repeat(1_500_000);

    let event = json!({
        "id": "1.0",
        "chat": "C1",
        "text": text,
        "content": [{"kind": "text", "text": text}]
    });

    let staged = [(event, Some("C1".into()), Some("1.0".into()), None)];
    let mut inbox = Inbox::default();

    inbox.channels.insert("other".into(), "x".repeat(14_000_000));

    assert_eq!(
        inbox.fitting_count(&staged, &BTreeMap::new(), "C1", None, Some("older")).unwrap(),
        1
    );

    inbox.stage(staged, &BTreeMap::new(), "C1", None, Some("older")).unwrap();

    assert!(inbox.pending[0].event["content"].as_array().unwrap().is_empty());
    assert_eq!(inbox.pending_event().unwrap()["content"][0]["text"], text);
}

#[test]
fn retains_attachment_metadata_until_event_acknowledgement() {
    let attachment = Attachment {
        url: "https://files.slack.com/files-pri/F1/download".into(),
        name: "note.txt".into(),
        mime: Some("text/plain".into()),
        size: None,
    };

    let mut inbox = Inbox::default();

    inbox
        .stage(
            [(json!({"content":[{"kind":"file","uri":"slack://file/F1"}]}), None, None, None)],
            &BTreeMap::from([(String::from("F1"), attachment)]),
            "C1",
            None,
            None,
        )
        .unwrap();

    assert!(inbox.attachments.contains_key("F1"));

    inbox.acknowledge(1).unwrap();

    assert!(inbox.attachments.is_empty());
}

#[tokio::test]
async fn polls_all_channels_and_preserves_direct_message_privacy() {
    let Some(listener) = loopback_listener().await else {
        return;
    };

    let address = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        for body in [
            br#"{"ok":true,"messages":[{"ts":"1","user":"U1","text":"group"}]}"#.to_vec(),
            br#"{"ok":true,"messages":[{"ts":"2","user":"U2","text":"direct"}]}"#.to_vec(),
        ] {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 4096];
            let _ = stream.read(&mut request).await.unwrap();
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(header.as_bytes()).await.unwrap();
            stream.write_all(&body).await.unwrap();
        }
    });

    let app = App {
        client: test_client(),
        socket: Arc::new(Mutex::new(None)),
        attachments: Arc::new(Mutex::new(BTreeMap::new())),
        inbox: Arc::new(Mutex::new(Inbox::default())),
        history: Arc::new(Mutex::new(HistoryPoll::default())),
    };

    let value = poll_at(&app, "token", "C1,D1", &format!("http://{address}")).await.unwrap();

    assert_eq!(value["events"][0]["chat"], "C1");
    assert_eq!(value["events"][0]["private"], false);
    assert_eq!(app.inbox.lock().await.pending.len(), 2);

    app.inbox.lock().await.acknowledge(1).unwrap();

    let next = app.inbox.lock().await.pending_event().unwrap();

    assert_eq!(next["chat"], "D1");
    assert_eq!(next["private"], true);

    server.await.unwrap();
}

#[test]
fn bounds_event_and_inbox_sizes() {
    let mut inbox = Inbox::default();
    let oversized = "x".repeat(EVENT_BYTES_LIMIT);

    assert!(
        inbox
            .stage(
                [(json!({"text": oversized}), None, None, None)],
                &BTreeMap::new(),
                "C1",
                None,
                None,
            )
            .is_err()
    );

    let events = (0..17)
        .map(|_| (json!({"text": "x".repeat(1_000_000)}), None, None, None))
        .collect::<Vec<_>>();

    assert!(inbox.stage(events, &BTreeMap::new(), "C1", None, None).is_err());
    assert!(inbox.pending.is_empty());
}

#[tokio::test]
async fn calls_a_bounded_api_response() {
    let Some(listener) = loopback_listener().await else {
        return;
    };

    let address = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let request = read_http_request(&mut stream).await;

        assert!(
            String::from_utf8_lossy(&request)
                .starts_with("POST /api/conversations.history HTTP/1.1\r\n")
        );

        let body = br#"{"ok":true,"messages":[]}"#;
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        stream.write_all(header.as_bytes()).await.unwrap();
        stream.write_all(body).await.unwrap();
    });

    let value = api_at(
        &test_client(),
        "xoxb-test",
        "conversations.history",
        json!({"channel":"C1"}),
        &format!("http://{address}/api"),
    )
    .await
    .unwrap();

    assert_eq!(value["ok"], true);

    server.await.unwrap();
}

#[tokio::test]
async fn rejects_an_oversized_api_response_before_parsing() {
    let body = futures_util::stream::iter(vec![Ok::<_, reqwest::Error>(vec![
        b'x';
        EVENT_BYTES_LIMIT + 1
    ])]);

    assert!(collect_api_body(body).await.is_err());
}

#[tokio::test]
async fn sends_a_message_through_the_normalized_contract() {
    let Some(listener) = loopback_listener().await else {
        return;
    };

    let address = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let request = read_http_request(&mut stream).await;

        assert!(
            String::from_utf8_lossy(&request)
                .starts_with("POST /api/chat.postMessage HTTP/1.1\r\n")
        );

        let encoded = String::from_utf8_lossy(&request);
        let payload: serde_json::Value =
            serde_json::from_str(encoded.split("\r\n\r\n").nth(1).unwrap()).unwrap();

        assert_eq!(payload["blocks"][0]["type"], "rich_text");
        assert_eq!(payload["blocks"][0]["elements"][0]["elements"][0]["style"]["bold"], true);
        assert_eq!(payload["text"], "hello");

        let body = br#"{"ok":true,"ts":"1"}"#;
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        stream.write_all(header.as_bytes()).await.unwrap();
        stream.write_all(body).await.unwrap();
    });

    let value = send_at(
        &test_client(),
        "xoxb-test",
        &json!({"chat":"C1","text":"**hello**","format":"markdown"}),
        &format!("http://{address}/api/"),
    )
    .await
    .unwrap();

    assert_eq!(value["ts"], "1");

    server.await.unwrap();
}

#[tokio::test]
async fn polls_history_and_rejects_api_errors() {
    let Some(listener) = loopback_listener().await else {
        return;
    };

    let address = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = [0_u8; 4096];
        let _ = stream.read(&mut request).await.unwrap();
        let body = br#"{"ok":true,"messages":[{"ts":"1","user":"U1","text":"hello"}]}"#;
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        stream.write_all(header.as_bytes()).await.unwrap();
        stream.write_all(body).await.unwrap();
    });

    let app = App {
        client: test_client(),
        socket: Arc::new(Mutex::new(None)),
        attachments: Arc::new(Mutex::new(BTreeMap::new())),
        inbox: Arc::new(Mutex::new(Inbox::default())),
        history: Arc::new(Mutex::new(HistoryPoll::default())),
    };

    let value = poll_at(&app, "token", "C1", &format!("http://{address}")).await.unwrap();

    assert_eq!(value["events"][0]["text"], "hello");

    server.await.unwrap();

    let Some(listener) = loopback_listener().await else {
        return;
    };

    let address = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let body = br#"{"ok":false,"error":"invalid_auth"}"#;
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        stream.write_all(header.as_bytes()).await.unwrap();
        stream.write_all(body).await.unwrap();
    });

    assert!(
        api_at(&test_client(), "token", "auth.test", json!({}), &format!("http://{address}"))
            .await
            .is_err()
    );

    server.await.unwrap();
}

#[tokio::test]
async fn check_names_the_bot_and_workspace() {
    let (base, requests) = krabb_test::http::responses(vec![(
        200,
        r#"{"ok":true,"user":"krabb","team":"Lab"}"#.into(),
    )])
    .await;

    let result = super::check(&test_client(), "token", &base).await;

    assert_eq!(result.unwrap(), json!({"account": "krabb in Lab"}));
    assert!(requests.await.unwrap()[0].headers.starts_with("POST /auth.test"));
}

#[tokio::test]
async fn polls_file_share_messages_and_normalizes_attachments() {
    let Some(listener) = loopback_listener().await else {
        return;
    };

    let address = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let body = br#"{"ok":true,"messages":[{"ts":"1.0","user":"U1","subtype":"file_share","files":[{"id":"F1","name":"note.txt","mimetype":"text/plain","url_private":"https://files.slack.com/files-pri/F1/download"}]}]}"#;
        let mut request = [0_u8; 4096];
        let _ = stream.read(&mut request).await.unwrap();
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        stream.write_all(header.as_bytes()).await.unwrap();
        stream.write_all(body).await.unwrap();
    });

    let app = App {
        client: test_client(),
        socket: Arc::new(Mutex::new(None)),
        attachments: Arc::new(Mutex::new(BTreeMap::new())),
        inbox: Arc::new(Mutex::new(Inbox::default())),
        history: Arc::new(Mutex::new(HistoryPoll::default())),
    };

    let value = poll_at(&app, "token", "C1", &format!("http://{address}")).await.unwrap();

    assert_eq!(value["events"][0]["content"][0]["kind"], "file");
    assert_eq!(value["events"][0]["content"][0]["uri"], "slack://file/F1");
    assert!(app.attachments.lock().await.contains_key("F1"));

    server.await.unwrap();
}

#[tokio::test]
async fn paginates_history_in_chronological_order() {
    let Some(listener) = loopback_listener().await else {
        return;
    };

    let address = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        for body in [
            br#"{"ok":true,"messages":[{"ts":"2.0","user":"U1","text":"new"}],"response_metadata":{"next_cursor":"older"}}"#.to_vec(),
            br#"{"ok":true,"messages":[{"ts":"1.0","user":"U1","text":"old"}]}"#.to_vec(),
        ] {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0_u8; 4096];
            let _ = stream.read(&mut request).await.unwrap();
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(header.as_bytes()).await.unwrap();
            stream.write_all(&body).await.unwrap();
        }
    });

    let app = App {
        client: test_client(),
        socket: Arc::new(Mutex::new(None)),
        attachments: Arc::new(Mutex::new(BTreeMap::new())),
        inbox: Arc::new(Mutex::new(Inbox::default())),
        history: Arc::new(Mutex::new(HistoryPoll::default())),
    };

    let value = match tokio::time::timeout(
        Duration::from_secs(5),
        poll_at(&app, "token", "C1", &format!("http://{address}")),
    )
    .await
    {
        Ok(Ok(value)) => value,

        Ok(Err(error)) => {
            server.abort();
            panic!("Slack history pagination failed: {error}");
        }

        Err(_) => {
            server.abort();
            panic!("Slack history pagination exceeded the poll deadline.");
        }
    };

    assert_eq!(value["events"][0]["id"], "1.0");

    app.inbox.lock().await.acknowledge(1).unwrap();

    assert_eq!(app.inbox.lock().await.pending_event().unwrap()["id"], "2.0");

    server.await.unwrap();
}

#[tokio::test]
async fn skips_history_until_interval_without_sleeping() {
    let state = Arc::new(Mutex::new(HistoryPoll::default()));

    history_succeeded(&state).await;

    let due = tokio::time::timeout(Duration::from_millis(100), pace_history(&state)).await.unwrap();

    assert!(!due);
}

#[tokio::test]
async fn defers_history_cursor_when_capacity_is_reached() {
    let Some(listener) = loopback_listener().await else {
        return;
    };

    let messages = (0..INBOX_LIMIT)
        .map(|id| json!({"ts": id.to_string(), "user": "U1", "text": "event"}))
        .collect::<Vec<_>>();

    let body = serde_json::to_vec(&json!({
        "ok":true,
        "messages":messages,
        "response_metadata":{"next_cursor":"older"}
    }))
    .unwrap();

    let address = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = [0_u8; 4096];
        let _ = stream.read(&mut request).await.unwrap();
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        stream.write_all(header.as_bytes()).await.unwrap();
        stream.write_all(&body).await.unwrap();
    });

    let app = App {
        client: test_client(),
        socket: Arc::new(Mutex::new(None)),
        attachments: Arc::new(Mutex::new(BTreeMap::new())),
        inbox: Arc::new(Mutex::new(Inbox::default())),
        history: Arc::new(Mutex::new(HistoryPoll::default())),
    };

    poll_at(&app, "token", "C1", &format!("http://{address}")).await.unwrap();

    assert_eq!(app.inbox.lock().await.pending.len(), INBOX_LIMIT);
    assert_eq!(app.inbox.lock().await.cursors["C1"], "older");

    server.await.unwrap();
}

#[tokio::test]
async fn defers_history_cursor_when_serialized_budget_is_reached() {
    let Some(listener) = loopback_listener().await else {
        return;
    };

    let text = "x".repeat(1_500_000);

    let body = serde_json::to_vec(&json!({
        "ok": true,
        "messages": [
            {"ts": "2.0", "user": "U1", "text": text},
            {"ts": "1.0", "user": "U1", "text": "x".repeat(1_500_000)},
        ],
        "response_metadata": {"next_cursor": "older"}
    }))
    .unwrap();

    let address = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = [0_u8; 4096];
        let _ = stream.read(&mut request).await.unwrap();
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        stream.write_all(header.as_bytes()).await.unwrap();
        stream.write_all(&body).await.unwrap();
    });

    let app = App {
        client: test_client(),
        socket: Arc::new(Mutex::new(None)),
        attachments: Arc::new(Mutex::new(BTreeMap::new())),
        inbox: Arc::new(Mutex::new(Inbox::default())),
        history: Arc::new(Mutex::new(HistoryPoll::default())),
    };

    app.inbox.lock().await.channels.insert("other".into(), "x".repeat(14_000_000));

    tokio::time::timeout(
        Duration::from_secs(5),
        poll_at(&app, "token", "C1", &format!("http://{address}")),
    )
    .await
    .expect("Slack history poll exceeded the test deadline")
    .unwrap();

    {
        let inbox = app.inbox.lock().await;

        assert!(inbox.pending.is_empty());
        assert!(!inbox.cursors.contains_key("C1"));
    }

    tokio::time::timeout(Duration::from_secs(5), server)
        .await
        .expect("Slack test server exceeded the test deadline")
        .unwrap();
}

#[tokio::test]
async fn defers_history_when_no_event_fits_serialized_budget() {
    let Some(listener) = loopback_listener().await else {
        return;
    };

    let body = br#"{
            "ok": true,
            "messages": [{"ts": "1.0", "user": "U1", "text": "hello"}],
            "response_metadata": {"next_cursor": "older"}
        }"#;

    let address = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = [0_u8; 4096];
        let _ = stream.read(&mut request).await.unwrap();
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        stream.write_all(header.as_bytes()).await.unwrap();
        stream.write_all(body).await.unwrap();
    });

    let app = App {
        client: test_client(),
        socket: Arc::new(Mutex::new(None)),
        attachments: Arc::new(Mutex::new(BTreeMap::new())),
        inbox: Arc::new(Mutex::new(Inbox::default())),
        history: Arc::new(Mutex::new(HistoryPoll::default())),
    };

    let mut inbox = app.inbox.lock().await;
    let base_size = inbox.serialized_size().unwrap();

    inbox.channels.insert("other".into(), String::new());

    let overhead = inbox.serialized_size().unwrap().saturating_sub(base_size);
    let filler = INBOX_BYTES_LIMIT.saturating_sub(base_size + overhead + 1);

    inbox.channels.insert("other".into(), "x".repeat(filler));

    assert!(inbox.serialized_size().unwrap() < INBOX_BYTES_LIMIT);

    drop(inbox);

    let value = poll_at(&app, "token", "C1", &format!("http://{address}")).await.unwrap();
    let inbox = app.inbox.lock().await;

    assert!(value["events"].as_array().unwrap().is_empty());
    assert!(inbox.pending.is_empty());
    assert!(!inbox.cursors.contains_key("C1"));

    server.await.unwrap();
}

#[tokio::test]
async fn rate_limited_history_returns_without_restarting() {
    let Some(listener) = loopback_listener().await else {
        return;
    };

    let address = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        read_http_request(&mut stream).await;
        let body = br#"{"ok":false,"error":"ratelimited","retry_after":1}"#;
        let header = format!(
            "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        stream.write_all(header.as_bytes()).await.unwrap();
        stream.write_all(body).await.unwrap();
    });

    let app = App {
        client: test_client(),
        socket: Arc::new(Mutex::new(None)),
        attachments: Arc::new(Mutex::new(BTreeMap::new())),
        inbox: Arc::new(Mutex::new(Inbox::default())),
        history: Arc::new(Mutex::new(HistoryPoll::default())),
    };

    let value = poll_at(&app, "token", "C1", &format!("http://{address}")).await.unwrap();

    assert_eq!(value["events"].as_array().unwrap().len(), 0);
    assert!(app.history.lock().await.next.is_some());

    server.await.unwrap();
}

#[tokio::test]
async fn rejects_invalid_media_and_send_payloads() {
    let app = App {
        client: test_client(),
        socket: Arc::new(Mutex::new(None)),
        attachments: Arc::new(Mutex::new(BTreeMap::new())),
        inbox: Arc::new(Mutex::new(Inbox::default())),
        history: Arc::new(Mutex::new(HistoryPoll::default())),
    };

    assert!(media(&app, "token", &json!({})).await.is_err());
    assert!(send_at(&test_client(), "token", &json!({}), "http://unused").await.is_err());

    assert!(
        remember_files(
            &json!({"files":[{"id":"bad id","url_private":"http://evil"}]}),
            &app.attachments
        )
        .await
        .is_empty()
    );
}
