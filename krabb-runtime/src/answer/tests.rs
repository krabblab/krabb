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
