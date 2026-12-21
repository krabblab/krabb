use super::*;
use krabb_core::task::Run;

/// A tool plugin that crashes on a write to `crash`, answers a write to `garbled` with a result
/// the host cannot read, and refuses any other write.
async fn writer(fixture: &Fixture) {
    let script = r#"
import json, sys
for line in sys.stdin:
    request = json.loads(line)
    if 'id' not in request:
        continue
    method = request.get('method')
    if method == 'hello':
        result = {'protocol':{'major':0,'minor':1},'id':'tools',
                  'version':'0.1.0','capabilities':['tool']}
    elif method == 'shutdown':
        result = {'ok':True}
    elif 'crash' in line:
        sys.exit(1)
    elif 'garbled' in line:
        result = {'content':[{'kind':'text','text':'saved'}] * 9}
    else:
        print(json.dumps({'jsonrpc':'2.0','id':request['id'],'error':{
            'code':-32000,'message':'The disk quota is exceeded.'}}), flush=True)
        continue
    print(json.dumps({'jsonrpc':'2.0','id':request['id'],'result':result}), flush=True)
    if method == 'shutdown':
        break
"#;

    let process = Process::start_with("python3", ["-u", "-c", script]).await.unwrap();

    fixture.context.plugins.insert(Live::new(process)).await;
}

fn running(fixture: &Fixture) -> Run {
    let mut store = fixture.context.sessions.lock().unwrap();

    store.ensure_task(&fixture.id, "model").unwrap();

    let task = store.claim_task(&fixture.id, unix_seconds()).unwrap();

    store
        .begin(
            &fixture.id,
            Message {
                id: "step".into(),
                session: fixture.id.clone(),
                role: Role::User,
                sender: None,
                content: vec![Content::Text { text: "Save the report.".into() }],
            },
        )
        .unwrap();

    Run { id: task.id, generation: task.step }
}

async fn write(fixture: &Fixture, run: &Run, path: &str) -> String {
    let registry = ToolRegistry { run: Some(run.clone()), ..crate::legacy_tool_registry(None) };
    let (notices, _events) = tokio::sync::mpsc::channel(4);
    let args = json!({"name": "file_write", "args": {"path": path, "text": "report"}});

    let response = crate::host_tool_with_registry(
        Request::call(7, "host/tool", args),
        &fixture.context.plugins,
        &fixture.context.sessions,
        &fixture.id,
        "codex",
        "model",
        None,
        true,
        false,
        false,
        ApprovalMode::Auto,
        Arc::clone(&fixture.context.approvals),
        "telegram",
        "7",
        None,
        notices,
        Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        registry,
        "turn".into(),
        tokio::time::Instant::now() + Duration::from_secs(10),
        None,
        None,
    )
    .await
    .unwrap();

    response.error.expect("the write fails").message
}

#[tokio::test]
async fn a_refused_change_reaches_the_model_and_leaves_the_task_certain() {
    let fixture = super::operations::fixture();

    writer(&fixture).await;

    let run = running(&fixture);

    assert_eq!(write(&fixture, &run, "refused").await, "The disk quota is exceeded.");

    let task = &fixture.context.sessions.lock().unwrap().tasks[&fixture.id];

    assert!(!task.uncertain, "a reported refusal changed nothing the model was not told");
    assert!(task.unsafe_step, "the step still attempted a change");
}

#[tokio::test]
async fn a_change_whose_plugin_crashed_mid_call_pauses_the_task() {
    let fixture = super::operations::fixture();

    writer(&fixture).await;

    let run = running(&fixture);

    write(&fixture, &run, "crash").await;

    let task = &fixture.context.sessions.lock().unwrap().tasks[&fixture.id];

    assert!(task.uncertain, "the write may have happened before the plugin died");
}

#[tokio::test]
async fn a_change_answered_with_an_unreadable_result_pauses_the_task() {
    let fixture = super::operations::fixture();

    writer(&fixture).await;

    let run = running(&fixture);

    assert_eq!(
        write(&fixture, &run, "garbled").await,
        "Tool result contains too many content items."
    );

    let task = &fixture.context.sessions.lock().unwrap().tasks[&fixture.id];

    assert!(task.uncertain, "the write may have happened even though its answer was unusable");
}
