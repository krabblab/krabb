use super::*;

#[cfg(unix)]
#[tokio::test]
async fn proxies_only_supported_capability_calls() {
    use std::os::unix::fs::PermissionsExt;

    let state = state_at("capability-call");
    let binary = PathBuf::from(format!("/tmp/krabb-ipc-capability-{}", std::process::id()));

    let script = r#"#!/bin/sh

while IFS= read -r line; do id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p'); case "$line" in *'"method":"hello"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"protocol":{"major":0,"minor":1},"id":"scheduler","version":"0.1.0","capabilities":["scheduler"]}}' ;; *'"method":"list"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"items":[{"id":7,"text":"scheduled task"}]}}' ;; *'"method":"run"'*|*'"method":"retry"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"id":7,"status":"active"}}' ;; *'"method":"shutdown"'*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"ok":true}}'; exit 0 ;; esac; done"#;

    std::fs::write(&binary, script).unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();

    let process = krabb_core::plugin::Process::start(&binary).await.unwrap();

    state.plugins.insert(crate::Live::new(process)).await;

    let response = capability_call(
        &IpcRequest::call(
            1,
            "secret",
            "capability.call",
            json!({"service": "scheduler", "method": "list", "params": {}}),
        ),
        &state,
    )
    .await;

    assert_eq!(response.result.unwrap()["items"][0]["id"], 7);

    for (id, method) in [(4, "run"), (5, "retry")] {
        let response = capability_call(
            &IpcRequest::call(
                id,
                "secret",
                "capability.call",
                json!({"service": "scheduler", "method": method, "params": {}}),
            ),
            &state,
        )
        .await;

        assert_eq!(response.result.unwrap()["status"], "active");
    }

    let denied = capability_call(
        &IpcRequest::call(
            2,
            "secret",
            "capability.call",
            json!({"service": "scheduler", "method": "due", "params": {}}),
        ),
        &state,
    )
    .await;

    assert_eq!(denied.error.unwrap().code, -32602);

    let bad_service = capability_call(
        &IpcRequest::call(
            3,
            "secret",
            "capability.call",
            json!({"service": "tools", "method": "execute", "params": {}}),
        ),
        &state,
    )
    .await;

    assert_eq!(bad_service.error.unwrap().code, -32602);

    if let Some(plugin) = state.plugins.remove("scheduler").await {
        plugin.stop().await.unwrap();
    }

    let _ = std::fs::remove_file(binary);
}

#[cfg(unix)]
#[tokio::test]
async fn proxies_value_and_structured_data_operations_to_the_sqlite_store() {
    let state = state_at("sqlite-capability-call");
    let script = r#"while IFS= read -r line; do id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p'); case "$line" in *hello*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"protocol":{"major":0,"minor":1},"id":"sqlite","version":"0.1.0","capabilities":["store"]}}' ;; *put*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"ok":true}}' ;; *get*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"found":true,"value":"stored"}}' ;; *delete*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"deleted":true}}' ;; *data*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"items":[]}}' ;; *shutdown*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"ok":true}}'; exit 0 ;; esac; done"#;
    let process = krabb_core::plugin::Process::start_with("sh", ["-c", script]).await.unwrap();

    state.plugins.insert(crate::Live::new(process)).await;

    for (id, method, expected) in [
        (1, "put", serde_json::json!({"ok": true})),
        (2, "get", serde_json::json!({"found": true, "value": "stored"})),
        (3, "delete", serde_json::json!({"deleted": true})),
        (4, "data", serde_json::json!({"items": []})),
    ] {
        let response = capability_call(
            &IpcRequest::call(
                id,
                "secret",
                "capability.call",
                json!({"service": "sqlite", "method": method, "params": {"key": "tui:default:item"}}),
            ),
            &state,
        )
        .await;

        assert_eq!(response.result.unwrap(), expected);
    }

    let denied = capability_call(
        &IpcRequest::call(
            5,
            "secret",
            "capability.call",
            json!({"service": "sqlite", "method": "enqueue", "params": {}}),
        ),
        &state,
    )
    .await;

    assert_eq!(denied.error.unwrap().code, -32602);

    for (_, plugin) in state.plugins.all().await {
        plugin.stop().await.unwrap();
    }

    let _ = std::fs::remove_dir_all(state.home);
}
