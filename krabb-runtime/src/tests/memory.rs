use super::*;

#[test]
fn memory_scope_is_bound_to_provider_and_exact_conversation() {
    assert_eq!(memory_scope("telegram", "dm:42"), "provider:telegram:dm:42");
    assert_eq!(memory_scope("tui", "default"), "tui:default");
    assert_eq!(memory_scope("tui", "global"), "tui:global");
    assert_ne!(memory_scope("tui", "global"), "global");
    assert_ne!(memory_scope("telegram", "dm:42"), memory_scope("discord", "dm:42"));
    assert_ne!(memory_scope("telegram", "dm:42"), memory_scope("telegram", "dm:43"));

    let tools = memory_tools();

    assert_eq!(
        tools.iter().map(|tool| tool.name.as_str()).collect::<Vec<_>>(),
        ["memory_search", "memory_remember"]
    );

    assert!(tools.iter().all(|tool| tool.schema["additionalProperties"] == false));
}

#[cfg(unix)]
#[tokio::test]
async fn injects_only_the_current_conversations_bounded_memory_index() {
    let script = r#"while IFS= read -r line; do case "$line" in *hello*) printf '%s\n' '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocol\":{\"major\":0,\"minor\":1},\"id\":\"memory\",\"version\":\"0.1.0\",\"capabilities\":[\"memory\"]}}' ;; *provider:telegram:dm:42*) printf '%s\n' '{\"jsonrpc\":\"2.0\",\"id\":4,\"result\":{\"learning\":\"autonomous\",\"items\":[{\"key\":\"preference\",\"summary\":\"likes concise replies\",\"scope\":\"provider:telegram:dm:42\",\"updated\":2}]}}' ;; *provider:tui:default*) printf '%s\n' '{\"jsonrpc\":\"2.0\",\"id\":5,\"result\":{\"learning\":\"guided\",\"items\":[{\"key\":\"legacy\",\"summary\":\"saved before the upgrade\",\"updated\":1}]}}' ;; *default*) printf '%s\n' '{\"jsonrpc\":\"2.0\",\"id\":4,\"result\":{\"learning\":\"guided\",\"items\":[{\"key\":\"current\",\"summary\":\"saved after the upgrade\",\"scope\":\"default\",\"updated\":3}]}}' ;; *index*) printf '%s\n' '{\"jsonrpc\":\"2.0\",\"id\":4,\"result\":{\"learning\":\"guided\",\"items\":[]}}' ;; *shutdown*) printf '%s\n' '{\"jsonrpc\":\"2.0\",\"id\":9999,\"result\":{\"ok\":true}}'; exit 0 ;; esac; done"#
            .replace("\\\\n", "\\n")
            .replace("\\\"", "\"");

    let process = Process::start_with("sh", ["-c", &script]).await.unwrap();
    let plugins = registry([process]).await;

    let mut messages = vec![Message {
        id: "user".into(),
        session: "telegram-42".into(),
        role: Role::User,
        sender: None,
        content: vec![Content::Text { text: "hello".into() }],
    }];

    let mut call = 4;

    tokio::time::timeout(
        Duration::from_secs(2),
        append_memory_context(&plugins, &mut messages, "provider:telegram:dm:42", &mut call),
    )
    .await
    .unwrap();

    assert_eq!(call, 5);
    assert_eq!(messages.len(), 2);

    let Content::Text { text } = &messages[1].content[0] else {
        panic!("memory context should be text");
    };

    assert!(text.contains("likes concise replies"));
    assert!(text.contains("Autonomous learning is enabled"));
    assert!(text.contains("Entries are ordered newest saved first"));
    assert!(text.contains("follow the newer memory"));
    assert!(!text.contains("another conversation's secret"));

    let mut tui_messages = vec![Message {
        id: "user".into(),
        session: "default".into(),
        role: Role::User,
        sender: Some("tui".into()),
        content: vec![Content::Text { text: "ping".into() }],
    }];

    let mut tui_call = 4;

    tokio::time::timeout(
        Duration::from_secs(2),
        append_memory_context(
            &plugins,
            &mut tui_messages,
            &memory_scope("tui", "default"),
            &mut tui_call,
        ),
    )
    .await
    .unwrap();

    assert_eq!(tui_messages.len(), 2);

    let Content::Text { text } = &tui_messages[1].content[0] else {
        panic!("TUI memory context should be text");
    };

    assert!(text.contains("saved before the upgrade"));
    assert!(text.contains("saved after the upgrade"));

    stop_registry(&plugins).await;
}
