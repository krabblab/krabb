mod admission;
mod frames;
mod parallel;
mod routes;
mod supervision;
mod tags;
mod teardown;

use super::{Emitter, Process, binary_name, serve_io, serve_io_events, serve_io_events_concurrent};

#[cfg(unix)]
use super::{Pid, Signal, external_group, getpgrp, kill_session};

use crate::{
    jsonl,
    types::{Capability, Hello, Protocol, Request, Response},
};

use serde_json::json;
use std::sync::Arc;

use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, duplex, split},
    time::{Duration, timeout},
};

fn hello() -> Hello {
    Hello {
        formats: vec![],
        protocol: Protocol::CURRENT,
        id: "test".into(),
        version: "0.1.0".into(),
        capabilities: vec![Capability::Model],
        commands: vec![],
    }
}

#[test]
fn plugin_binary_names_use_the_platform_suffix() {
    assert_eq!(binary_name("model"), format!("krabb-plugin-model{}", std::env::consts::EXE_SUFFIX));
}

#[cfg(unix)]
fn temp_path(name: &str, suffix: &str) -> std::path::PathBuf {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock must be after the Unix epoch")
        .as_nanos();

    std::env::temp_dir()
        .join(format!("krabb-plugin-{name}-{}-{nonce}.{suffix}", std::process::id()))
}

#[tokio::test]
async fn a_burst_of_notes_reaches_the_handler_in_order() {
    let (input, mut host) = tokio::io::duplex(1 << 20);

    let (plugin_read, plugin_write) = tokio::io::split(input);
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let recorded = Arc::clone(&seen);

    let hello = Hello {
        formats: vec![],
        protocol: Protocol::CURRENT,
        id: "ordered".into(),
        version: "0.1.0".into(),
        capabilities: vec![],
        commands: vec![],
    };

    tokio::spawn(serve_io_events_concurrent(
        hello,
        tokio::io::BufReader::new(plugin_read),
        plugin_write,
        move |request, _| {
            let recorded = Arc::clone(&recorded);

            async move {
                if let Request::Note { params, .. } = request {
                    recorded.lock().unwrap().push(params["n"].as_u64().unwrap());
                }

                Ok(None)
            }
        },
    ));

    let mut lines = String::new();

    for n in 0..200 {
        lines.push_str(&format!(
            "{{\"jsonrpc\":\"2.0\",\"method\":\"line\",\"params\":{{\"n\":{n}}}}}\n"
        ));
    }

    tokio::io::AsyncWriteExt::write_all(&mut host, lines.as_bytes()).await.unwrap();

    tokio::time::timeout(Duration::from_secs(5), async {
        while seen.lock().unwrap().len() < 200 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    assert_eq!(*seen.lock().unwrap(), (0..200).collect::<Vec<u64>>());
}

#[cfg(unix)]
#[tokio::test]
async fn a_plugin_still_open_for_writing_starts_once_it_is_closed() {
    use std::{io::Write, os::unix::fs::PermissionsExt};

    let path = temp_path("busy", "sh");
    let mut file = std::fs::File::create(&path).unwrap();

    file.write_all(concat!(
        "#!/bin/sh\nprintf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocol\":",
        "{\"major\":0,\"minor\":1},\"id\":\"test\",\"version\":\"0.1.0\",\"capabilities\":[]}}'\n",
        "while IFS= read -r line; do case \"$line\" in *shutdown*) exit 0 ;; esac; done\n"
    ).as_bytes())
    .unwrap();

    file.flush().unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();

    let release = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(60)).await;
        drop(file);
    });

    let process = Process::start(&path).await.unwrap();

    release.await.unwrap();
    process.stop().await.unwrap();
    std::fs::remove_file(path).unwrap();
}

#[cfg(unix)]
async fn start_test_plugin(_mode: &str, script: &str) -> crate::Result<Process> {
    Process::start_with("sh", ["-c", script]).await
}

#[cfg(unix)]
#[tokio::test]
async fn host_notes_reach_the_plugin_while_its_call_is_still_running() {
    let script = r#"printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"test","version":"0.1.0","capabilities":[]}}'
IFS= read -r hello
while IFS= read -r line; do
    case "$line" in
        *'"generation.renew"'*'"total_millis":450'*) printf '%s\n' '{"jsonrpc":"2.0","id":9,"result":{"renewed":true}}' ;;
        *'"shutdown"'*) exit 0 ;;
    esac
done"#;

    for valid in [true, false] {
        let mut process = Process::start_with("sh", ["-c", script]).await.unwrap();
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();

        let note = if valid {
            Request::Note {
                jsonrpc: "2.0".into(),
                method: crate::execution::RENEW.into(),
                params: json!({"id":9,"total_millis":450}),
            }
        } else {
            Request::call(10, crate::execution::RENEW, json!({"id":9,"total_millis":450}))
        };

        sender.send(note).unwrap();

        let result = process
            .call_full_timeout_inbound_async(
                Request::call(9, "generate", json!({})),
                Duration::from_secs(5),
                |_| std::future::ready(Ok(())),
                |_| std::future::ready(Err(crate::Error::Protocol("unexpected".into()))),
                receiver,
            )
            .await;

        if valid {
            assert_eq!(result.unwrap().result.unwrap()["renewed"], true);
        } else {
            assert!(result.is_err());
        }

        drop(sender);
        process.stop().await.unwrap();
    }
}

#[cfg(unix)]
#[tokio::test]
async fn captures_plugin_stderr_without_blocking_the_protocol() {
    let script = r#"printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"test","version":"0.1.0","capabilities":[]}}'; printf 'plugin diagnostic\n' >&2; cat >/dev/null"#;
    let mut process = Process::start_with("sh", ["-c", script]).await.unwrap();
    let mut stderr = process.take_stderr().unwrap();

    let diagnostic = timeout(Duration::from_secs(1), async {
        let mut diagnostic = Vec::new();

        while !diagnostic.ends_with(b"\n") {
            diagnostic.extend(stderr.recv().await.unwrap());
        }

        diagnostic
    })
    .await
    .unwrap();

    assert_eq!(diagnostic, b"plugin diagnostic\n");

    process.stop().await.unwrap();
}

#[cfg(windows)]
fn windows_test_plugin() -> std::path::PathBuf {
    static PATH: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

    PATH.get_or_init(|| {
        let root = std::env::temp_dir().join(format!("krabb-plugin-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let source = root.join("fixture.rs");
        let binary = root.join("fixture.exe");
        std::fs::write(&source, WINDOWS_TEST_PLUGIN).unwrap();

        let output = std::process::Command::new("rustc")
            .args(["--edition", "2024"])
            .arg(&source)
            .arg("-o")
            .arg(&binary)
            .output()
            .unwrap();

        assert!(
            output.status.success(),
            "could not compile the Windows plugin fixture: {}",
            String::from_utf8_lossy(&output.stderr)
        );

        let _ = std::fs::remove_file(source);
        binary
    })
    .clone()
}

#[cfg(windows)]
async fn start_test_plugin(mode: &str, _script: &str) -> crate::Result<Process> {
    Process::start_with(windows_test_plugin(), [mode]).await
}

#[cfg(windows)]
const WINDOWS_TEST_PLUGIN: &str = r###"
use std::io::{BufRead, Write};

fn send(value: &str) {
    println!("{value}");
    std::io::stdout().flush().unwrap();
}

fn main() {
    let mode = std::env::args().nth(1).unwrap_or_default();
    let mut lines = std::io::stdin().lock().lines();

    match mode.as_str() {
        "bad_handshake" => send(r#"{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"","version":"0.1.0","capabilities":[]}}"#),

        "bad_version" => {
            send(r#"{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":1,"minor":0},"id":"test","version":"0.1.0","capabilities":[]}}"#);
            std::thread::sleep(std::time::Duration::from_secs(5));
        }

        "bad_jsonrpc" => {
            send(r#"{"jsonrpc":"1.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"test","version":"0.1.0","capabilities":[]}}"#);
            std::thread::sleep(std::time::Duration::from_secs(5));
        }

        "bad_result" => {
            send(r#"{"jsonrpc":"2.0","id":1,"error":{"code":-1,"message":"failed"}}"#);
            std::thread::sleep(std::time::Duration::from_secs(5));
        }

        "invalid_calls" => {
            for line in lines.by_ref().map_while(Result::ok) {
                if line.contains("\"method\":\"hello\"") {
                    send(r#"{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"test","version":"0.1.0","capabilities":[]}}"#);
                } else if line.contains("\"method\":\"ping\"") {
                    send(r#"{"jsonrpc":"1.0","id":2,"result":{}}"#);
                } else if line.contains("\"method\":\"shutdown\"") {
                    break;
                }
            }
        }

        "stream" => {
            for line in lines.by_ref().map_while(Result::ok) {
                if line.contains("\"method\":\"hello\"") {
                    send(r#"{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"test","version":"0.1.0","capabilities":["model"]}}"#);
                } else if line.contains("\"method\":\"generate\"") {
                    send(r#"{"jsonrpc":"2.0","method":"event","params":{"kind":"text","text":"part"}}"#);
                    send(r#"{"jsonrpc":"2.0","id":2,"result":{"ok":true}}"#);
                } else if line.contains("\"method\":\"shutdown\"") {
                    send(r#"{"jsonrpc":"2.0","id":9999,"result":{"ok":true}}"#);
                    break;
                }
            }
        }

        "server_request" => {
            while let Some(Ok(line)) = lines.next() {
                if line.contains("\"method\":\"hello\"") {
                    send(r#"{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"test","version":"0.1.0","capabilities":["model"]}}"#);
                } else if line.contains("\"method\":\"generate\"") {
                    send(r#"{"jsonrpc":"2.0","id":7,"method":"host/tool","params":{"name":"read"}}"#);

                    if lines.next().map(|reply| reply.unwrap_or_default().contains("accepted")).unwrap_or(false) {
                        send(r#"{"jsonrpc":"2.0","id":2,"result":{"ok":true}}"#);
                    } else {
                        break;
                    }
                } else if line.contains("\"method\":\"shutdown\"") {
                    send(r#"{"jsonrpc":"2.0","id":9999,"result":{"ok":true}}"#);
                    break;
                }
            }
        }

        "stream_server_request" | "listener_budget" | "operation_budget" => {
            while let Some(Ok(line)) = lines.next() {
                if line.contains("\"method\":\"hello\"") {
                    send(r#"{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"test","version":"0.1.0","capabilities":[]}}"#);
                } else if line.contains("\"method\":\"command\"") {
                    let count = if mode == "stream_server_request" { 1 } else { 300 };

                    for _ in 0..count {
                        if mode != "stream_server_request" {
                            send(r#"{"jsonrpc":"2.0","method":"event","params":{}}"#);
                        }

                        send(r#"{"jsonrpc":"2.0","id":7,"method":"host/model_stream","params":{}}"#);
                        let _ = lines.next();

                        if mode == "stream_server_request" {
                            let _ = lines.next();
                        }
                    }

                    send(r#"{"jsonrpc":"2.0","id":2,"result":{"done":true}}"#);
                } else if line.contains("\"method\":\"shutdown\"") {
                    send(r#"{"jsonrpc":"2.0","id":9999,"result":{"ok":true}}"#);
                    break;
                }
            }
        }

        _ => {
            for line in lines.map_while(Result::ok) {
                if line.contains("\"method\":\"hello\"") {
                    send(r#"{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"test","version":"0.1.0","capabilities":["model"]}}"#);
                } else if line.contains("\"method\":\"ping\"") {
                    send(r#"{"jsonrpc":"2.0","id":2,"result":{"ok":true}}"#);
                } else if line.contains("\"method\":\"shutdown\"") {
                    send(r#"{"jsonrpc":"2.0","id":9999,"result":{"ok":true}}"#);
                    break;
                }
            }
        }
    }
}
"###;
