#![forbid(unsafe_code)]

//! Runs `krabb a2a serve` against a real daemon. One binary plays every part: the daemon, the
//! CLI, the A2A plugin, and a model, so the check runs the same on every platform.

use krabb_core::{
    plugin::{Emitter, serve_events},
    types::{Capability, Hello, Protocol, Request, Response},
};

use serde_json::{Value, json};

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{ExitCode, Stdio},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
    process::{Child, Command},
};

const ANSWER: &str = "Take the morning train.";
const INSTRUCTIONS: &str = "Plan trips by rail.";

/// A prompt the model answers by asking for a tool that does not exist, which blocks the task.
const STUCK: &str = "Look it up in the missing index.";
const MISSING_TOOL: &str = "missing_index";

#[tokio::main(worker_threads = 2)]
async fn main() -> ExitCode {
    let executable = std::env::current_exe().unwrap();

    let role = match executable.file_stem().and_then(|name| name.to_str()) {
        Some("krabb-plugin-a2a") => Some("a2a".to_owned()),
        Some("krabb-plugin-fixture") => Some("fixture".to_owned()),
        _ => std::env::var("KRABB_REMOTE_ROLE").ok(),
    };

    match role.as_deref() {
        Some("a2a") => {
            return worker(krabb_log::run_plugin("a2a", krabb_plugin_a2a::serve())).await;
        }

        Some("fixture") => return worker(krabb_log::run_plugin("fixture", model())).await,
        Some("cli") => return krabb_runtime::cli().await,

        Some("host") => {
            krabb_runtime::daemon().await.unwrap();
            return ExitCode::SUCCESS;
        }

        _ => {}
    }

    let name = "remote::a2a_callers_reach_only_their_granted_agents";
    let args = std::env::args().skip(1).collect::<Vec<_>>();

    if args.iter().any(|arg| arg == "--list") {
        println!("{name}: test");
        return ExitCode::SUCCESS;
    }

    let filtered = args.iter().any(|arg| !arg.starts_with('-') && !name.contains(arg.as_str()));

    if args.iter().any(|arg| arg == "--ignored") || filtered {
        return ExitCode::SUCCESS;
    }

    print!("test {name} ... ");
    a2a_callers_reach_only_their_granted_agents().await;
    println!("ok");

    ExitCode::SUCCESS
}

/// Runs a plugin role on a worker thread with room to spare, as the real plugin binaries do,
/// since Windows gives the main thread 1 MiB of stack.
async fn worker(role: impl std::future::Future<Output = ExitCode> + Send + 'static) -> ExitCode {
    let thread = std::thread::Builder::new()
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap().block_on(role)
        })
        .unwrap();

    tokio::task::spawn_blocking(move || thread.join().unwrap()).await.unwrap()
}

/// A model that records what it was asked and always gives the same answer, except to `STUCK`.
async fn model() -> krabb_core::Result<()> {
    let hello = Hello {
        formats: Vec::new(),
        protocol: Protocol::CURRENT,
        id: "fixture".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        capabilities: vec![Capability::Model],
        commands: Vec::new(),
    };

    serve_events(hello, |request, _: Emitter| async move {
        let Request::Call { id, method, params, .. } = request else { return Ok(None) };

        if method != "generate" {
            return Ok(None);
        }

        let home = PathBuf::from(std::env::var_os("KRABB_HOME").unwrap());
        let mut ledger = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(home.join("generations.jsonl"))?;

        writeln!(ledger, "{params}")?;

        if params.to_string().contains(STUCK) {
            let event = json!({"kind": "tool", "name": MISSING_TOOL, "args": {}});

            return Ok(Some(Response::ok(
                id,
                json!({"text": "", "stop": "tool", "events": [event]}),
            )));
        }

        Ok(Some(Response::ok(id, json!({"text": ANSWER, "stop": "stop"}))))
    })
    .await
}

struct Fixture {
    root: PathBuf,
    home: PathBuf,
    host: Option<Child>,
}

impl Fixture {
    async fn new() -> Self {
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let parent = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));

        fs::create_dir_all(&parent).unwrap();

        let root = parent.join(format!("krabb-remote-{}-{nonce}", std::process::id()));

        fs::create_dir(&root).unwrap();

        let fixture = Self { home: root.join("home"), root, host: None };

        fixture.cli(&["init"]).await;

        fs::write(
            fixture.home.join("config.toml"),
            format!(
                "provider='fixture'\nmodel='model'\n\
                 [agents.travel]\nprovider='fixture'\nmodel='model'\ninstructions='{INSTRUCTIONS}'\n\
                 [agents.private]\nprovider='fixture'\n\
                 [clients.partner]\nagents=['travel']\n"
            ),
        )
        .unwrap();

        for (id, manifest) in [
            ("a2a", include_str!("../../krabb-plugins/a2a/krabb-plugin.toml").to_owned()),
            (
                "fixture",
                format!(
                    "id='fixture'\nversion='{}'\nprotocol={{major=0,minor=1}}\n\
                     capabilities=['model']\n",
                    env!("CARGO_PKG_VERSION")
                ),
            ),
        ] {
            let source = fixture.root.join(id);

            fs::create_dir_all(source.join("bin")).unwrap();
            fs::write(source.join("krabb-plugin.toml"), manifest).unwrap();

            let binary = source
                .join("bin")
                .join(format!("krabb-plugin-{id}{}", std::env::consts::EXE_SUFFIX));

            install_binary(&binary, id);

            let source = source.to_str().unwrap();

            fixture.cli(&["plugin", "install", id, "--source", source, "--yes", "--link"]).await;
        }

        fixture
    }

    fn command(&self, role: &str) -> Command {
        let mut command = Command::new(std::env::current_exe().unwrap());

        command
            .env_clear()
            .env("KRABB_HOME", &self.home)
            .env("KRABB_REMOTE_ROLE", role)
            .kill_on_drop(true);

        for name in
            ["PATH", "SystemRoot", "WINDIR", "TEMP", "TMP", "LLVM_PROFILE_FILE", "RUST_BACKTRACE"]
        {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }

        command
    }

    async fn cli(&self, args: &[&str]) -> String {
        let output = tokio::time::timeout(slow(30), self.command("cli").args(args).output())
            .await
            .unwrap()
            .unwrap();

        assert!(
            output.status.success(),
            "CLI {args:?} failed: {} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );

        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    async fn start_host(&mut self) {
        let mut command = self.command("host");

        command
            .stdout(Stdio::null())
            .stderr(Stdio::from(fs::File::create(self.root.join("host.stderr")).unwrap()));

        self.host = Some(command.spawn().unwrap());

        tokio::time::timeout(slow(45), async {
            while !self.home.join("run/ipc.port").exists() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("Host did not start.");
    }

    /// Starts `krabb a2a serve` on a free port and returns its address.
    async fn serve(&self) -> (Child, String) {
        let mut command = self.command("cli");

        command
            .args(["a2a", "serve", "--listen", "127.0.0.1:0"])
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());

        let mut child = command.spawn().unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();

        let address = tokio::time::timeout(slow(30), async {
            while let Some(line) = lines.next_line().await.unwrap() {
                if let Some(rest) = line.split("http://").nth(1) {
                    return rest.split('/').next().unwrap().trim_end_matches('.').to_owned();
                }
            }

            panic!("a2a serve stopped before it listened.");
        })
        .await
        .expect("a2a serve did not start.");

        (child, address)
    }

    async fn finish(mut self) {
        if let Some(mut host) = self.host.take() {
            host.kill().await.unwrap();
            host.wait().await.unwrap();
        }

        let _ = fs::remove_dir_all(&self.root);
    }
}

#[cfg(unix)]
fn install_binary(binary: &Path, role: &str) {
    use std::os::unix::fs::PermissionsExt;

    let executable = std::env::current_exe().unwrap();
    let quoted = executable.to_str().unwrap().replace('\'', "'\\''");

    fs::write(binary, format!("#!/bin/sh\nKRABB_REMOTE_ROLE={role} exec '{quoted}' \"$@\"\n"))
        .unwrap();

    fs::set_permissions(binary, fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(not(unix))]
fn install_binary(binary: &Path, _role: &str) {
    let executable = std::env::current_exe().unwrap();

    if fs::hard_link(&executable, binary).is_err() {
        fs::copy(&executable, binary).unwrap();
    }
}

/// Loaded Windows runners can take tens of seconds to start a host and its plugins.
fn slow(seconds: u64) -> Duration {
    Duration::from_secs(if cfg!(windows) { seconds * 3 } else { seconds })
}

/// One HTTP request and its status and JSON body.
async fn http(
    address: &str,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Value,
) -> (u16, Value) {
    let mut stream = TcpStream::connect(address).await.unwrap();
    let body = if method == "GET" { String::new() } else { body.to_string() };

    let authorization = token.map(|token| format!("Authorization: Bearer {token}\r\n"));

    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\n\
         {}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        authorization.unwrap_or_default(),
        body.len()
    );

    stream.write_all(request.as_bytes()).await.unwrap();

    let mut response = String::new();

    tokio::time::timeout(slow(90), stream.read_to_string(&mut response)).await.unwrap().unwrap();

    let status = response.split_whitespace().nth(1).unwrap().parse().unwrap();
    let json = response.split("\r\n\r\n").nth(1).unwrap_or_default();

    (status, serde_json::from_str(json).unwrap_or(Value::Null))
}

fn send(id: &str, context: &str, text: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": 1, "method": "SendMessage", "params": {"message": {
        "messageId": id, "contextId": context, "role": "ROLE_USER", "parts": [{"text": text}]
    }}})
}

async fn a2a_callers_reach_only_their_granted_agents() {
    let mut fixture = Fixture::new().await;

    let issued: Value =
        serde_json::from_str(&fixture.cli(&["client", "token", "partner", "--json"]).await)
            .unwrap();

    let token = issued["token"].as_str().unwrap().to_owned();

    fixture.start_host().await;

    let (mut server, address) = fixture.serve().await;

    // The card is public and says nothing about whether the agent exists.
    let (status, card) =
        http(&address, "GET", "/agents/travel/.well-known/agent-card.json", None, Value::Null)
            .await;

    assert_eq!((status, card["name"].as_str()), (200, Some("travel")));

    let request = send("message-1", "holiday", "How should I get to Lyon?");

    for wrong in [None, Some("not-a-token")] {
        let (status, _) = http(&address, "POST", "/agents/travel", wrong, request.clone()).await;

        assert_eq!(status, 401, "{wrong:?}");
    }

    let (status, _) =
        http(&address, "POST", "/agents/private", Some(&token), request.clone()).await;

    assert_eq!(status, 403);

    // A blocking message waits for the agent's answer, in the caller's own context.
    let (status, reply) = http(&address, "POST", "/agents/travel", Some(&token), request).await;
    let task = &reply["result"]["task"];

    assert_eq!(status, 200, "{reply}");
    assert_eq!(task["status"]["state"], "TASK_STATE_COMPLETED", "{reply}");
    assert_eq!(task["status"]["message"]["parts"][0]["text"], ANSWER);
    assert_eq!(task["contextId"], "holiday");

    let lookup = json!({"jsonrpc": "2.0", "id": 2, "method": "GetTask",
        "params": {"id": task["id"]}});

    let (_, found) = http(&address, "POST", "/agents/travel", Some(&token), lookup).await;

    assert_eq!(found["result"]["status"]["state"], "TASK_STATE_COMPLETED", "{found}");

    let missing = json!({"jsonrpc": "2.0", "id": 3, "method": "GetTask",
        "params": {"id": "task-that-does-not-exist"}});

    let (_, absent) = http(&address, "POST", "/agents/travel", Some(&token), missing).await;

    assert_eq!(absent["error"]["code"], -32001, "{absent}");

    // A task only its owner can move answers the blocking message, and later reads, with why.
    let request = send("message-2", "museum", STUCK);
    let (_, reply) = http(&address, "POST", "/agents/travel", Some(&token), request).await;
    let stuck = &reply["result"]["task"];

    let lookup = json!({"jsonrpc": "2.0", "id": 4, "method": "GetTask",
        "params": {"id": stuck["id"]}});

    let (_, found) = http(&address, "POST", "/agents/travel", Some(&token), lookup).await;

    for task in [stuck, &found["result"]] {
        let text = task["status"]["message"]["parts"][0]["text"].as_str().unwrap_or_default();

        assert_eq!(task["status"]["state"], "TASK_STATE_INPUT_REQUIRED", "{task}");
        assert!(text.contains(MISSING_TOOL), "{task}");
    }

    // The agent's instructions reached the model, apart from the caller's text.
    let generations = fs::read_to_string(fixture.home.join("generations.jsonl")).unwrap();

    assert!(generations.contains(INSTRUCTIONS) && generations.contains("Lyon"));

    // The plugin stops with the CLI, so the port is free again.
    server.kill().await.unwrap();

    tokio::time::timeout(slow(30), async {
        while TcpStream::connect(&address).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("The A2A server outlived its CLI.");

    fixture.finish().await;
}
