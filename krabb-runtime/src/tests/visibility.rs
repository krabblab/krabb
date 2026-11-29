use super::*;

/// A memory plugin that answers every search with notes from the owner's private chat and the
/// group, so only the host's own filter decides what a role sees.
const MEMORY: &str = r#"
import json, sys
for line in sys.stdin:
    request = json.loads(line)
    if 'id' not in request:
        continue
    if request['method'] == 'hello':
        result = {'protocol': {'major': 0, 'minor': 1}, 'id': 'memory', 'version': '0.1.0',
                  'capabilities': ['memory']}
    else:
        result = {'items': [
            {'id': 1, 'scope': 'provider:telegram:dm-ada', 'text': 'owner secret'},
            {'id': 2, 'scope': 'provider:telegram:group', 'text': 'group note'},
        ]}
    print(json.dumps({'jsonrpc': '2.0', 'id': request['id'], 'result': result}), flush=True)
    if request['method'] == 'shutdown':
        break
"#;

const PRESET: &str = r#"
preset = "standard"

[channels.telegram]
owner = "ada"
member = ["bob"]
"#;

async fn search(config: &str, sender: &str) -> String {
    let process = Process::start_with("python3", ["-u", "-c", MEMORY]).await.unwrap();
    let mut plugins = registry([process]).await;
    let config: Config = toml::from_str(config).unwrap();
    let event = serde_json::json!({"sender": sender, "chat": "group", "private": false});
    let reach = crate::access::event_grant(&config, "telegram", &event).reach();

    plugins.config = Arc::new(config);

    let registry = super::super::ToolRegistry {
        source: Some(super::super::sharing::principal("telegram")),
        reach: Some(reach),
        ..super::super::ToolRegistry::default()
    };

    let result = super::super::tool_with_registry(
        &plugins,
        &registry,
        2,
        "memory_search",
        serde_json::json!({"query": "note"}),
        false,
        None,
        "provider:telegram:group",
        "telegram-group",
        "turn",
        &mut None,
    )
    .await
    .unwrap();

    stop_registry(&plugins).await;

    super::super::tool_result_text(&result)
}

#[tokio::test]
async fn a_member_never_reads_the_owners_private_memory() {
    let member = search(PRESET, "bob").await;

    assert!(member.contains("group note"), "{member}");
    assert!(!member.contains("owner secret"), "{member}");

    let widened = format!(
        "{PRESET}\n[channels.telegram.roles]\nmember = {{ visibility = \"integration\" }}\n"
    );
    let member = search(&widened, "bob").await;

    assert!(member.contains("owner secret"), "{member}");
}

#[tokio::test]
async fn without_a_preset_a_channel_keeps_sharing_its_own_chats() {
    let legacy = search("[channels.telegram]\nowner = \"ada\"\n", "bob").await;

    assert!(legacy.contains("owner secret"), "{legacy}");
}
