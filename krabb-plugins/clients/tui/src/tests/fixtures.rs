use super::*;

pub(super) async fn mock_control(
    _home: String,
    method: String,
    params: serde_json::Value,
) -> krabb_core::Result<serde_json::Value> {
    if [
        "session.answer",
        "session.ensure",
        "session.new",
        "session.append",
        "session.append_reserved",
        "session.reserve",
        "session.renew",
        "session.release",
        "session.compact",
        "session.clear",
        "session.model",
        "session.rename",
        "session.delete",
    ]
    .contains(&method.as_str())
    {
        if method == "session.answer" {
            return Ok(json!({"text": "Reply"}));
        }

        if method == "session.reserve" {
            return Ok(json!({"id": params["id"], "owner": "mock-reservation-owner"}));
        }

        if method == "session.compact" {
            return Ok(json!({"compacted": false}));
        }

        return Ok(json!({"id": params["id"]}));
    }

    match method.as_str() {
        "session.get" => Ok(json!({
            "id": params["id"],
            "model": "base",
            "workspace": null,
            "status": "idle",
            "inflight": false,
            "messages": []
        })),

        "capability.call" => match (params["service"].as_str(), params["method"].as_str()) {
            (Some("scheduler"), Some("list")) => Ok(json!({
                "items": [{"id": 7, "name": "morning-check", "due": 42, "text": "call back"}]
            })),

            (Some("scheduler"), Some("add")) => Ok(json!({"id": params["params"]["id"]})),
            (Some("scheduler"), Some("remove")) => Ok(json!({"deleted": true})),

            (Some("memory"), Some("list")) => {
                assert_eq!(
                    params["params"]["scopes"],
                    json!(["global", "tui:default", "provider:tui:default"])
                );

                Ok(json!({
                    "items": [
                        {"key": "close-up", "value": "banana at the end", "type": "global"},
                        {"key": "drink", "value": "tea", "type": "session"},
                        {"key": "old-note", "value": "saved before upgrade", "type": "session"}
                    ],
                    "total": 3,
                    "page": params["params"]["page"],
                    "pages": 1
                }))
            }

            (Some("memory"), Some("remember")) => Ok(json!({"ok": true})),
            (Some("memory"), Some("recall"))
                if params["params"]["key"] == "drink"
                    && params["params"]["scope"] == "tui:default" =>
            {
                Ok(json!({"item": {"key": "drink", "scope": "tui:default"}}))
            }

            (Some("memory"), Some("recall"))
                if params["params"]["key"] == "old-note"
                    && params["params"]["scope"] == "provider:tui:default" =>
            {
                Ok(json!({"item": {"key": "old-note", "scope": "provider:tui:default"}}))
            }

            (Some("memory"), Some("recall")) => Ok(json!({"item": null})),
            (Some("memory"), Some("forget"))
                if params["params"]["key"] == "old-note"
                    && params["params"]["scope"] == "tui:default" =>
            {
                Ok(json!({"deleted": false}))
            }

            (Some("memory"), Some("forget"))
                if params["params"]["key"] == "old-note"
                    && params["params"]["scope"] == "provider:tui:default" =>
            {
                Ok(json!({"deleted": true}))
            }

            (Some("memory"), Some("forget")) => Ok(json!({"deleted": true})),
            _ => Err(krabb_core::Error::Denied("Method not found.".into())),
        },

        "approval.list" => Ok(json!({
            "items": [{
                "id": "0123456789abcdef01234567",
                "target": {
                    "session": "telegram-7",
                    "tool": "write",
                    "args": {"path": "note.txt"}
                }
            }]
        })),

        "plugin.list" => Ok(json!({
            "items": [{"id": "codex", "health": "ready", "capabilities": ["model"]}]
        })),

        "model.list" => Ok(json!({
            "text": "Codex models (1):\n  gpt-test - Test model (default)"
        })),

        "approval.resolve" => Ok(json!({
            "resolved": true, "approved": params["approved"], "saved": params["always"]
        })),
        // The fixture uses 2025-01-02 and 2025-01-03 UTC timestamps in Unix seconds.
        "session.list" => Ok(json!({
            "items": [{
                "id": "tui-saved",
                "model": "provider/model",
                "status": "idle",
                "created": 1735776000,
                "updated": 1735862400,
                "messages": 2
            }]
        })),
        "session.workspace" => Ok(json!({
            "id": params["id"],
            "workspace": params["workspace"]
        })),

        "session.archive" | "session.unarchive" => {
            if method == "session.unarchive" && params["id"] == "tui-missing" {
                Err(krabb_core::Error::Denied("Session was not found.".into()))
            } else {
                Ok(json!({"id": params["id"], "changed": true}))
            }
        }

        _ => Err(krabb_core::Error::Denied("Method not found.".into())),
    }
}

pub(super) async fn delayed_control(
    home: String,
    method: String,
    params: serde_json::Value,
) -> krabb_core::Result<serde_json::Value> {
    if method == "session.answer" {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;

        return Ok(json!({"text": "Delayed reply"}));
    }

    mock_control(home, method, params).await
}

pub(super) async fn session_id_error_control(
    home: String,
    method: String,
    params: serde_json::Value,
) -> krabb_core::Result<serde_json::Value> {
    if method == "session.answer" {
        let id = params["id"].as_str().unwrap_or_default();

        return Err(krabb_core::Error::Denied(format!("Request for session {id} failed.")));
    }

    mock_control(home, method, params).await
}

pub(super) async fn mock_deep_delete(
    _home: String,
    method: String,
    params: serde_json::Value,
) -> krabb_core::Result<serde_json::Value> {
    assert_eq!(method, "session.delete");
    assert_eq!(params["deep"], true);

    Ok(json!({"id": params["id"], "worktree": {"status": "removed"}}))
}

#[cfg(unix)]
pub(super) async fn delayed_answer_control(
    home: String,
    method: String,
    params: serde_json::Value,
) -> krabb_core::Result<serde_json::Value> {
    if method == "session.answer" {
        tokio::time::sleep(std::time::Duration::from_secs(30)).await;
        return Ok(json!({"text": "late reply"}));
    }

    super::local_aware(home, method, params).await
}

pub(super) async fn controls_fixture(
    home: String,
    method: String,
    params: serde_json::Value,
) -> krabb_core::Result<serde_json::Value> {
    if method == "session.answer" {
        std::fs::write(std::path::Path::new(&home).join("inference-busy"), b"busy").unwrap();
        std::future::pending::<()>().await;
    }

    if method == "session.enqueue" {
        assert_eq!(params["text"], "Explain the second dataset");
        assert_eq!(params["client"], krabb_core::client::TUI);

        return Ok(json!({"task":"task-queued", "status":"queued"}));
    }

    if method == "task.message" {
        assert!(std::path::Path::new(&home).join("inference-busy").exists());
        assert_eq!(params["client"], krabb_core::client::TUI);
        assert_eq!(params["session"], "default");

        if params["text"] == "/task defer task-42 2030-11-12T09:00 Europe/Rome" {
            return Ok(json!({"handled":true,
                "text":"Resume saved for 2030-11-12 09:00 Europe/Rome."}));
        }

        assert_eq!(params["text"], "/task pause task-42");

        return Ok(json!({"handled":true, "text":"Pause requested. The current step is stopping \
                    safely."}));
    }

    mock_control(home, method, params).await
}
