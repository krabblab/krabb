#[test]
fn media_cache_reserves_bytes_and_files_preserving_pinned_images() {
    krabb_test::cache::check(super::reserve_media);
}

mod logging;

mod recovery;

mod delivery;

mod replies;

use super::{
    Action, BODY_LIMIT, GatewayState, Operation, acknowledge, action, approval_request, call,
    call_with, chunks, collect, custom_id, discord_media_url, edit_request, edit_requests,
    gateway_url, heartbeat, intents, load_cursor_at, load_dispatches_at, local_media, media_root,
    normalize, normalize_interaction, operation, prepare_gateway_value, queued_dispatch,
    remember_attachments, response_body, safe_name, save_cursor_at, save_dispatches_at, snowflake,
    stage_event,
};

use futures_util::{SinkExt, StreamExt};
use krabb_core::types::Request;
use serde_json::json;

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::Mutex as AsyncMutex,
    time::{Duration, Instant},
};

use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{WebSocketStream, accept_async};

async fn loopback_listener() -> Option<TcpListener> {
    match TcpListener::bind("127.0.0.1:0").await {
        Ok(listener) => Some(listener),
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => None,
        Err(error) => panic!("Could not bind the Discord test listener: {error}."),
    }
}

#[test]
fn parses_provider_responses() {
    assert_eq!(response_body(reqwest::StatusCode::OK, json!({"id": "1"})).unwrap()["id"], "1");
    assert!(response_body(reqwest::StatusCode::UNAUTHORIZED, json!({"message":"no"})).is_err());
    assert!(super::credential().is_err());
    assert!(super::keyring("discord").is_none());
}

#[test]
fn normalizes_stickers_and_link_previews() {
    let message = json!({
        "id": "1",
        "channel_id": "2",
        "content": "",
        "author": {"id": "3", "bot": false},
        "sticker_items": [
            {"id": "5", "name": "wave", "format_type": 1},
            {"id": "6", "name": "dance", "format_type": 3}
        ],
        "embeds": [
            {"type": "rich"},
            {"type": "gifv", "thumbnail": {"url": "https://media.tenor.com/a.png", "proxy_url": "https://images-ext-1.discordapp.net/external/a.png"}}
        ]
    });

    assert_eq!(
        normalize(&message).unwrap()["content"],
        json!([
            {"kind": "image", "uri": "discord://attachment/2/1/5", "alt": "Sticker wave"},
            {"kind": "text", "text": "[Sticker dance omitted because animated Lottie stickers are not read.]"},
            {"kind": "image", "uri": "discord://attachment/2/1/e0", "alt": "Link preview"}
        ])
    );

    let mut attachments = std::collections::BTreeMap::new();

    remember_attachments(&message, &mut attachments);

    assert_eq!(attachments["5"].url, "https://media.discordapp.net/stickers/5.png");
    assert_eq!(attachments["1-e0"].url, "https://images-ext-1.discordapp.net/external/a.png");
    assert!(!attachments.contains_key("6"));

    let link = json!({"id":"7","channel_id":"2","content":"https://tenor.com/view/peak-123","author":{"id":"3","bot":false}});

    assert_eq!(
        normalize(&link).unwrap()["content"][1],
        json!({"kind": "image", "uri": "discord://attachment/2/7/e0", "alt": "GIF, first frame only"})
    );

    assert!(super::proxied("https://images-ext-2.discordapp.net/external/a.png"));
    assert!(!super::proxied("https://images-ext-.discordapp.net/a.png"));
    assert!(!super::proxied("https://images-ext-1.discordapp.net.evil.com/a.png"));
    assert!(!super::proxied("http://images-ext-1.discordapp.net/a.png"));
    assert!(!super::proxied("https://cdn.discordapp.com/a.png"));

    assert!(super::embed("e0") && !super::embed("e10") && !super::embed("e"));
}

#[test]
fn normalizes_gateway_messages() {
    let message =
        json!({"id":"1","channel_id":"2","content":"hello","author":{"id":"3","bot":false}});

    assert_eq!(normalize(&message).unwrap()["chat"], "2");

    let attachment = json!({"id":"1","channel_id":"2","content":"","attachments":[{"id":"4","url":"https://cdn.discordapp.com/a.png","content_type":"image/png","filename":"a.png"}],"author":{"id":"3","bot":false}});

    assert_eq!(normalize(&attachment).unwrap()["content"][0]["kind"], "image");

    assert_eq!(normalize(&attachment).unwrap()["content"][0]["uri"], "discord://attachment/2/1/4");

    let file = json!({"id":"2","channel_id":"2","guild_id":"9","content":"","thread":{"id":"thread"},"attachments":[{"id":"5","url":"https://cdn.discordapp.com/a.txt","content_type":"text/plain","filename":"a.txt"}],"author":{"id":"3","bot":false}});
    let normalized = normalize(&file).unwrap();

    assert_eq!(normalized["kind"], "guild");
    assert_eq!(normalized["private"], false);
    assert_eq!(normalized["thread"], "thread");
    assert_eq!(normalized["topic"], "thread");
    assert_eq!(normalized["content"][0]["kind"], "file");

    let voice = json!({"id":"6","channel_id":"2","content":"","attachments":[{"id":"7","url":"https://cdn.discordapp.com/a.ogg","content_type":"audio/ogg","filename":"a.ogg"}],"author":{"id":"3","bot":false}});

    assert_eq!(normalize(&voice).unwrap()["content"][0]["kind"], "audio");

    let thread = json!({"id":"3","channel_id":"thread","channel_type":11,"content":"inside","guild_id":"9","author":{"id":"3","bot":false}});

    assert_eq!(normalize(&thread).unwrap()["thread"], "thread");
    assert!(normalize(&json!({"channel_id":"2","content":"hi"})).is_none());

    assert!(
        normalize(&json!({"id":"1","channel_id":"2","content":"hello","author":{"bot":true}}))
            .is_none()
    );

    assert!(normalize(&json!({"id":"1","channel_id":"2","content":""})).is_none());
    assert_eq!(intents(), 37_377);

    assert_eq!(
        gateway_url("https://discord.com/api/v10"),
        "wss://gateway.discord.gg/?v=10&encoding=json"
    );

    assert_eq!(gateway_url("https://example.test"), "wss://example.test");
    assert_eq!(gateway_url("http://127.0.0.1:1"), "ws://127.0.0.1:1");
}

#[test]
fn classifies_gateway_events() {
    assert!(matches!(
        action(
            &json!({"op":0,"t":"MESSAGE_CREATE","d":{"id":"1","channel_id":"2","content":"hi","author":{"id":"3"}}})
        ),
        Action::Event(Some(_))
    ));

    assert!(matches!(action(&json!({"op":0,"t":"MESSAGE_CREATE","d":{}})), Action::Event(None)));

    assert!(matches!(
        action(
            &json!({"op":0,"t":"INTERACTION_CREATE","d":{"type":3,"id":"1","channel_id":"2","token":"token","data":{"custom_id":"allow"},"user":{"id":"3"}}})
        ),
        Action::Event(Some(_))
    ));

    assert!(matches!(
        action(&json!({"op":1,"d":null})),
        Action::Heartbeat(serde_json::Value::Null)
    ));

    assert!(matches!(action(&json!({"op":7})), Action::Reconnect));
    assert!(matches!(action(&json!({"op":9,"d":true})), Action::Reject { resumable: true }));
    assert!(matches!(action(&json!({"op":9,"d":false})), Action::Reject { resumable: false }));
    assert!(matches!(action(&json!({"op":11})), Action::Ignore));
}

#[test]
fn prepares_channel_operations() {
    assert!(matches!(
        operation("send", &json!({"channel": "1", "text": "hello"})).unwrap(),
        Some(Operation::Send { channel, text, content })

            if channel == "1" && text == "hello" && content.is_empty()
    ));

    assert!(matches!(
        operation("edit", &json!({"channel": "1", "message": "2", "text": "hello"}))
            .unwrap(),
        Some(Operation::Edit { channel, message_id, text })

            if channel == "1" && message_id == "2" && text == "hello"
    ));

    assert!(matches!(
        operation(
            "approval",
            &json!({"channel": "1", "text": "Approve write?", "approve": "allow", "deny": "deny"})
        )
        .unwrap(),
        Some(Operation::Approval { channel, text, approve, deny, always: None })

            if channel == "1" && text == "Approve write?" && approve == "allow" && deny == "deny"
    ));

    let lasting =
        json!({"channel": "1", "text": "Run?", "approve": "a", "deny": "d", "always": "l"});

    assert!(matches!(
        operation("approval", &lasting).unwrap(),
        Some(Operation::Approval { always: Some(always), .. }) if always == "l"
    ));

    let spaced =
        json!({"channel": "1", "text": "Run?", "approve": "a", "deny": "d", "always": "a b"});

    assert!(operation("approval", &spaced).is_err());

    assert!(matches!(
        operation("callback", &json!({"id": "1", "text": "Denied."})).unwrap(),
        Some(Operation::Callback { id, text }) if id == "1" && text == "Denied."
    ));

    assert!(matches!(operation("poll", &json!({})).unwrap(), Some(Operation::Poll(25))));

    assert!(matches!(
        operation("poll", &json!({"wait_seconds": 1})).unwrap(),
        Some(Operation::Poll(1))
    ));

    assert!(matches!(operation("ack", &json!({"sequence": 7})).unwrap(), Some(Operation::Ack(7))));

    assert!(operation("send", &json!({})).is_err());
    assert!(operation("send", &json!({"channel": "1"})).is_err());
    assert!(operation("edit", &json!({"channel": "x", "message": "2", "text": "hi"})).is_err());
    assert!(operation("edit", &json!({"channel": "1", "message": "2", "text": ""})).is_err());

    assert!(
        operation("edit", &json!({"channel": "1", "message": "2", "text": "x".repeat(2_001)}))
            .is_ok()
    );

    assert!(operation("ack", &json!({})).is_err());

    assert!(
        operation(
            "approval",
            &json!({"channel": "1", "text": "Approve?", "approve": "x".repeat(101), "deny": "deny"})
        )
        .is_err()
    );

    assert!(operation("callback", &json!({"id": "invalid"})).is_err());
    assert!(operation("unknown", &json!({})).unwrap().is_none());
}

#[test]
fn plain_messages_ping_nobody() {
    let body = super::quiet("@everyone look");

    assert_eq!(body["content"], "@everyone look");
    assert_eq!(body["allowed_mentions"], json!({"parse": []}));

    let edits = edit_requests("http://x", "1", "2", &"@everyone ".repeat(300)).unwrap();

    assert!(edits.len() > 1);

    for (_, _, body) in edits {
        assert_eq!(body["allowed_mentions"], json!({"parse": []}));
    }
}

#[test]
fn approvals_show_text_literally_without_mentions_and_fit_one_message() {
    let body = approval_request("Note: @everyone *now*\nrm -rf ||x||", None, "a", "d").unwrap();

    assert_eq!(body["content"], "Note: \\@everyone \\*now\\*\nrm \\-rf \\|\\|x\\|\\|");
    assert_eq!(body["allowed_mentions"], json!({"parse": []}));

    let markdown = "Clean the \\*build\\*\n\n```\nrm -rf ||x||\n```";
    let shown = approval_request("Clean", Some(markdown), "a", "d").unwrap();

    assert_eq!(shown["content"], "Clean the \\*build\\*\n\n```\nrm -rf ||x||\n```");

    let hostile = "````\nls\n```\n@everyone\n````";
    let literal = approval_request("│ ls\n│ ```\n│ @everyone", Some(hostile), "a", "d").unwrap();

    assert_eq!(literal["content"], "│ ls\n│ \\`\\`\\`\n│ \\@everyone");

    let dashes = "-".repeat(1_500);
    let fenced = approval_request(&dashes, None, "a", "d").unwrap();

    assert_eq!(fenced["content"], format!("```\n{dashes}\n```"));
    assert!(approval_request(&"-".repeat(1_995), None, "a", "d").is_err());
    assert!(approval_request(&format!("```{}", "-".repeat(1_100)), None, "a", "d").is_err());
}

#[test]
fn a_many_line_approval_shows_when_its_markdown_fits() {
    let code = "a line of the file\n".repeat(90);
    let markdown = format!("Save it\n\n```\n{code}```");
    let text = krabb_text::prompt::outline(&markdown);

    assert!(markdown.len() < 2_000 && text.len() > 2_000);

    let params = json!({
        "channel": "1", "text": text, "markdown": markdown, "approve": "a", "deny": "d"
    });

    assert!(operation("approval", &params).unwrap().is_some());

    let body = approval_request(&text, Some(&markdown), "a", "d").unwrap();

    assert_eq!(body["content"].as_str().unwrap().matches("a line of the file").count(), 90);
    assert!(!body["content"].as_str().unwrap().contains('│'));
}

#[test]
fn prepares_approval_controls_and_normalizes_interactions() {
    let body = approval_request("Approve write?", None, "approve-token", "deny-token").unwrap();

    assert_eq!(body["content"], "Approve write?");
    assert_eq!(body["components"][0]["type"], 1);
    assert_eq!(body["components"][0]["components"][0]["label"], "Approve");
    assert_eq!(body["components"][0]["components"][0]["custom_id"], "approve-token");
    assert_eq!(body["components"][0]["components"][1]["label"], "Deny");
    assert_eq!(body["components"][0]["components"][1]["custom_id"], "deny-token");
    assert!(approval_request("Approve?", None, "same", "same").is_err());

    let event = normalize_interaction(&json!({
        "type": 3,
        "id": "10",
        "channel_id": "20",
        "guild_id": "30",
        "token": "interaction-secret",
        "data": {"custom_id": "approve-token"},
        "member": {"user": {"id": "40"}, "roles": ["50"]}
    }))
    .unwrap();

    assert_eq!(event["kind"], "callback");
    assert_eq!(event["id"], "10");
    assert_eq!(event["chat"], "20");
    assert_eq!(event["sender"], "40");
    assert_eq!(event["roles"], json!(["50"]));
    assert_eq!(event["data"], "approve-token");
    assert_eq!(event["callback_token"], "interaction-secret");
    assert!(normalize_interaction(&json!({"type": 2})).is_none());

    let command = normalize_interaction(&json!({
        "type": 2,
        "id": "11",
        "channel_id": "21",
        "token": "command-secret",
        "data": {"name": "model", "options": [{"name": "arguments", "type": 3, "value": "list"}]},
        "user": {"id": "41"}
    }))
    .unwrap();

    assert_eq!(
        (command["text"].as_str(), command["sender"].as_str()),
        (Some("/model list"), Some("41"))
    );

    assert_eq!(
        (&command["private"], &command["addressed"], &command["command"]),
        (&json!(true), &json!(true), &json!(true))
    );

    assert_eq!(command["content"][0]["text"], "/model list");
    assert_eq!(command["callback_token"], "command-secret");

    let bare = json!({"type": 2, "id": "12", "channel_id": "22", "guild_id": "32",
        "token": "t", "data": {"name": "status"}, "member": {"user": {"id": "42"}}});

    assert_eq!(normalize_interaction(&bare).unwrap()["text"], "/status");
    assert!(normalize_interaction(&bare).unwrap()["thread"].is_null());

    let threaded = json!({"type": 2, "id": "12", "channel_id": "22", "guild_id": "32",
        "channel": {"id": "22", "type": 11}, "token": "t", "data": {"name": "status"},
        "member": {"user": {"id": "42"}}});

    let threaded = normalize_interaction(&threaded).unwrap();

    assert_eq!((&threaded["thread"], &threaded["topic"]), (&json!("22"), &json!("22")));

    for invalid in [
        json!({"type": 2, "id": "12", "channel_id": "22", "token": "t", "data": {"name": "launch"}, "user": {"id": "42"}}),
        json!({"type": 2, "id": "12", "channel_id": "22", "token": "bad token", "data": {"name": "status"}, "user": {"id": "42"}}),
        json!({"type": 2, "id": "12", "channel_id": "22", "token": "t", "data": {"name": "status"}}),
    ] {
        assert!(normalize_interaction(&invalid).is_none(), "{invalid}");
    }

    let menu = super::menu();

    assert_eq!(
        menu.as_array().unwrap().len(),
        krabb_core::slash::SPECS.iter().filter(|spec| spec.channel()).count()
    );

    assert!(menu.as_array().unwrap().iter().all(|command| command["name"] != "schedule"));

    assert!(menu.as_array().unwrap().iter().all(|command| {
        let options = command["options"].as_array().unwrap();

        command["description"].as_str().unwrap().len() <= 100
            && options.iter().all(|option| {
                let description = option["description"].as_str().unwrap();

                (1..=100).contains(&description.len())
            })
    }));

    let status = menu.as_array().unwrap().iter().find(|command| command["name"] == "status");

    assert_eq!(status.unwrap()["options"], json!([]));

    assert!(
        normalize_interaction(&json!({
            "type": 3,
            "id": "10",
            "channel_id": "20",
            "token": "interaction-secret",
            "data": {"custom_id": "invalid custom id"},
            "user": {"id": "40"}
        }))
        .is_none()
    );
}

#[test]
fn prepares_message_edits() {
    let (method, url, body) = edit_request("https://discord.test/api/v10", "1", "2", "hello");

    assert_eq!(method, reqwest::Method::PATCH);
    assert_eq!(url, "https://discord.test/api/v10/channels/1/messages/2");
    assert_eq!(body, json!({"content": "hello", "allowed_mentions": {"parse": []}}));

    let requests =
        edit_requests("https://discord.test/api/v10", "1", "2", &"x".repeat(2_001)).unwrap();

    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].0, reqwest::Method::PATCH);
    assert_eq!(requests[0].2["content"].as_str().unwrap().len(), 2_000);
    assert_eq!(requests[1].0, reqwest::Method::POST);
    assert_eq!(requests[1].1, "https://discord.test/api/v10/channels/1/messages");
    assert_eq!(requests[1].2["content"], "x");
    assert!(edit_requests("https://discord.test/api/v10", "1", "2", "").is_err());
}

#[test]
fn persists_gateway_cursor() {
    let path = std::env::temp_dir().join(format!(
        "krabb-discord-cursor-{}-{}.json",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));

    assert_eq!(load_cursor_at(&path), (None, None));

    std::fs::write(&path, "{}").unwrap();

    assert_eq!(load_cursor_at(&path), (None, None));

    save_cursor_at(&path, Some(7), Some("session")).unwrap();

    assert_eq!(load_cursor_at(&path), (Some(7), Some("session".into())));

    std::fs::write(&path, "not json").unwrap();

    assert_eq!(load_cursor_at(&path), (None, None));

    let _ = std::fs::remove_file(path);
}

#[test]
fn persists_queued_gateway_dispatches() {
    let path = std::env::temp_dir().join(format!(
        "krabb-discord-dispatches-{}-{}.json",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));

    let dispatches = [json!({"op": 0, "t": "MESSAGE_CREATE", "s": 7})].into();

    assert!(load_dispatches_at(&path).is_empty());

    save_dispatches_at(&path, &dispatches).unwrap();

    assert_eq!(load_dispatches_at(&path), dispatches);

    let _ = std::fs::remove_file(path);
}

#[test]
fn keeps_queued_gateway_dispatch_when_cursor_persistence_fails() {
    let dispatch = json!({
        "op": 0,
        "t": "MESSAGE_CREATE",
        "s": 7,
        "d": {
            "id": "1",
            "channel_id": "2",
            "content": "hello",
            "author": {"id": "3", "bot": false}
        }
    });

    let mut state = GatewayState {
        sequence: Some(6),
        session_id: Some("session".into()),
        queued_dispatches: [dispatch.clone()].into(),
        ..Default::default()
    };

    let result = queued_dispatch(&mut state, |sequence, session_id| {
        assert_eq!(sequence, Some(6));
        assert_eq!(session_id, Some("session"));

        Err(krabb_core::Error::Denied("cursor write failed".into()))
    });

    assert!(result.is_err());
    assert_eq!(state.queued_dispatches.front(), Some(&dispatch));
    assert_eq!(state.pending_sequence, None);
    assert_eq!(state.session_id.as_deref(), Some("session"));

    let event = queued_dispatch(&mut state, |_, _| Ok(())).unwrap().unwrap();

    assert_eq!(event["gateway_sequence"], 7);
    assert_eq!(state.queued_dispatches.front(), Some(&dispatch));
    assert_eq!(state.pending_sequence, Some(7));
}

#[tokio::test]
async fn acknowledges_only_the_pending_gateway_event() {
    let state = AsyncMutex::new(GatewayState {
        socket: None,
        interval: Duration::from_secs(45),
        next_heartbeat: Instant::now(),
        heartbeat_pending: false,
        sequence: Some(6),
        session_id: Some("session".into()),
        pending_sequence: Some(7),
        pending_event: None,
        queued_dispatches: Default::default(),
        pending_from_queue: false,
        interactions: Default::default(),
        attachments: Default::default(),
    });

    assert_eq!(acknowledge(&state, 7).await.unwrap()["acknowledged"], true);
    assert_eq!(acknowledge(&state, 7).await.unwrap()["acknowledged"], true);
    assert!(acknowledge(&state, 6).await.is_err());
}

#[test]
fn stages_gateway_sequences_for_host_acknowledgement() {
    let mut pending = None;
    let event = stage_event(Some(json!({"id": "1"})), Some(2), &mut pending).unwrap().unwrap();

    assert_eq!(event["gateway_sequence"], 2);
    assert_eq!(pending, Some(2));
    assert!(stage_event(None, Some(3), &mut pending).unwrap().is_none());
    assert!(stage_event(Some(json!({"id": "1"})), None, &mut pending).is_err());
}

#[test]
fn records_gateway_ready_and_sequences() {
    let mut sequence = None;
    let mut session_id = None;
    let mut pending = None;
    let ready = json!({"op": 0, "t": "READY", "s": 1, "d": {"session_id": "session"}});

    assert!(matches!(
        prepare_gateway_value(&ready, &mut sequence, &mut session_id, None, &mut pending).unwrap(),
        Action::Ignore
    ));

    assert_eq!(sequence, Some(1));
    assert_eq!(session_id.as_deref(), Some("session"));

    let message = json!({
        "op": 0,
        "t": "MESSAGE_CREATE",
        "s": 2,
        "d": {"id": "1", "channel_id": "2", "content": "hi", "author": {"id": "3"}}
    });

    assert!(matches!(
        prepare_gateway_value(&message, &mut sequence, &mut session_id, None, &mut pending)
            .unwrap(),
        Action::Event(Some(_))
    ));

    assert_eq!(pending, Some(2));
}

#[test]
fn validates_gateway_hello() {
    // Discord heartbeat interval: 45,000 milliseconds (45 seconds).
    let message =
        Message::Text(json!({"op":10,"d":{"heartbeat_interval":45000}}).to_string().into());

    assert_eq!(heartbeat(&message).unwrap(), 45000);

    let bad = Message::Text(json!({"op":0,"d":{}}).to_string().into());

    assert!(heartbeat(&bad).is_err());

    let zero = Message::Text(json!({"op":10,"d":{"heartbeat_interval":0}}).to_string().into());

    assert!(heartbeat(&zero).is_err());

    let invalid = Message::Text("not json".into());

    assert!(heartbeat(&invalid).is_err());
}

#[test]
fn covers_gateway_helpers_and_control_actions() {
    assert_eq!(super::cursor_version(), 1);

    assert_eq!(
        gateway_url("https://discord.com/api/v10"),
        "wss://gateway.discord.gg/?v=10&encoding=json"
    );

    assert_eq!(gateway_url("https://gateway.example"), "wss://gateway.example");
    assert_eq!(gateway_url("http://gateway.example"), "ws://gateway.example");
    assert_eq!(gateway_url("gateway.example"), "gateway.example");

    assert!(matches!(action(&json!({"op": 1, "d": {"heartbeat": true}})), Action::Heartbeat(_)));

    assert!(matches!(action(&json!({"op": 7})), Action::Reconnect));
    assert!(matches!(action(&json!({"op": 9, "d": true})), Action::Reject { resumable: true }));
    assert!(matches!(action(&json!({"op": 42})), Action::Ignore));
    assert_eq!(chunks("𝄞ab", 2), vec!["𝄞a", "b"]);
}

#[tokio::test]
async fn validates_channel_calls() {
    let client = reqwest::Client::new();

    assert!(
        call_with(&client, 1, "unknown".into(), json!({}), "secret", "http://127.0.0.1:1")
            .await
            .unwrap()
            .is_none()
    );

    assert!(
        call_with(&client, 1, "poll".into(), json!({}), "secret", "http://127.0.0.1:1")
            .await
            .is_err()
    );

    assert!(
        call_with(&client, 1, "send".into(), json!({}), "secret", "http://127.0.0.1:1")
            .await
            .is_err()
    );

    assert!(
        call_with(
            &client,
            1,
            "send".into(),
            json!({"channel":"1"}),
            "secret",
            "http://127.0.0.1:1"
        )
        .await
        .is_err()
    );

    assert!(
        call_with(
            &client,
            1,
            "send".into(),
            json!({"channel":"1","text":"hi"}),
            "bad\nvalue",
            "http://127.0.0.1:1"
        )
        .await
        .is_err()
    );

    let note = Request::Note { jsonrpc: "2.0".into(), method: "send".into(), params: json!({}) };

    assert!(call(&client, note).await.unwrap().is_none());
}

#[tokio::test]
async fn receives_and_acknowledges_a_gateway_event() {
    let Some(listener) = loopback_listener().await else {
        return;
    };

    let address = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket: WebSocketStream<_> = accept_async(stream).await.unwrap();
        socket
            .send(Message::Text(
                json!({"op":10,"d":{"heartbeat_interval":1000}}).to_string().into(),
            ))
            .await
            .unwrap();
        let _ = socket.next().await.unwrap().unwrap();
        socket
            .send(Message::Text(
                json!({
                    "op":0,
                    "t":"MESSAGE_CREATE",
                    "s":1,
                    "d":{"id":"10","channel_id":"20","content":"hello","author":{"id":"30","bot":false}}
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
    });

    let state = AsyncMutex::new(GatewayState::default());

    let events = super::gateway(&state, "token", 2, &format!("http://{address}")).await.unwrap();

    assert_eq!(events["events"][0]["text"], "hello");
    assert_eq!(events["events"][0]["gateway_sequence"], 1);
    assert_eq!(acknowledge(&state, 1).await.unwrap()["acknowledged"], true);

    server.await.unwrap();
}

#[tokio::test]
async fn receives_approval_callbacks_while_a_gateway_event_is_pending() {
    let Some(listener) = loopback_listener().await else {
        return;
    };

    let address = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket: WebSocketStream<_> = accept_async(stream).await.unwrap();
        socket
            .send(Message::Text(
                json!({"op":10,"d":{"heartbeat_interval":1000}}).to_string().into(),
            ))
            .await
            .unwrap();

        let _ = socket.next().await.unwrap().unwrap();
        socket
            .send(Message::Text(
                json!({
                    "op":0,
                    "t":"MESSAGE_CREATE",
                    "s":7,
                    "d":{"id":"10","channel_id":"20","content":"pending","author":{"id":"30","bot":false}}
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
        socket
            .send(Message::Text(
                json!({
                    "op":0,
                    "t":"INTERACTION_CREATE",
                    "s":8,
                    "d":{"type":3,"id":"11","channel_id":"20","token":"interaction-token","data":{"custom_id":"approve-token"},"user":{"id":"30"}}
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
        socket
            .send(Message::Text(
                json!({
                    "op":0,
                    "t":"MESSAGE_CREATE",
                    "s":9,
                    "d":{"id":"12","channel_id":"20","content":"queued","author":{"id":"30","bot":false}}
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
    });

    let state = AsyncMutex::new(GatewayState::default());
    let base = format!("http://{address}");
    let pending = super::gateway(&state, "token", 2, &base).await.unwrap();

    assert_eq!(pending["events"][0]["gateway_sequence"], 7);

    let callback = super::gateway(&state, "token", 2, &base).await.unwrap();

    assert_eq!(callback["events"][0]["text"], "pending");
    assert_eq!(callback["events"][0]["gateway_sequence"], 7);
    assert_eq!(callback["events"][1]["kind"], "callback");
    assert!(callback["events"][1].get("gateway_sequence").is_none());

    let queued = super::gateway(&state, "token", 2, &base).await.unwrap();

    assert_eq!(queued["events"][0]["text"], "pending");

    {
        let state = state.lock().await;

        assert_eq!(state.sequence, None);
        assert_eq!(state.pending_sequence, Some(7));
        assert_eq!(state.queued_dispatches.len(), 1);
    }

    assert_eq!(super::acknowledge(&state, 7).await.unwrap()["acknowledged"], true);

    let queued = super::gateway(&state, "token", 2, &base).await.unwrap();

    assert_eq!(queued["events"][0]["text"], "queued");
    assert_eq!(queued["events"][0]["gateway_sequence"], 9);

    server.await.unwrap();
}

#[tokio::test]
async fn receives_approval_callbacks_when_the_dispatch_queue_is_full() {
    let Some(listener) = loopback_listener().await else {
        return;
    };

    let address = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket: WebSocketStream<_> = accept_async(stream).await.unwrap();
        socket
            .send(Message::Text(json!({"op":10,"d":{"heartbeat_interval":100}}).to_string().into()))
            .await
            .unwrap();

        let _ = socket.next().await.unwrap().unwrap();
        let heartbeat = socket.next().await.unwrap().unwrap();

        assert_eq!(
            serde_json::from_str::<serde_json::Value>(heartbeat.to_text().unwrap()).unwrap()["op"],
            1
        );

        socket.send(Message::Text(json!({"op": 11}).to_string().into())).await.unwrap();

        socket
            .send(Message::Text(
                json!({
                    "op":0,
                    "t":"INTERACTION_CREATE",
                    "s":8,
                    "d":{"type":3,"id":"11","channel_id":"20","token":"interaction-token","data":{"custom_id":"approve-token"},"user":{"id":"30"}}
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
    });

    let gateway_state = super::GatewayState {
        sequence: Some(6),
        pending_sequence: Some(7),
        queued_dispatches: (0..super::PENDING_DISPATCHES)
            .map(|_| json!({"op":0,"t":"MESSAGE_CREATE"}))
            .collect(),
        ..Default::default()
    };

    let state = AsyncMutex::new(gateway_state);
    let base = format!("http://{address}");
    let callback = super::gateway(&state, "token", 2, &base).await.unwrap();

    assert_eq!(callback["events"][0]["kind"], "callback");
    assert_eq!(callback["events"][0]["callback_id"], "11");
    assert!(callback["events"][0].get("callback_token").is_none());

    let state = state.lock().await;

    assert_eq!(state.pending_sequence, Some(7));
    assert_eq!(state.queued_dispatches.len(), super::PENDING_DISPATCHES);
    assert_eq!(state.interactions["11"].token, "interaction-token");

    drop(state);
    server.await.unwrap();
}

#[tokio::test]
async fn reconnects_from_the_committed_cursor_when_the_dispatch_queue_is_full() {
    let Some(listener) = loopback_listener().await else {
        return;
    };

    let address = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket: WebSocketStream<_> = accept_async(stream).await.unwrap();
        socket
            .send(Message::Text(
                json!({"op":10,"d":{"heartbeat_interval":1000}}).to_string().into(),
            ))
            .await
            .unwrap();

        let _ = socket.next().await.unwrap().unwrap();
        socket
            .send(Message::Text(
                json!({
                    "op":0,
                    "t":"MESSAGE_CREATE",
                    "s":8,
                    "d":{"id":"12","channel_id":"20","content":"overflow","author":{"id":"30","bot":false}}
                })
                .to_string()
                .into(),
            ))
            .await
            .unwrap();
    });

    let gateway_state = super::GatewayState {
        sequence: Some(6),
        pending_sequence: Some(7),
        queued_dispatches: (0..super::PENDING_DISPATCHES)
            .map(|_| json!({"op":0,"t":"MESSAGE_CREATE"}))
            .collect(),
        ..Default::default()
    };

    let state = AsyncMutex::new(gateway_state);
    let base = format!("http://{address}");
    let response = super::gateway(&state, "token", 2, &base).await.unwrap();

    assert!(response["events"].as_array().unwrap().is_empty());

    let state = state.lock().await;

    assert_eq!(state.sequence, Some(6));
    assert_eq!(state.pending_sequence, Some(7));
    assert_eq!(state.queued_dispatches.len(), super::PENDING_DISPATCHES);
    assert!(state.socket.is_none());

    drop(state);
    server.await.unwrap();
}

#[tokio::test]
async fn sends_edits_and_acknowledges_approvals() {
    let Some(listener) = loopback_listener().await else {
        return;
    };

    let address = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        for _ in 0..3 {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut reader = tokio::io::BufReader::new(&mut stream);
            let mut header = String::new();
            let mut length = 0;

            loop {
                let mut line = String::new();
                tokio::io::AsyncBufReadExt::read_line(&mut reader, &mut line).await.unwrap();

                if line == "\r\n" {
                    break;
                }

                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse::<usize>().unwrap();
                }

                header.push_str(&line);
            }

            let mut bytes = vec![0; length];
            reader.read_exact(&mut bytes).await.unwrap();
            let payload: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            drop(reader);

            if payload.get("components").is_none() {
                assert!(payload["content"].as_str().unwrap().starts_with("**"));
                assert_eq!(payload["allowed_mentions"]["parse"], json!([]));
            }

            let body = br#"{"id":"1","ok":true}"#;
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(header.as_bytes()).await.unwrap();
            stream.write_all(body).await.unwrap();
        }
    });

    let client = reqwest::Client::new();
    let base = format!("http://{address}");

    let sent = call_with(
        &client,
        1,
        "send".into(),
        json!({"channel":"1","text":"**hello**","format":"markdown"}),
        "token",
        &base,
    )
    .await
    .unwrap()
    .unwrap();

    assert_eq!(sent.result.unwrap()["ok"], true);

    let edited = call_with(
        &client,
        2,
        "edit".into(),
        json!({"channel":"1","message":"2","text":"**updated**","format":"markdown"}),
        "token",
        &base,
    )
    .await
    .unwrap()
    .unwrap();

    assert_eq!(edited.result.unwrap()["edited"]["ok"], true);

    let approval = call_with(
        &client,
        3,
        "approval".into(),
        json!({"channel":"1","text":"Approve?","approve":"yes","deny":"no"}),
        "token",
        &base,
    )
    .await
    .unwrap()
    .unwrap();

    assert_eq!(approval.result.unwrap()["ok"], true);

    server.await.unwrap();
}

#[tokio::test]
async fn acknowledges_interaction_callbacks_once() {
    let Some(listener) = loopback_listener().await else {
        return;
    };

    let address = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = [0_u8; 4096];
        let _ = stream.read(&mut request).await.unwrap();
        stream
            .write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
    });

    let state = AsyncMutex::new(GatewayState {
        socket: None,
        interval: Duration::from_secs(45),
        next_heartbeat: Instant::now(),
        heartbeat_pending: false,
        sequence: None,
        session_id: None,
        pending_sequence: None,
        pending_event: None,
        queued_dispatches: Default::default(),
        pending_from_queue: false,
        interactions: [(
            "10".into(),
            super::Interaction {
                token: "secret".into(),
                expires: Instant::now() + Duration::from_secs(60),
            },
        )]
        .into_iter()
        .collect(),
        attachments: Default::default(),
    });

    let value = super::callback(
        &reqwest::Client::new(),
        &state,
        "10",
        "Thanks.",
        &format!("http://{address}"),
    )
    .await
    .unwrap();

    assert_eq!(value["acknowledged"], true);

    assert!(
        super::callback(
            &reqwest::Client::new(),
            &state,
            "10",
            "Again.",
            &format!("http://{address}"),
        )
        .await
        .is_err()
    );

    server.await.unwrap();
}

#[tokio::test]
async fn downloads_binary_attachments() {
    let Some(listener) = loopback_listener().await else {
        return;
    };

    let address = listener.local_addr().unwrap();
    let image = b"\x89PNG\r\n\x1a\n\xff\x00";

    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = [0; 4096];
        let count = stream.read(&mut request).await.unwrap();
        let request = String::from_utf8_lossy(&request[..count]);

        assert!(request.starts_with("GET /image.png HTTP/1.1\r\n"));
        assert!(request.contains("authorization: Bot fixture-token"));
        let headers = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            image.len()
        );
        stream.write_all(headers.as_bytes()).await.unwrap();
        stream.write_all(image).await.unwrap();
    });

    let bytes = super::download(
        &reqwest::Client::new(),
        &format!("http://{address}/image.png"),
        "fixture-token",
    )
    .await
    .unwrap();

    assert_eq!(bytes, image);

    server.await.unwrap();
}

#[test]
fn incoming_attachments_respect_cache_budgets() {
    let image = b"\x89PNG\r\n\x1a\n\xff\x00";
    let bytes = image.to_vec();

    for case in ["bytes", "files", "protected-bytes", "protected-files"] {
        let fixture = krabb_test::cache::WriteFixture::new(case);

        let attachment = super::Attachment {
            url: "https://cdn.discordapp.com/image.png".into(),
            name: "image.png".into(),
            mime: Some("image/png".into()),
            size: Some(bytes.len()),
            expires: tokio::time::Instant::now() + std::time::Duration::from_secs(60),
        };

        let result = super::cache_media(&fixture.root, "4", &attachment, bytes.clone());

        fixture.verify(result, "4.bin", image);
    }
}

#[tokio::test]
async fn bounds_channel_bodies() {
    use futures_util::stream;

    assert_eq!(
        collect(stream::iter(vec![Ok::<_, std::io::Error>(b"ok".to_vec())]), BODY_LIMIT)
            .await
            .unwrap(),
        b"ok"
    );

    let image = b"\x89PNG\r\n\x1a\n\xff\x00";

    let bytes = collect(
        stream::iter(vec![Ok::<_, std::io::Error>(&image[..5]), Ok(&image[5..])]),
        BODY_LIMIT,
    )
    .await
    .unwrap();

    assert_eq!(bytes, image);

    assert!(
        collect(
            stream::iter(vec![Ok::<_, std::io::Error>(vec![b'x'; BODY_LIMIT + 1])]),
            BODY_LIMIT
        )
        .await
        .is_err()
    );
}

#[test]
fn chunks_long_messages() {
    let parts = chunks(&"x".repeat(9), 4);

    assert_eq!(parts, vec!["xxxx", "xxxx", "x"]);
    assert_eq!(chunks("", 4), vec![String::new()]);
}

#[test]
fn validates_media_metadata_and_identifiers() {
    assert!(super::parse_content(&json!({})).unwrap().is_empty());
    assert!(super::parse_content(&json!([{"kind": "unknown"}])).is_err());

    let too_many = (0..9).map(|_| json!({"kind": "text", "text": "x"})).collect::<Vec<_>>();

    assert!(super::parse_content(&json!(too_many)).is_err());
    assert!(discord_media_url("https://cdn.discordapp.com/files/a.png"));
    assert!(discord_media_url("https://media.discordapp.net/files/a.png"));
    assert!(!discord_media_url("http://cdn.discordapp.com/files/a.png"));
    assert!(!discord_media_url("https://example.test/files/a.png"));
    assert_eq!(safe_name("nested/file.txt").as_deref(), Some("file.txt"));
    assert!(safe_name("").is_none());
    assert!(safe_name(&"x".repeat(256)).is_none());
    assert!(snowflake("123456"));
    assert!(!snowflake(""));
    assert!(!snowflake("not-a-snowflake"));
    assert!(custom_id("approve:write"));
    assert!(!custom_id(""));
    assert!(!custom_id("not valid"));

    let mut attachments = std::collections::BTreeMap::new();

    remember_attachments(&json!({}), &mut attachments);

    remember_attachments(
        &json!({
            "attachments": [
                {"id": "1", "url": "https://cdn.discordapp.com/a.txt", "filename": "a.txt", "content_type": "text/plain", "size": 4},
                {"id": "invalid", "url": "https://cdn.discordapp.com/b.txt"},
                {"id": "2", "url": "http://example.test/b.txt"}
            ]
        }),
        &mut attachments,
    );

    assert_eq!(attachments.len(), 1);
    assert_eq!(attachments["1"].name, "a.txt");

    let many = (0..257)
        .map(|id| {
            json!({
                "id": (id + 10).to_string(),
                "url": "https://cdn.discordapp.com/a.txt",
                "filename": "a.txt"
            })
        })
        .collect::<Vec<_>>();

    remember_attachments(&json!({"attachments": many}), &mut attachments);

    assert_eq!(attachments.len(), 256);

    super::reserve_media(std::path::Path::new("/path/that/does/not/exist"), 0).unwrap();

    let content = json!([{"kind":"text","text":"hello"}]);

    assert!(matches!(
        operation("send", &json!({"channel":"1", "content": content})).unwrap(),
        Some(Operation::Send { content, .. }) if content.len() == 1
    ));

    assert!(operation("media", &json!({"uri":"discord://attachment/1"})).is_ok());
    assert!(operation("media", &json!({})).is_err());

    assert!(operation("send", &json!({"channel":"1", "content": [{"kind":"unknown"}]})).is_err());

    let too_many =
        serde_json::Value::Array((0..9).map(|_| json!({"kind":"text","text":"x"})).collect());

    assert!(operation("send", &json!({"channel":"1", "content": too_many})).is_err());
    assert!(media_root().is_err());
    assert!(local_media("outside").is_err());
}

#[tokio::test]
async fn refreshes_an_attachment_from_its_message_after_a_restart() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let Some(listener) = loopback_listener().await else {
        return;
    };

    let address = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut reader = BufReader::new(stream);
        let mut request = Vec::new();

        loop {
            let mut line = Vec::new();
            let length = reader.read_until(b'\n', &mut line).await.unwrap();

            assert_ne!(length, 0, "request ended before the header block");

            let end_of_headers = line == b"\r\n";
            request.extend_from_slice(&line);

            if end_of_headers {
                break;
            }
        }

        let mut stream = reader.into_inner();
        let request = String::from_utf8(request).unwrap();

        assert!(request.starts_with("GET /channels/2/messages/1 HTTP/1.1\r\n"));
        let authorization = request
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find(|(name, _)| name.eq_ignore_ascii_case("authorization"));

        assert_eq!(authorization.map(|(_, value)| value.trim()), Some("Bot test-token"));

        let body = json!({
            "id": "1",
            "channel_id": "2",
            "attachments": [{
                "id": "4",
                "url": "https://cdn.discordapp.com/a.png",
                "content_type": "image/png",
                "filename": "a.png"
            }]
        })
        .to_string();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );

        stream.write_all(response.as_bytes()).await.unwrap();
    });

    let gateway = super::AsyncMutex::new(GatewayState::default());

    let attachment = super::refresh_attachment(
        &reqwest::Client::new(),
        &gateway,
        "2",
        "1",
        "4",
        "test-token",
        &format!("http://{address}"),
    )
    .await
    .unwrap();

    assert_eq!(attachment.url, "https://cdn.discordapp.com/a.png");
    assert_eq!(gateway.lock().await.attachments["4"].name, "a.png");

    server.await.unwrap();
}

#[test]
fn rejects_invalid_interactions_and_cursors() {
    let invalid_token = json!({
        "type": 3,
        "id": "10",
        "channel_id": "20",
        "token": "bad token",
        "data": {"custom_id": "approve"},
        "user": {"id": "40"}
    });

    assert!(normalize_interaction(&invalid_token).is_none());

    let path = std::env::temp_dir().join(format!(
        "krabb-discord-invalid-cursor-{}-{}.json",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));

    std::fs::write(&path, json!({"version": 2, "sequence": 4}).to_string()).unwrap();

    assert_eq!(load_cursor_at(&path), (None, None));

    let _ = std::fs::remove_file(path);
}
