use super::*;

#[test]
fn an_approved_action_repeats_only_its_identifiers() {
    let fill = serde_json::json!({
        "session_id": "s-1",
        "tab_id": "t-2",
        "by": {"label": "Password"},
        "value": "hunter2"
    });

    let named = approved("browser_fill", &fill);

    assert_eq!(named, r#"browser_fill on {"session_id":"s-1","tab_id":"t-2"}"#);
    assert!(!named.contains("hunter2"), "typed values must not be repeated");

    let write = serde_json::json!({"content": "x".repeat(5_000), "path": "notes/a.md"});

    assert_eq!(approved("file_write", &write), r#"file_write on {"path":"notes/a.md"}"#);
    assert_eq!(approved("shell", &serde_json::json!({"command": "ls"})), "shell");

    let long = approved("browser_navigate", &serde_json::json!({"url": "u".repeat(2_000)}));

    assert!(long.len() < 300, "an identifier is clipped");
}

#[test]
fn reads_the_setting_that_turned_tools_off_for_a_source() {
    let mut config = Config::default();

    config
        .channels
        .insert("telegram".into(), ChannelConfig { tools: Some(true), ..ChannelConfig::default() });

    let telegram = sharing::Principal::Channel("telegram".into());
    let stranger = grants(&config, &telegram, false, false);

    assert!(stranger.tools && !stranger.sender && !stranger.shell);
    assert!(grants(&config, &telegram, false, true).sender);
    assert!(grants(&config, &telegram, true, false).sender);

    let discord = sharing::Principal::Channel("discord".into());
    let unconfigured = grants(&config, &discord, false, false);

    assert!(!unconfigured.tools && unconfigured.sender);

    let tui = sharing::Principal::Client("tui".into());

    config.shell = true;

    let client = grants(&config, &tui, false, false);

    assert!(!client.tools && client.shell && client.sender);
}

#[test]
fn context_use_is_measured_against_the_window_that_applies() {
    let reply = |input, usage| ModelReply {
        timing: None,
        text: "pong".into(),
        stop: "stop".into(),
        input,
        output: Some(100),
        context_usage: usage,
        events: Vec::new(),
    };

    let own = Some(ContextUsage { used: 5_000, limit: 400_000 });

    // A provider that counts by itself, such as Codex, may know a larger window than applies.

    assert_eq!(
        occupied(&reply(None, own), 0, Some(128_000)),
        Some(ContextUsage { used: 5_000, limit: 128_000 })
    );

    assert_eq!(occupied(&reply(None, own), 0, None), own);

    // Otherwise the counted request is used, or the estimate of it.

    assert_eq!(
        occupied(&reply(Some(900), None), 1_200, Some(4_096)),
        Some(ContextUsage { used: 1_000, limit: 4_096 })
    );

    assert_eq!(
        occupied(&reply(None, None), 1_200, Some(4_096)),
        Some(ContextUsage { used: 1_300, limit: 4_096 })
    );

    assert_eq!(occupied(&reply(Some(900), None), 1_200, None), None);
}
