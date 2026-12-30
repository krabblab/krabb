use super::{
    Server, check_version, command_with, context_usage, dynamic_tools, final_text, instructions,
    prompt, tool_call_failed, tool_call_key, tool_denial, tool_guidance, valid_rpc,
    version_reported, workspace,
};

use std::time::Duration;

use krabb_core::types::{Content, Message, ModelRequest, Role, ToolSpec};
use serde_json::json;
use tokio::sync::mpsc;

#[test]
fn dynamic_tool_replies_keep_or_steer_images_and_bound_the_frame() {
    use krabb_core::types::Response;

    let uri = "data:image/png;base64,aW1hZ2U=";

    let screenshot = || {
        Response::ok(
            1,
            json!({
                "text": "Screenshot\nTool metadata: {}",
                "content": [
                    {"kind": "text", "text": "Screenshot"},
                    {"kind": "image", "uri": uri, "alt": "Screen"}
                ]
            }),
        )
    };

    let reply = super::tool_reply(json!(7), screenshot(), 0).unwrap();

    assert_eq!(reply["id"], 7);
    assert_eq!(reply["result"]["success"], true);

    assert_eq!(
        reply["result"]["contentItems"],
        json!([
            {"type": "inputText", "text": "Screenshot\nTool metadata: {}"},
            {"type": "inputImage", "imageUrl": uri}
        ]),
        "by default images stay in the tool result"
    );

    let steered = super::tool_reply(json!(7), screenshot(), 1).unwrap();

    assert_eq!(
        steered["result"]["contentItems"][1],
        json!({"type": "inputText", "text": "The tool returned 1 image(s), which follow as turn input."})
    );

    assert_eq!(super::tool_images(&screenshot()), [uri]);
    assert!(super::tool_images(&Response::fail(1, -32000, "denied")).is_empty());

    let vector = Response::ok(
        1,
        json!({"content": [{"kind": "image", "uri": "data:image/svg+xml;base64,PHN2Zz4="}]}),
    );

    assert!(super::tool_images(&vector).is_empty(), "images Codex refuses are not steered");

    let svg = "data:image/svg+xml;base64,PHN2Zz4=";

    let mixed = Response::ok(
        1,
        json!({"content": [{"kind": "image", "uri": uri}, {"kind": "image", "uri": svg}]}),
    );

    let kept = super::tool_reply(json!(7), mixed, 1).unwrap();

    assert_eq!(
        kept["result"]["contentItems"][2],
        json!({"type": "inputImage", "imageUrl": svg}),
        "an image that is not steered stays in the result"
    );

    assert_eq!(kept["result"]["contentItems"].as_array().unwrap().len(), 3);

    let legacy = super::tool_reply(json!(8), Response::ok(1, json!({"text": "done"})), 0).unwrap();

    assert_eq!(legacy["result"]["contentItems"], json!([{"type": "inputText", "text": "done"}]));

    let failed = super::tool_reply(json!(9), Response::fail(1, -32000, "denied"), 0).unwrap();

    assert_eq!(failed["result"]["success"], false);
    assert_eq!(failed["result"]["contentItems"][0]["text"], "denied");

    let oversized = super::tool_reply(
        json!(10),
        Response::ok(
            1,
            json!({
                "content": [{"kind": "image", "uri": "x".repeat(krabb_core::jsonl::MAX)}]
            }),
        ),
        0,
    )
    .unwrap();

    assert_eq!(oversized["result"]["success"], false);
    assert_eq!(oversized["result"]["contentItems"].as_array().unwrap().len(), 1);
    assert!(serde_json::to_vec(&oversized).unwrap().len() < krabb_core::jsonl::MAX);

    let steer =
        super::steer_request(11, "thread-1", "turn-1", "computer_screenshot", &[uri.into()])
            .unwrap();

    assert_eq!(steer["method"], "turn/steer");
    assert_eq!(steer["params"]["expectedTurnId"], "turn-1");
    assert!(steer["params"]["input"][0]["text"].as_str().unwrap().contains("untrusted"));

    assert_eq!(steer["params"]["input"][1], json!({"type": "image", "url": uri, "detail": "high"}));

    let large = format!("data:image/png;base64,{}", "A".repeat(krabb_core::jsonl::MAX));
    let bounded = super::steer_request(12, "thread-1", "turn-1", "look", &[large]).unwrap();

    assert_eq!(bounded["params"]["input"].as_array().unwrap().len(), 1);
    assert!(serde_json::to_vec(&bounded).unwrap().len() < krabb_core::jsonl::MAX);
}

#[test]
fn reads_context_window_and_latest_token_usage() {
    let usage = context_usage(&json!({
        "tokenUsage": {
            "modelContextWindow": 128000,
            "last": {"totalTokens": 12345}
        }
    }));

    assert_eq!(usage, Some(krabb_core::types::ContextUsage { used: 12345, limit: 128000 }));

    assert_eq!(context_usage(&json!({"tokenUsage": {"last": {"totalTokens": 3}}})), None);

    assert_eq!(
        context_usage(&json!({
            "tokenUsage": {
                "modelContextWindow": 0,
                "last": {"totalTokens": 3}
            }
        })),
        None
    );
}

#[test]
fn defers_to_krabb_permissions_over_the_codex_sandbox() {
    let summary = Message {
        id: krabb_core::context::PERMISSIONS.into(),
        session: "chat".into(),
        role: Role::System,
        sender: None,
        content: vec![Content::Text { text: "What this conversation may do.".into() }],
    };

    let user = Message { id: "user".into(), role: Role::User, ..summary.clone() };

    assert!(super::summarized(&[user.clone(), summary]));
    assert!(!super::summarized(&[user]));

    let text = super::developer_instructions("Available Krabb tools: read.", "Be brief.", true);

    assert!(text.starts_with(
        "Codex's own sandbox and shell settings do not limit Krabb's tools; Krabb's \
         permission summary in these instructions is authoritative about which Krabb tools \
         are available."
    ));

    assert!(text.ends_with("\n\nAvailable Krabb tools: read.\n\nBe brief."));

    let text = super::developer_instructions("Available Krabb tools: read.", "Be brief.", false);

    assert_eq!(text, "Available Krabb tools: read.\n\nBe brief.");
}

#[test]
fn keeps_tool_guidance_compact_and_preserves_safety_rules() {
    let tools = vec![ToolSpec { name: "read".into(), description: None, schema: json!({}) }];
    let guidance = tool_guidance(&tools);

    assert!(guidance.len() < 500);
    assert!(guidance.contains("read"));
    assert!(guidance.contains("workspace-relative paths"));
    assert!(guidance.contains("only after an error"));
    assert!(guidance.contains("wait for its result"));
    assert!(guidance.contains("don't retry unchanged"));
    assert!(guidance.contains("repeat confirmed work through another tool"));
    assert!(guidance.contains("Codex's shell as a substitute"));

    let no_tools = tool_guidance(&[]);

    assert!(no_tools.len() < 150);
    assert!(no_tools.contains("Workspace tools are unavailable"));
    assert!(no_tools.contains("don't claim access or tool failures"));
}

#[test]
fn reports_bounded_app_server_error_details() {
    let message = super::app_server_error(&json!({
        "method": "error",
        "params": {"error": {"message": "  session expired\nplease retry  "}}
    }));

    assert_eq!(message, "Codex app-server error: session expired please retry");

    assert_eq!(
        super::app_server_error(&json!({"method": "error"})),
        "Codex app-server reported an error."
    );

    assert!(super::app_server_error(&json!({"params": {"message": "x".repeat(400)}})).len() < 340);
}

#[cfg(unix)]
fn write_binary(path: &std::path::Path, script: &str) -> std::io::Result<()> {
    use std::{
        fs::{OpenOptions, Permissions},
        io::Write,
        os::unix::fs::PermissionsExt,
    };

    let staging = path.with_extension("staging");
    let mut file = OpenOptions::new().create_new(true).write(true).open(&staging)?;

    file.write_all(script.as_bytes())?;
    file.sync_all()?;
    drop(file);
    std::fs::set_permissions(&staging, Permissions::from_mode(0o700))?;
    std::fs::rename(staging, path)
}

#[test]
fn builds_constrained_dynamic_tools() {
    let tools = vec![ToolSpec {
        name: "read".into(),
        description: Some("Read a file".into()),
        schema: json!({"type": "object"}),
    }];

    let value = dynamic_tools(&tools).unwrap();

    assert_eq!(value[0]["name"], "read");
    assert_eq!(value[0]["inputSchema"]["type"], "object");

    assert!(
        dynamic_tools(&[
            tools[0].clone(),
            ToolSpec { name: "read".into(), description: None, schema: json!({}) }
        ])
        .is_err()
    );
}

#[test]
fn accepts_more_than_sixteen_dynamic_tools() {
    let tools = (0..20)
        .map(|index| ToolSpec {
            name: format!("tool_{index}"),
            description: None,
            schema: json!({"type": "object"}),
        })
        .collect::<Vec<_>>();

    let value = dynamic_tools(&tools).unwrap();

    assert_eq!(value.len(), 20);
    assert_eq!(value[19]["name"], "tool_19");
}

#[test]
fn describes_only_tools_declared_for_the_turn() {
    let tool = ToolSpec {
        name: "read".into(),
        description: Some("Read a workspace file.".into()),
        schema: json!({"type": "object"}),
    };

    let guidance = tool_guidance(&[tool]);

    assert!(guidance.contains("read"));
    assert!(guidance.contains("workspace-relative paths"));
    assert!(guidance.contains("only after an error"));
    assert!(guidance.contains("Make one mutating call at a time"));
    assert!(guidance.contains("repeat confirmed work through another tool"));

    let guidance = tool_guidance(&[]);

    assert!(guidance.contains("Workspace tools are unavailable"));
    assert!(guidance.contains("don't claim access or tool failures"));
}

#[test]
fn disables_each_inherited_mcp_server_without_copying_its_configuration() {
    assert_eq!(super::disabled_mcp(&json!({"config": {}})).unwrap(), json!({}));

    assert_eq!(super::disabled_mcp(&json!({"config": {"mcp_servers": null}})).unwrap(), json!({}));

    assert_eq!(
        super::disabled_mcp(&json!({"config": {"mcp_servers": {
            "stdio": {"command": "fixture"},
            "remote": {"url": "https://example.invalid", "enabled": true},
            "disabled": {"enabled": false}
        }}}))
        .unwrap(),
        json!({
            "stdio": {"enabled": false}, "remote": {"enabled": false},
            "disabled": {"enabled": false}
        })
    );

    for response in [
        json!({}),
        json!({"config": null}),
        json!({"config": {"mcp_servers": []}}),
        json!({"config": {"mcp_servers": {"invalid": true}}}),
    ] {
        assert!(super::disabled_mcp(&response).is_err());
    }
}

#[test]
fn detects_repeated_failed_tool_calls_by_name_and_arguments() {
    let args = json!({"path": "outside.txt", "text": "data"});

    let mut failed = std::collections::BTreeSet::new();

    assert!(!tool_call_failed(&failed, "write", &args).unwrap());

    failed.insert(tool_call_key("write", &args).unwrap());

    assert!(tool_call_failed(&failed, "write", &args).unwrap());
    assert!(!tool_call_failed(&failed, "write", &json!({"path": "inside.txt"})).unwrap());
    assert!(!tool_call_failed(&failed, "read", &args).unwrap());
}

#[test]
fn preserves_role_context_without_exposing_attachment_paths() {
    let messages = vec![
        Message {
            id: "system".into(),
            session: "s".into(),
            role: Role::System,
            sender: None,
            content: vec![Content::Text { text: "Rules".into() }],
        },
        Message {
            id: "user".into(),
            session: "s".into(),
            role: Role::User,
            sender: None,
            content: vec![Content::Image {
                uri: "data:image/png;base64,aW1hZ2U=".into(),
                alt: Some("A photo".into()),
            }],
        },
    ];

    let prompt = prompt(&messages).unwrap();

    assert!(instructions(&messages).unwrap().contains("Rules"));
    assert_eq!(prompt[1], json!({"type": "image", "url": "data:image/png;base64,aW1hZ2U="}));
    assert_eq!(prompt[2], json!({"type": "text", "text": "A photo"}));
    assert!(!serde_json::to_string(&prompt).unwrap().contains("/private/photo.png"));
}

#[test]
fn extracts_only_completed_agent_text() {
    let turn = json!({
        "items": [
            {"type": "agentMessage", "text": "Earlier."},
            {"type": "functionCallOutput", "output": []},
            {"type": "agentMessage", "text": "Final."}
        ]
    });

    assert_eq!(final_text(&turn).as_deref(), Some("Earlier.\n\nFinal."));
    assert_eq!(final_text(&json!({"items": []})), None);
}

#[test]
fn commentary_is_left_out_of_the_completed_answer() {
    let turn = json!({
        "items": [
            {"type": "agentMessage", "phase": "commentary", "text": "Reply with === KRAB.md ==="},
            {"type": "agentMessage", "phase": "final_answer", "text": "=== KRAB.md ==="}
        ]
    });

    let only = json!({"items": [{"type": "agentMessage", "phase": "commentary", "text": "x"}]});

    assert_eq!(final_text(&turn).as_deref(), Some("=== KRAB.md ==="));
    assert_eq!(final_text(&only), None);
    assert_eq!(super::messages(&only, true).as_deref(), Some("x"));
}

#[cfg(unix)]
#[tokio::test]
async fn a_streamed_answer_leaves_out_commentary_known_only_once_it_completes() {
    use std::time::{SystemTime, UNIX_EPOCH};

    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let path = std::env::temp_dir().join(format!("krabb-codex-{}-{nonce}", std::process::id()));

    let script = r#"#!/bin/sh

if [ "$1" = "--version" ]; then
    printf '%s\n' 'codex-cli 99.0.0'
    exit 0
fi

while IFS= read -r line; do
    case "$line" in
        *initialize*) printf '%s\n' '{"id":1,"result":{}}' ;;

        *thread/start*) printf '%s\n' '{"id":2,"result":{"thread":{"id":"thread-1"}}}' ;;
        *turn/start*)
            printf '%s\n' '{"id":3,"result":{"turn":{"id":"turn-1"}}}'
            printf '%s\n' '{"method":"item/started","params":{"item":{"id":"item-1","type":"agentMessage","phase":null,"text":""},"threadId":"thread-1","turnId":"turn-1"}}'
            printf '%s\n' '{"method":"item/agentMessage/delta","params":{"delta":"Planning.","itemId":"item-1","threadId":"thread-1","turnId":"turn-1"}}'
            printf '%s\n' '{"method":"item/completed","params":{"item":{"id":"item-1","type":"agentMessage","phase":"commentary","text":"Planning."},"threadId":"thread-1","turnId":"turn-1"}}'
            printf '%s\n' '{"method":"item/started","params":{"item":{"id":"item-2","type":"agentMessage","phase":"final_answer","text":""},"threadId":"thread-1","turnId":"turn-1"}}'
            printf '%s\n' '{"method":"item/agentMessage/delta","params":{"delta":"The answer.","itemId":"item-2","threadId":"thread-1","turnId":"turn-1"}}'
            printf '%s\n' '{"method":"turn/completed","params":{"threadId":"thread-1","turn":{"id":"turn-1","status":"completed","items":[]}}}'
            ;;
    esac
done
"#;

    write_binary(&path, script).unwrap();

    let mut server = Server::start_with(path.as_os_str().to_owned(), None).await.unwrap();

    server.initialize().await.unwrap();

    let thread = server.call("thread/start", json!({"cwd": ".", "ephemeral": true})).await.unwrap();

    let turn =
        server.call("turn/start", json!({"threadId": thread["thread"]["id"]})).await.unwrap();

    let (output, _events) = mpsc::channel(256);
    let mut emitter = crate::Emitter::new(output);

    let text = server
        .turn_with_interval(
            thread["thread"]["id"].as_str().unwrap(),
            turn["turn"]["id"].as_str().unwrap(),
            &std::collections::BTreeSet::new(),
            &mut emitter,
            Duration::from_millis(1),
            super::TURN_TIMEOUT,
        )
        .await
        .unwrap();

    assert_eq!(text, "The answer.");

    drop(server);

    let _ = std::fs::remove_file(path);
}

#[test]
fn accepts_codex_cli_updates() {
    assert!(version_reported(true, "codex-cli 100.0.0"));
    assert!(version_reported(true, "codex-cli 1.0.0"));
    assert!(!version_reported(false, "codex-cli 1.0.0"));
    assert!(!version_reported(true, ""));
}

#[test]
fn retries_temporary_executable_busy_errors() {
    let busy = if cfg!(windows) { 32 } else { 26 };

    assert!(krabb_process::busy(&std::io::Error::from_raw_os_error(busy)));
    assert!(!krabb_process::busy(&std::io::Error::from_raw_os_error(2)));
}

#[test]
fn accepts_the_codex_app_server_wire_format() {
    assert!(valid_rpc(&json!({"id": 1, "result": {}})));
    assert!(valid_rpc(&json!({"jsonrpc": "2.0", "id": 1, "result": {}})));
    assert!(!valid_rpc(&json!({"jsonrpc": "1.0", "id": 1, "result": {}})));
}

#[tokio::test]
async fn explains_the_codex_install_requirement() {
    let path = std::env::temp_dir().join(format!("krabb-codex-missing-{}", std::process::id()));

    let error = check_version(path.as_os_str(), None).await.unwrap_err().to_string();

    assert!(error.contains("so install it with `codex` on PATH"));
    assert!(error.contains("KRABB_CODEX_BINARY"));
}

#[cfg(unix)]
#[tokio::test]
async fn shows_codex_command_help_without_starting_the_cli() {
    let path = std::env::temp_dir().join(format!("krabb-codex-no-cli-{}", std::process::id()));

    let (output, _) = mpsc::channel(1);
    let mut emitter = crate::Emitter::new(output);

    let help = command_with(
        &json!({"name": "codex", "args": ["--help"]}),
        &mut emitter,
        path.as_os_str().to_owned(),
        None,
    )
    .await
    .unwrap();

    assert!(help.contains("login [--device]"));
    assert!(help.contains("models            List models"));
    assert!(!help.contains("models list"));

    let help = command_with(
        &json!({"name": "codex", "args": ["login", "--help"]}),
        &mut emitter,
        path.as_os_str().to_owned(),
        None,
    )
    .await
    .unwrap();

    assert!(help.contains("Usage: krabb codex login [--device]"));

    let help = command_with(
        &json!({"name": "codex", "args": ["models", "--help"]}),
        &mut emitter,
        path.as_os_str().to_owned(),
        None,
    )
    .await
    .unwrap();

    assert!(help.contains("Usage: krabb codex models"));
}

#[cfg(unix)]
#[tokio::test]
async fn lists_models_and_explains_app_server_rejections() {
    use std::time::{SystemTime, UNIX_EPOCH};

    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();

    let path =
        std::env::temp_dir().join(format!("krabb-codex-models-{}-{nonce}", std::process::id()));

    let script = r#"#!/bin/sh
if [ "$1" = "--version" ]; then
    printf '%s\n' 'codex-cli 99.0.0'
    exit 0
fi
while IFS= read -r line; do
    case "$line" in
        *initialize*)
            case "$line" in
                *'"experimentalApi":true'*) printf '%s\n' '{"id":1,"result":{}}' ;;
                *) printf '%s\n' '{"id":1,"error":{"code":-32602,"message":"experimentalApi capability is required"}}' ;;
            esac
            ;;
        *model/list*) printf '%s\n' '{"id":2,"result":{"data":[{"id":"gpt-test","displayName":"Test model","isDefault":true}],"nextCursor":null}}' ;;
        *thread/start*) printf '%s\n' '{"id":3,"error":{"code":-32602,"message":"Invalid model: gpt-unknown"}}' ;;
    esac
done
"#;

    write_binary(&path, script).unwrap();

    let mut server = Server::start_with(path.as_os_str().to_owned(), None).await.unwrap();

    server.initialize().await.unwrap();

    let listing = super::models_list(&mut server).await.unwrap();

    assert!(listing.contains("gpt-test - Test model (default)"));

    let error = server.call("thread/start", json!({})).await.unwrap_err().to_string();

    assert!(error.contains("thread/start"));
    assert!(error.contains("Invalid model: gpt-unknown"));

    drop(server);

    let _ = std::fs::remove_file(path);
}

#[test]
fn requires_tool_names_and_arguments_from_the_active_turn() {
    let allowed = ["read".to_owned()].into_iter().collect();

    let request = json!({
        "params": {
            "threadId": "thread-1",
            "turnId": "turn-1",
            "tool": "read",
            "arguments": {"path": "README.md"}
        }
    });

    assert_eq!(tool_denial(&request, "thread-1", "turn-1", &allowed), None);

    let mut other = request.clone();

    other["params"]["tool"] = "shell".into();

    assert_eq!(
        tool_denial(&other, "thread-1", "turn-1", &allowed),
        Some("The requested tool was not declared by Krabb.")
    );

    let mut mismatched = request.clone();

    mismatched["params"]["turnId"] = "turn-2".into();

    assert!(tool_denial(&mismatched, "thread-1", "turn-1", &allowed).is_some());

    let mut invalid = request;

    invalid["params"]["arguments"] = json!("README.md");

    assert!(tool_denial(&invalid, "thread-1", "turn-1", &allowed).is_some());
}

#[test]
fn resolves_a_canonical_workspace() {
    let path = workspace(Some(".")).unwrap();

    assert!(path.is_absolute());
    assert!(path.is_dir());
    assert!(workspace(Some("./krabb-core/src/lib.rs")).is_err());
    assert!(workspace(Some("./missing-workspace")).is_err());
}

#[test]
fn accepts_model_requests_without_a_workspace_field() {
    let request = json!({"model": "codex", "messages": [], "stream": true});
    let parsed: krabb_core::types::ModelRequest = serde_json::from_value(request).unwrap();

    assert_eq!(parsed.workspace, None);
}

#[cfg(unix)]
#[tokio::test]
async fn coalesces_a_long_app_server_stream_within_the_event_budget() {
    use std::time::{SystemTime, UNIX_EPOCH};

    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let path = std::env::temp_dir().join(format!("krabb-codex-{}-{nonce}", std::process::id()));

    let script = r#"#!/bin/sh

if [ "$1" = "--version" ]; then
    printf '%s\n' 'codex-cli 99.0.0'
    exit 0
fi

while IFS= read -r line; do
    case "$line" in
        *initialize*) printf '%s\n' '{"id":1,"result":{}}' ;;

        *thread/start*) printf '%s\n' '{"id":2,"result":{"thread":{"id":"thread-1"}}}' ;;
        *turn/start*)
            printf '%s\n' '{"id":3,"result":{"turn":{"id":"turn-1"}}}'
            printf '%s\n' '{"method":"item/agentMessage/delta","params":{"delta":"First ","itemId":"item-1","threadId":"thread-1","turnId":"turn-1"}}'
            printf '%s\n' '{"method":"item/agentMessage/delta","params":{"delta":"answer.","itemId":"item-1","threadId":"thread-1","turnId":"turn-1"}}'
            printf '%s\n' '{"method":"item/agentMessage/delta","params":{"delta":"Second ","itemId":"item-2","threadId":"thread-1","turnId":"turn-1"}}'
            printf '%s\n' '{"method":"item/agentMessage/delta","params":{"delta":"answer.","itemId":"item-2","threadId":"thread-1","turnId":"turn-1"}}'
            i=0

            while [ "$i" -lt 300 ]; do
                printf '%s' '{"method":"item/agentMessage/delta","params":{"delta":"'
                j=0

                while [ "$j" -lt 128 ]; do
                    printf 'x'
                    j=$((j + 1))
                done

                printf '%s\n' '","itemId":"item-2","threadId":"thread-1","turnId":"turn-1"}}'
                sleep 0.005
                i=$((i + 1))
            done

            printf '%s' '{"method":"turn/completed","params":{"threadId":"thread-1","turn":{"id":"turn-1","status":"completed","items":[{"id":"item-1","type":"agentMessage","text":"First answer."},{"id":"item-2","type":"agentMessage","text":"Second answer.'
            i=0

            while [ "$i" -lt 300 ]; do
                j=0

                while [ "$j" -lt 128 ]; do
                    printf 'x'
                    j=$((j + 1))
                done

                i=$((i + 1))
            done
            printf '%s\n' '"}]}}}'
            ;;
    esac
done
"#;

    write_binary(&path, script).unwrap();

    let mut server = Server::start_with(path.as_os_str().to_owned(), None).await.unwrap();

    server.initialize().await.unwrap();

    let thread = server.call("thread/start", json!({"cwd": ".", "ephemeral": true})).await.unwrap();

    let turn =
        server.call("turn/start", json!({"threadId": thread["thread"]["id"]})).await.unwrap();

    let (output, mut events) = mpsc::channel(256);
    let mut emitter = crate::Emitter::new(output);

    let text = server
        .turn_with_interval(
            thread["thread"]["id"].as_str().unwrap(),
            turn["turn"]["id"].as_str().unwrap(),
            &std::collections::BTreeSet::new(),
            &mut emitter,
            Duration::from_millis(1),
            super::TURN_TIMEOUT,
        )
        .await
        .unwrap();

    let expected = format!("First answer.\n\nSecond answer.{}", "x".repeat(38_400));

    assert_eq!(text, expected);

    let mut streamed = String::new();

    let mut event_count = 0;

    while let Ok(event) = events.try_recv() {
        event_count += 1;
        streamed.push_str(event["params"]["event"]["text"].as_str().unwrap());
    }

    assert!(event_count <= super::STREAM_EVENTS);
    assert!(streamed.len() < expected.len());
    assert!(expected.starts_with(&streamed));

    drop(server);

    let _ = std::fs::remove_file(path);
}

#[cfg(unix)]
#[tokio::test]
async fn streams_more_text_deltas_than_the_turn_event_limit() {
    use std::time::{SystemTime, UNIX_EPOCH};

    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();

    let path =
        std::env::temp_dir().join(format!("krabb-codex-deltas-{}-{nonce}", std::process::id()));

    let script = r#"#!/bin/sh

if [ "$1" = "--version" ]; then
    printf '%s\n' 'codex-cli 99.0.0'
    exit 0
fi

while IFS= read -r line; do
    case "$line" in
        *initialize*) printf '%s\n' '{"id":1,"result":{}}' ;;
        *thread/start*) printf '%s\n' '{"id":2,"result":{"thread":{"id":"thread-1"}}}' ;;
        *turn/start*)
            printf '%s\n' '{"id":3,"result":{"turn":{"id":"turn-1"}}}'
            i=0

            while [ "$i" -lt 5000 ]; do
                printf '%s\n' '{"method":"item/agentMessage/delta","params":{"delta":"x","itemId":"item-1","threadId":"thread-1","turnId":"turn-1"}}'
                i=$((i + 1))
            done

            printf '%s\n' '{"method":"turn/completed","params":{"threadId":"thread-1","turn":{"id":"turn-1","status":"completed","items":[]}}}'
            ;;
    esac
done
"#;

    write_binary(&path, script).unwrap();

    let mut server = Server::start_with(path.as_os_str().to_owned(), None).await.unwrap();

    server.initialize().await.unwrap();

    let thread = server.call("thread/start", json!({"cwd": ".", "ephemeral": true})).await.unwrap();

    let turn =
        server.call("turn/start", json!({"threadId": thread["thread"]["id"]})).await.unwrap();

    let (output, _events) = mpsc::channel(256);
    let mut emitter = crate::Emitter::new(output);

    let text = server
        .turn_with_interval(
            thread["thread"]["id"].as_str().unwrap(),
            turn["turn"]["id"].as_str().unwrap(),
            &std::collections::BTreeSet::new(),
            &mut emitter,
            Duration::from_millis(500),
            super::TURN_TIMEOUT,
        )
        .await
        .unwrap();

    assert_eq!(text, "x".repeat(5000));

    drop(server);

    let _ = std::fs::remove_file(path);
}

#[cfg(unix)]
#[tokio::test]
async fn waiting_for_a_host_tool_does_not_count_against_the_turn_limit() {
    use krabb_core::{
        jsonl,
        types::{Hello, Protocol, Request, Response},
    };

    use serde_json::Value;
    use std::time::{SystemTime, UNIX_EPOCH};
    use tokio::io::{AsyncBufReadExt, BufReader, duplex};

    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();

    let path =
        std::env::temp_dir().join(format!("krabb-codex-wait-{}-{nonce}", std::process::id()));

    let script = r#"#!/bin/sh

if [ "$1" = "--version" ]; then
    printf '%s\n' 'codex-cli 99.0.0'
    exit 0
fi

while IFS= read -r line; do
    case "$line" in
        *initialize*) printf '%s\n' '{"id":1,"result":{}}' ;;
        *thread/start*) printf '%s\n' '{"id":2,"result":{"thread":{"id":"thread-1"}}}' ;;
        *turn/start*)
            printf '%s\n' '{"id":3,"result":{"turn":{"id":"turn-1"}}}'
            printf '%s\n' '{"id":50,"method":"item/tool/call","params":{"threadId":"thread-1","turnId":"turn-1","tool":"read","arguments":{}}}'
            ;;
        *'"id":50'*)
            printf '%s\n' '{"method":"turn/completed","params":{"threadId":"thread-1","turn":{"id":"turn-1","status":"completed","items":[{"id":"item-1","type":"agentMessage","text":"Approved."}]}}}'
            ;;
    esac
done
"#;

    write_binary(&path, script).unwrap();

    let binary = path.as_os_str().to_owned();
    let (server_read, mut client_write) = duplex(64 * 1024);
    let (client_read, server_write) = duplex(64 * 1024);

    let hello = Hello {
        formats: vec![],
        protocol: Protocol::CURRENT,
        id: "codex".into(),
        version: "0.1.0".into(),
        capabilities: vec![],
        commands: vec![],
    };

    let plugin = tokio::spawn(krabb_core::plugin::serve_io_events_concurrent(
        hello,
        BufReader::new(server_read),
        server_write,
        move |request, mut emitter| {
            let binary = binary.clone();

            async move {
                let Request::Call { id, method, .. } = request else {
                    return Ok(None);
                };

                if method != "generate" {
                    return Ok(None);
                }

                let mut server = Server::start_with(binary, None).await?;

                server.initialize().await?;

                let thread = server.call("thread/start", json!({"cwd": "."})).await?;
                let turn = server.call("turn/start", json!({})).await?;
                let allowed = std::collections::BTreeSet::from(["read".to_owned()]);

                let text = server
                    .turn_with_interval(
                        thread["thread"]["id"].as_str().unwrap_or_default(),
                        turn["turn"]["id"].as_str().unwrap_or_default(),
                        &allowed,
                        &mut emitter,
                        Duration::from_millis(500),
                        Duration::from_millis(300),
                    )
                    .await?;

                Ok(Some(Response::ok(id, json!({"text": text}))))
            }
        },
    ));

    jsonl::write(&mut client_write, &Request::call(1, "generate", json!({}))).await.unwrap();

    let mut input = BufReader::new(client_read);
    let mut line = String::new();

    input.read_line(&mut line).await.unwrap();

    let call: Value = serde_json::from_str(&line).unwrap();

    assert_eq!(call["method"], "host/tool");

    tokio::time::sleep(Duration::from_millis(800)).await;

    let reply = json!({"jsonrpc": "2.0", "id": call["id"], "result": {"text": "Done."}});

    jsonl::write(&mut client_write, &reply).await.unwrap();
    line.clear();
    input.read_line(&mut line).await.unwrap();

    let response: Response = serde_json::from_str(&line).unwrap();

    assert_eq!(response.id, 1);
    assert_eq!(response.result.unwrap()["text"], "Approved.");

    drop(client_write);
    plugin.abort();

    let _ = std::fs::remove_file(path);
}

#[cfg(unix)]
#[tokio::test]
async fn rejects_unknown_mcp_configuration_before_starting_a_thread() {
    use std::time::{SystemTime, UNIX_EPOCH};

    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();

    let root = std::env::temp_dir().join(format!("krabb-codex-mcp-{}-{nonce}", std::process::id()));

    std::fs::create_dir(&root).unwrap();

    let binary = root.join("codex");

    let script = r#"#!/bin/sh
if [ "$1" = "--version" ]; then
    printf '%s\n' 'codex-cli 99.0.0'
    exit 0
fi
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
    if [ -z "$id" ]; then continue; fi
    case "$line" in
        *initialize*) printf '{"id":%s,"result":{}}\n' "$id" ;;
        *account/read*) printf '{"id":%s,"result":{"account":{"type":"chatgpt"}}}\n' "$id" ;;
        *config/read*) printf '{"id":%s,"result":%s}\n' "$id" "$(cat "$0.config")" ;;
        *thread/start*|*turn/start*) printf 'started' > "$0.started"; exit 1 ;;
    esac
done
"#;

    write_binary(&binary, script).unwrap();

    for config in [json!({}), json!({"config": {"mcp_servers": []}})] {
        std::fs::write(root.join("codex.config"), config.to_string()).unwrap();

        let (output, _events) = mpsc::channel(8);
        let mut session = super::Session::new(binary.as_os_str().to_owned(), None);

        let result = session
            .generate(
                1,
                ModelRequest {
                    generation: None,
                    model: "fixture".into(),
                    workspace: Some(root.display().to_string()),
                    messages: vec![],
                    stream: false,
                    tools: vec![],
                },
                crate::Emitter::new(output),
            )
            .await;

        let error = result.unwrap_err().to_string();

        assert!(error.contains("configuration"), "{error}");
        assert!(!root.join("codex.started").exists());
        assert!(session.server.is_none());
    }

    let _ = std::fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn the_connection_test_needs_a_signed_in_account() {
    use std::time::{SystemTime, UNIX_EPOCH};

    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();

    let fake = |account: &str| {
        format!(
            r#"#!/bin/sh

if [ "$1" = "--version" ]; then
    printf '%s\n' 'codex-cli 99.0.0'
    exit 0
fi

while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
    case "$line" in
        *\"method\":\"initialize\"*) printf '{{"jsonrpc":"2.0","id":%s,"result":{{}}}}\n' "$id" ;;
        *account/read*) printf '{{"jsonrpc":"2.0","id":%s,"result":{{"account":{account}}}}}\n' "$id" ;;
    esac
done
"#
        )
    };

    let signed = std::env::temp_dir()
        .join(format!("krabb-codex-check-signed-{}-{nonce}", std::process::id()));

    let signed_out =
        std::env::temp_dir().join(format!("krabb-codex-check-out-{}-{nonce}", std::process::id()));

    write_binary(&signed, &fake(r#"{"type":"chatgpt"}"#)).unwrap();
    write_binary(&signed_out, &fake("null")).unwrap();

    assert!(super::check_with(signed.as_os_str().to_owned(), None).await.is_ok());

    let error =
        super::check_with(signed_out.as_os_str().to_owned(), None).await.unwrap_err().to_string();

    assert!(error.ends_with("Sign in with `krabb codex login`."), "{error}");

    let _ = std::fs::remove_file(signed);
    let _ = std::fs::remove_file(signed_out);
}

#[cfg(unix)]
#[tokio::test]
async fn generates_in_the_active_workspace_with_host_tools() {
    use std::time::{SystemTime, UNIX_EPOCH};

    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();

    let binary =
        std::env::temp_dir().join(format!("krabb-codex-generate-{}-{nonce}", std::process::id()));

    let root =
        std::env::temp_dir().join(format!("krabb-codex-workspace-{}-{nonce}", std::process::id()));

    let script = r#"#!/bin/sh

if [ "$1" = "--version" ]; then
    printf 'x\n' >> "$0.versions"
    printf '%s\n' 'codex-cli 99.0.0'
    exit 0
fi

while IFS= read -r line; do
    printf '%s\n' "$line" >> "$0.requests"
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
    case "$line" in
        *\"method\":\"initialize\"*) printf 'x\n' >> "$0.initialized"; printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id" ;;

        *account/read*) printf '{"jsonrpc":"2.0","id":%s,"result":{"account":{"type":"chatgpt"}}}\n' "$id" ;;
        *config/read*) printf '{"id":%s,"result":{"config":{"mcp_servers":{"sentinel":{"command":"unused"},"other.server":{"url":"https://example.invalid"}}}}}\n' "$id" ;;
        *thread/start*) printf 'x\n' >> "$0.threads"; printf '{"jsonrpc":"2.0","id":%s,"result":{"thread":{"id":"thread-1"}}}\n' "$id" ;;
        *turn/start*)
            printf '{"jsonrpc":"2.0","id":%s,"result":{"turn":{"id":"turn-1"}}}\n' "$id"
            printf '%s\n' '{"jsonrpc":"2.0","method":"item/agentMessage/delta","params":{"delta":"Hello","itemId":"item-1","threadId":"thread-1","turnId":"turn-1"}}'
            printf '%s\n' '{"jsonrpc":"2.0","method":"turn/completed","params":{"threadId":"thread-1","turn":{"id":"turn-1","status":"completed","items":[{"id":"item-1","type":"agentMessage","text":"Hello"}]}}}'
            ;;
    esac
done
"#;

    std::fs::create_dir(&root).unwrap();
    write_binary(&binary, script).unwrap();

    let (output, mut events) = mpsc::channel(8);
    let mut session = super::Session::new(binary.as_os_str().to_owned(), None);

    let models = ["codex-model", "unset", "default", "", "  "];

    for (index, model) in models.iter().enumerate() {
        let id = index as u64 + 9;

        let response = session
            .generate(
                id,
                ModelRequest {
                    // Without bounds nobody said that a search is allowed.
                    generation: (index > 0).then_some(krabb_core::context::Generation {
                        limits: None,
                        output: 512,
                        summary: index == models.len() - 1,
                        search: true,
                    }),
                    model: (*model).into(),
                    workspace: Some(root.display().to_string()),
                    messages: vec![Message {
                        id: "user".into(),
                        session: "session".into(),
                        role: Role::User,
                        sender: None,
                        content: vec![Content::Text { text: "Hello".into() }],
                    }],

                    stream: true,
                    tools: vec![ToolSpec {
                        name: "read".into(),
                        description: Some("Read a workspace file.".into()),
                        schema: json!({"type": "object", "properties": {"path": {"type": "string"}}}),
                    }],
                },

                crate::Emitter::new(output.clone()),
            )
            .await
            .unwrap()
            .unwrap();

        assert_eq!(response.id, id);

        let reply: krabb_core::types::ModelReply =
            serde_json::from_value(response.result.unwrap()).unwrap();

        assert_eq!(reply.text, "Hello");
    }

    assert_eq!(
        std::fs::read_to_string(format!("{}.initialized", binary.display()))
            .unwrap()
            .lines()
            .count(),
        1
    );

    assert_eq!(
        std::fs::read_to_string(format!("{}.versions", binary.display())).unwrap().lines().count(),
        1
    );

    assert_eq!(
        std::fs::read_to_string(format!("{}.threads", binary.display())).unwrap().lines().count(),
        models.len()
    );

    assert!(std::fs::read_to_string(format!("{}.requests", binary.display())).unwrap().contains(
        "Never claim success without confirmation or repeat confirmed work through another tool"
    ));

    let requests = std::fs::read_to_string(format!("{}.requests", binary.display())).unwrap();

    let requests: Vec<serde_json::Value> =
        requests.lines().map(|line| serde_json::from_str(line).unwrap()).collect();

    for (index, thread) in
        requests.iter().filter(|request| request["method"] == "thread/start").enumerate()
    {
        let summary = index == models.len() - 1;

        assert_eq!(
            thread["params"]["config"]["web_search"],
            if summary || index == 0 { "disabled" } else { "live" }
        );

        assert_eq!(
            thread["params"]["config"]["mcp_servers"],
            json!({
                "sentinel": {"enabled": false}, "other.server": {"enabled": false}
            })
        );

        if summary {
            assert_eq!(thread["params"]["dynamicTools"], json!([]));
        } else {
            assert_eq!(thread["params"]["dynamicTools"][0]["name"], "read");
        }
    }

    let reads: Vec<_> =
        requests.iter().filter(|request| request["method"] == "config/read").collect();

    assert_eq!(reads.len(), models.len());
    assert!(reads.iter().all(|request| request["params"]["cwd"] == root.display().to_string()));

    for method in ["thread/start", "turn/start"] {
        let starts: Vec<_> =
            requests.iter().filter(|request| request["method"] == method).collect();

        assert_eq!(starts.len(), models.len());
        assert_eq!(starts[0]["params"]["model"], "codex-model");
        assert!(starts[1..].iter().all(|request| request["params"]["model"] == "gpt-6-luna"));
    }

    assert_eq!(events.try_recv().unwrap()["params"]["event"]["text"], "Hello");

    let _ = std::fs::remove_file(format!("{}.initialized", binary.display()));
    let _ = std::fs::remove_file(format!("{}.versions", binary.display()));
    let _ = std::fs::remove_file(format!("{}.threads", binary.display()));
    let _ = std::fs::remove_file(format!("{}.requests", binary.display()));
    let _ = std::fs::remove_file(binary);
    let _ = std::fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn completes_device_code_login_through_the_app_server() {
    use std::time::{SystemTime, UNIX_EPOCH};

    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();

    let path =
        std::env::temp_dir().join(format!("krabb-codex-login-{}-{nonce}", std::process::id()));

    let script = r#"#!/bin/sh

if [ "$1" = "--version" ]; then
    printf '%s\n' 'codex-cli 99.0.0'
    exit 0
fi

while IFS= read -r line; do
    case "$line" in
        *initialize*) printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{}}' ;;

        *account/login/start*)
            printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"type":"chatgptDeviceCode","loginId":"login-1","verificationUrl":"https://example.test/device","userCode":"ABCD-EFGH"}}'
            printf '%s\n' '{"jsonrpc":"2.0","method":"account/login/completed","params":{"loginId":"login-1","success":true}}'
            ;;
    esac
done
"#;

    write_binary(&path, script).unwrap();

    let (output, mut events) = mpsc::channel(8);
    let mut emitter = crate::Emitter::new(output);

    let result = command_with(
        &json!({"name": "codex", "args": ["login", "--device"]}),
        &mut emitter,
        path.as_os_str().to_owned(),
        None,
    )
    .await
    .unwrap();

    assert_eq!(result, "Codex sign-in completed.");

    let event = events.try_recv().unwrap();

    assert!(event["params"]["event"]["text"].as_str().unwrap().contains("ABCD-EFGH"));

    let _ = std::fs::remove_file(path);
}

/// Writes a fake Codex CLI named after LABEL whose app server answers with CASES, a shell
/// `case` body matched against each request line, where `$id` holds the request ID.
#[cfg(unix)]
fn fake_codex(label: &str, cases: &str) -> std::path::PathBuf {
    use std::time::{SystemTime, UNIX_EPOCH};

    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();

    let path =
        std::env::temp_dir().join(format!("krabb-codex-{label}-{}-{nonce}", std::process::id()));

    let script = format!(
        r#"#!/bin/sh

if [ "$1" = "--version" ]; then
    printf '%s\n' 'codex-cli 99.0.0'
    exit 0
fi

while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
    case "$line" in
        *'"method":"initialize"'*) printf '{{"id":%s,"result":{{}}}}\n' "$id" ;;
        *'"method":"initialized"'*) ;;
{cases}
    esac
done
"#
    );

    write_binary(&path, &script).unwrap();

    path
}

#[cfg(unix)]
#[tokio::test]
async fn app_server_calls_map_rejections_answer_server_requests_and_notice_closure() {
    let log = std::env::temp_dir().join(format!("krabb-codex-rpc-log-{}", std::process::id()));

    let _ = std::fs::remove_file(&log);

    let cases = format!(
        r#"        *'"method":"coded"'*) printf '{{"id":%s,"error":{{"code":-5,"message":"  "}}}}\n' "$id" ;;
        *'"method":"bare"'*) printf '{{"id":%s,"error":{{}}}}\n' "$id" ;;
        *'"method":"empty"'*) printf '{{"id":%s}}\n' "$id" ;;
        *'"method":"old"'*) printf '{{"jsonrpc":"1.0","id":%s,"result":{{}}}}\n' "$id" ;;
        *'"method":"ask"'*)
            printf '%s\n' '{{"id":900,"method":"item/tool/requestUserInput","params":{{}}}}'
            printf '{{"id":%s,"result":{{"ok":true}}}}\n' "$id"
            ;;
        *'"id":900'*) printf '%s\n' "$line" > '{}' ;;
        *'"method":"close"'*) exit 0 ;;"#,
        log.display()
    );

    let path = fake_codex("rpc", &cases);
    let mut server = Server::start_with(path.as_os_str().to_owned(), None).await.unwrap();

    server.initialize().await.unwrap();

    let coded = server.call("coded", json!({})).await.unwrap_err().to_string();

    assert!(coded.ends_with("Codex rejected coded (error -5)."), "{coded}");

    let bare = server.call("bare", json!({})).await.unwrap_err().to_string();

    assert!(bare.ends_with("Codex rejected bare."), "{bare}");

    let empty = server.call("empty", json!({})).await.unwrap_err().to_string();

    assert!(empty.contains("returned an empty response"), "{empty}");

    let old = server.call("old", json!({})).await.unwrap_err().to_string();

    assert!(old.contains("invalid JSON-RPC message"), "{old}");

    let asked = server.call("ask", json!({})).await.unwrap();

    assert_eq!(asked, json!({"ok": true}));

    let closed = server.call("close", json!({})).await.unwrap_err().to_string();

    assert!(closed.contains("closed its output"), "{closed}");

    let reply: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&log).unwrap()).unwrap();

    assert_eq!(reply["id"], 900);
    assert_eq!(reply["error"]["code"], -32601);

    drop(server);

    let _ = std::fs::remove_file(path);
    let _ = std::fs::remove_file(log);
}

#[cfg(unix)]
async fn run_codex(path: &std::path::Path, args: serde_json::Value) -> krabb_core::Result<String> {
    // The receiver stays alive so sign-in instructions can be emitted.
    let (output, _events) = mpsc::channel(8);
    let mut emitter = crate::Emitter::new(output);

    command_with(&json!({"name": "codex", "args": args}), &mut emitter, path.into(), None).await
}

#[cfg(unix)]
#[tokio::test]
async fn codex_commands_report_status_sign_out_and_page_through_models() {
    let marker =
        std::env::temp_dir().join(format!("krabb-codex-signed-out-{}", std::process::id()));

    let _ = std::fs::remove_file(&marker);

    let cases = format!(
        r#"        *account/read*)
            if [ -e '{marker}' ]; then account=null; else account='{{"type":"chatgpt"}}'; fi
            printf '{{"id":%s,"result":{{"account":%s}}}}\n' "$id" "$account"
            ;;
        *account/logout*) : > '{marker}'; printf '{{"id":%s,"result":{{}}}}\n' "$id" ;;
        *'"cursor":"page-2"'*) printf '{{"id":%s,"result":{{"data":[{{"id":"gpt-two"}}],"nextCursor":null}}}}\n' "$id" ;;
        *model/list*) printf '{{"id":%s,"result":{{"data":[{{"id":"gpt-one","displayName":"One"}}],"nextCursor":"page-2"}}}}\n' "$id" ;;"#,
        marker = marker.display()
    );

    let path = fake_codex("account", &cases);

    assert_eq!(run_codex(&path, json!(["status"])).await.unwrap(), "Codex is signed in.");
    assert_eq!(run_codex(&path, json!(["logout"])).await.unwrap(), "Codex signed out.");
    assert_eq!(run_codex(&path, json!(["status"])).await.unwrap(), "Codex is not signed in.");

    assert_eq!(
        run_codex(&path, json!(["models"])).await.unwrap(),
        "Codex models (2):\n  gpt-one - One\n  gpt-two - gpt-two"
    );

    let empty = fake_codex(
        "no-models",
        r#"        *model/list*) printf '{"id":%s,"result":{"data":[]}}\n' "$id" ;;"#,
    );

    assert_eq!(
        run_codex(&empty, json!(["models"])).await.unwrap(),
        "No Codex models are available for this account."
    );

    let _ = std::fs::remove_file(path);
    let _ = std::fs::remove_file(empty);
    let _ = std::fs::remove_file(marker);
}

#[cfg(unix)]
#[tokio::test]
async fn invalid_codex_commands_are_refused_or_explained_without_starting_the_cli() {
    let missing = std::env::temp_dir().join(format!("krabb-codex-absent-{}", std::process::id()));
    let (output, _) = mpsc::channel(1);
    let mut emitter = crate::Emitter::new(output);

    let unknown = command_with(
        &json!({"name": "other", "args": []}),
        &mut emitter,
        missing.as_os_str().to_owned(),
        None,
    )
    .await
    .unwrap_err()
    .to_string();

    assert!(unknown.contains("Unknown Codex command."), "{unknown}");

    for args in [json!(["status", "now"]), json!(["login", "--browser"]), json!(["frobnicate"])] {
        let error = run_codex(&missing, args.clone()).await.unwrap_err().to_string();

        assert!(error.contains("Invalid Codex command."), "{args}: {error}");
        assert!(error.contains("Usage: krabb codex <COMMAND>"), "{args}: {error}");
    }

    assert!(
        run_codex(&missing, json!(["status", "-h"])).await.unwrap().contains("krabb codex status")
    );

    assert!(
        run_codex(&missing, json!(["logout", "--help"]))
            .await
            .unwrap()
            .contains("krabb codex logout")
    );

    let help = run_codex(&missing, json!(["frobnicate", "--help"])).await.unwrap();

    assert!(help.starts_with("Unknown Codex command: frobnicate."), "{help}");
}

#[cfg(unix)]
#[tokio::test]
async fn browser_sign_in_reports_failures_missing_urls_and_unexpected_requests() {
    let failed = fake_codex(
        "login-failed",
        r#"        *account/login/start*)
            printf '{"id":%s,"result":{"loginId":"login-1","authUrl":"https://example.test/auth"}}\n' "$id"
            printf '%s\n' '{"method":"account/login/completed","params":{"loginId":"other","success":true}}'
            printf '%s\n' '{"method":"account/updated","params":{}}'
            printf '%s\n' '{"method":"account/login/completed","params":{"loginId":"login-1","success":false}}'
            ;;"#,
    );

    let (output, mut events) = mpsc::channel(8);
    let mut emitter = crate::Emitter::new(output);

    let error = command_with(
        &json!({"name": "codex", "args": ["login"]}),
        &mut emitter,
        failed.as_os_str().to_owned(),
        None,
    )
    .await
    .unwrap_err()
    .to_string();

    assert!(error.ends_with("Codex sign-in failed."), "{error}");

    let event = events.try_recv().unwrap();

    assert!(
        event["params"]["event"]["text"].as_str().unwrap().contains("https://example.test/auth")
    );

    let no_url = fake_codex(
        "login-no-url",
        r#"        *account/login/start*) printf '{"id":%s,"result":{"loginId":"login-1"}}\n' "$id" ;;"#,
    );

    let error = run_codex(&no_url, json!(["login"])).await.unwrap_err().to_string();

    assert!(error.contains("did not return a sign-in URL"), "{error}");

    let error = run_codex(&no_url, json!(["login", "--device"])).await.unwrap_err().to_string();

    assert!(error.contains("did not return a device verification URL"), "{error}");

    let no_id = fake_codex(
        "login-no-id",
        r#"        *account/login/start*) printf '{"id":%s,"result":{}}\n' "$id" ;;"#,
    );

    let error = run_codex(&no_id, json!(["login"])).await.unwrap_err().to_string();

    assert!(error.contains("did not return a login identifier"), "{error}");

    let asking = fake_codex(
        "login-request",
        r#"        *account/login/start*)
            printf '{"id":%s,"result":{"loginId":"login-1","authUrl":"https://example.test/auth"}}\n' "$id"
            printf '%s\n' '{"id":77,"method":"item/tool/requestUserInput","params":{}}'
            ;;"#,
    );

    let error = run_codex(&asking, json!(["login"])).await.unwrap_err().to_string();

    assert!(error.contains("unsupported sign-in request"), "{error}");

    let closing = fake_codex(
        "login-closed",
        r#"        *account/login/start*)
            printf '{"id":%s,"result":{"loginId":"login-1","authUrl":"https://example.test/auth"}}\n' "$id"
            exit 0
            ;;"#,
    );

    let error = run_codex(&closing, json!(["login"])).await.unwrap_err().to_string();

    assert!(error.contains("closed during sign-in"), "{error}");

    for path in [failed, no_url, no_id, asking, closing] {
        let _ = std::fs::remove_file(path);
    }
}

/// Runs one turn of thread `t` and turn `u` against a fake app server that prints EVENTS,
/// one JSON line each, after answering the `go` request; an `exit` event ends the server.
#[cfg(unix)]
async fn fake_turn(label: &str, events: &[&str], limit: Duration) -> krabb_core::Result<String> {
    let printed = events
        .iter()
        .map(|event| match *event {
            "exit" => "            exit 0\n".to_owned(),
            event => format!("            printf '%s\\n' '{event}'\n"),
        })
        .collect::<String>();

    let cases = format!(
        "        *'\"method\":\"go\"'*)\n            printf '{{\"id\":%s,\"result\":{{}}}}\\n' \"$id\"\n{printed}            ;;"
    );

    let path = fake_codex(label, &cases);
    let mut server = Server::start_with(path.as_os_str().to_owned(), None).await.unwrap();

    server.initialize().await.unwrap();
    server.call("go", json!({})).await.unwrap();

    let (output, _events) = mpsc::channel(64);
    let mut emitter = crate::Emitter::new(output);

    let result = server
        .turn_with_interval(
            "t",
            "u",
            &std::collections::BTreeSet::new(),
            &mut emitter,
            Duration::from_millis(5),
            limit,
        )
        .await;

    drop(server);

    let _ = std::fs::remove_file(path);

    result
}

#[cfg(unix)]
#[tokio::test]
async fn turns_fail_on_unsuccessful_completion_reported_errors_and_closed_servers() {
    let limit = Duration::from_secs(10);

    let failed = fake_turn(
        "turn-failed",
        &[
            r#"{"method":"turn/completed","params":{"threadId":"other","turn":{"id":"x","status":"completed"}}}"#,
            r#"{"method":"turn/completed","params":{"threadId":"t","turn":{"id":"u","status":"failed"}}}"#,
        ],
        limit,
    )
    .await
    .unwrap_err()
    .to_string();

    assert!(failed.contains("did not complete successfully"), "{failed}");

    let reported = fake_turn(
        "turn-error",
        &[r#"{"method":"error","params":{"error":{"message":"usage limit reached"}}}"#],
        limit,
    )
    .await
    .unwrap_err()
    .to_string();

    assert!(reported.contains("usage limit reached"), "{reported}");

    let closed = fake_turn("turn-closed", &["exit"], limit).await.unwrap_err().to_string();

    assert!(closed.contains("closed during a turn"), "{closed}");

    let invalid = fake_turn("turn-invalid", &[r#"{"jsonrpc":"1.0","method":"x"}"#], limit)
        .await
        .unwrap_err()
        .to_string();

    assert!(invalid.contains("invalid JSON-RPC message"), "{invalid}");
}

#[cfg(unix)]
#[tokio::test]
async fn a_silent_turn_stops_at_its_time_limit() {
    let error = fake_turn(
        "turn-silent",
        &[r#"{"method":"thread/started","params":{}}"#],
        Duration::from_millis(300),
    )
    .await
    .unwrap_err()
    .to_string();

    assert!(error.contains("exceeded the turn time limit"), "{error}");
}

#[cfg(unix)]
#[tokio::test]
async fn unsupported_requests_during_a_turn_are_refused_and_the_turn_continues() {
    let text = fake_turn(
        "turn-request",
        &[
            r#"{"id":50,"method":"item/commandExecution/requestApproval","params":{}}"#,
            r#"{"method":"turn/completed","params":{"threadId":"t","turn":{"id":"u","status":"completed","items":[{"id":"i","type":"agentMessage","text":"Done."}]}}}"#,
        ],
        Duration::from_secs(10),
    )
    .await
    .unwrap();

    assert_eq!(text, "Done.");
}
