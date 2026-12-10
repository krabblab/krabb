use super::*;

#[test]
fn host_arguments_replace_a_model_supplied_workspace_and_reach() {
    let mut values =
        serde_json::json!({"path": "a", "workspace": "/", "approve": true, "reach": "host"})
            .as_object()
            .cloned()
            .unwrap();

    host_arguments(&mut values, false, None, None);

    assert_eq!(values.get("approve"), Some(&serde_json::Value::Bool(false)));
    assert!(!values.contains_key("workspace"));
    assert!(!values.contains_key("reach"));

    host_arguments(&mut values, true, Some(Path::new("/work")), Some("home"));

    assert_eq!(values["workspace"], "/work");
    assert_eq!(values["reach"], "home");
}

#[test]
fn refusals_name_the_setting_that_lifts_them() {
    assert_eq!(
        refusal("Blocked.", None, "telegram", "shell=true"),
        "Blocked. Fix: `krabb config set channels.telegram.shell=true --force`."
    );

    let tui = sharing::Principal::Client("tui".into());

    assert!(refusal("Blocked.", Some(&tui), "tui", "approval=prompt").contains("clients.tui"));
}

#[tokio::test]
async fn channels_without_a_loaded_plugin_cannot_prompt() {
    let plugins = Plugins::default();

    let desktop = sharing::Principal::Client("desktop".into());

    assert!(!prompts(&plugins, "telegram", None).await);
    assert!(prompts(&plugins, "tui", None).await);
    assert!(prompts(&plugins, "desktop", Some(&desktop)).await);
}

#[cfg(unix)]
#[tokio::test]
async fn official_channels_from_before_the_approvals_key_can_prompt() {
    let script = r#"
import json, sys
for line in sys.stdin:
    request = json.loads(line)
    if 'id' not in request:
        continue
    result = {'protocol': {'major': 0, 'minor': 1}, 'id': sys.argv[1], 'version': '0.1.0',
              'capabilities': ['channel']} if request['method'] == 'hello' else {}
    print(json.dumps({'jsonrpc': '2.0', 'id': request['id'], 'result': result}), flush=True)
    if request['method'] == 'shutdown':
        break
"#;

    let plugins = Plugins::default();

    for id in ["telegram", "discord", "slack"] {
        let process =
            crate::Process::start_with("python3", ["-u", "-c", script, id]).await.unwrap();

        plugins.insert(crate::Live::new(process)).await;
    }

    assert!(prompts(&plugins, "telegram", None).await);
    assert!(prompts(&plugins, "discord", None).await);
    assert!(!prompts(&plugins, "slack", None).await);
}
