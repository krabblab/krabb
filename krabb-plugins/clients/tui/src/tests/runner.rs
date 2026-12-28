use super::*;

#[test]
fn final_reply_keeps_answers_after_a_different_progress_prefix() {
    assert_eq!(super::final_reply_suffix("Hello", "Hello world"), " world");
    assert_eq!(super::final_reply_suffix("Hello world", "Hello world"), "");

    assert_eq!(
        super::final_reply_suffix("Hello", "A duplicated final reply"),
        "\n\nA duplicated final reply"
    );

    assert_eq!(super::final_reply_suffix("", "Non-streamed reply"), "Non-streamed reply");

    let clipped = format!("Hello…{}", krabb_core::types::CLIP_NOTICE);

    assert_eq!(super::final_reply_suffix("Hello world", &clipped), krabb_core::types::CLIP_NOTICE);
}

#[test]
fn tui_advertises_only_read_only_workspace_tools() {
    let names = super::read_only_tools().into_iter().map(|tool| tool.name).collect::<Vec<_>>();

    assert_eq!(names, ["file_read", "file_list", "file_search", "web_fetch"]);
}

#[test]
fn workspace_defaults_to_the_home_workspace_and_honors_session_selection() {
    assert_eq!(
        super::workspace_root("/tmp/krabb-home", None),
        super::PathBuf::from("/tmp/krabb-home/workspace")
    );

    assert_eq!(
        super::workspace_root("/tmp/krabb-home", Some("/work/project")),
        super::PathBuf::from("/work/project")
    );
}

#[test]
fn relative_workspace_paths_resolve_against_the_tui_launch_directory() {
    let root = std::env::temp_dir().join(format!("krabb-tui-workspace-{}", std::process::id()));
    let project = root.join("project");

    std::fs::create_dir_all(&project).unwrap();

    assert_eq!(
        super::resolve_workspace_at(".", &project).unwrap(),
        Some(project.canonicalize().unwrap().to_string_lossy().into_owned())
    );

    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn tui_refuses_mutating_tool_calls_even_without_a_tool_process() {
    let response = super::serve_read_only_tool(
        std::sync::Arc::new(tokio::sync::Mutex::new(None)),
        krabb_core::types::Request::call(
            1,
            "host/tool",
            serde_json::json!({"name": "file_write", "args": {"path": "file", "text": "x"}}),
        ),
        None,
    )
    .await
    .unwrap();

    assert!(response.error.unwrap().message.contains("Only read-only tools"));
}

#[cfg(unix)]
#[tokio::test]
async fn tui_routes_read_only_tool_calls_to_the_installed_tools_plugin() {
    let script = concat!(
        "while IFS= read -r line; do\n",
        "id=$(printf '%s' \"$line\" | sed -n 's/.*\"id\":\\([0-9][0-9]*\\).*/\\1/p')\n",
        "case \"$line\" in\n",
        "*'\"method\":\"hello\"'*) printf '%s\\n' ",
        "'{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocol\":{\"major\":0,\"minor\":1},\"id\":\"tools\",\"version\":\"0.1.0\",\"capabilities\":[\"tool\"]}}' ;;\n",
        "*'\"method\":\"file_list\"'*) printf '{\"jsonrpc\":\"2.0\",\"id\":%s,\"result\":{\"items\":[\"Cargo.toml\",\"src\"]}}\\n' \"$id\" ;;\n",
        "*'\"method\":\"web_fetch\"'*) printf '{\"jsonrpc\":\"2.0\",\"id\":%s,\"result\":{\"status\":200,\"content_type\":\"text/plain\",\"text\":\"Fetched text\",\"truncated\":true}}\\n' \"$id\" ;;\n",
        "*'\"method\":\"shutdown\"'*) printf '{\"jsonrpc\":\"2.0\",\"id\":%s,\"result\":{\"ok\":true}}\\n' \"$id\"; exit 0 ;;\n",
        "esac\n",
        "done\n",
    );

    let process = krabb_core::plugin::Process::start_with("sh", ["-c", script]).await.unwrap();

    let tools = std::sync::Arc::new(tokio::sync::Mutex::new(Some(super::ToolsProcess { process })));

    let response = super::serve_read_only_tool(
        std::sync::Arc::clone(&tools),
        krabb_core::types::Request::call(
            7,
            "host/tool",
            json!({"name": "file_list", "args": {"path": "."}}),
        ),
        Some("/workspace/project".into()),
    )
    .await
    .unwrap();

    assert_eq!(response.result.unwrap()["text"], "Cargo.toml\nsrc");

    let response = super::serve_read_only_tool(
        std::sync::Arc::clone(&tools),
        krabb_core::types::Request::call(
            8,
            "host/tool",
            json!({"name": "web_fetch", "args": {"url": "https://example.com"}}),
        ),
        None,
    )
    .await
    .unwrap();

    assert_eq!(
        response.result.unwrap()["text"],
        "HTTP 200 (text/plain)\nFetched text\n[response truncated at the text limit]"
    );

    if let Some(tools) = tools.lock().await.take() {
        tools.process.stop().await.unwrap();
    }
}

#[cfg(unix)]
#[tokio::test]
async fn model_turn_uses_workspace_tools_without_repeating_the_final_reply() {
    use std::{fs, os::unix::fs::PermissionsExt, time::SystemTime};
    use tokio::io::duplex;

    let nonce = SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().join(format!("krabb-tui-tools-{nonce}"));
    let codex = root.join("plugins/codex/bin/krabb-plugin-codex");
    let tools = root.join("plugins/tools/bin/krabb-plugin-tools");

    fs::create_dir_all(codex.parent().unwrap()).unwrap();
    fs::create_dir_all(tools.parent().unwrap()).unwrap();

    let codex_script = r#"#!/bin/sh
while IFS= read -r line; do
    request_id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
    case "$line" in
        *'"method":"hello"'*)
            printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"codex","version":"0.1.0","capabilities":["model"]}}'
            ;;
        *'"method":"generate"'*)
            printf '%s\n' '{"jsonrpc":"2.0","id":71,"method":"host/tool","params":{"name":"file_list","args":{"path":"."}}}'
            IFS= read -r tool_reply
            case "$tool_reply" in *Cargo.toml*src*) ;; *) exit 42 ;; esac
            printf '%s\n' '{"jsonrpc":"2.0","method":"event","params":{"event":{"kind":"text","text":"Directory entries: Cargo.toml, src."}}}'
            printf '{"jsonrpc":"2.0","id":%s,"result":{"text":"Cargo.toml, src.","stop":"stop","events":[]}}\n' "$request_id"
            ;;
        *'"method":"shutdown"'*)
            printf '{"jsonrpc":"2.0","id":%s,"result":{"ok":true}}\n' "$request_id"
            exit 0
            ;;
    esac
done
"#;

    let tools_script = r#"#!/bin/sh
while IFS= read -r line; do
    request_id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
    case "$line" in
        *'"method":"hello"'*)
            printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"tools","version":"0.1.0","capabilities":["tool"]}}'
            ;;
        *'"method":"file_list"'*)
            printf '{"jsonrpc":"2.0","id":%s,"result":{"items":["Cargo.toml","src"]}}\n' "$request_id"
            ;;
        *'"method":"shutdown"'*)
            printf '{"jsonrpc":"2.0","id":%s,"result":{"ok":true}}\n' "$request_id"
            exit 0
            ;;
    esac
done
"#;

    fs::write(&codex, codex_script).unwrap();
    fs::write(&tools, tools_script).unwrap();
    fs::set_permissions(&codex, fs::Permissions::from_mode(0o700)).unwrap();
    fs::set_permissions(&tools, fs::Permissions::from_mode(0o700)).unwrap();

    let (mut input_tx, input_rx) = duplex(1024);

    input_tx.write_all(b"List the current directory\n/quit\n").await.unwrap();
    drop(input_tx);

    let (output_tx, mut output_rx) = duplex(16 * 1024);
    let (interrupt_tx, interrupt_rx) = tokio::sync::mpsc::unbounded_channel();

    drop(interrupt_tx);

    let engine = super::run_with(
        input_rx,
        output_tx,
        super::EngineConfig {
            home: root.display().to_string(),
            plugin: "codex".into(),
            model: "gpt-test".into(),
            model_override: None,
            session: "default".into(),
        },
        super::local_aware,
        super::EngineEvents::default(),
        interrupt_rx,
    );

    tokio::time::timeout(std::time::Duration::from_secs(10), engine).await.unwrap().unwrap();

    let mut output = String::new();

    output_rx.read_to_string(&mut output).await.unwrap();

    assert_eq!(output.matches("Reply").count(), 1);

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn runs_commands_and_model_turn() {
    use std::{fs, os::unix::fs::PermissionsExt};

    let root = std::env::temp_dir().join(format!("krabb-tui-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();

    let binary = root.join("plugins/codex/bin/krabb-plugin-codex");

    fs::create_dir_all(binary.parent().unwrap()).unwrap();

    fs::write(
        &binary,
        r#"#!/bin/sh

while IFS= read -r line; do case "$line" in *generate*) printf '%s\n' '{"jsonrpc":"2.0","method":"event","params":{"event":{"kind":"text","text":"Reply"}}}'; printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"text":"Reply","stop":"stop","events":[]}}' ;; *hello*) printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"codex","version":"0.1.0","capabilities":["model"]}}' ;; *shutdown*) printf '%s\n' '{"jsonrpc":"2.0","id":9999,"result":{"ok":true}}'; exit 0 ;; esac; done"#,
    )
    .unwrap();

    fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();

    let input_path = root.join("input");
    let output_path = root.join("output");

    fs::write(
        &input_path,
        format!(
            "/help\n/status\n/approval\n/approvals\n/approve 0123456789abcdef01234567\n/deny 0123456789abcdef01234567\n/session list\n/session help\n/deliveries\n/retry bad id\n/drop bad id\n/plugin\n/workspace\n/workspace {}\n/workspace reset\n/schedule list\n/schedule add 30 break\n/schedule remove 7\n/memory\n/memory help\n/memory list\n/memory remember drink=tea\n/memory forget drink\n/memory forget old-note\n/model \n/model test\n/session bad!\n/new two\n/session create test-one\n/session one\n/session rename renamed\n/session archive two\n/session unarchive two\n/session unarchive missing\n/session delete two -y\n/session delete renamed -y\n/session archive renamed\n/compact\n/clear\n\nhello\n/quit\n",
            root.display()
        ),
    )
    .unwrap();

    let input = tokio::fs::File::from_std(fs::File::open(&input_path).unwrap());
    let output = tokio::fs::File::from_std(fs::File::create(&output_path).unwrap());
    let (interrupt_tx, interrupt_rx) = tokio::sync::mpsc::unbounded_channel();

    drop(interrupt_tx);

    let run = super::run_with(
        input,
        output,
        super::EngineConfig {
            home: root.display().to_string(),
            plugin: "codex".into(),
            model: "base".into(),
            model_override: None,
            session: "default".into(),
        },
        mock_control,
        super::EngineEvents::default(),
        interrupt_rx,
    );

    tokio::time::timeout(std::time::Duration::from_secs(10), run).await.unwrap().unwrap();

    let text = fs::read_to_string(&output_path).unwrap();

    assert_eq!(text.matches("Reply").count(), 1);
    assert!(text.contains("Current model: base."));
    assert!(text.contains("└─ Runtime: running\n\nSee the full status with `krabb status`."));
    assert!(text.contains("Pending approvals:"));
    assert!(text.contains("Approval accepted."));
    assert!(text.contains("Approval denied."));
    assert!(text.contains("There are not enough earlier turns to compact."));

    assert!(text.contains(
        "Plugins (1–1 of 1, page 1 of 1)\n└─ codex@vunknown\n   ├─ Ready\n   ├─ Capabilities \
             include model\n   ├─ Uses protocol \
             version 0.0\n   ├─ No commands\n   └─ No permissions"
    ));

    assert!(text.contains("Created session two."));
    assert!(text.contains("Created session test-one."));

    assert!(text.contains(concat!(
        "Sessions | 1–1 of 1 | page 1/1:\n└─ saved | idle\n",
        "   ├─ model: provider/model\n   ├─ created: 2025-01-02\n",
        "   ├─ updated: 2025-01-03\n   └─ messages: 2"
    )));

    assert!(text.contains("Using session one."));
    assert!(text.contains("Renamed session one to renamed."));
    assert!(text.contains("Archived session two."));
    assert!(text.contains("Unarchived session two."));
    assert!(text.contains("Session not found\n> "));
    assert!(!text.contains("Session update failed:"));
    assert!(text.contains("Deleted session two."));
    assert!(text.contains("Kept active session renamed"));
    assert!(text.contains("Kept active session renamed"));
    assert!(text.contains(&format!("Workspace changed to: {}", root.display())));

    assert!(
        text.contains(
            "Schedules (1–1 of 1, page 1 of 1)\n└─ 7 | morning-check | pending\n   ├─ Next run: 1970-01-01 00:00:42 UTC\n   └─ Automatic retries are off"
        )
    );

    assert!(text.contains("is active."));
    assert!(text.contains("Schedule morning-check (7) was removed."));
    assert!(text.contains("Memories | 1–3 of 3 | page 1/1:"));
    assert!(text.contains("├─ close-up\n│  ├─ type: global\n│  └─ banana at the end"));
    assert!(text.contains("├─ drink\n│  ├─ type: session\n│  └─ tea"));
    assert!(text.contains("old-note"));
    assert!(text.matches("Manage memories for this session.").count() >= 2);
    assert!(text.contains("Memory saved for this session."));
    assert!(text.matches("Session memory removed.").count() >= 2);

    let one_shot = super::run_once(
        root.display().to_string(),
        "codex".into(),
        "base".into(),
        None,
        "once".into(),
        "hello once".into(),
        mock_control,
    )
    .await
    .unwrap();

    assert_eq!(one_shot, "Reply");

    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn one_shot_waits_for_a_delayed_model_response() {
    let root =
        std::env::temp_dir().join(format!("krabb-tui-one-shot-delay-{}", std::process::id()));

    let reply = super::run_once(
        root.display().to_string(),
        "codex".into(),
        "base".into(),
        None,
        "once-delayed".into(),
        "hello once".into(),
        delayed_control,
    )
    .await
    .unwrap();

    assert_eq!(reply, "Delayed reply");

    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn one_shot_does_not_print_session_ids_from_diagnostic_events() {
    let root =
        std::env::temp_dir().join(format!("krabb-tui-one-shot-error-{}", std::process::id()));

    let session = "tui-once-sensitive-session-id";

    let error = super::run_once(
        root.display().to_string(),
        "codex".into(),
        "base".into(),
        None,
        session.into(),
        "hello once".into(),
        session_id_error_control,
    )
    .await
    .unwrap_err();

    let krabb_core::Error::Denied(message) = error else {
        panic!("one-shot diagnostics should be reported with a generic message");
    };

    assert_eq!(message, "The one-shot request did not complete.");
    assert!(!message.contains(session));

    let _ = std::fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn keeps_the_session_engine_alive_after_a_model_error() {
    use std::{fs, os::unix::fs::PermissionsExt};
    use tokio::io::duplex;

    let root = std::env::temp_dir().join(format!("krabb-tui-model-error-{}", std::process::id()));

    let _ = fs::remove_dir_all(&root);

    let binary = root.join("plugins/codex/bin/krabb-plugin-codex");

    fs::create_dir_all(binary.parent().unwrap()).unwrap();

    fs::write(
        &binary,
        r#"#!/bin/sh
count=0
while IFS= read -r line; do
    request_id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
    case "$line" in
        *'"method":"generate"'*)
            count=$((count + 1))
            if [ "$count" -eq 1 ]; then
                printf '{"jsonrpc":"2.0","id":%s,"error":{"code":-32000,"message":"Denied: Codex rejected thread/start: Invalid model"}}\n' "$request_id"
            else
                printf '{"jsonrpc":"2.0","id":%s,"result":{"text":"Recovered reply","stop":"stop","events":[]}}\n' "$request_id"
            fi
            ;;
        *'"method":"hello"'*)
            printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"codex","version":"0.1.0","capabilities":["model"]}}'
            ;;
        *shutdown*)
            printf '{"jsonrpc":"2.0","id":%s,"result":{"ok":true}}\n' "$request_id"
            exit 0
            ;;
    esac
done
"#,
    )
    .unwrap();

    fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();

    crate::local_aware(
        root.display().to_string(),
        "session.ensure".into(),
        serde_json::json!({"id": "default", "model": "unset"}),
    )
    .await
    .unwrap();

    let (mut input_tx, input_rx) = duplex(1024);

    input_tx.write_all(b"first\n/model set default\nsecond\n/quit\n").await.unwrap();
    drop(input_tx);

    let (output_tx, mut output_rx) = duplex(16 * 1024);
    let (interrupt_tx, interrupt_rx) = tokio::sync::mpsc::unbounded_channel();

    drop(interrupt_tx);

    let engine = super::run_with(
        input_rx,
        output_tx,
        super::EngineConfig {
            home: root.display().to_string(),
            plugin: "codex".into(),
            model: "unset".into(),
            model_override: None,
            session: "default".into(),
        },
        super::local_aware,
        super::EngineEvents::default(),
        interrupt_rx,
    );

    tokio::time::timeout(std::time::Duration::from_secs(10), engine).await.unwrap().unwrap();

    let mut output = String::new();

    output_rx.read_to_string(&mut output).await.unwrap();

    assert_eq!(output.matches("Reply").count(), 2);
    assert!(!output.contains("The session engine is no longer running"));

    let session = super::read_session(&root.display().to_string(), "default", super::local_aware)
        .await
        .unwrap();

    assert_eq!(session.messages.len(), 2);
    assert_eq!(session.model, "default");

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn model_subcommands_list_show_and_select_models() {
    use std::{fs, os::unix::fs::PermissionsExt};
    use tokio::io::duplex;

    let root = std::env::temp_dir().join(format!("krabb-tui-model-list-{}", std::process::id()));

    let _ = fs::remove_dir_all(&root);

    let binary = root.join("plugins/codex/bin/krabb-plugin-codex");

    fs::create_dir_all(binary.parent().unwrap()).unwrap();

    fs::write(
        &binary,
        r#"#!/bin/sh
while IFS= read -r line; do
    request_id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
    case "$line" in
        *models*)
            printf '{"jsonrpc":"2.0","id":%s,"result":{"text":"Codex models (1):\\n  gpt-test - Test model (default)"}}\n' "$request_id"
            ;;
        *hello*)
            printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"codex","version":"0.1.0","capabilities":["model"]}}'
            ;;
        *shutdown*)
            printf '{"jsonrpc":"2.0","id":%s,"result":{"ok":true}}\n' "$request_id"
            exit 0
            ;;
    esac
done
"#,
    )
    .unwrap();

    fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();

    crate::local_aware(
        root.display().to_string(),
        "session.ensure".into(),
        serde_json::json!({"id": "default", "model": "unset"}),
    )
    .await
    .unwrap();

    let (mut input_tx, input_rx) = duplex(1024);

    input_tx
        .write_all(b"/model help\n/model show\n/model list\n/model list none\n/model set gpt-test\n/quit\n")
        .await
        .unwrap();

    drop(input_tx);

    let (output_tx, mut output_rx) = duplex(16 * 1024);
    let (interrupt_tx, interrupt_rx) = tokio::sync::mpsc::unbounded_channel();

    drop(interrupt_tx);

    let engine = super::run_with(
        input_rx,
        output_tx,
        super::EngineConfig {
            home: root.display().to_string(),
            plugin: "codex".into(),
            model: "unset".into(),
            model_override: None,
            session: "default".into(),
        },
        super::local_aware,
        super::EngineEvents::default(),
        interrupt_rx,
    );

    tokio::time::timeout(std::time::Duration::from_secs(10), engine).await.unwrap().unwrap();

    let mut output = String::new();

    output_rx.read_to_string(&mut output).await.unwrap();

    assert!(output.contains("Manage the selected model.\n\nCommands:"));
    assert!(output.contains("Current model: unset."));
    assert!(output.contains("gpt-test - Test model (default)"));
    assert!(output.contains("No model has none in its name."));
    assert!(output.contains("Using model gpt-test."));

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn escape_interrupts_generation_and_restarts_the_plugin() {
    use std::{fs, os::unix::fs::PermissionsExt};
    use tokio::io::duplex;

    let root = std::env::temp_dir().join(format!("krabb-tui-interrupt-{}", std::process::id()));

    let _ = fs::remove_dir_all(&root);
    let binary = root.join("plugins/codex/bin/krabb-plugin-codex");

    fs::create_dir_all(binary.parent().unwrap()).unwrap();

    fs::write(
        &binary,
        r#"#!/bin/sh
while IFS= read -r line; do case "$line" in *generate*) printf '%s\n' '{"jsonrpc":"2.0","method":"event","params":{"event":{"kind":"text","text":"Partial"}}}'; sleep 30; printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"text":"Partial answer","stop":"stop","events":[]}}' ;; *hello*) printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"codex","version":"0.1.0","capabilities":["model"]}}' ;; *shutdown*) printf '%s\n' '{"jsonrpc":"2.0","id":9999,"result":{"ok":true}}'; exit 0 ;; esac; done"#,
    )
    .unwrap();

    fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();

    let (mut input_tx, input_rx) = duplex(4096);

    input_tx.write_all(b"hello\n").await.unwrap();

    let (output_tx, mut output_rx) = duplex(16 * 1024);
    let (interrupt_tx, interrupt_rx) = tokio::sync::mpsc::unbounded_channel();
    let (engine_event_tx, mut engine_event_rx) = tokio::sync::mpsc::unbounded_channel();

    let engine = tokio::spawn(super::run_with(
        input_rx,
        output_tx,
        super::EngineConfig {
            home: root.display().to_string(),
            plugin: "codex".into(),
            model: "base".into(),
            model_override: None,
            session: "default".into(),
        },
        delayed_answer_control,
        super::EngineEvents { engine: Some(engine_event_tx), ..super::EngineEvents::default() },
        interrupt_rx,
    ));

    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(3), engine_event_rx.recv())
            .await
            .unwrap(),
        Some(super::EngineEvent::UserSaved("hello".into()))
    );

    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(3), engine_event_rx.recv())
            .await
            .unwrap(),
        Some(super::EngineEvent::GenerationStarted)
    );

    let mut output = Vec::new();
    let mut buffer = [0_u8; 256];

    interrupt_tx.send(()).unwrap();

    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(3), engine_event_rx.recv())
            .await
            .unwrap(),
        Some(super::EngineEvent::GenerationFinished { interrupted: true })
    );

    while let Ok(Ok(count)) =
        tokio::time::timeout(std::time::Duration::from_millis(200), output_rx.read(&mut buffer))
            .await
    {
        if count == 0 {
            break;
        }

        output.extend_from_slice(&buffer[..count]);
    }

    let shown = String::from_utf8_lossy(&output);

    assert!(!shown.contains("Generation interrupted."), "{shown}");
    assert!(!shown.contains("late reply"), "{shown}");

    input_tx.write_all(b"/quit\n").await.unwrap();
    drop(input_tx);
    tokio::time::timeout(std::time::Duration::from_secs(3), engine)
        .await
        .unwrap()
        .unwrap()
        .unwrap();

    let saved = super::read_session(&root.display().to_string(), "default", super::local_aware)
        .await
        .unwrap();

    assert_eq!(saved.messages.len(), 1);

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn runs_without_daemon_or_intelligence_plugin() {
    let root = std::env::temp_dir().join(format!("krabb-tui-offline-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(&root).unwrap();

    let input = tokio::io::duplex(4096);
    let (mut input_writer, input_reader) = input;
    let (output_writer, mut output_reader) = tokio::io::duplex(16 * 1024);

    input_writer.write_all(b"/session list\n/quit\n").await.unwrap();
    drop(input_writer);

    let (interrupt_tx, interrupt_rx) = tokio::sync::mpsc::unbounded_channel();

    drop(interrupt_tx);

    let run = super::run_with(
        input_reader,
        output_writer,
        super::EngineConfig {
            home: root.display().to_string(),
            plugin: "missing-model".into(),
            model: "small".into(),
            model_override: None,
            session: "tui-offline".into(),
        },
        super::local_aware,
        super::EngineEvents::default(),
        interrupt_rx,
    );

    let output = async {
        let mut value = String::new();
        output_reader.read_to_string(&mut value).await.unwrap();
        value
    };

    let (result, text) = tokio::join!(run, output);

    result.unwrap();

    assert!(text.contains("No intelligence plugin is installed"));
    assert!(text.contains("└─ offline | active\n   ├─ model: unset\n   ├─ created:"));
    assert!(super::data::plugin_file(&root, "tui", "sessions.json").is_file());

    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn interactive_engine_omits_the_transcript_startup_banner() {
    let root = std::env::temp_dir().join(format!("krabb-tui-banner-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(&root).unwrap();

    let (mut input_writer, input_reader) = tokio::io::duplex(1024);

    input_writer.write_all(b"/quit\n").await.unwrap();
    drop(input_writer);

    let (output_writer, mut output_reader) = tokio::io::duplex(1024);
    let (engine_event_tx, _engine_event_rx) = tokio::sync::mpsc::unbounded_channel();
    let (interrupt_tx, interrupt_rx) = tokio::sync::mpsc::unbounded_channel();

    drop(interrupt_tx);

    let engine = super::run_with(
        input_reader,
        output_writer,
        super::EngineConfig {
            home: root.display().to_string(),
            plugin: "missing-model".into(),
            model: "unset".into(),
            model_override: None,
            session: "default".into(),
        },
        super::local_aware,
        super::EngineEvents { engine: Some(engine_event_tx), ..super::EngineEvents::default() },
        interrupt_rx,
    );

    let output = async {
        let mut output = String::new();
        output_reader.read_to_string(&mut output).await.unwrap();
        output
    };

    let (result, output) = tokio::join!(engine, output);

    result.unwrap();

    assert!(!output.contains("terminal. Type /help"));
    assert!(!output.contains("No intelligence plugin is installed"));

    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn requires_the_daemon_for_the_session_backend() {
    let root = std::env::temp_dir().join(format!("krabb-tui-backend-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(&root).unwrap();

    let home = root.display().to_string();
    let error = super::require_daemon(&home).await.unwrap_err();

    assert!(error.to_string().contains("daemon is not running"));

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn formats_denied_cli_errors_without_debug_wrappers() {
    let error = krabb_core::Error::Denied(
        "The Krabb daemon is not running.\nStart it with `krabb service start`.".into(),
    );

    assert_eq!(
        super::cli_error_message(&error),
        "The Krabb daemon is not running.\nStart it with `krabb service start`."
    );
}

#[test]
fn says_why_the_tui_closed_after_an_error() {
    let failed = super::closed_by(krabb_core::Error::Io(std::io::Error::other("lost")));

    assert_eq!(
        super::cli_error_message(&failed),
        "The TUI closed because of an error: I/O error: lost.\nRun `krabb tui` to open it again."
    );

    let guided = super::closed_by(krabb_core::Error::Denied(
        "The Krabb daemon is not running.\nStart it with `krabb service start`.".into(),
    ));

    assert_eq!(
        super::cli_error_message(&guided),
        "The TUI closed because of an error: The Krabb daemon is not running.\n\
            Start it with `krabb service start`."
    );
}

#[tokio::test]
async fn applies_an_explicit_model_override_to_an_existing_session() {
    let root = std::env::temp_dir().join(format!("krabb-tui-model-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(&root).unwrap();

    let home = root.display().to_string();

    super::local_aware(
        home.clone(),
        "session.ensure".into(),
        serde_json::json!({"id": "saved", "model": "saved-model"}),
    )
    .await
    .unwrap();

    let (mut input_writer, input_reader) = tokio::io::duplex(4096);
    let (output_writer, mut output_reader) = tokio::io::duplex(16 * 1024);

    input_writer.write_all(b"/quit\n").await.unwrap();
    drop(input_writer);

    let (interrupt_tx, interrupt_rx) = tokio::sync::mpsc::unbounded_channel();

    drop(interrupt_tx);

    let engine = super::run_with(
        input_reader,
        output_writer,
        super::EngineConfig {
            home: home.clone(),
            plugin: "missing-model".into(),
            model: "fallback-model".into(),
            model_override: Some("alternate-model".into()),
            session: "saved".into(),
        },
        super::local_aware,
        super::EngineEvents::default(),
        interrupt_rx,
    );

    let output = async {
        let mut output = String::new();
        output_reader.read_to_string(&mut output).await.unwrap();
        output
    };

    let (result, _) = tokio::join!(engine, output);

    result.unwrap();

    let saved = super::read_session(&home, "saved", super::local_aware).await.unwrap();

    assert_eq!(saved.model, "alternate-model");

    let _ = std::fs::remove_dir_all(root);
}
