use std::{sync::Arc, time::Instant};

use base64::Engine;
use krabb_test::http::responses;
use serde_json::{Value, json};
use tokio::sync::Mutex;

use super::*;
use webhook::Line;

const SECRET: &str = "channel-secret";

fn app(base: &str) -> App {
    App {
        client: reqwest::Client::new(),
        queue: Arc::new(Mutex::new(Inbox::default())),
        tokens: Arc::default(),
        api: Api { base: base.into(), data: base.into() },
    }
}

fn delivery(id: &str, source: Value, message: Value) -> Value {
    json!({
        "type": "message",
        "mode": "active",
        "webhookEventId": id,
        "replyToken": format!("token-{id}"),
        "deliveryContext": {"isRedelivery": false},
        "source": source,
        "message": message,
    })
}

fn private_text(id: &str, text: &str) -> Value {
    delivery(
        id,
        json!({"type": "user", "userId": "U1"}),
        json!({"id": "m1", "type": "text", "text": text}),
    )
}

fn signed_request(body: &str, signature: &str) -> Vec<u8> {
    let headers = format!("Content-Length: {}\r\nx-line-signature: {signature}", body.len());

    format!("POST /callback HTTP/1.1\r\n{headers}\r\n\r\n{body}").into_bytes()
}

fn sign(body: &str) -> String {
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, SECRET.as_bytes());

    base64::engine::general_purpose::STANDARD.encode(ring::hmac::sign(&key, body.as_bytes()))
}

async fn deliver(app: &App, body: &str, signature: &str) -> (u16, String) {
    let provider = Line { tokens: Arc::clone(&app.tokens), secret: Some(SECRET.into()) };
    let request = signed_request(body, signature);

    krabb_webhook::handle(&mut request.as_slice(), &provider, &app.queue, limits()).await
}

#[tokio::test]
async fn a_signed_delivery_becomes_one_event_and_a_replay_is_dropped() {
    let app = app("http://127.0.0.1:9");
    let body = json!({"destination": "Ubot", "events": [private_text("e1", "hello")]}).to_string();

    assert_eq!(deliver(&app, &body, &sign(&body)).await, (200, "OK".into()));
    assert_eq!(deliver(&app, &body, &sign(&body)).await, (200, "OK".into()));

    let events = app.queue.lock().await.events(1).unwrap();

    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["chat"], "U1");
    assert_eq!(events[0]["private"], true);
    assert_eq!(events[0]["content"][0]["text"], "hello");
}

#[tokio::test]
async fn unsigned_and_wrongly_signed_deliveries_are_refused() {
    let app = app("http://127.0.0.1:9");
    let body = json!({"events": [private_text("e1", "hello")]}).to_string();

    for signature in ["", "bad", &sign("{}")] {
        assert_eq!(deliver(&app, &body, signature).await.0, 400, "{signature:?}");
    }

    assert_eq!(app.queue.lock().await.waiting(), 0);
}

#[test]
fn groups_rooms_and_media_normalize_with_their_chat() {
    let group = json!({"type": "group", "groupId": "C1", "userId": "U2"});
    let room = json!({"type": "room", "roomId": "R1", "userId": "U3"});

    let image = webhook::normalize(&delivery(
        "e1",
        group,
        json!({
            "id": "m2",
            "type": "image",
            "contentProvider": {"type": "line"},
            "quotedMessageId": "m0",
        }),
    ))
    .unwrap();

    assert_eq!((image["chat"].as_str(), image["sender"].as_str()), (Some("C1"), Some("U2")));
    assert_eq!(image["private"], false);
    assert_eq!(image["content"][0], json!({"kind": "image", "uri": "line://content/m2"}));
    assert_eq!(image["reply"]["id"], "m0");

    let file = webhook::normalize(&delivery(
        "e2",
        room,
        json!({"id": "m3", "type": "file", "fileName": "notes.pdf"}),
    ))
    .unwrap();

    assert_eq!(file["chat"], "R1");
    assert_eq!(file["content"][0]["name"], "notes.pdf");

    let sticker = webhook::normalize(&delivery(
        "e3",
        json!({"type": "user", "userId": "U1"}),
        json!({"id": "m4", "type": "sticker", "keywords": ["happy", "cat"]}),
    ))
    .unwrap();

    assert_eq!(sticker["text"], "[Sticker: happy, cat]");
}

#[test]
fn events_krabb_does_not_read_are_skipped() {
    let user = json!({"type": "user", "userId": "U1"});

    let skipped = [
        json!({"type": "follow", "webhookEventId": "e1", "source": user}),
        delivery("e2", user.clone(), json!({"id": "m1", "type": "location"})),
        delivery(
            "e3",
            user.clone(),
            json!({"id": "m2", "type": "image", "contentProvider": {"type": "external"}}),
        ),
        delivery("e4", user.clone(), json!({"id": "m../x", "type": "text", "text": "hi"})),
        delivery(
            "e5",
            json!({"type": "group", "groupId": "C1"}),
            json!({"id": "m3", "type": "text", "text": "hi"}),
        ),
    ];

    let mut standby = private_text("e6", "hi");

    standby["mode"] = json!("standby");

    let skipped = [skipped.as_slice(), &[standby]].concat();

    for delivery in &skipped {
        assert!(webhook::normalize(delivery).is_none(), "{delivery}");
    }
}

#[tokio::test]
async fn a_fresh_reply_token_answers_free_and_later_parts_are_pushed() {
    let (base, server) = responses(vec![
        (
            200,
            r#"{"sentMessages":[{"id":"s1"},{"id":"s2"},{"id":"s3"},{"id":"s4"},{"id":"s5"}]}"#
                .into(),
        ),
        (200, r#"{"sentMessages":[{"id":"s6"}]}"#.into()),
    ])
    .await;

    let app = app(&base);

    app.tokens.remember("U1", "reply-token", Instant::now());

    let content: Vec<Value> =
        (2..=6).map(|part| json!({"kind": "text", "text": format!("part {part}")})).collect();

    let params = json!({"delivery": "d1", "chat": "U1", "text": "part 1", "content": content});

    let result = outbound::send(&app, &params, "token").await.unwrap();
    let requests = server.await.unwrap();

    assert_eq!(requests[0].body["replyToken"], "reply-token");
    assert_eq!(requests[0].body["messages"].as_array().unwrap().len(), 5);
    assert!(requests[0].headers.contains("/v2/bot/message/reply"));

    assert!(requests[1].headers.contains("/v2/bot/message/push"));
    assert_eq!(requests[1].body["to"], "U1");
    assert!(requests[1].headers.to_lowercase().contains(&outbound::retry_key("d1", 1)));
    assert_eq!(result["references"].as_array().unwrap().len(), 6);
    assert!(app.tokens.take("U1").is_none(), "a token answers once");
}

#[tokio::test]
async fn a_refused_reply_token_falls_back_to_a_push() {
    let (base, server) = responses(vec![
        (400, r#"{"message":"Invalid reply token"}"#.into()),
        (200, r#"{"sentMessages":[{"id":"s1"}]}"#.into()),
    ])
    .await;

    let app = app(&base);

    app.tokens.remember("U1", "stale", Instant::now());

    let params = json!({"delivery": "d1", "chat": "U1", "text": "**hello**"});

    outbound::send(&app, &params, "token").await.unwrap();

    let requests = server.await.unwrap();

    assert!(requests[1].headers.contains("/v2/bot/message/push"));
    assert_eq!(requests[1].body["messages"][0]["text"], "hello", "Markdown markers are removed");
}

#[tokio::test]
async fn a_push_line_already_took_counts_as_sent() {
    let (base, _server) = responses(vec![(409, "{}".into())]).await;
    let params = json!({"delivery": "d1", "chat": "C1", "text": "again"});

    assert!(outbound::send(&app(&base), &params, "token").await.is_ok());
}

#[tokio::test]
async fn sends_refuse_bad_chats_files_and_empty_text() {
    let app = app("http://127.0.0.1:9");

    let refused = [
        json!({"chat": "../U1", "text": "hi"}),
        json!({"chat": "U1", "text": "  "}),
        json!({"chat": "U1", "content": [{"kind": "image", "uri": "file:///tmp/a.png"}]}),
        json!({"chat": "U1", "content": [{"kind": "unknown"}]}),
    ];

    for params in refused {
        assert!(outbound::send(&app, &params, "token").await.is_err(), "{params}");
    }
}

#[test]
fn retry_keys_are_stable_uuids_per_delivery_and_batch() {
    let key = outbound::retry_key("d1", 0);

    assert_eq!(key, outbound::retry_key("d1", 0));
    assert_ne!(key, outbound::retry_key("d1", 1));
    assert_ne!(key, outbound::retry_key("d2", 0));
    assert_eq!(key.len(), 36);
    assert_eq!(&key[14..15], "4");
}

#[test]
fn reply_tokens_expire_and_redeliveries_leave_none() {
    let tokens = Arc::new(Tokens::default());
    let old = Instant::now().checked_sub(tokens::FRESH).unwrap();

    tokens.remember("U1", "old", old);

    assert!(tokens.take("U1").is_none());

    let provider = Line { tokens: Arc::clone(&tokens), secret: Some(SECRET.into()) };
    let mut redelivered = private_text("e1", "hi");

    redelivered["deliveryContext"]["isRedelivery"] = json!(true);
    krabb_webhook::Provider::events(&provider, &json!({"events": [redelivered]}));

    assert!(tokens.take("U1").is_none());

    krabb_webhook::Provider::events(&provider, &json!({"events": [private_text("e2", "hi")]}));

    assert_eq!(tokens.take("U1").as_deref(), Some("token-e2"));
}

#[tokio::test]
async fn typing_starts_the_loading_animation_in_private_chats_only() {
    let (base, server) = responses(vec![(202, "{}".into())]).await;
    let app = app(&base);

    let group = typing::send(&app, &json!({"chat": "C1", "private": false}), "token").await;

    assert_eq!(group.unwrap(), json!(false));

    let private = typing::send(&app, &json!({"chat": "U1", "private": true}), "token").await;
    let requests = server.await.unwrap();

    assert_eq!(private.unwrap(), json!(true));
    assert_eq!(requests[0].body, json!({"chatId": "U1", "loadingSeconds": 20}));
}

#[tokio::test]
async fn media_downloads_into_the_cache_and_waits_for_preparing_files() {
    let root = std::env::temp_dir().join(format!("krabb-line-media-{}", std::process::id()));
    let (base, server) = responses(vec![(200, "image-bytes".into()), (202, String::new())]).await;
    let app = app(&base);

    let saved = media::fetch(&app, "line://content/m1", "token", &root).await.unwrap();
    let path = saved["uri"].as_str().unwrap().strip_prefix("file://").unwrap().to_owned();
    let preparing = media::fetch(&app, "line://content/m2", "token", &root).await;
    let invalid = media::fetch(&app, "line://content/../m1", "token", &root).await;

    server.await.unwrap();

    let bytes = std::fs::read(&path).unwrap();
    let _ = std::fs::remove_dir_all(&root);

    assert_eq!(bytes, b"image-bytes");
    assert!(preparing.unwrap_err().to_string().contains("not ready"));
    assert!(invalid.is_err());
}

#[tokio::test]
async fn check_confirms_the_token_without_sending() {
    let (base, server) =
        responses(vec![(200, r#"{"userId":"Ubot"}"#.into()), (401, "{}".into())]).await;

    let app = app(&base);

    assert!(check(&app, "good").await.is_ok());
    assert!(check(&app, "bad").await.is_err());
    assert!(server.await.unwrap()[0].headers.contains("/v2/bot/info"));
}

#[tokio::test]
async fn poll_and_ack_drain_the_inbox() {
    let app = app("http://127.0.0.1:9");
    let body = json!({"events": [private_text("e1", "hello")]}).to_string();

    deliver(&app, &body, &sign(&body)).await;

    let poll = call(&app, Request::call(1, "poll", json!({}))).await.unwrap().unwrap();
    let sequence = poll.result.unwrap()["events"][0]["gateway_sequence"].as_u64().unwrap();

    call(&app, Request::call(2, "ack", json!({"sequence": sequence}))).await.unwrap();

    assert_eq!(app.queue.lock().await.waiting(), 0);
    assert!(call(&app, Request::call(3, "unknown", json!({}))).await.unwrap().is_none());
    assert!(call(&app, Request::call(4, "ack", json!({}))).await.is_err());
}

#[tokio::test]
async fn the_consoles_verify_request_is_accepted_without_events() {
    let app = app("http://127.0.0.1:9");
    let body = json!({"destination": "Ubot", "events": []}).to_string();

    assert_eq!(deliver(&app, &body, &sign(&body)).await, (200, "OK".into()));
    assert_eq!(app.queue.lock().await.waiting(), 0);
}

#[tokio::test]
async fn calls_that_need_the_token_name_it_when_it_is_missing() {
    if std::env::var_os("KRABB_LINE_TOKEN").is_some() {
        return;
    }

    let app = app("http://127.0.0.1:9");

    let calls = [
        ("check", json!({})),
        ("send", json!({"chat": "U1", "text": "hi"})),
        ("typing", json!({"chat": "U1", "private": true})),
        ("media", json!({"uri": "line://content/m1"})),
    ];

    for (id, (method, params)) in (1..).zip(calls) {
        let error = call(&app, Request::call(id, method, params)).await.unwrap_err();

        assert!(error.to_string().contains("KRABB_LINE_TOKEN is required."), "{method}: {error}");
    }

    let missing = call(&app, Request::call(9, "media", json!({}))).await.unwrap_err();

    assert!(missing.to_string().contains("media.uri is required."));
}

#[tokio::test]
async fn a_retried_delivery_skips_the_batch_that_went_out_as_a_reply() {
    let (base, server) = responses(vec![
        (200, r#"{"sentMessages":[{"id":"s1"}]}"#.into()),
        (500, "{}".into()),
        (200, r#"{"sentMessages":[{"id":"s6"}]}"#.into()),
    ])
    .await;

    let app = app(&base);

    let content: Vec<Value> =
        (2..=6).map(|part| json!({"kind": "text", "text": format!("part {part}")})).collect();

    let params = json!({"delivery": "d1", "chat": "U1", "text": "part 1", "content": content});

    app.tokens.remember("U1", "reply-token", Instant::now());

    assert!(outbound::send(&app, &params, "token").await.is_err(), "the push failed");
    assert!(outbound::send(&app, &params, "token").await.is_ok());

    let requests = server.await.unwrap();

    assert!(requests[2].headers.contains("/v2/bot/message/push"));
    assert_eq!(requests[2].body["messages"].as_array().unwrap().len(), 1, "only the sixth part");
}

#[tokio::test]
async fn a_reply_refused_for_its_content_is_not_pushed() {
    let (base, server) = responses(vec![(400, r#"{"message":"Invalid message"}"#.into())]).await;
    let app = app(&base);

    app.tokens.remember("U1", "reply-token", Instant::now());

    let params = json!({"delivery": "d1", "chat": "U1", "text": "hello"});

    assert!(outbound::send(&app, &params, "token").await.is_err());
    assert_eq!(server.await.unwrap().len(), 1);
}
