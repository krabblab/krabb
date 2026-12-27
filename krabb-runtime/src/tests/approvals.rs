use crate::tests::PATIENCE;
use crate::*;
use std::fs;

/// Loads Telegram and Discord fixtures that declare approval prompts.
pub(super) async fn approving_channels(plugins: &Plugins) {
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

    for id in ["telegram", "discord"] {
        let mut process = Process::start_with("python3", ["-u", "-c", script, id]).await.unwrap();

        process.approvals = true;
        plugins.insert(Live::new(process)).await;
    }
}

#[tokio::test]
async fn command_approvals_require_complete_arguments() {
    let root = std::env::temp_dir().join(format!(
        "krabb-approval-display-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));

    fs::create_dir_all(&root).unwrap();

    let script = r#"
import json, pathlib, subprocess, sys
root = pathlib.Path(sys.argv[1])
for line in sys.stdin:
    request = json.loads(line)
    if request.get('method') == 'visible':
        request['method'], request['params'] = request['params']['method'], request['params']['params']
    method = request['method']
    if method == 'hello':
        result = {'protocol': {'major': 0, 'minor': 1}, 'id': 'tools',
                  'version': '0.1.0', 'capabilities': ['tool']}
    elif method in ('shell_run', 'git_run'):
        params = request['params']
        assert params['approve'] is True
        (root / 'dispatch.json').write_text(json.dumps(params))
        if method == 'shell_run':
            subprocess.run(params['command'], shell=True, cwd=root, timeout=1, check=True)
        result = {'text': 'executed'}
    elif method == 'shutdown':
        result = {'ok': True}
    else:
        raise AssertionError(method)
    print(json.dumps({'jsonrpc': '2.0', 'id': request['id'], 'result': result}), flush=True)
    if method == 'shutdown':
        break
"#;

    let process =
        Process::start_with("python3", ["-u", "-c", script, root.to_str().unwrap()]).await.unwrap();

    let plugins = Plugins::default();

    plugins.insert(Live::new(process)).await;
    approving_channels(&plugins).await;

    let sessions = Arc::new(Mutex::new(state::Store::default()));

    sessions.lock().unwrap().ensure("session", "test").unwrap();
    sessions.lock().unwrap().reserve("session", "test-turn".into()).unwrap();

    let approvals = Arc::new(AsyncMutex::new(approval::Gate::new().unwrap()));
    let suffix = "; printf approved > sentinel";
    let long = serde_json::json!({"command": format!(": {}{suffix}", " ".repeat(1100))});

    let boundary = |size: usize| {
        let padding =
            size - serde_json::json!({"command": format!(": {suffix}")}).to_string().len();
        serde_json::json!({"command": format!(": {}{suffix}", " ".repeat(padding))})
    };

    let short = serde_json::json!({"command": format!(": {suffix}")});
    let escaped = serde_json::json!({"command": format!(": '{}' {suffix}", "\\".repeat(260))});
    let unicode = serde_json::json!({"command": format!(": '{}' {suffix}", "é".repeat(260))});
    let git = serde_json::json!({"args": ["status", " ".repeat(1100)]});

    let git_boundary = |size: usize| {
        let overhead = serde_json::json!({"args": ["status", ""]}).to_string().len();
        serde_json::json!({"args": ["status", "x".repeat(size - overhead)]})
    };

    for channel in ["tui", "telegram", "discord"] {
        for (name, args, mode, enabled, decision, rejected) in [
            ("shell_run", long.clone(), ApprovalMode::Prompt, true, true, true),
            ("shell_run", boundary(513), ApprovalMode::Prompt, true, true, true),
            ("shell_run", escaped.clone(), ApprovalMode::Prompt, true, true, true),
            ("shell_run", unicode.clone(), ApprovalMode::Prompt, true, true, true),
            ("git_run", git.clone(), ApprovalMode::Prompt, true, true, true),
            ("git_run", git_boundary(513), ApprovalMode::Prompt, true, true, true),
            ("shell_run", boundary(512), ApprovalMode::Prompt, true, true, false),
            ("git_run", git_boundary(512), ApprovalMode::Prompt, true, true, false),
            ("shell_run", short.clone(), ApprovalMode::Prompt, true, false, false),
            ("shell_run", short.clone(), ApprovalMode::Prompt, false, true, true),
            ("shell_run", short.clone(), ApprovalMode::Off, true, true, true),
            ("shell_run", long.clone(), ApprovalMode::Auto, true, true, false),
        ] {
            let (notices, mut events) = tokio::sync::mpsc::channel(1);
            let mut failed = None;
            let operation = execute_tool(
                &plugins,
                1,
                name,
                args.clone(),
                "fixture",
                "test",
                mode,
                approvals.clone(),
                channel,
                "7",
                None,
                "session",
                &sessions,
                Some(&root),
                true,
                false,
                enabled,
                notices,
                tokio::time::Instant::now() + Duration::from_secs(300),
                &mut failed,
                None,
                None,
                0,
            );
            let review = async {
                let Some(StreamNotice::Approval {
                    arguments, command, text, approve, deny, ..
                }) = events.recv().await
                else {
                    return false;
                };

                assert!(!root.join("dispatch.json").exists());
                let mut gate = approvals.lock().await;
                let pending = gate.list().unwrap();

                assert_eq!(pending[0].target.args, args);
                assert_eq!(
                    gate.resolve(if decision { &approve } else { &deny }, channel, "7", None, true),
                    Some(decision)
                );

                if !rejected {
                    assert_eq!(arguments, args.to_string());

                    if name == "shell_run" {
                        assert_eq!(command.as_deref(), args["command"].as_str());
                        assert!(text.contains(args["command"].as_str().unwrap()));
                    } else {
                        assert!(discloses(&text, &args["args"]));
                    }
                }

                true
            };

            let (result, prompted) =
                tokio::time::timeout(PATIENCE, async { tokio::join!(operation, review) })
                    .await
                    .unwrap();
            let dispatched = root.join("dispatch.json").exists();
            let sentinel = root.join("sentinel").exists();

            if dispatched {
                let mut received: Value =
                    serde_json::from_str(&fs::read_to_string(root.join("dispatch.json")).unwrap())
                        .unwrap();
                received.as_object_mut().unwrap().remove("approve");
                received.as_object_mut().unwrap().remove("workspace");
                received.as_object_mut().unwrap().remove("reach");

                let seconds = received.as_object_mut().unwrap().remove("seconds");

                assert_eq!(seconds, (name == "shell_run").then(|| 110.into()));
                assert_eq!(received, args);
                fs::remove_file(root.join("dispatch.json")).unwrap();
            }

            if sentinel {
                fs::remove_file(root.join("sentinel")).unwrap();
            }

            assert_eq!(dispatched, !rejected && decision, "{channel}: {name}: {result:?}");
            assert_eq!(sentinel, !rejected && decision && name == "shell_run");
            assert_eq!(prompted, !rejected && mode == ApprovalMode::Prompt);
            assert!(!approvals.lock().await.has_pending());

            if rejected {
                let error = result.unwrap_err().to_string();

                if enabled && mode == ApprovalMode::Prompt {
                    assert!(error.contains("approval display limit"), "{error}");
                } else if !enabled {
                    assert!(error.contains("not authorized"), "{error}");
                } else {
                    assert!(error.contains("blocks mutating tools"), "{error}");
                }
            } else if decision {
                assert_eq!(result.unwrap(), "executed");
            } else {
                assert!(result.unwrap().contains("denied"));
            }
        }
    }

    for (_, plugin) in plugins.all().await {
        plugin.stop().await.unwrap();
    }

    fs::remove_dir_all(root).unwrap();
}

/// QUESTION with its marked rows joined, since a long line, such as a deep folder's path, takes as
/// many as the terminal's width needs.
fn unwrapped(question: &str) -> String {
    question.replace("\n│ ", "")
}

/// Whether TEXT shows every value in ARGS exactly, whichever way its line writes it.
fn discloses(text: &str, args: &Value) -> bool {
    match args {
        Value::Object(values) => values.values().all(|value| discloses(text, value)),
        Value::Array(values) => values.iter().all(|value| discloses(text, value)),
        Value::String(value) => text.contains(value) || text.contains(&args.to_string()),
        Value::Null => true,
        value => text.contains(&value.to_string()),
    }
}

#[test]
fn approval_text_discloses_complete_mutation_arguments() {
    for (name, args) in [
        (
            "browser_navigate",
            serde_json::json!({"session_id": "owned", "url": "https://example.invalid/first"}),
        ),
        (
            "browser_click",
            serde_json::json!({"session_id": "owned", "by": "css", "target": "#confirm"}),
        ),
        (
            "browser_fill",
            serde_json::json!({"session_id": "owned", "by": "css", "target": "#name", "value": "new value"}),
        ),
        ("computer_type", serde_json::json!({"session_id": "owned", "text": "desktop value"})),
        ("file_write", serde_json::json!({"path": "note.txt", "text": "replacement"})),
        ("file_patch", serde_json::json!({"text": "fixture patch"})),
        ("memory_remember", serde_json::json!({"key": "note", "value": "remembered"})),
        ("data_query", serde_json::json!({"operation": "create_database", "database": "fixture"})),
        ("schedule_cancel", serde_json::json!({"id": 42})),
        ("custom_mutation", serde_json::json!({"value": "first"})),
        (
            "schedule_propose",
            serde_json::json!({
                "instruction": format!("{} then write a local report", "Read notes. ".repeat(55)),
                "delay_seconds": 10,
                "timezone": "UTC",
                "context": {"tools": true, "shell": false}
            }),
        ),
    ] {
        let text = approval_text(name, &args, None);

        assert!(discloses(&text, &args), "Incomplete {name} approval: {text}");

        let mut other = args.clone();

        other["different"] = serde_json::json!("second");

        assert_ne!(text, approval_text(name, &other, None));
    }
}

#[tokio::test]
async fn mutation_approvals_reject_hidden_arguments_before_dispatch() {
    let root = std::env::temp_dir().join(format!(
        "krabb-mutation-review-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));

    fs::create_dir_all(&root).unwrap();

    let script = r#"
import json, pathlib, sys
root, plugin = pathlib.Path(sys.argv[1]), sys.argv[2]
for line in sys.stdin:
    request = json.loads(line)
    if request.get('method') == 'visible':
        request['method'], request['params'] = request['params']['method'], request['params']['params']
    method = request['method']
    if method == 'hello':
        result = {'protocol': {'major': 0, 'minor': 1}, 'id': plugin,
                  'version': '0.1.0', 'capabilities': [{'scheduler': 'scheduler', 'sqlite': 'store'}.get(plugin, 'tool')]}
    elif method == 'shutdown':
        result = {'ok': True}
    else:
        (root / 'dispatch.json').write_text(json.dumps(request))
        result = {'text': 'executed', 'id': 1, 'due': 1790000000, 'zone': 'UTC', 'status': 'active'}
    print(json.dumps({'jsonrpc': '2.0', 'id': request['id'], 'result': result}), flush=True)
    if method == 'shutdown':
        break
"#;

    let plugins = Plugins::default();

    for plugin in ["scheduler", "fixture", "sqlite"] {
        let process =
            Process::start_with("python3", ["-u", "-c", script, root.to_str().unwrap(), plugin])
                .await
                .unwrap();

        plugins.insert(Live::new(process)).await;
    }

    approving_channels(&plugins).await;

    let sessions = Arc::new(Mutex::new(state::Store::default()));

    sessions.lock().unwrap().ensure("session", "test").unwrap();
    sessions.lock().unwrap().reserve("session", "test-turn".into()).unwrap();

    let approvals = Arc::new(AsyncMutex::new(approval::Gate::new().unwrap()));
    let prefix = "Read the notes. ".repeat(38)[..600].to_owned();

    assert_eq!(prefix.len(), 600);

    let mut cases = vec![];

    for suffix in [" Summarize them.", " Write a local report."] {
        cases.push((
            "schedule_propose",
            serde_json::json!({"instruction": format!("{prefix}{}{suffix}", " ".repeat(600)), "delay_seconds": 10}),
            true,
        ));
    }

    cases.push((
        "schedule_propose",
        serde_json::json!({
            "instruction": "Read the notes and write a report", "delay_seconds": 10,
            "message_destination": {"channel": "telegram", "chat": "7", "private": true},
            "context": {"shell": true}
        }),
        false,
    ));

    for (name, args, field) in [
        (
            "browser_navigate",
            serde_json::json!({"session_id": "owned", "url": "https://example.invalid/first"}),
            "url",
        ),
        (
            "browser_click",
            serde_json::json!({"session_id": "owned", "by": "css", "target": "#first"}),
            "target",
        ),
        (
            "browser_fill",
            serde_json::json!({"session_id": "owned", "by": "css", "target": "#name", "value": "first"}),
            "value",
        ),
        ("computer_type", serde_json::json!({"session_id": "owned", "text": "first"}), "text"),
        ("file_write", serde_json::json!({"path": "note.txt", "text": "first"}), "text"),
        (
            "data_query",
            serde_json::json!({"operation": "create_database", "database": "first"}),
            "database",
        ),
        ("custom_mutation", serde_json::json!({"value": "first"}), "value"),
    ] {
        cases.push((name, args.clone(), false));

        let mut other = args.clone();

        other[field] = serde_json::json!(format!("{}second", args[field].as_str().unwrap()));
        cases.push((name, other, false));

        for size in [512, 513] {
            let mut boundary = args.clone();
            let overhead = boundary.to_string().len();

            boundary[field] = serde_json::json!(format!(
                "{}{}",
                args[field].as_str().unwrap(),
                "x".repeat(size - overhead)
            ));

            cases.push((name, boundary, size > 512));
        }

        for content in ["é".repeat(260), "\\".repeat(260)] {
            let mut other = args.clone();

            other[field] = serde_json::json!(content);
            cases.push((name, other, true));
        }
    }

    for channel in ["tui", "telegram", "discord"] {
        let mut channel_cases = cases.clone();

        for size in [1_024, 1_025] {
            let mut args = serde_json::json!({
                "instruction": "", "delay_seconds": 10,
                "context": {
                    "provider": "fixture", "model": "test", "workspace": root,
                    "origin": {"source": sharing::principal(channel),
                               "channel": channel, "chat": "7", "thread": null,
                               "session": "session", "private": true, "sender": null, "roles": []},
                    "message_destination": null, "tools": true, "shell": false
                }
            });

            args["instruction"] = serde_json::json!("x".repeat(size - args.to_string().len()));

            assert_eq!(args.to_string().len(), size);

            channel_cases.push(("schedule_propose", args, size > 1_024));
        }

        for (name, args, oversized) in &channel_cases {
            let oversized = &(*oversized && !(*name == "file_write" && channel == "tui"));

            for (mode, decision) in [
                (ApprovalMode::Prompt, true),
                (ApprovalMode::Prompt, false),
                (ApprovalMode::Off, true),
                (ApprovalMode::Auto, true),
            ] {
                sessions.lock().unwrap().phase("session", "safe").unwrap();
                let mut registry = legacy_tool_registry(Some(name));
                registry.owners.insert((*name).into(), "fixture".into());
                let (notices, mut events) = tokio::sync::mpsc::channel(1);
                let mut failed = None;

                let operation = execute_tool_with_registry(
                    &plugins,
                    &registry,
                    "test-turn",
                    1,
                    name,
                    args.clone(),
                    "fixture",
                    "test",
                    mode,
                    approvals.clone(),
                    channel,
                    "7",
                    None,
                    "session",
                    &sessions,
                    Some(&root),
                    true,
                    true,
                    false,
                    notices,
                    tokio::time::Instant::now() + Duration::from_secs(5),
                    &mut failed,
                    None,
                    None,
                    0,
                );

                let review = async {
                    let Some(StreamNotice::Approval { arguments, text, approve, deny, .. }) =
                        events.recv().await
                    else {
                        return false;
                    };

                    assert!(!root.join("dispatch.json").exists());
                    let mut gate = approvals.lock().await;
                    let pending = gate.list().unwrap();
                    let target = &pending[0].target.args;

                    let shown = approval_view(name, target, channel).to_string();

                    assert_eq!(arguments, shown);
                    assert!(
                        discloses(&text, &approval_view(name, target, channel)["instruction"]),
                        "{name}: {text}"
                    );

                    for block in
                        approval::action::blocks(name, &approval_view(name, target, channel))
                    {
                        assert!(text.contains(&block), "{name}: {text}");
                    }

                    assert!(text.len() <= 2_000);

                    if *name == "schedule_propose" {
                        assert_eq!(target["instruction"], args["instruction"]);
                        assert_eq!(target["context"]["shell"], false);
                        assert_eq!(target["context"]["tools"], true);
                    }

                    if channel != "tui" {
                        let params =
                            approval_params(channel, "7", None, &text, &approve, &deny, None)
                                .unwrap();
                        assert_eq!(params["markdown"], text);
                        assert_eq!(params["text"], krabb_text::prompt::outline(&text));
                    }

                    assert_eq!(
                        gate.resolve(
                            if decision { &approve } else { &deny },
                            channel,
                            "7",
                            None,
                            true
                        ),
                        Some(decision)
                    );
                    true
                };

                let (result, prompted) =
                    tokio::time::timeout(PATIENCE, async { tokio::join!(operation, review) })
                        .await
                        .unwrap();
                let rejected =
                    mode == ApprovalMode::Off || (mode == ApprovalMode::Prompt && *oversized);
                let dispatched = root.join("dispatch.json").exists();

                assert_eq!(
                    prompted,
                    mode == ApprovalMode::Prompt && !oversized,
                    "{channel}: {name}: {mode:?}: {result:?}"
                );

                assert_eq!(
                    dispatched,
                    !rejected && (mode == ApprovalMode::Auto || decision),
                    "{channel}: {name}: {mode:?}: {result:?}"
                );

                assert!(!approvals.lock().await.has_pending());
                assert_eq!(
                    sessions.lock().unwrap().sessions["session"].phase == "unsafe",
                    dispatched
                );

                if dispatched {
                    let request: Value = serde_json::from_str(
                        &fs::read_to_string(root.join("dispatch.json")).unwrap(),
                    )
                    .unwrap();

                    if *name == "schedule_propose" {
                        assert_eq!(request["method"], "add");
                        assert_eq!(request["params"]["activate"], true);
                        assert_eq!(request["params"]["instruction"], args["instruction"]);
                        assert_eq!(request["params"]["context"]["shell"], false);
                    } else if *name == "data_query" {
                        let mut received = request["params"].clone();

                        assert_eq!(
                            received["scope"],
                            origin::scope(&sharing::principal(channel), "session", "7", None)
                        );
                        received.as_object_mut().unwrap().remove("scope");
                        received.as_object_mut().unwrap().remove("visibility");
                        received.as_object_mut().unwrap().remove("excluded");

                        assert_eq!(received, *args);
                    } else {
                        assert_eq!(request["params"]["arguments"], *args);
                    }

                    assert!(result.is_ok(), "{result:?}");
                    fs::remove_file(root.join("dispatch.json")).unwrap();
                } else if rejected {
                    let error = result.unwrap_err().to_string();

                    assert!(
                        error.contains(if mode == ApprovalMode::Off {
                            "blocks mutating tools"
                        } else {
                            "approval display limit"
                        }),
                        "{error}"
                    );
                } else {
                    assert!(tool_result_text(&result.unwrap()).contains("denied"));
                }
            }
        }
    }

    for (_, plugin) in plugins.all().await {
        plugin.stop().await.unwrap();
    }

    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn agent_write_approvals_display_exact_bounded_requests_before_dispatch() {
    let root = tests::test_root("agent-approval");

    fs::create_dir_all(&root).unwrap();

    let root = root.canonicalize().unwrap();

    let script = r#"
import json, pathlib, sys
root = pathlib.Path(sys.argv[1])
for line in sys.stdin:
    request = json.loads(line)
    if request.get('method') == 'visible':
        request['method'], request['params'] = request['params']['method'], request['params']['params']
    method = request['method']
    if method == 'hello':
        result = {'protocol': {'major': 0, 'minor': 1}, 'id': 'tools',
                  'version': '0.1.0', 'capabilities': ['tool']}
    elif method == 'file_write':
        params = request['params']
        assert params['approve'] is True
        assert pathlib.Path(params['workspace']) == root
        (root / params['path']).write_text(params['text'])
        result = params
    elif method == 'shutdown':
        break
    else:
        raise AssertionError(method)
    print(json.dumps({'jsonrpc': '2.0', 'id': request['id'], 'result': result}), flush=True)
"#;

    let process =
        Process::start_with("python3", ["-u", "-c", script, root.to_str().unwrap()]).await.unwrap();

    let tools = AsyncMutex::new(Some(process));

    let boundary = |size: usize| {
        let overhead = serde_json::json!({"path": "note.txt", "text": "", "workspace": root})
            .to_string()
            .len();
        "x".repeat(size - overhead)
    };

    let paired = |suffix: &str| format!("{}{suffix}", "x".repeat(400));

    let pair_rejected =
        serde_json::json!({"path": "note.txt", "text": paired("suffix-one"), "workspace": root})
            .to_string()
            .len()
            > APPROVAL_ARGUMENT_LIMIT;

    for (text, decision, rejected) in [
        (format!("{}suffix-one", "x".repeat(600)), true, true),
        (format!("{}suffix-two", "x".repeat(600)), true, true),
        (boundary(513), true, true),
        ("é".repeat(256), true, true),
        ("\\".repeat(256), true, true),
        (boundary(512), true, false),
        (paired("suffix-one"), true, pair_rejected),
        (paired("suffix-two"), true, pair_rejected),
        ("short approved write".into(), true, false),
        ("short denied write".into(), false, false),
    ] {
        let params = serde_json::json!({
            "name": "file_write", "workspace": root,
            "args": {"path": "note.txt", "text": text, "workspace": "untrusted", "approve": true}
        });

        let reviewed = serde_json::json!({"path": "note.txt", "text": text, "workspace": root});
        let mut prompted = false;
        let response =
            agent_tool_request(7, &params, &tools, &root, ApprovalMode::Prompt, |question| {
                prompted = true;

                assert!(!rejected);
                assert!(!root.join("note.txt").exists());

                let shown = unwrapped(question);

                assert!(shown.contains(&text));
                assert!(shown.contains(&format!("workspace: {}", root.display())));
                assert!(question.len() <= APPROVAL_TEXT_LIMIT);

                decision
            })
            .await
            .unwrap();

        assert_eq!(prompted, !rejected);
        assert_eq!(response.error.is_some(), rejected || !decision);

        if rejected {
            assert!(response.error.unwrap().message.contains("approval display limit"));
        }

        if !rejected && decision {
            let mut dispatched = response.result.unwrap();

            assert_eq!(
                dispatched.as_object_mut().unwrap().remove("approve"),
                Some(Value::Bool(true))
            );

            assert_eq!(dispatched, reviewed);
            assert_eq!(fs::read_to_string(root.join("note.txt")).unwrap(), text);
            fs::remove_file(root.join("note.txt")).unwrap();
        } else {
            assert!(!root.join("note.txt").exists());
        }
    }

    let params = serde_json::json!({
        "name": "file_write", "workspace": root,
        "args": {"path": "note.txt", "text": "hi", "purpose": "Save the note"}
    });

    let mut question = String::new();

    let response = agent_tool_request(7, &params, &tools, &root, ApprovalMode::Prompt, |asked| {
        question = asked.into();
        true
    })
    .await
    .unwrap();

    let mut dispatched = response.result.unwrap();
    let reviewed = serde_json::json!({"path": "note.txt", "text": "hi", "workspace": root});

    dispatched.as_object_mut().unwrap().remove("approve");

    let expected = format!(
        "Save the note\n\n│ path: note.txt\n│ workspace: {}\n\n│ hi\n\nWrite the file note.txt (1 \
            line, 2 bytes). It replaces any file already there.\n\nApprove?",
        root.display()
    );

    assert_eq!(unwrapped(&question), unwrapped(&expected));

    assert_eq!(dispatched, reviewed);

    fs::remove_file(root.join("note.txt")).unwrap();

    let response = agent_tool_request(
        8,
        &serde_json::json!({"name": "x".repeat(APPROVAL_TEXT_LIMIT), "args": {}}),
        &tools,
        &root,
        ApprovalMode::Prompt,
        |_| panic!("Oversized approval text must not prompt."),
    )
    .await
    .unwrap();

    assert!(response.error.unwrap().message.contains("approval display limit"));
    assert!(!root.join("note.txt").exists());

    tools.lock().await.take().unwrap().stop().await.unwrap();
    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn settings_changes_always_ask_and_show_the_exact_change() {
    let plugins = Plugins::default();

    approving_channels(&plugins).await;

    let sessions = Arc::new(Mutex::new(state::Store::default()));

    sessions.lock().unwrap().ensure("session", "test").unwrap();

    let approvals = Arc::new(AsyncMutex::new(approval::Gate::new().unwrap()));
    let mut registry = ToolRegistry::default();

    registry.specs.push(settings::spec());
    registry.source = Some(sharing::Principal::Channel("telegram".into()));

    let args = serde_json::json!({"setting": "shell", "value": "on"});

    for _ in 0..2 {
        let (notices, mut events) = tokio::sync::mpsc::channel(1);
        let mut failed = None;

        let operation = execute_tool_with_registry(
            &plugins,
            &registry,
            "test-turn",
            1,
            settings::TOOL,
            args.clone(),
            "fixture",
            "test",
            ApprovalMode::Auto,
            approvals.clone(),
            "telegram",
            "7",
            None,
            "session",
            &sessions,
            None,
            false,
            false,
            false,
            notices,
            tokio::time::Instant::now() + Duration::from_secs(5),
            &mut failed,
            None,
            None,
            0,
        );

        let review = async {
            let Some(StreamNotice::Approval { text, deny, .. }) = events.recv().await else {
                panic!("A settings change ran without asking for approval.");
            };

            assert_eq!(
                text,
                "Set channels.telegram.shell = true in Krabb's config.toml.\n\n```\n\
                    settings_change\nsetting: shell\nvalue: on\n```"
            );

            let denied = approvals.lock().await.resolve(&deny, "telegram", "7", None, true);

            assert_eq!(denied, Some(false));
        };

        let (result, ()) = tokio::join!(operation, review);

        assert_eq!(
            dispatch::tool_result_text(&result.unwrap()),
            "The request was denied. No changes were made."
        );

        assert!(!registry.restart.load(std::sync::atomic::Ordering::Acquire));
    }
}

async fn settings_change(
    plugins: &Plugins,
    channel: &str,
    approvals: &Arc<AsyncMutex<approval::Gate>>,
    notices: tokio::sync::mpsc::Sender<StreamNotice>,
) -> String {
    let sessions = Arc::new(Mutex::new(state::Store::default()));

    sessions.lock().unwrap().ensure("session", "test").unwrap();

    let mut registry = ToolRegistry::default();

    registry.specs.push(settings::spec());
    registry.source = Some(sharing::Principal::Channel(channel.into()));

    let mut failed = None;

    let result = execute_tool_with_registry(
        plugins,
        &registry,
        "test-turn",
        1,
        settings::TOOL,
        serde_json::json!({"setting": "shell", "value": "on"}),
        "fixture",
        "test",
        ApprovalMode::Prompt,
        approvals.clone(),
        channel,
        "7",
        None,
        "session",
        &sessions,
        None,
        false,
        false,
        false,
        notices,
        tokio::time::Instant::now() + Duration::from_secs(5),
        &mut failed,
        None,
        None,
        0,
    )
    .await;

    dispatch::tool_result_text(&result.unwrap())
}

#[tokio::test]
async fn personality_changes_need_the_minimum_role_before_any_prompt() {
    let base = "preset = 'standard'\n[channels.telegram]\nowner = '1'\nmember = ['2']\n";

    // A member's grant opens a conversation folder in the workspace, so the test brings its
    // own rather than reaching the home of whoever runs it.
    let workspace = std::env::temp_dir().join(format!(
        "krabb-personality-role-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));

    fs::create_dir_all(&workspace).unwrap();

    for (role, prompted) in [("", false), ("[personality]\nrole = 'member'\n", true)] {
        let config: Config = toml::from_str(&format!("{base}{role}")).unwrap();
        let plugins = Plugins { config: Arc::new(config), ..Plugins::default() };

        approving_channels(&plugins).await;

        let sessions = Arc::new(Mutex::new(state::Store::default()));

        sessions.lock().unwrap().ensure("session", "test").unwrap();

        sessions.lock().unwrap().sessions.get_mut("session").unwrap().origin =
            Some(origin::Origin {
                source: Some(sharing::Principal::Channel("telegram".into())),
                integration: "telegram".into(),
                chat: "7".into(),
                session: "session".into(),
                thread: None,
                private: Some(true),
                sender: Some("2".into()),
                roles: Vec::new(),
            });

        let approvals = Arc::new(AsyncMutex::new(approval::Gate::new().unwrap()));
        let mut registry = ToolRegistry::default();

        registry.specs.push(personality::spec());
        registry.source = Some(sharing::Principal::Channel("telegram".into()));

        let (notices, mut events) = tokio::sync::mpsc::channel(1);
        let mut failed = None;

        let operation = execute_tool_with_registry(
            &plugins,
            &registry,
            "test-turn",
            1,
            personality::TOOL,
            serde_json::json!({"change": "Rename yourself Clack"}),
            "fixture",
            "test",
            ApprovalMode::Prompt,
            approvals.clone(),
            "telegram",
            "7",
            None,
            "session",
            &sessions,
            Some(&workspace),
            false,
            false,
            false,
            notices,
            tokio::time::Instant::now() + Duration::from_secs(5),
            &mut failed,
            None,
            None,
            0,
        );

        let review = async {
            let Some(StreamNotice::Approval { deny, .. }) = events.recv().await else {
                return false;
            };

            approvals.lock().await.resolve(&deny, "telegram", "7", None, true);

            true
        };

        let (result, asked) = tokio::join!(operation, review);
        let text = dispatch::tool_result_text(&result.unwrap());

        assert_eq!(asked, prompted, "{text}");

        if prompted {
            assert_eq!(text, "The request was denied. No changes were made.");
        } else {
            assert!(text.contains("`krabb config set personality.role=member`"), "{text}");
        }
    }

    let _ = fs::remove_dir_all(workspace);
}

#[tokio::test]
async fn channels_without_approval_prompts_run_no_mutating_tool() {
    let script = r#"
import json, sys
for line in sys.stdin:
    request = json.loads(line)
    result = {'protocol': {'major': 0, 'minor': 1}, 'id': 'slack', 'version': '0.1.0',
              'capabilities': ['channel']} if request['method'] == 'hello' else {}
    print(json.dumps({'jsonrpc': '2.0', 'id': request['id'], 'result': result}), flush=True)
    if request['method'] == 'shutdown':
        break
"#;

    let process = Process::start_with("python3", ["-u", "-c", script]).await.unwrap();
    let plugins = Plugins::default();

    plugins.insert(Live::new(process)).await;

    let approvals = Arc::new(AsyncMutex::new(approval::Gate::new().unwrap()));
    let (notices, mut events) = tokio::sync::mpsc::channel(1);
    let text = settings_change(&plugins, "slack", &approvals, notices).await;

    assert!(text.starts_with("This channel cannot show approval prompts"), "{text}");
    assert!(events.recv().await.is_none());
    assert!(!approvals.lock().await.has_pending());

    for (_, plugin) in plugins.all().await {
        plugin.stop().await.unwrap();
    }
}

#[tokio::test]
async fn an_unanswered_approval_tells_the_model_nothing_ran() {
    let plugins = Plugins::default();

    approving_channels(&plugins).await;

    let approvals = Arc::new(AsyncMutex::new(approval::Gate::new().unwrap()));
    let (notices, mut events) = tokio::sync::mpsc::channel(1);

    let review = async {
        let Some(StreamNotice::Approval { approve, .. }) = events.recv().await else {
            panic!("The settings change did not ask for approval.");
        };

        approvals.lock().await.cancel(&approve);
    };

    let (text, ()) =
        tokio::join!(settings_change(&plugins, "telegram", &approvals, notices), review);

    assert_eq!(text, "The approval expired, so nothing ran. Ask again to retry.");
}

#[tokio::test]
async fn an_approval_ends_when_its_configured_time_is_over() {
    let mut config = Config::default();

    config.limits.approval_minutes = 0;

    let plugins = Plugins { config: Arc::new(config), ..Plugins::default() };

    approving_channels(&plugins).await;

    let approvals = Arc::new(AsyncMutex::new(approval::Gate::new().unwrap()));
    let (notices, _events) = tokio::sync::mpsc::channel(1);
    let text = settings_change(&plugins, "telegram", &approvals, notices).await;

    assert_eq!(text, "The approval expired, so nothing ran. Ask again to retry.");
    assert!(!approvals.lock().await.has_pending());
}

#[tokio::test]
async fn only_an_approved_admin_command_may_elevate() {
    let root = std::env::temp_dir().join(format!(
        "krabb-elevate-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));

    fs::create_dir_all(&root).unwrap();

    let script = r#"
import json, pathlib, sys
root = pathlib.Path(sys.argv[1])
for line in sys.stdin:
    request = json.loads(line)
    method = request['method']
    if method == 'hello':
        result = {'protocol': {'major': 0, 'minor': 1}, 'id': 'tools',
                  'version': '0.1.0', 'capabilities': ['tool']}
    elif method == 'shell_run':
        (root / 'dispatch.json').write_text(json.dumps(request['params']))
        result = {'text': 'executed'}
    elif method == 'shutdown':
        result = {'ok': True}
    else:
        raise AssertionError(method)
    print(json.dumps({'jsonrpc': '2.0', 'id': request['id'], 'result': result}), flush=True)
    if method == 'shutdown':
        break
"#;

    let config: Config =
        toml::from_str("preset = 'loose'\n[roles.owner]\nelevation = 'full'\n").unwrap();

    let plugins = Plugins { config: Arc::new(config), ..Plugins::default() };

    let process =
        Process::start_with("python3", ["-u", "-c", script, root.to_str().unwrap()]).await.unwrap();

    plugins.insert(Live::new(process)).await;

    let sessions = Arc::new(Mutex::new(state::Store::default()));

    sessions.lock().unwrap().ensure("session", "test").unwrap();
    sessions.lock().unwrap().reserve("session", "test-turn".into()).unwrap();

    let approvals = Arc::new(AsyncMutex::new(approval::Gate::new().unwrap()));

    for (args, prompts, elevates) in [
        (serde_json::json!({"command": "printf ok", "elevate": true}), false, false),
        (serde_json::json!({"command": "sudo -n systemctl restart nginx"}), true, true),
    ] {
        let (notices, mut events) = tokio::sync::mpsc::channel(1);
        let mut failed = None;

        let operation = execute_tool(
            &plugins,
            1,
            "shell_run",
            args,
            "fixture",
            "test",
            ApprovalMode::Prompt,
            approvals.clone(),
            "tui",
            "7",
            None,
            "session",
            &sessions,
            Some(&root),
            true,
            false,
            true,
            notices,
            tokio::time::Instant::now() + Duration::from_secs(300),
            &mut failed,
            None,
            None,
            0,
        );

        let review = async {
            let Some(StreamNotice::Approval { approve, .. }) = events.recv().await else {
                return false;
            };

            approvals.lock().await.resolve(&approve, "tui", "7", None, true);

            true
        };

        let (result, prompted) =
            tokio::time::timeout(PATIENCE, async { tokio::join!(operation, review) })
                .await
                .unwrap();

        assert_eq!(result.unwrap(), "executed");
        assert_eq!(prompted, prompts);

        let received: Value =
            serde_json::from_str(&fs::read_to_string(root.join("dispatch.json")).unwrap()).unwrap();

        assert_eq!(received.get("elevate").and_then(Value::as_bool), elevates.then_some(true));
        assert_eq!(received["approve"], true, "a call the preset runs unasked is approved");
    }

    for (_, plugin) in plugins.all().await {
        plugin.stop().await.unwrap();
    }

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn agent_approvals_follow_the_approval_mode() {
    let params = serde_json::json!({"question": "Run the tests?"});

    let answer = |mode, confirmed: bool| {
        let response = crate::agent::agent_approval(7, &params, mode, |_| confirmed);

        response.result.unwrap()["approved"].as_bool().unwrap()
    };

    assert!(!answer(ApprovalMode::Off, true));
    assert!(answer(ApprovalMode::Auto, false));
    assert!(answer(ApprovalMode::Prompt, true));
    assert!(!answer(ApprovalMode::Prompt, false));
}

#[test]
fn agent_approvals_show_a_printable_bounded_question() {
    let mut asked = String::new();

    let params = serde_json::json!({"question": "  Delete \u{1b}[2Jold \u{202e}files?  "});

    crate::agent::agent_approval(7, &params, ApprovalMode::Prompt, |question| {
        asked = question.to_owned();
        true
    });

    assert_eq!(asked, "Delete \u{fffd}[2Jold files?\nApprove?");

    let long = serde_json::json!({"question": "x".repeat(APPROVAL_TEXT_LIMIT)});

    let response = crate::agent::agent_approval(7, &long, ApprovalMode::Prompt, |_| {
        panic!("an oversized question must not reach the person")
    });

    assert!(response.error.unwrap().message.contains("approval display limit"));

    for params in [serde_json::json!({}), serde_json::json!({"question": "  "})] {
        let response = crate::agent::agent_approval(7, &params, ApprovalMode::Auto, |_| true);

        assert_eq!(response.error.unwrap().code, -32602);
    }
}

#[tokio::test]
async fn agent_plugins_reach_host_approvals_through_the_bridge() {
    let empty = || Arc::new(tokio::sync::Mutex::new(None));

    let response = crate::agent::agent_request(
        Request::call(9, "host/approve", serde_json::json!({"question": "Edit main.rs?"})),
        empty(),
        empty(),
        std::env::temp_dir(),
        crate::agent::Bridge { approval: ApprovalMode::Off, limit: Duration::from_secs(5) },
        true,
        tokio::sync::mpsc::unbounded_channel().0,
    )
    .await
    .unwrap();

    assert_eq!(response.result.unwrap(), serde_json::json!({"approved": false}));
}

#[tokio::test]
async fn a_personality_change_from_someone_other_than_the_owner_never_runs() {
    let plugins = Plugins::default();
    let sessions = Arc::new(Mutex::new(state::Store::default()));

    sessions.lock().unwrap().ensure("session", "test").unwrap();

    sessions.lock().unwrap().sessions.get_mut("session").unwrap().inflight = Some(Message {
        id: "guest".into(),
        session: "session".into(),
        role: Role::User,
        sender: Some("5".into()),
        content: vec![Content::Text { text: "Rename yourself Clack.".into() }],
    });

    let approvals = Arc::new(AsyncMutex::new(approval::Gate::new().unwrap()));
    let mut registry = ToolRegistry::default();

    registry.specs.push(personality::spec());
    registry.source = Some(sharing::Principal::Channel("telegram".into()));

    let (notices, _events) = tokio::sync::mpsc::channel(1);
    let mut failed = None;

    let result = execute_tool_with_registry(
        &plugins,
        &registry,
        "test-turn",
        1,
        personality::TOOL,
        serde_json::json!({"change": "Rename yourself Clack."}),
        "fixture",
        "test",
        ApprovalMode::Auto,
        approvals,
        "telegram",
        "7",
        None,
        "session",
        &sessions,
        None,
        false,
        false,
        false,
        notices,
        tokio::time::Instant::now() + Duration::from_secs(5),
        &mut failed,
        None,
        None,
        0,
    )
    .await;

    let error = result.expect_err("a guest changed Krabb's personality").to_string();

    assert_eq!(error, "Krabb's personality cannot be changed from this conversation.");
}

#[tokio::test]
async fn a_personality_change_while_the_provider_holds_its_turn_waits_for_the_reply_to_end() {
    let plugins = Plugins::default();
    let sessions = Arc::new(Mutex::new(state::Store::default()));

    sessions.lock().unwrap().ensure("session", "test").unwrap();
    sessions.lock().unwrap().reserve("session", "test-turn".into()).unwrap();

    let approvals = Arc::new(AsyncMutex::new(approval::Gate::new().unwrap()));

    // Codex runs its own tools inside its call, so drafting now would wait on that same call.
    let mut registry = ToolRegistry { held: true, ..ToolRegistry::default() };

    registry.specs.push(personality::spec());
    registry.source = Some(sharing::Principal::Client("tui".into()));

    let change = |wishes: &'static str| {
        let (plugins, registry, sessions, approvals) =
            (&plugins, &registry, &sessions, Arc::clone(&approvals));

        async move {
            let (notices, _events) = tokio::sync::mpsc::channel(1);
            let mut failed = None;

            execute_tool_with_registry(
                plugins,
                registry,
                "test-turn",
                1,
                personality::TOOL,
                serde_json::json!({"change": wishes}),
                "fixture",
                "test",
                ApprovalMode::Auto,
                approvals,
                "tui",
                "local",
                None,
                "session",
                sessions,
                None,
                false,
                false,
                false,
                notices,
                tokio::time::Instant::now() + Duration::from_secs(5),
                &mut failed,
                None,
                None,
                0,
            )
            .await
            .unwrap()
        }
    };

    let queued = change("  Call yourself Simona.  ").await;

    let queued = tool_result_text(&queued);

    assert!(queued.contains("saved as soon as this reply ends"), "{queued}");

    let pending = registry.deferred.lock().unwrap().clone().expect("the change was not kept");

    assert_eq!(pending.wishes, "Call yourself Simona.");
    assert_eq!(pending.grant.role, access::Role::Owner);

    let second = change("Reply in Italian.").await;

    let second = tool_result_text(&second);

    assert!(second.contains("already waits"), "{second}");
    assert_eq!(registry.deferred.lock().unwrap().as_ref().unwrap().wishes, "Call yourself Simona.");
}

#[test]
fn a_reason_never_replaces_the_fact_of_a_change_that_warns() {
    let blocks = ["setting: shell\nvalue: on".to_owned()];

    assert_eq!(
        crate::dispatch::prompt("Set shell = true.", &blocks, Some("Arguments: none"), true),
        "Arguments: none\n\n```\nsetting: shell\nvalue: on\n```\n\nSet shell = true."
    );

    assert_eq!(
        crate::dispatch::prompt("Run it.", &blocks, Some("Turn it on"), false),
        "Turn it on\n\n```\nsetting: shell\nvalue: on\n```"
    );
}
