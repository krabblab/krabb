use crate::*;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

#[test]
fn bounds_rate_limit_waits_and_requires_an_explicit_rejection() {
    let limited = reqwest::StatusCode::TOO_MANY_REQUESTS;

    assert_eq!(
        retry_delay(limited, &json!({"retry_after": 0.25}), None),
        Some(Duration::from_millis(250))
    );

    assert_eq!(retry_delay(limited, &json!({}), Some(1.0)), Some(Duration::from_secs(1)));

    for delay in [-1.0, 5.1, f64::INFINITY, f64::NAN] {
        assert!(retry_delay(limited, &json!({}), Some(delay)).is_none());
    }

    assert!(retry_delay(limited, &json!({}), None).is_none());

    assert!(
        retry_delay(reqwest::StatusCode::INTERNAL_SERVER_ERROR, &json!({"retry_after":0}), None)
            .is_none()
    );
}

#[tokio::test]
async fn retries_the_rejected_chunk_without_replaying_delivered_chunks() {
    for statuses in [vec![200, 429, 200], vec![200, 1429, 200], vec![429, 429, 429], vec![500]] {
        let succeeds = statuses.last() == Some(&200);

        let expected = if succeeds {
            vec!["x".repeat(2_000), "TAIL".into(), "TAIL".into()]
        } else {
            vec!["short".into(); statuses.len()]
        };

        let label = format!("{statuses:?}");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let source = if succeeds { format!("{}TAIL", "x".repeat(2_000)) } else { "short".into() };

        let server = tokio::spawn(async move {
            let mut chunks = Vec::new();

            for status in statuses {
                let (socket, _) = listener.accept().await.unwrap();
                let mut socket = BufReader::new(socket);
                let mut line = String::new();
                socket.read_line(&mut line).await.unwrap();

                assert!(
                    line.starts_with("POST /channels/1/messages "),
                    "unexpected request {line:?}"
                );

                let mut length = 0;

                loop {
                    line.clear();

                    let size = socket.read_line(&mut line).await.unwrap();

                    assert_ne!(size, 0, "request ended before its headers");

                    if line == "\r\n" {
                        break;
                    }

                    if let Some((name, value)) = line.split_once(':')
                        && name.eq_ignore_ascii_case("content-length")
                    {
                        length = value.trim().parse::<usize>().unwrap();
                    }
                }

                let mut body = vec![0; length];
                socket.read_exact(&mut body).await.unwrap();
                let body: Value = serde_json::from_slice(&body).unwrap();
                chunks.push(body["content"].as_str().unwrap().to_owned());
                let (status, header, response) = match status {
                    1429 => (429, "Retry-After: 0\r\n", "<html>Slow down</html>".to_owned()),
                    429 => (429, "", json!({"retry_after":0}).to_string()),
                    status => (status, "", json!({"id":"9"}).to_string()),
                };

                socket.get_mut().write_all(format!("HTTP/1.1 {status} Fixture\r\n{header}Content-Length: {}\r\nConnection: close\r\n\r\n{response}", response.len()).as_bytes()).await.unwrap();
            }

            chunks
        });

        let client =
            reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(10)).build().unwrap();

        let result = call_with(
            &client,
            1,
            "send".into(),
            json!({"channel":"1", "text":source, "format":"markdown"}),
            "fixture-token",
            &base,
        )
        .await;

        let chunks = tokio::time::timeout(Duration::from_secs(15), server)
            .await
            .unwrap_or_else(|_| panic!("{label}: fixture awaited a request after {result:?}"))
            .unwrap();

        assert_eq!(result.is_ok(), succeeds, "{label}: {result:?}");
        assert_eq!(chunks, expected, "{label}");
    }
}

#[tokio::test]
async fn a_plain_send_records_its_message_for_later_replies() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());

    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut socket = BufReader::new(socket);
        let mut line = String::new();
        let mut length = 0;

        loop {
            line.clear();
            socket.read_line(&mut line).await.unwrap();

            if line == "\r\n" {
                break;
            }

            if let Some((name, value)) = line.split_once(':')
                && name.eq_ignore_ascii_case("content-length")
            {
                length = value.trim().parse::<usize>().unwrap();
            }
        }

        let mut body = vec![0; length];
        socket.read_exact(&mut body).await.unwrap();

        let response = json!({"id":"9"}).to_string();
        let reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
            response.len()
        );

        socket.get_mut().write_all(reply.as_bytes()).await.unwrap();
    });

    let client =
        reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(3)).build().unwrap();

    let response = call_with(
        &client,
        1,
        "send".into(),
        json!({"channel":"1", "text":"plain answer"}),
        "fixture-token",
        &base,
    )
    .await
    .unwrap()
    .unwrap();

    server.await.unwrap();

    let references = &response.result.unwrap()["references"];

    assert_eq!(references[0]["id"], "9");
    assert_eq!(references[0]["text"], "plain answer");
}

#[tokio::test]
async fn an_unreachable_discord_reports_its_transport_cause() {
    let closed = tokio::net::TcpSocket::new_v4().unwrap();

    closed.bind("127.0.0.1:0".parse().unwrap()).unwrap();

    let base = format!("http://{}", closed.local_addr().unwrap());
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    let error =
        message(&client, reqwest::Method::GET, format!("{base}/gateway"), "fixture", Value::Null)
            .await
            .unwrap_err();

    assert!(error.to_string().contains("could not be reached"), "{error}");

    let error = message(
        &client,
        reqwest::Method::POST,
        format!("{base}/channels/1/messages"),
        "fixture",
        json!({"content":"hello"}),
    )
    .await
    .unwrap_err();

    assert!(
        matches!(
            &error,
            krabb_core::Error::Failed { failure, .. }
                if failure.kind == krabb_core::failure::Kind::Transient
        ),
        "{error}"
    );

    drop(closed);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());

    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = [0; 1024];
        let _ = socket.read(&mut request).await;
    });

    let error = message(
        &client,
        reqwest::Method::POST,
        format!("{base}/channels/1/messages"),
        "fixture",
        json!({"content":"hello"}),
    )
    .await
    .unwrap_err();

    assert!(
        matches!(
            &error,
            krabb_core::Error::Failed { failure, .. }
                if failure.kind == krabb_core::failure::Kind::Uncertain
        ),
        "{error}"
    );
}

/// Answers one connection per RESPONSE in turn and returns each request line and body it read.
async fn serve(
    responses: Vec<(&'static str, String)>,
) -> (String, tokio::task::JoinHandle<Vec<(String, String)>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());

    let served = tokio::spawn(async move {
        let mut bodies = Vec::new();

        for (status, response) in responses {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket = BufReader::new(socket);
            let mut request = String::new();
            let mut line = String::new();
            let mut length = 0;

            socket.read_line(&mut request).await.unwrap();

            loop {
                line.clear();
                socket.read_line(&mut line).await.unwrap();

                if line == "\r\n" || line.is_empty() {
                    break;
                }

                if let Some((name, value)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("content-length")
                {
                    length = value.trim().parse::<usize>().unwrap();
                }
            }

            let mut body = vec![0; length];

            socket.read_exact(&mut body).await.unwrap();

            let reply = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
                response.len()
            );

            socket.get_mut().write_all(reply.as_bytes()).await.unwrap();
            bodies.push((request.trim_end().to_owned(), String::from_utf8(body).unwrap()));
        }

        bodies
    });

    (base, served)
}

fn test_client() -> reqwest::Client {
    reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(3)).build().unwrap()
}

#[tokio::test]
async fn content_sends_split_long_text_skip_empty_text_and_render_tool_calls() {
    let responses =
        (1..=4).map(|id| ("200 OK", json!({"id": id.to_string()}).to_string())).collect();

    let (base, served) = serve(responses).await;

    let content = [
        Content::Text { text: String::new() },
        Content::Text { text: "extra".into() },
        Content::ToolCall {
            name: "read".into(),
            args: json!({"path": "note.txt"}),
            id: None,
            thought_signature: None,
        },
    ];

    let result =
        send_content(&test_client(), "1", &"a".repeat(2_500), &content, "fixture-token", &base)
            .await
            .unwrap();

    let bodies = served.await.unwrap();

    let contents = bodies
        .iter()
        .map(|(_, body)| serde_json::from_str::<Value>(body).unwrap()["content"].clone())
        .collect::<Vec<_>>();

    for (_, body) in &bodies {
        let body = serde_json::from_str::<Value>(body).unwrap();

        assert_eq!(body["allowed_mentions"], json!({"parse": []}), "{body}");
    }

    assert_eq!(contents[0].as_str().unwrap().len(), 2_000);
    assert_eq!(contents[1].as_str().unwrap().len(), 500);
    assert_eq!(contents[2], "extra");
    assert_eq!(contents[3], "[Tool call read]: {\"path\":\"note.txt\"}");
    assert_eq!(result["id"], "4");

    let references = result["references"].as_array().unwrap();

    assert_eq!(references.len(), 4);
    assert_eq!(references[2]["text"], "extra");
    assert_eq!(references[3]["id"], "4");
}

#[tokio::test]
async fn content_with_nothing_to_send_is_refused_without_contacting_discord() {
    let content = [Content::Text { text: String::new() }];

    let error = send_content(&test_client(), "1", "", &content, "fixture", "http://127.0.0.1:9")
        .await
        .unwrap_err();

    assert!(error.to_string().contains("send.text or send.content is required"), "{error}");
}

fn cached(url: &str, size: Option<usize>, expires: Instant) -> Attachment {
    Attachment { url: url.into(), name: "a.png".into(), mime: None, size, expires }
}

#[tokio::test]
async fn media_refuses_malformed_forgotten_foreign_and_oversized_attachments() {
    let gateway = AsyncMutex::new(GatewayState::default());
    let client = test_client();
    let later = Instant::now() + Duration::from_secs(60);

    {
        let mut state = gateway.lock().await;

        state
            .attachments
            .insert("7".into(), cached("http://cdn.discordapp.com/a.png", None, later));
        state.attachments.insert(
            "8".into(),
            cached(
                "https://cdn.discordapp.com/a.png",
                Some(krabb_core::limits::attachment() + 1),
                later,
            ),
        );
        state.attachments.insert(
            "9".into(),
            cached(
                "https://cdn.discordapp.com/a.png",
                None,
                Instant::now() - Duration::from_secs(1),
            ),
        );
    }

    let cases = [
        ("file:///tmp/a.png", "media URI is invalid"),
        ("discord://attachment/abc", "media URI is invalid"),
        ("discord://attachment/1/2", "media URI is invalid"),
        ("discord://attachment/1/2/e10", "media URI is invalid"),
        ("discord://attachment/5", "no longer available"),
        ("discord://attachment/9", "no longer available"),
        ("discord://attachment/7", "URL is not allowed"),
        ("discord://attachment/8", "attachment is too large"),
    ];

    for (uri, expected) in cases {
        let error =
            media(&client, &gateway, uri, "fixture", "http://127.0.0.1:9").await.unwrap_err();

        assert!(error.to_string().contains(expected), "{uri}: {error}");
    }

    assert!(!gateway.lock().await.attachments.contains_key("9"));
}

#[tokio::test]
async fn refreshing_refuses_a_mismatched_message_or_a_missing_attachment() {
    let gateway = AsyncMutex::new(GatewayState::default());
    let client = test_client();

    let (base, _) =
        serve(vec![("200 OK", json!({"id": "1", "channel_id": "3"}).to_string())]).await;

    let error =
        refresh_attachment(&client, &gateway, "2", "1", "4", "fixture", &base).await.err().unwrap();

    assert!(error.to_string().contains("does not match its reference"), "{error}");

    let (base, _) = serve(vec![(
        "200 OK",
        json!({"id": "1", "channel_id": "2", "attachments": []}).to_string(),
    )])
    .await;

    let error =
        refresh_attachment(&client, &gateway, "2", "1", "4", "fixture", &base).await.err().unwrap();

    assert!(error.to_string().contains("attachment is unavailable"), "{error}");
    assert!(gateway.lock().await.attachments.is_empty());
}

#[tokio::test]
async fn media_downloads_report_refused_connections_and_failed_statuses() {
    let client = test_client();
    let closed = tokio::net::TcpSocket::new_v4().unwrap();

    closed.bind("127.0.0.1:0".parse().unwrap()).unwrap();

    let error = download(&client, &format!("http://{}/a.png", closed.local_addr().unwrap()), "t")
        .await
        .unwrap_err();

    assert!(error.to_string().contains("Discord media failed: "), "{error}");

    let (base, _) = serve(vec![("404 Not Found", "gone".into())]).await;
    let error = download(&client, &format!("{base}/a.png"), "t").await.unwrap_err();

    assert!(error.to_string().ends_with("Discord media download failed."), "{error}");
}

fn reply(id: &str) -> (&'static str, String) {
    ("200 OK", json!({"id": id}).to_string())
}

#[tokio::test]
async fn the_connection_check_names_the_bot_account_when_discord_reports_one() {
    let (base, served) = serve(vec![
        ("200 OK", json!({"username": "krabb"}).to_string()),
        ("200 OK", "{}".to_owned()),
    ])
    .await;

    for expected in [json!({"account": "krabb"}), json!({})] {
        let response = call_with(&test_client(), 1, "check".into(), json!({}), "t", &base)
            .await
            .unwrap()
            .unwrap();

        assert_eq!(response.result.unwrap(), expected);
    }

    let requests = served.await.unwrap();

    assert!(requests.iter().all(|(line, _)| line.starts_with("GET /users/@me ")));
}

#[tokio::test]
async fn markdown_sends_with_content_keep_every_reference_in_order() {
    let (base, served) = serve(vec![reply("1"), reply("2")]).await;

    let response = call_with(
        &test_client(),
        1,
        "send".into(),
        json!({
            "channel": "5", "text": "**bold**", "format": "markdown",
            "content": [{"kind": "text", "text": "more"}]
        }),
        "t",
        &base,
    )
    .await
    .unwrap()
    .unwrap();

    let references = response.result.unwrap()["references"].clone();

    assert_eq!(references.as_array().unwrap().len(), 2);
    assert_eq!(references[0]["id"], "1");
    assert_eq!(references[1]["id"], "2");
    assert_eq!(references[1]["text"], "more");

    let requests = served.await.unwrap();

    assert!(requests[0].1.contains("**bold**"), "{}", requests[0].1);
    assert_eq!(serde_json::from_str::<Value>(&requests[1].1).unwrap()["content"], "more");
}

#[tokio::test]
async fn approvals_offer_an_always_allow_button_between_approve_and_deny() {
    let (base, served) = serve(vec![reply("1")]).await;

    call_with(
        &test_client(),
        1,
        "approval".into(),
        json!({"channel": "5", "text": "Run it?", "approve": "yes-1", "deny": "no-1", "always": "always-1"}),
        "t",
        &base,
    )
    .await
    .unwrap();

    let requests = served.await.unwrap();
    let body: Value = serde_json::from_str(&requests[0].1).unwrap();
    let buttons = body["components"][0]["components"].as_array().unwrap();

    assert_eq!(buttons.len(), 3);
    assert_eq!(buttons[1]["custom_id"], "always-1");
    assert_eq!(buttons[1]["label"], "Always allow");

    let invalid = call_with(
        &test_client(),
        2,
        "approval".into(),
        json!({"channel": "5", "text": "Run it?", "approve": "yes-1", "deny": "no-1", "always": ""}),
        "t",
        &base,
    )
    .await
    .unwrap_err();

    assert!(invalid.to_string().contains("approval.always is invalid"), "{invalid}");
}

#[tokio::test]
async fn long_markdown_edits_patch_the_message_and_send_the_overflow() {
    let (base, served) = serve(vec![reply("9"), reply("10")]).await;

    let response = call_with(
        &test_client(),
        1,
        "edit".into(),
        json!({"channel": "5", "message": "9", "text": "word ".repeat(500), "format": "markdown"}),
        "t",
        &base,
    )
    .await
    .unwrap()
    .unwrap();

    let result = response.result.unwrap();

    assert_eq!(result["edited"]["id"], "9");
    assert_eq!(result["sent"][0]["id"], "10");

    let requests = served.await.unwrap();

    assert!(requests[0].0.starts_with("PATCH /channels/5/messages/9 "), "{}", requests[0].0);
    assert!(requests[1].0.starts_with("POST /channels/5/messages "), "{}", requests[1].0);
}
