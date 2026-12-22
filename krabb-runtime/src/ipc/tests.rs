use super::super::{Stop, state::Store};

use super::{
    FRAME, State, active, approval_allow, approval_forget, approval_list, approval_resolve,
    cancel as cancel_request, capability_call, compaction_boundary, dispatch, is_client_disconnect,
    last_interaction_was_compaction, load, plugins, run_terminal_command, unload,
    write_stream_notice,
};

use krabb_core::{
    jsonl,
    types::{Content, IpcRequest, IpcResponse, Message, Role},
};

use serde_json::json;

use std::{
    collections::BTreeMap,
    io,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use tokio::{
    io::{BufReader, duplex},
    net::{TcpListener, TcpStream},
    sync::Semaphore,
    time::Duration,
};

mod approvals;
mod commands;
mod compaction;
mod connections;
mod dispatch;
mod lifecycle;
mod proxy;
mod settings;
mod terminal;
mod turns;

fn state() -> State {
    state_at("")
}

pub(super) fn state_at(label: &str) -> State {
    let path = test_store_path(label);
    let thread = std::thread::current()
        .name()
        .unwrap_or("test")
        .chars()
        .map(|value| if value.is_ascii_alphanumeric() { value } else { '_' })
        .collect::<String>();

    let _ = std::fs::remove_file(&path);
    let temp = std::env::temp_dir();
    let plugins = crate::Plugins::default();

    State {
        token: "secret".into(),
        sessions: Arc::new(Mutex::new(Store::load(path).unwrap())),
        stop: Arc::new(Stop::new()),
        slots: Arc::new(Semaphore::new(super::CLIENTS)),
        cancels: Arc::new(Mutex::new(BTreeMap::new())),
        root: temp.clone(),
        home: temp.join(format!("krabb-ipc-home-{}-{thread}-{label}", std::process::id())),
        approval_mode: "off".into(),
        pending: Arc::new(tokio::sync::Mutex::new(crate::approval::Gate::new().unwrap())),
        plugins,
        config: crate::Config::default(),
        channel: "telegram".into(),
        model: "codex".into(),
    }
}

#[cfg(unix)]
pub(super) async fn pending_tui_provider(mode: &str) -> Arc<State> {
    let state = state_at(mode);
    let _ = std::fs::remove_dir_all(&state.home);
    std::fs::create_dir_all(&state.home).unwrap();
    let script = r#"
import json, pathlib, sys, time
root, mode = pathlib.Path(sys.argv[1]), sys.argv[2]
for line in sys.stdin:
    request = json.loads(line)
    method = request['method']
    if method == 'hello':
        result = {'protocol': {'major': 0, 'minor': 1}, 'id': 'fixture',
                  'version': '0.1.0', 'capabilities': ['model', 'context'] if mode == 'budget' else ['model']}
    elif method == 'model.info':
        result = {'window': {'tokens': 32768, 'output': 4096}}
    elif method == 'generate':
        count = len(list(root.glob('started-*')))
        (root / f'started-{count}').touch()
        if mode == 'stream' and count == 0:
            print(json.dumps({'jsonrpc': '2.0', 'method': 'event',
                              'params': {'kind': 'text', 'text': 'started'}}), flush=True)
        if mode == 'budget' or count == 0:
            while not (root / f'release-{count}').exists():
                time.sleep(0.01)
        result = {'text': 'fresh answer', 'stop': 'stop'}
    elif method == 'shutdown':
        break
    else:
        result = {}
    print(json.dumps({'jsonrpc': '2.0', 'id': request['id'], 'result': result}), flush=True)
"#;

    let process = krabb_core::plugin::Process::start_with(
        "python3",
        ["-u", "-c", script, state.home.to_str().unwrap(), mode],
    )
    .await
    .unwrap();

    state.plugins.insert(crate::Live::new(process)).await;

    {
        let mut sessions = state.sessions.lock().unwrap();
        sessions.create("turn", "fixture").unwrap();

        for index in 0..if mode == "stream" { 1 } else { 4 } {
            sessions
                .append(
                    "turn",
                    Message {
                        id: format!("user-{index}"),
                        session: "turn".into(),
                        role: Role::User,
                        sender: Some("tui".into()),
                        content: vec![Content::Text { text: "x".repeat(30 * 1024) }],
                    },
                )
                .unwrap();
        }

        sessions.reserve("turn", "owner".into()).unwrap();
    }

    Arc::new(state)
}

#[cfg(unix)]
const TUI_REQUEST_WAIT: Duration = Duration::from_secs(15);

#[cfg(unix)]
pub(super) async fn wait_for_tui_request(state: &State, index: usize) {
    let started = state.home.join(format!("started-{index}"));

    tokio::time::timeout(TUI_REQUEST_WAIT, async {
        while !started.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!("the fixture provider did not receive generate request {index} in time")
    });
}

#[cfg(unix)]
async fn advance_tui_time(seconds: u64) {
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(seconds)).await;
    tokio::time::resume();
}

pub(super) fn test_store_path(label: &str) -> PathBuf {
    let thread = std::thread::current()
        .name()
        .unwrap_or("test")
        .chars()
        .map(|value| if value.is_ascii_alphanumeric() { value } else { '_' })
        .collect::<String>();

    std::env::temp_dir()
        .join(format!("krabb-ipc-test-{}-{thread}-{label}.json", std::process::id()))
}
