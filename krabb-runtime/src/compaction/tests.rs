use super::*;
use serde_json::json;

const FIXTURE: &str = r#"
import json, sys, time
native = sys.argv[1] == 'native'
mode = sys.argv[2]
calls = []
for line in sys.stdin:
    req = json.loads(line)
    method = req['method']
    calls.append(req)
    if method == 'shutdown': break
    if method == 'hello':
        result = {'id':'fixture','version':'0.1.0','protocol':{'major':0,'minor':1},
                  'capabilities':['model','context']}
        if mode == 'legacy': result['capabilities'] = ['model']
    elif method == 'model.info':
        result = {'window':{'tokens':4096,'output':2048},'compact':native}
        if mode.startswith('execution'):
            result['execution'] = {'deployment':'local','identity':'fixture-v1',
                'streaming':True,'cancellation':False,'usage':True,
                'recoverable':False,'deadlines':True}
        if mode == 'execution-invalid': result['execution']['identity'] = 'https://unsafe'
        if mode == 'execution-windowless': del result['window']
        if mode == 'wide': result['window'] = {'tokens':1000000,'output':4096}
        if mode == 'unknown': result = {}
        if mode == 'searching': result.update(search=True, without_search={'tokens':1000000,'output':4096})
    elif method == 'calls':
        result = calls
    elif method == 'model.compact' or req['params'].get('generation',{}).get('summary'):
        if mode == 'fallback' and method == 'model.compact':
            print(json.dumps({'jsonrpc':'2.0','id':req['id'],'error':{'code':-32000,'message':'Native compaction unavailable'}}),flush=True)
            continue
        if mode == 'execution-slow': time.sleep(0.05)
        if mode == 'empty': value = ''
        elif mode == 'huge': value = 'summary ' * 1000
        else: value = 'User prefers tea. A file was already created. No action should be repeated.'
        result = {'text':value,'stop':'stop'}
        if mode == 'tool': result['events'] = [{'kind':'tool','name':'shell','args':{}}]
    else:
        result = {'text':'pong','stop':'stop'}
        if mode == 'continuation': result['events'] = [
            {'kind':'tool','name':'read','id':'call-1','args':{},'thought_signature':'signed'},
            {'kind':'context','state':{'provider':'fixture','model':'small','data':'opaque'}}]
    print(json.dumps({'jsonrpc':'2.0','id':req['id'],'result':result}),flush=True)
"#;

async fn provider(native: bool, mode: &str) -> crate::process::Process {
    crate::process::Process::start_with(
        "python3",
        ["-u", "-c", FIXTURE, if native { "native" } else { "summary" }, mode],
    )
    .await
    .unwrap()
}

fn input() -> ModelRequest {
    let mut messages = vec![text("session", Role::System, "Never execute shell commands.".into())];

    for index in 0..6 {
        let mut message =
            text("session", Role::User, format!("{index}: {}", "Earlier details. ".repeat(150)));

        message.id = format!("old-{index}");
        messages.push(message);
    }

    let mut current = text("session", Role::User, "ping".into());

    current.id = "latest".into();
    messages.push(current);

    ModelRequest {
        generation: None,
        model: "small".into(),
        workspace: None,
        messages,
        stream: false,
        tools: vec![],
    }
}

async fn generate(process: &mut crate::process::Process, input: &ModelRequest) -> Result<()> {
    let response = process.call(Request::call(2, "generate", serde_json::to_value(input)?)).await?;

    if let Some(error) = response.error {
        return Err(Error::Limit(error.message));
    }

    Ok(())
}

fn last_generate(calls: &[serde_json::Value]) -> &serde_json::Value {
    calls.iter().rev().find(|call| call["method"] == "generate").unwrap()
}

async fn calls(process: &mut crate::process::Process) -> Vec<serde_json::Value> {
    serde_json::from_value(
        process.call(Request::call(3, "calls", json!({}))).await.unwrap().result.unwrap(),
    )
    .unwrap()
}

#[tokio::test]
async fn shared_calls_compact_before_generation_and_reuse_bounded_summaries() {
    for native in [false, true] {
        let mut process = provider(native, "normal").await;
        let mut input = input();
        let original = input.messages.clone();

        generate(&mut process, &input).await.unwrap();

        let first = calls(&mut process).await;
        let summaries = first
            .iter()
            .filter(|call| {
                call["method"] == "model.compact" || call["params"]["generation"]["summary"] == true
            })
            .count();

        assert!(summaries > 1 && summaries <= BATCHES);
        assert_eq!(input.messages, original);

        let final_call = first.iter().rev().find(|call| call["method"] == "generate").unwrap();
        let prepared: ModelRequest = serde_json::from_value(final_call["params"].clone()).unwrap();

        assert!(context::estimate(&prepared.messages, &[]) <= 2048);
        assert_eq!(prepared.messages[0], input.messages[0]);
        assert_eq!(prepared.messages.last(), input.messages.last());
        assert!(
            prepared.messages.iter().any(|message| message.sender.as_deref() == Some("compaction"))
        );

        assert_eq!(prepared.generation.unwrap().output, 2048);

        for call in first.iter().filter(|call| call["params"]["generation"]["summary"] == true) {
            assert_eq!(call["params"]["generation"]["output"], 2048);
            assert!(call["params"].get("tools").is_none());
            assert_eq!(call["params"]["stream"], false);
            let prompt: ModelRequest = serde_json::from_value(call["params"].clone()).unwrap();

            assert!(context::estimate(&prompt.messages, &[]) <= 2048);
        }

        input.messages.push(text("session", Role::Assistant, "pong".into()));
        input.messages.push(text("session", Role::User, "next".into()));
        generate(&mut process, &input).await.unwrap();

        let second = calls(&mut process).await;

        assert_eq!(second.iter().filter(|call| call["method"] == "model.info").count(), 1);
        assert_eq!(
            second
                .iter()
                .filter(|call| {
                    call["method"] == "model.compact"
                        || call["params"]["generation"]["summary"] == true
                })
                .count(),
            summaries
        );

        process.stop().await.unwrap();
    }
}

#[tokio::test]
async fn changed_history_invalidates_summary_and_other_sessions_do_not_inherit_it() {
    let mut process = provider(false, "normal").await;

    let mut input = input();

    generate(&mut process, &input).await.unwrap();

    let record = process.context.record("small", None, "session").unwrap();

    assert!(process.context.record("other", None, "session").is_none());
    assert!(process.context.record("small", Some("other"), "session").is_none());
    assert!(process.context.record("small", None, "other").is_none());

    input.messages[1].content = vec![Content::Text { text: "A corrected preference.".into() }];

    assert!(!record.apply(&mut input.messages.clone()).unwrap());
    assert!(!record.apply(&mut vec![]).unwrap());

    let decoded: Record = serde_json::from_value(serde_json::to_value(record).unwrap()).unwrap();
    let mut original = self::input();

    assert!(decoded.apply(&mut original.messages).unwrap());

    process.stop().await.unwrap();
}

#[tokio::test]
async fn oversized_summaries_are_bounded_and_irreducible_current_turns_fail() {
    let mut process = provider(false, "huge").await;
    let mut input = input();

    generate(&mut process, &input).await.unwrap();

    let record = process.context.record("small", None, "session").unwrap();

    assert!(context::estimate(&[record.summary], &[]) < 1024);

    input.messages.last_mut().unwrap().content = vec![Content::Text { text: "x".repeat(10_000) }];

    let error = generate(&mut process, &input).await.unwrap_err();

    assert!(error.to_string().contains("current turn exceed"));

    process.stop().await.unwrap();
}

#[tokio::test]
async fn empty_compaction_is_reported_instead_of_silently_discarding_history() {
    let mut process = provider(false, "empty").await;
    let error = generate(&mut process, &input()).await.unwrap_err();

    assert!(error.to_string().contains("empty compaction summary"));
    assert!(process.context.record("small", None, "session").is_none());

    process.stop().await.unwrap();
}

#[tokio::test]
async fn summaries_survive_restart_without_replacing_the_stored_transcript() {
    let root = crate::tests::test_root("shared-compaction-store");

    std::fs::create_dir_all(&root).unwrap();

    let path = root.join("sessions.json");
    let mut store = crate::state::Store::load(&path).unwrap();

    store.create("session", "small").unwrap();

    let input = input();

    for message in &input.messages {
        store.append("session", message.clone()).unwrap();
    }

    store.set_status("session", "working").unwrap();

    let mut process = provider(false, "normal").await;

    generate(&mut process, &input).await.unwrap();

    let record = process.context.record("small", None, "session").unwrap();

    assert!(!store.compact("missing", &record).unwrap());
    assert!(store.compact("session", &record).unwrap());
    assert!(!store.compact("session", &record).unwrap());
    assert_eq!(store.sessions["session"].messages, input.messages);

    process.stop().await.unwrap();

    let mut restored = crate::state::Store::load(&path).unwrap();
    let compacted = restored.sessions["session"].context();

    assert!(compacted.len() < input.messages.len());
    assert_eq!(compacted.last(), input.messages.last());
    assert!(compacted.iter().any(|message| message.sender.as_deref() == Some("compaction")));
    assert_eq!(restored.sessions["session"].messages, input.messages);

    for index in 0..105 {
        let mut message = text("session", Role::User, format!("Later message {index}"));

        message.id = format!("later-{index}");
        restored.append("session", message).unwrap();
    }

    let rolled = crate::state::Store::load(&path).unwrap();

    assert!(
        rolled.sessions["session"].messages.len() <= krabb_core::session::MESSAGE_HISTORY_LIMIT
    );

    assert!(
        rolled.sessions["session"]
            .context()
            .iter()
            .any(|message| message.sender.as_deref() == Some("compaction"))
    );

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn batches_bound_unicode_work_and_do_not_copy_image_data() {
    let messages = vec![text("session", Role::User, "你好🙂".repeat(100))];
    let batches = batches(&messages, 128).unwrap();

    assert!(batches.iter().all(|batch| context::text_tokens(batch) <= 128));
    assert_eq!(batches.concat(), format!("User: {}\n", "你好🙂".repeat(100)));

    assert_eq!(
        super::batches(&[text("s", Role::User, "x".repeat(100_000))], 128).unwrap().len(),
        BATCHES
    );

    assert!(
        super::batches(
            &[
                text("s", Role::User, "x".repeat(100_000)),
                text("s", Role::User, "Important recent detail".into()),
            ],
            128
        )
        .is_err()
    );

    let mut image = text("s", Role::User, "".into());

    image.content = vec![Content::Image { uri: "x".repeat(100_000), alt: None }];

    assert_eq!(super::batches(&[image], 128).unwrap().concat(), "User: [image]\n");
}

#[tokio::test]
async fn native_compaction_failure_falls_back_without_executing_tools() {
    let mut process = provider(true, "fallback").await;

    generate(&mut process, &input()).await.unwrap();

    let requests = calls(&mut process).await;

    assert_eq!(requests.iter().filter(|request| request["method"] == "model.compact").count(), 1);
    assert!(requests.iter().any(|request| request["params"]["generation"]["summary"] == true));

    process.stop().await.unwrap();

    let mut process = provider(false, "tool").await;

    assert!(
        generate(&mut process, &input())
            .await
            .unwrap_err()
            .to_string()
            .contains("requested a tool")
    );

    process.stop().await.unwrap();
}

/// The first turn may not search and has the whole window. Then somebody turns search on, whose
/// window is smaller, and the same conversation has to fit it.
#[tokio::test]
async fn a_long_conversation_is_summarized_once_search_is_on() {
    let mut process = provider(false, "searching").await;
    let mut input = input();

    input.generation =
        Some(Generation { output: 4096, limits: None, summary: false, search: false });

    generate(&mut process, &input).await.unwrap();

    let first = calls(&mut process).await;

    let sent: ModelRequest =
        serde_json::from_value(last_generate(&first)["params"].clone()).unwrap();

    assert_eq!(sent.messages, input.messages);
    assert_eq!(sent.generation.unwrap().output, 4096);

    let whole = context::estimate(&input.messages, &[]);

    input.generation = None;
    generate(&mut process, &input).await.unwrap();

    let second = calls(&mut process).await;

    let sent: ModelRequest =
        serde_json::from_value(last_generate(&second)["params"].clone()).unwrap();

    let generation = sent.generation.unwrap();

    assert!(generation.search);
    assert_eq!(generation.output, 2048);
    assert!(context::estimate(&sent.messages, &[]) <= 2048);
    assert!(sent.messages.iter().any(|message| message.sender.as_deref() == Some("compaction")));
    assert_eq!(sent.messages.last(), input.messages.last());

    // The summary itself does not search, so all of the history fits into one request.
    let summaries = second.iter().filter(|call| call["params"]["generation"]["summary"] == true);

    assert!(whole > 2048);
    assert_eq!(summaries.count(), 1);

    process.stop().await.unwrap();
}

#[tokio::test]
async fn a_reply_says_how_much_of_the_window_its_request_took() {
    let mut process = provider(false, "searching").await;
    let input = input();
    let request = Request::call(2, "generate", serde_json::to_value(&input).unwrap());
    let reply = process.call(request).await.unwrap().result.unwrap();
    let usage: ContextUsage = serde_json::from_value(reply["context_usage"].clone()).unwrap();

    // The history was summarized first, so it does not fill the window any more.

    assert_eq!(usage.limit, 4096);
    assert!(usage.used > 0 && usage.used <= 2048, "{usage:?}");

    process.stop().await.unwrap();
}

#[test]
fn context_use_is_measured_against_the_window_that_applies() {
    let prepared = Some(ContextUsage { used: 1_200, limit: 128_000 });

    let measured = |reply: serde_json::Value| {
        let mut response = Response::ok(1, reply);

        measure(&mut response, prepared);

        let usage = &response.result.unwrap()["context_usage"];

        (usage["used"].as_u64().unwrap(), usage["limit"].as_u64().unwrap())
    };

    // A provider that counts by itself, such as Codex, may know a larger window.
    let own = json!({"used": 5_000, "limit": 400_000});

    assert_eq!(measured(json!({"context_usage": own})), (5_000, 128_000));
    assert_eq!(measured(json!({"input": 900, "output": 100})), (1_000, 128_000));
    assert_eq!(measured(json!({"input": 3_600, "output": 100})), (1_300, 128_000));
    assert_eq!(measured(json!({"text": "pong"})), (1_200, 128_000));
}

#[tokio::test]
async fn unknown_budgets_send_only_recent_history() {
    let mut process = provider(false, "unknown").await;
    let mut input = input();

    input.messages = (0..150)
        .map(|index| {
            let mut message = text("session", Role::User, format!("Note {index}"));

            message.id = format!("{index}");
            message
        })
        .collect();

    generate(&mut process, &input).await.unwrap();

    let requests = calls(&mut process).await;
    let sent = requests.iter().find(|request| request["method"] == "generate").unwrap();
    let messages = sent["params"]["messages"].as_array().unwrap();

    assert_eq!(messages.len(), super::UNBUDGETED);
    assert_eq!(messages[0]["id"], "0", "the opening request stays");
    assert_eq!(messages[1]["id"], "51");
    assert_eq!(messages.last().unwrap()["id"], "149");

    process.stop().await.unwrap();
}

#[tokio::test]
async fn unknown_budgets_keep_the_summary_and_do_not_count_system_messages() {
    let mut process = provider(false, "unknown").await;
    let mut input = input();

    input.messages = (0..150)
        .map(|index| {
            let mut message = text("session", Role::User, format!("Note {index}"));

            message.id = format!("{index}");
            message
        })
        .collect();

    input.messages[0].role = Role::System;

    input.messages[1].role = Role::Assistant;
    input.messages[1].sender = Some(super::SUMMARY.into());

    generate(&mut process, &input).await.unwrap();

    let requests = calls(&mut process).await;
    let sent = requests.iter().find(|request| request["method"] == "generate").unwrap();
    let messages = sent["params"]["messages"].as_array().unwrap();

    assert_eq!(messages.len(), super::UNBUDGETED + 1);
    assert_eq!((messages[0]["id"].as_str(), messages[1]["id"].as_str()), (Some("0"), Some("1")));
    assert_eq!(messages.last().unwrap()["id"], "149");

    process.stop().await.unwrap();
}

#[tokio::test]
async fn unknown_budgets_preserve_requests_and_wide_windows_compact_before_retention() {
    let mut process = provider(false, "unknown").await;
    let input = input();

    generate(&mut process, &input).await.unwrap();

    let requests = calls(&mut process).await;
    let sent = requests.iter().find(|request| request["method"] == "generate").unwrap();

    assert_eq!(sent["params"], serde_json::to_value(&input).unwrap());

    process.stop().await.unwrap();

    let mut process = provider(false, "wide").await;
    let mut input = input;

    input.messages = (0..krabb_core::session::MESSAGE_HISTORY_LIMIT - 10)
        .map(|index| {
            let mut message = text("session", Role::User, format!("Preference {index}"));

            message.id = format!("{index}");
            message
        })
        .collect();

    generate(&mut process, &input).await.unwrap();

    let requests = calls(&mut process).await;

    assert!(requests.iter().any(|request| request["params"]["generation"]["summary"] == true));

    process.stop().await.unwrap();
}

#[tokio::test]
async fn prepared_images_do_not_invalidate_persisted_summaries() {
    let mut original = input();

    original.messages[1]
        .content
        .push(Content::Image { uri: "media/image.png".into(), alt: Some("A graph".into()) });

    let mut prepared = original.clone();

    let Content::Image { uri, .. } = prepared.messages[1].content.last_mut().unwrap() else {
        panic!("image missing")
    };

    *uri = "data:image/png;base64,AA==".into();

    let mut process = provider(false, "normal").await;

    generate(&mut process, &prepared).await.unwrap();

    let record = process.context.record("small", None, "session").unwrap();

    assert!(record.apply(&mut original.messages).unwrap());

    process.stop().await.unwrap();
}

#[tokio::test]
async fn oversized_wire_history_is_compacted_before_frame_truncation() {
    let mut input = input();

    input.messages[1].content = vec![Content::Image {
        uri: "x".repeat(krabb_core::jsonl::MAX),
        alt: Some("Old image".into()),
    }];

    let request = crate::context_request(2, &input.model, &input.messages, &[], None).unwrap();
    let Request::Call { params, .. } = &request else { unreachable!() };

    assert_eq!(params["messages"].as_array().unwrap().len(), input.messages.len());

    let mut process = provider(false, "wide").await;

    process.call(request).await.unwrap();

    let requests = calls(&mut process).await;

    assert!(requests.iter().any(|request| request["params"]["generation"]["summary"] == true));

    assert!(
        requests
            .iter()
            .all(|request| serde_json::to_vec(request).unwrap().len() < krabb_core::jsonl::MAX)
    );

    process.stop().await.unwrap();
}

#[tokio::test]
async fn model_bridges_recover_continuation_without_exposing_or_executing_it() {
    let mut process = provider(false, "continuation").await;
    let mut input = input();

    input.messages = vec![text("session", Role::User, "Read the release notes.".into())];
    generate(&mut process, &input).await.unwrap();

    let mut assistant = text("session", Role::Assistant, String::new());

    assistant.id = "tool-turn".into();

    assistant.content = vec![Content::ToolCall {
        name: "read".into(),
        args: json!({}),
        id: Some("call-1".into()),
        thought_signature: None,
    }];

    input.messages.push(assistant);
    input.messages.push(text("session", Role::Tool, "Notes".into()));

    process
        .call_full_async(
            Request::call(3, "generate", serde_json::to_value(&input).unwrap()),
            |_| async { Ok(()) },
            |_| async { panic!("No host action should execute") },
        )
        .await
        .unwrap();

    let requests = calls(&mut process).await;

    let generated =
        requests.iter().filter(|request| request["method"] == "generate").collect::<Vec<_>>();

    let replayed: ModelRequest = serde_json::from_value(generated[1]["params"].clone()).unwrap();

    assert!(
        matches!(&replayed.messages[1].content[0], Content::ToolCall { thought_signature:Some(signature), .. } if signature == "signed")
    );

    assert!(
        matches!(&replayed.messages[1].content[1], Content::Context { state } if state.data == "opaque")
    );

    assert!(
        !replayed.messages[1]
            .content
            .iter()
            .map(Content::render)
            .collect::<String>()
            .contains("opaque")
    );

    process.stop().await.unwrap();
}

#[test]
fn all_intelligence_manifests_accept_the_normalized_context_capability() {
    for source in [
        include_str!("../../../krabb-plugins/intelligence/anthropic/krabb-plugin.toml"),
        include_str!("../../../krabb-plugins/intelligence/codex/krabb-plugin.toml"),
        include_str!("../../../krabb-plugins/intelligence/gemini/krabb-plugin.toml"),
        include_str!("../../../krabb-plugins/intelligence/ollama/krabb-plugin.toml"),
        include_str!("../../../krabb-plugins/intelligence/openai/krabb-plugin.toml"),
        include_str!("../../../krabb-plugins/intelligence/openrouter/krabb-plugin.toml"),
    ] {
        let manifest: crate::Manifest = toml::from_str(source).unwrap();

        manifest.validate().unwrap();

        assert!(manifest.capabilities.iter().any(|capability| capability == "context"));
    }
}

#[tokio::test]
async fn long_history_makes_bounded_progress_and_still_answers_the_current_ping() {
    let mut process = provider(false, "normal").await;

    let mut input = input();
    let current = input.messages.pop().unwrap();

    input.messages.truncate(1);

    for index in 0..80 {
        let mut message = text("session", Role::User, "Old conversation details. ".repeat(250));

        message.id = format!("history-{index}");
        input.messages.push(message);
    }

    input.messages.push(current.clone());
    generate(&mut process, &input).await.unwrap();

    let requests = calls(&mut process).await;

    let summaries = requests
        .iter()
        .filter(|request| request["params"]["generation"]["summary"] == true)
        .count();

    assert!(summaries > 0 && summaries <= BATCHES);

    let sent: ModelRequest = serde_json::from_value(
        requests.iter().rev().find(|request| request["method"] == "generate").unwrap()["params"]
            .clone(),
    )
    .unwrap();

    assert_eq!(sent.messages.last().unwrap(), &current);
    assert_eq!(sent.messages[0], input.messages[0]);
    assert!(sent.messages.iter().any(|item| item.sender.as_deref() == Some("compaction")));
    assert!(context::estimate(&sent.messages, &sent.tools) <= 2048);

    let record = process.context.record("small", None, "session").unwrap();
    let mut persisted = input.messages.clone();

    assert!(record.apply(&mut persisted).unwrap());
    assert!(persisted.iter().any(|item| item.id == "history-79"));

    process.stop().await.unwrap();
}

#[tokio::test]
async fn local_context_limits_are_rejections_and_leave_the_process_usable() {
    let mut process = provider(false, "normal").await;
    let mut input = input();

    input.messages = vec![text("session", Role::User, "large ".repeat(8000))];

    let response = process
        .call(Request::call(2, "generate", serde_json::to_value(input).unwrap()))
        .await
        .unwrap();

    assert!(response.error.unwrap().message.contains("current turn exceed"));

    let requests = calls(&mut process).await;

    assert_eq!(requests.iter().filter(|request| request["method"] == "hello").count(), 1);
    assert!(!requests.iter().any(|request| request["method"] == "generate"));

    process.stop().await.unwrap();
}

#[tokio::test]
async fn empty_or_tool_compaction_replies_are_rejections_without_restarting_the_process() {
    for mode in ["empty", "tool"] {
        let mut process = provider(false, mode).await;

        let response = process
            .call(Request::call(2, "generate", serde_json::to_value(input()).unwrap()))
            .await
            .unwrap();

        assert!(response.error.is_some());

        let requests = calls(&mut process).await;

        assert_eq!(requests.iter().filter(|request| request["method"] == "hello").count(), 1);

        process.stop().await.unwrap();
    }
}

#[tokio::test]
async fn negotiated_deadlines_reach_compaction_and_generation_within_the_host_allowance() {
    let mut process = provider(false, "execution").await;

    let response = process
        .call_stream_timeout_async(
            Request::call(2, "generate", serde_json::to_value(input()).unwrap()),
            Duration::from_secs(2),
            |_| async { Ok(()) },
        )
        .await
        .unwrap();

    assert!(response.error.is_none());

    let requests = calls(&mut process).await;

    let generations =
        requests.iter().filter(|request| request["method"] == "generate").collect::<Vec<_>>();

    assert!(generations.len() > 1);
    assert!(generations.iter().any(|request| request["params"]["generation"]["summary"] == true));

    for request in generations {
        let limits: krabb_core::execution::Limits =
            serde_json::from_value(request["params"]["generation"]["limits"].clone()).unwrap();

        limits.validate().unwrap();

        assert!(limits.total_millis <= 2_000);
    }

    let mut input = input();

    input.messages = vec![input.messages.pop().unwrap()];

    input.generation = Some(Generation {
        output: 512,
        summary: false,
        search: false,
        limits: Some(krabb_core::execution::Limits {
            first_millis: 3_000,
            idle_millis: 4_000,
            total_millis: 10_000,
            ceiling_millis: None,
        }),
    });

    process
        .call_stream_timeout_async(
            Request::call(2, "generate", serde_json::to_value(&input).unwrap()),
            Duration::from_secs(2),
            |_| async { Ok(()) },
        )
        .await
        .unwrap();

    let requests = calls(&mut process).await;
    let last = requests.iter().rfind(|request| request["method"] == "generate").unwrap();

    let restricted: krabb_core::execution::Limits =
        serde_json::from_value(last["params"]["generation"]["limits"].clone()).unwrap();

    assert!(restricted.total_millis <= 2_000);
    assert_eq!(restricted.first_millis, restricted.total_millis);
    assert_eq!(restricted.idle_millis, restricted.total_millis);

    input.generation = Some(Generation {
        output: 512,
        summary: false,
        search: false,
        limits: Some(krabb_core::execution::Limits {
            first_millis: 100,
            idle_millis: 200,
            total_millis: 1_000,
            ceiling_millis: None,
        }),
    });

    generate(&mut process, &input).await.unwrap();

    let requests = calls(&mut process).await;
    let last = requests.iter().rfind(|request| request["method"] == "generate").unwrap();

    assert_eq!(
        last["params"]["generation"]["limits"],
        json!({
            "first_millis":100,"idle_millis":200,"total_millis":1_000,
        })
    );

    process.stop().await.unwrap();
}

#[tokio::test]
async fn negotiated_deadlines_reach_a_request_without_a_window_or_generation() {
    let mut process = provider(false, "execution-windowless").await;
    let mut input = input();

    input.generation = None;

    generate(&mut process, &input).await.unwrap();

    let requests = calls(&mut process).await;
    let last = requests.iter().rfind(|request| request["method"] == "generate").unwrap();

    let limits: krabb_core::execution::Limits =
        serde_json::from_value(last["params"]["generation"]["limits"].clone()).unwrap();

    limits.validate().unwrap();

    assert_eq!(last["params"]["generation"]["output"], crate::inference::WINDOW_OUTPUT);

    process.stop().await.unwrap();
}

#[tokio::test]
async fn legacy_or_invalid_metadata_never_silently_accepts_requested_deadlines() {
    for mode in ["normal", "legacy", "execution-invalid"] {
        let mut process = provider(false, mode).await;
        let mut input = input();

        input.messages = vec![input.messages.pop().unwrap()];

        input.generation = Some(Generation {
            output: 512,
            summary: false,
            search: false,
            limits: Some(krabb_core::execution::Limits {
                first_millis: 100,
                idle_millis: 200,
                total_millis: 1_000,
                ceiling_millis: None,
            }),
        });

        assert!(generate(&mut process, &input).await.is_err());

        let requests = calls(&mut process).await;

        assert!(!requests.iter().any(|request| request["method"] == "generate"));

        process.stop().await.unwrap();
    }

    let mut process = provider(false, "normal").await;
    let mut input = input();

    input.messages = vec![input.messages.pop().unwrap()];
    generate(&mut process, &input).await.unwrap();

    let requests = calls(&mut process).await;
    let sent = requests.iter().find(|request| request["method"] == "generate").unwrap();

    assert!(sent["params"]["generation"].get("limits").is_none());

    process.stop().await.unwrap();
}

#[tokio::test]
async fn restarting_the_provider_refreshes_execution_metadata_before_another_generation() {
    let mut process = provider(false, "execution").await;
    let mut input = input();

    input.messages = vec![input.messages.pop().unwrap()];
    generate(&mut process, &input).await.unwrap();
    process.restart().await.unwrap();
    generate(&mut process, &input).await.unwrap();

    let requests = calls(&mut process).await;
    let metadata = requests.iter().position(|request| request["method"] == "model.info").unwrap();
    let generation = requests.iter().position(|request| request["method"] == "generate").unwrap();

    assert!(metadata < generation);
    assert!(requests[generation]["params"]["generation"]["limits"].is_object());

    process.stop().await.unwrap();
}

#[tokio::test]
async fn time_spent_summarizing_is_not_granted_again_to_later_inference_calls() {
    let mut process = provider(false, "execution-slow").await;

    let response = process
        .call_stream_timeout_async(
            Request::call(2, "generate", serde_json::to_value(input()).unwrap()),
            Duration::from_secs(2),
            |_| async { Ok(()) },
        )
        .await
        .unwrap();

    assert!(response.error.is_none());

    let requests = calls(&mut process).await;

    let generations =
        requests.iter().filter(|request| request["method"] == "generate").collect::<Vec<_>>();

    assert!(generations.len() > 1);

    let allowances = generations
        .iter()
        .map(|request| request["params"]["generation"]["limits"]["total_millis"].as_u64().unwrap())
        .collect::<Vec<_>>();

    for window in allowances.windows(2) {
        assert!(window[1].saturating_add(40) <= window[0]);
    }

    let last = generations.last().unwrap();

    assert_eq!(last["params"]["generation"]["summary"], false);

    process.stop().await.unwrap();
}

#[tokio::test]
async fn only_the_renewable_answer_carries_a_renewal_ceiling() {
    let mut process = provider(false, "execution-slow").await;
    let mut input = input();

    input.generation = Some(Generation {
        output: 512,
        summary: false,
        search: false,
        limits: Some(krabb_core::execution::Limits {
            first_millis: 1_500,
            idle_millis: 1_500,
            total_millis: 1_500,
            ceiling_millis: Some(1_800),
        }),
    });

    let response = process
        .call_stream_timeout_async(
            Request::call(2, "generate", serde_json::to_value(input).unwrap()),
            Duration::from_secs(2),
            |_| async { Ok(()) },
        )
        .await
        .unwrap();

    assert!(response.error.is_none());

    let requests = calls(&mut process).await;
    let generations = requests.iter().filter(|request| request["method"] == "generate");

    let (summaries, answers): (Vec<_>, Vec<_>) =
        generations.partition(|request| request["params"]["generation"]["summary"] == true);

    assert!(!summaries.is_empty());

    for summary in summaries {
        assert!(summary["params"]["generation"]["limits"]["ceiling_millis"].is_null());
    }

    assert!(answers.iter().all(|answer| {
        answer["params"]["generation"]["limits"]["ceiling_millis"].as_u64().is_some()
    }));

    process.stop().await.unwrap();
}
