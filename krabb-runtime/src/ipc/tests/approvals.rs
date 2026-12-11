use super::*;

#[tokio::test]
async fn lists_and_resolves_approvals_over_authenticated_ipc() {
    let state = state_at("approval-controls");

    let challenge = state
        .pending
        .lock()
        .await
        .issue(crate::approval::Target {
            source: krabb_core::scope::Principal::Channel("telegram".into()),
            channel: "telegram".into(),
            chat: "7".into(),
            thread: None,
            session: "telegram-7".into(),
            tool: "file_write".into(),
            args: json!({"path": "note.txt", "text": "approved"}),
            requester: None,
        })
        .unwrap();

    let request = IpcRequest::call(1, "secret", "approval.list", json!({}));
    let listed = approval_list(&request, &state).await;
    let listed = listed.result.unwrap();
    let id = listed["items"][0]["id"].as_str().unwrap();

    assert_eq!(id.len(), 24);

    let request =
        IpcRequest::call(2, "secret", "approval.resolve", json!({"id": id, "approved": true}));

    let resolved = approval_resolve(&request, &state).await;

    assert_eq!(resolved.result.unwrap()["approved"], true);
    assert!(challenge.answer.await.unwrap());
}

#[tokio::test]
async fn approving_with_always_saves_the_rule_as_the_owner() {
    let state = state_at("approval-always");

    crate::home::init_at(&state.home).unwrap();

    let challenge = state
        .pending
        .lock()
        .await
        .issue(crate::approval::Target {
            source: krabb_core::scope::Principal::Channel("telegram".into()),
            channel: "telegram".into(),
            chat: "7".into(),
            thread: None,
            session: "telegram-7".into(),
            tool: "shell_run".into(),
            args: json!({"command": "cargo test"}),
            requester: None,
        })
        .unwrap();

    let id = challenge.approve.split('.').next().unwrap().to_owned();

    let request = IpcRequest::call(
        1,
        "secret",
        "approval.resolve",
        json!({"id": id, "approved": true, "always": true, "source": "cli"}),
    );

    let resolved = approval_resolve(&request, &state).await.result.unwrap();

    assert_eq!(
        (resolved["approved"].clone(), resolved["saved"].clone()),
        (json!(true), json!(true))
    );

    assert!(challenge.answer.await.unwrap());

    let rules = crate::load_config_at(&state.home).unwrap().rules;

    assert_eq!(rules[0].scope, "telegram:7");
    assert_eq!(rules[0].saved_by, crate::access::Role::Owner);
    assert_eq!(state.pending.lock().await.rules, rules);

    let _ = std::fs::remove_dir_all(&state.home);
}

#[tokio::test]
async fn validates_approval_resolution_requests() {
    let state = state_at("approval-invalid");

    let missing_id = approval_resolve(
        &IpcRequest::call(1, "secret", "approval.resolve", json!({"approved": true})),
        &state,
    )
    .await;

    assert!(missing_id.error.unwrap().message.contains(".id is required"));

    let missing_action = approval_resolve(
        &IpcRequest::call(1, "secret", "approval.resolve", json!({"id": "bad"})),
        &state,
    )
    .await;

    assert!(missing_action.error.unwrap().message.contains(".approved is required"));

    let expired = approval_resolve(
        &IpcRequest::call(
            1,
            "secret",
            "approval.resolve",
            json!({"id": "0123456789abcdef01234567", "approved": true}),
        ),
        &state,
    )
    .await;

    assert_eq!(expired.error.unwrap().code, -32004);
}

#[tokio::test]
async fn rules_saved_or_forgotten_through_the_daemon_take_effect_at_once() {
    let state = state_at("approval-rules");

    crate::home::init_at(&state.home).unwrap();

    // Above the owner's default admin level, so the saved rule cannot count yet.
    let shell = json!({"command": "sudo systemctl restart nginx"});

    let allow = IpcRequest::call(
        1,
        "secret",
        "approval.allow",
        json!({"scope": "telegram:7", "tool": "shell_run", "args": shell, "source": "cli"}),
    );

    let saved = approval_allow(&allow, &state).await.result.unwrap();
    let id = saved["rule"]["id"].as_str().unwrap().to_owned();
    let config = crate::load_config_at(&state.home).unwrap();

    assert_eq!(saved["rule"]["saved_by"], "owner");
    assert_eq!(config.rules.len(), 1);
    assert_eq!(state.pending.lock().await.rules.len(), 1);

    assert!(
        !crate::access::rules::allowed(
            &config,
            &config.rules,
            "telegram:7",
            "shell_run",
            &shell,
            crate::access::Role::Owner,
        ),
        "an admin rule counts only while its saver's admin level covers the command"
    );

    let vague = IpcRequest::call(
        2,
        "secret",
        "approval.allow",
        json!({"scope": "tui", "tool": "web_fetch", "args": {"url": "https://x"}}),
    );

    assert!(approval_allow(&vague, &state).await.error.is_some());

    let forget = IpcRequest::call(3, "secret", "approval.forget", json!({"id": id}));

    assert_eq!(approval_forget(&forget, &state).await.result.unwrap()["removed"], true);
    assert!(state.pending.lock().await.rules.is_empty());
    assert!(crate::load_config_at(&state.home).unwrap().rules.is_empty());

    let again = approval_forget(&forget, &state).await.result.unwrap();

    assert_eq!(again["removed"], false);

    let _ = std::fs::remove_dir_all(&state.home);
}
