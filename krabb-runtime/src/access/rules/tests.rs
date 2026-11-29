use super::*;

use serde_json::json;

fn rule(scope: &str, tool: &str, args: serde_json::Value) -> Rule {
    Rule::new(scope, tool, &args, Role::Owner).unwrap()
}

#[test]
fn rules_match_the_exact_command_or_path_in_their_own_conversation() {
    let test = rule("telegram:42", "shell_run", json!({"command": "cargo test"}));

    assert!(test.allows("telegram:42", "shell_run", &json!({"command": "cargo test"})));
    assert!(!test.allows("telegram:42", "shell_run", &json!({"command": "cargo test; rm -rf ~"})));
    assert!(!test.allows("telegram:7", "shell_run", &json!({"command": "cargo test"})));
    assert!(!test.allows("telegram:42", "file_write", &json!({"command": "cargo test"})));

    let file = rule("tui", "file_write", json!({"path": "notes/today.md", "content": "x"}));

    assert!(file.allows("tui", "file_write", &json!({"path": "notes/today.md"})));
    assert!(!file.allows("tui", "file_write", &json!({"path": "notes/other.md"})));

    let folder = Rule { path: Some("notes/**".into()), ..file.clone() };

    assert!(folder.allows("tui", "file_write", &json!({"path": "notes/a/b.md"})));
    assert!(!folder.allows("tui", "file_write", &json!({"path": "notes/../secret"})));
    assert!(!folder.allows("tui", "file_write", &json!({"path": "notesx/a.md"})));

    assert!(Rule::new("tui", "message_send", &json!({}), Role::Owner).is_none());
    assert!(Rule::new("tui", "shell_run", &json!({"command": ""}), Role::Owner).is_none());
    assert_eq!(test.id, rule("telegram:42", "shell_run", json!({"command": "cargo test"})).id);
    assert_ne!(test.id, file.id);
}

#[test]
fn scopes_name_the_client_or_the_channel_chat() {
    use crate::sharing::Principal;

    assert_eq!(scope(&Principal::Client("tui".into()), "session"), "tui");
    assert_eq!(scope(&Principal::Channel("telegram".into()), "42"), "telegram:42");
}

#[test]
fn admin_rules_need_a_role_whose_level_covers_them() {
    let config: Config =
        toml::from_str("preset = 'standard'\n[roles]\nadmin = { elevation = 'packages' }\n")
            .unwrap();

    let install = json!({"command": "sudo apt install htop"});
    let restart = json!({"command": "sudo systemctl restart nginx"});

    assert!(may_save(&config, "tui", Role::Owner, "shell_run", &install));
    assert!(may_save(&config, "tui", Role::Admin, "shell_run", &install));
    assert!(!may_save(&config, "tui", Role::Admin, "shell_run", &restart));
    assert!(!may_save(&config, "tui", Role::Member, "shell_run", &install));
    assert!(may_save(&config, "tui", Role::Member, "shell_run", &json!({"command": "cargo test"})));

    let mut saved = config.clone();

    saved.rules.push(Rule::new("tui", "shell_run", &install, Role::Admin).unwrap());

    assert!(allowed(&saved, &saved.rules, "tui", "shell_run", &install, Role::Admin));
    assert!(allowed(&saved, &saved.rules, "tui", "shell_run", &install, Role::Member));

    assert!(
        !allowed(&saved, &saved.rules, "tui", "shell_run", &install, Role::Owner),
        "an admin's rule never answers for the owner's turn"
    );

    saved.roles.clear();

    assert!(!allowed(&saved, &saved.rules, "tui", "shell_run", &install, Role::Admin));
}

#[test]
fn an_admin_level_set_in_one_place_counts_for_rules_saved_there() {
    let config: Config = toml::from_str(
        "preset = 'standard'\n[channels.telegram.roles]\nadmin = { elevation = 'packages' }\n",
    )
    .unwrap();

    let install = json!({"command": "sudo apt install htop"});

    assert!(may_save(&config, "telegram:42", Role::Admin, "shell_run", &install));
    assert!(!may_save(&config, "discord:9", Role::Admin, "shell_run", &install));
}

#[test]
fn rules_are_saved_once_listed_and_forgotten() {
    let root = crate::tests::test_root("approval-rules");

    crate::home::init_at(&root).unwrap();

    let test = rule("tui", "shell_run", json!({"command": "cargo test"}));

    save(&root, &test).unwrap();
    save(&root, &test).unwrap();

    let config = crate::load_config_at(&root).unwrap();

    assert_eq!(config.rules, std::slice::from_ref(&test));

    assert!(
        listing(&config.rules).contains(&format!("{}  tui  shell_run  \"cargo test\"", test.id))
    );

    assert!(forget(&root, &test.id).unwrap());
    assert!(!forget(&root, &test.id).unwrap());
    assert!(crate::load_config_at(&root).unwrap().rules.is_empty());
    assert!(!std::fs::read_to_string(root.join("config.toml")).unwrap().contains("[[rules]]"));

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn pending_approvals_show_their_place_fact_and_exact_request() {
    let value = serde_json::json!({"items": [{
        "id": "0123456789abcdef01234567",
        "expires": 0,
        "target": {
            "source": "channels.telegram",
            "channel": "telegram",
            "chat": "42",
            "session": "telegram-42",
            "tool": "shell_run",
            "args": {"command": "rm -rf build"}
        }
    }]});

    let text = pending(&value);

    assert!(
        text.starts_with("Waiting for approval\n  0123456789abcdef01234567  telegram:42  "),
        "{text}"
    );

    assert!(text.contains("  shell_run\n    "), "{text}");
    assert!(text.contains("rm -rf build"), "{text}");
    assert!(text.ends_with("`krabb approval approve <id>` or `deny <id>`."));
    assert_eq!(pending(&serde_json::json!({"items": []})), "Nothing is waiting for approval.");
}

#[test]
fn offline_rules_need_an_exact_command_or_path() {
    let root = crate::tests::test_root("rules-offline");

    crate::home::init_at(&root).unwrap();

    let command = serde_json::json!({"command": "cargo test", "path": null});
    let rule = allow_offline(&root, "tui", "shell_run", &command).unwrap();

    assert_eq!((rule.scope.as_str(), rule.saved_by), ("tui", Role::Owner));
    assert_eq!(crate::load_config_at(&root).unwrap().rules, [rule]);

    let empty = serde_json::json!({"command": null, "path": null});

    assert!(allow_offline(&root, "tui", "shell_run", &empty).is_err());
    assert!(allow_offline(&root, "", "file_write", &serde_json::json!({"path": "a"})).is_err());

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn rules_for_other_tools_never_count_and_fail_validation() {
    let patch = Rule {
        id: "0123456789abcdef".into(),
        scope: "tui".into(),
        tool: "file_patch".into(),
        command: None,
        path: Some("src/**".into()),
        saved_by: Role::Owner,
    };

    assert!(!patch.allows("tui", "file_patch", &json!({"path": "src/a.rs", "text": "x"})));

    let config = Config { rules: vec![patch], ..Config::default() };

    assert!(config.validate().unwrap_err().contains("must be shell_run"));
}
