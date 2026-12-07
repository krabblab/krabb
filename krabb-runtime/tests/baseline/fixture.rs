use krabb_core::types::{IpcRequest, IpcResponse};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
    process::{Child, Command},
};

/// Where the model records when each reply started.
pub const LEDGER: &str = "baseline.jsonl";

/// Where the workload tells the model how long its replies take.
pub const PACE: &str = "baseline-pace.json";

/// How long the model takes for a foreground answer and for one background step, or, with a
/// local model, roughly how long its replies may take.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Pace {
    pub answer: u64,
    pub step: u64,
    #[serde(default)]
    pub local: Option<Local>,
}

/// An OpenAI-compatible local model that answers and works instead of fixed waits.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Local {
    pub url: String,
    pub model: String,
}

/// One model reply the ledger saw start, or, with a local model, one inference that ended.
#[derive(Debug, Deserialize)]
pub struct Entry {
    pub at: u128,
    pub label: String,
    pub phase: String,
    /// Milliseconds the local model spent on an `inferred` entry.
    #[serde(default)]
    pub took: u64,
}

pub fn now() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis()
}

#[cfg(unix)]
fn install_binary(binary: &Path, role: &str) {
    use std::os::unix::fs::PermissionsExt;

    let executable = std::env::current_exe().unwrap();
    let quoted = executable.to_str().unwrap().replace('\'', "'\\''");

    fs::write(binary, format!("#!/bin/sh\nKRABB_BASELINE_ROLE={role} exec '{quoted}' \"$@\"\n"))
        .unwrap();

    fs::set_permissions(binary, fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(not(unix))]
fn install_binary(binary: &Path, _role: &str) {
    let executable = std::env::current_exe().unwrap();

    // Windows cannot run a script as a plugin, so the executable's name selects its role.
    if fs::hard_link(&executable, binary).is_err() {
        fs::copy(&executable, binary).unwrap();
    }
}

pub struct Daemon {
    pub root: PathBuf,
    pub home: PathBuf,
    pub host: Option<Child>,
}

impl Daemon {
    pub async fn new(pace: Pace) -> Self {
        let parent = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        let root = parent.join(format!("krabb-baseline-{}-{}", std::process::id(), now()));

        fs::create_dir_all(&root).unwrap();

        let daemon = Self { home: root.join("home"), root, host: None };

        daemon.cli(&["init"]).await;

        // A real model answers queued calls one at a time, so they may wait far longer than
        // the default before the provider is free.
        let queue = if pace.local.is_some() { "[inference]\nqueue_seconds=300\n" } else { "" };

        fs::write(
            daemon.home.join("config.toml"),
            format!(
                "provider='fixture'\nmodel='model'\napproval='auto'\n{queue}[clients.tui]\ntools=true\n"
            ),
        )
        .unwrap();

        fs::write(daemon.home.join(PACE), serde_json::to_vec(&pace).unwrap()).unwrap();

        let source = daemon.root.join("fixture");

        let binary = source
            .join("bin")
            .join(format!("krabb-plugin-fixture{}", std::env::consts::EXE_SUFFIX));

        fs::create_dir_all(source.join("bin")).unwrap();

        fs::write(
            source.join("krabb-plugin.toml"),
            format!(
                "id='fixture'\nversion='{}'\nprotocol={{major=0,minor=1}}\ncapabilities=['model']\n",
                env!("CARGO_PKG_VERSION")
            ),
        )
        .unwrap();

        install_binary(&binary, "fixture");

        daemon
            .cli(&[
                "plugin",
                "install",
                "fixture",
                "--source",
                source.to_str().unwrap(),
                "--yes",
                "--link",
            ])
            .await;

        daemon
    }

    fn command(&self, role: &str) -> Command {
        let mut command = Command::new(std::env::current_exe().unwrap());

        command
            .env_clear()
            .env("KRABB_HOME", &self.home)
            .env("KRABB_BASELINE_ROLE", role)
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

    async fn cli(&self, args: &[&str]) {
        let output =
            tokio::time::timeout(Duration::from_secs(60), self.command("cli").args(args).output())
                .await
                .unwrap()
                .unwrap();

        assert!(
            output.status.success(),
            "CLI {args:?} failed: {} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// Starts the host and returns how long it took to answer its first status request.
    pub async fn start(&mut self) -> Duration {
        let mut command = self.command("host");

        command
            .env("KRABB_LOG", "info")
            .stdout(Stdio::null())
            .stderr(Stdio::from(fs::File::create(self.root.join("host.stderr")).unwrap()));

        // A restarted host must not answer through the previous host's port.
        let _ = fs::remove_file(self.home.join("run/ipc.port"));

        let started = Instant::now();

        self.host = Some(command.spawn().unwrap());

        tokio::time::timeout(Duration::from_secs(60), async {
            loop {
                if self.rpc("status", json!({})).await.is_ok() {
                    break;
                }

                if let Some(status) = self.host.as_mut().unwrap().try_wait().unwrap() {
                    panic!("Host exited {status}: {}", self.stderr());
                }

                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("Host did not start: {}", self.stderr()));

        started.elapsed()
    }

    pub fn pid(&self) -> u32 {
        self.host.as_ref().and_then(Child::id).expect("The host is not running.")
    }

    /// What a failed run needs to show: the tasks, the end of the daemon's log, and its stderr.
    pub async fn diagnosis(&self) -> String {
        let tasks = self.rpc("task.list", json!({})).await.map(|tasks| tasks.to_string());

        let mut logs = fs::read_dir(self.home.join("logs"))
            .map(|entries| entries.flatten().map(|entry| entry.path()).collect::<Vec<_>>())
            .unwrap_or_default();

        logs.sort();

        let log = logs
            .iter()
            .filter(|path| path.is_file())
            .filter_map(|path| fs::read_to_string(path).ok())
            .collect::<String>();

        let tail = log.lines().rev().take(80).collect::<Vec<_>>();
        let tail = tail.into_iter().rev().collect::<Vec<_>>().join("\n");

        format!("Tasks: {tasks:?}\nDaemon log:\n{tail}\nStderr:\n{}", self.stderr())
    }

    fn stderr(&self) -> String {
        fs::read_to_string(self.root.join("host.stderr")).unwrap_or_default()
    }

    pub async fn rpc(&self, method: &str, params: Value) -> io::Result<Value> {
        let port = fs::read_to_string(self.home.join("run/ipc.port"))?;
        let token = fs::read_to_string(self.home.join("run/ipc.token"))?;
        let stream = TcpStream::connect(format!("127.0.0.1:{}", port.trim())).await?;
        let (input, mut output) = stream.into_split();
        let request = IpcRequest::call(1, token.trim(), method, params);

        output.write_all(&serde_json::to_vec(&request)?).await?;
        output.write_all(b"\n").await?;

        let mut response = String::new();

        tokio::time::timeout(
            Duration::from_secs(30),
            BufReader::new(input).read_line(&mut response),
        )
        .await
        .map_err(io::Error::other)??;

        let response: IpcResponse = serde_json::from_str(&response)?;

        response.result.ok_or_else(|| {
            io::Error::other(response.error.map(|error| error.message).unwrap_or_default())
        })
    }

    /// Opens conversation SESSION and queues TEXT in it, as the TUI does.
    pub async fn submit(&self, session: &str, text: &str) -> String {
        self.rpc("session.ensure", json!({"id":session, "model":"model"})).await.unwrap();

        let receipt = self
            .rpc(
                "session.enqueue",
                json!({"session":session, "client":"tui", "plugin":"fixture",
                    "id":format!("{session}-request"), "text":text}),
            )
            .await
            .unwrap_or_else(|error| panic!("Cannot queue {text}: {error}\n{}", self.stderr()));

        receipt["task"].as_str().unwrap().into()
    }

    pub fn ledger(&self) -> Vec<Entry> {
        fs::read_to_string(self.home.join(LEDGER))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }

    /// Waits until the ledger satisfies DONE, failing with the daemon's log after LIMIT.
    pub async fn until(&self, label: &str, limit: Duration, done: impl Fn(&[Entry]) -> bool) {
        let reached = tokio::time::timeout(limit, async {
            while !done(&self.ledger()) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;

        if reached.is_err() {
            panic!(
                "Timed out waiting for {label}: {:?}\n{}",
                self.ledger(),
                self.diagnosis().await
            );
        }
    }

    pub async fn kill(&mut self) {
        if let Some(mut host) = self.host.take() {
            host.kill().await.unwrap();
            host.wait().await.unwrap();
        }
    }

    pub async fn finish(mut self) {
        let _ = self.rpc("shutdown", json!({})).await;

        if let Some(mut host) = self.host.take()
            && tokio::time::timeout(Duration::from_secs(30), host.wait()).await.is_err()
        {
            host.kill().await.unwrap();
        }
    }
}

impl Drop for Daemon {
    /// Removes the temporary home even after a failed run, so repeated runs do not pile up.
    fn drop(&mut self) {
        if let Some(host) = self.host.as_mut() {
            let _ = host.start_kill();
        }

        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Bytes of every file under PATH.
pub fn size(path: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else { return 0 };

    entries
        .flatten()
        .map(|entry| match entry.file_type() {
            Ok(kind) if kind.is_dir() => size(&entry.path()),
            Ok(kind) if kind.is_file() => entry.metadata().map(|data| data.len()).unwrap_or(0),
            _ => 0,
        })
        .sum()
}
