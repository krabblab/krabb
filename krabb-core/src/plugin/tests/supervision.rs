//! Tests supervising real plugin processes: handshakes, restarts, cleanup, and server requests.

use super::*;

#[cfg(any(unix, windows))]
#[tokio::test]
async fn supervises_a_plugin_process() {
    let script = "#!/bin/sh\nwhile IFS= read -r line; do\ncase \"$line\" in\n*hello*) printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocol\":{\"major\":0,\"minor\":1},\"id\":\"test\",\"version\":\"0.1.0\",\"capabilities\":[\"model\"]}}' ;;\n*ping*) printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"ok\":true}}' ;;\n*shutdown*) printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":9999,\"result\":{\"ok\":true}}'; exit 0 ;;\nesac\ndone\n";
    let mut process = start_test_plugin("normal", script).await.unwrap();
    let response = process.call(Request::call(2, "ping", json!({}))).await.unwrap();

    assert_eq!(response.result.unwrap()["ok"], true);

    process.restart().await.unwrap();

    let response = process.call(Request::call(2, "ping", json!({}))).await.unwrap();

    assert_eq!(response.result.unwrap()["ok"], true);

    timeout(Duration::from_secs(2), process.stop()).await.unwrap().unwrap();
}

#[cfg(any(unix, windows))]
#[tokio::test]
async fn stops_plugin_after_bad_handshake() {
    #[cfg(windows)]
    {
        assert!(start_test_plugin("bad_handshake", "").await.is_err());
        return;
    }

    #[cfg(unix)]
    {
        let marker = temp_path("bad", "pid");
        let script = format!(
            "#!/bin/sh\necho $$ > '{}'\nprintf '%s\\n' '{{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{{\"protocol\":{{\"major\":0,\"minor\":1}},\"id\":\"\",\"version\":\"0.1.0\",\"capabilities\":[]}}}}'\nwhile IFS= read -r line; do :; done\n",
            marker.display()
        );

        assert!(start_test_plugin("bad_handshake", &script).await.is_err());

        for _ in 0..100 {
            if marker.is_file() {
                break;
            }

            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        let pid = std::fs::read_to_string(&marker).unwrap();
        let status = std::process::Command::new("kill")
            .args(["-0", pid.trim()])
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();

        assert!(!status.success());
        let _ = std::fs::remove_file(marker);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn cancelling_handshakes_stops_and_reaps_starting_processes() {
    for restart in [false, true] {
        let marker = temp_path("cancelled-handshake", "pid");
        let script = format!("sleep 30 & printf '%s\\n' $$ $! > '{}'; wait", marker.display());

        let task = tokio::spawn(async move {
            if restart {
                let ready = r#"printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"test","version":"0.1.0","capabilities":[]}}'; cat >/dev/null"#;
                let mut process = Process::start_with("sh", ["-c", ready]).await.unwrap();
                process.args = vec!["-c".into(), script.into()];
                process.restart().await
            } else {
                Process::start_with("sh", ["-c", &script]).await.map(|_| ())
            }
        });

        let pids = timeout(Duration::from_secs(3), async {
            loop {
                let pids = std::fs::read_to_string(&marker).unwrap_or_default();
                let pids = pids.split_whitespace().map(str::to_owned).collect::<Vec<_>>();

                if pids.len() == 2 {
                    break pids;
                }

                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        task.abort();

        assert!(task.await.unwrap_err().is_cancelled());

        timeout(Duration::from_secs(3), async {
            for (index, pid) in pids.iter().enumerate() {
                loop {
                    let status = std::process::Command::new("ps")
                        .args(["-o", "stat=", "-p", pid])
                        .output()
                        .unwrap();

                    let state = String::from_utf8_lossy(&status.stdout);

                    // The direct child must be reaped; orphan descendants may await init.
                    if state.trim().is_empty() || (index > 0 && state.trim_start().starts_with('Z'))
                    {
                        break;
                    }

                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }
        })
        .await
        .expect("cancelled handshake left a live process or an unreaped child");

        std::fs::remove_file(marker).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn process_cleanup_rejects_its_own_group() {
    let group = u32::try_from(getpgrp().as_raw_pid()).unwrap();

    assert!(external_group(group).is_none());
    assert!(external_group(u32::MAX).is_none());
}

#[cfg(unix)]
#[tokio::test]
async fn stops_descendants_after_the_plugin_exits() {
    let marker = temp_path("descendant", "pid");

    let script = format!(
        "sleep 30 & echo $! > '{}'; printf '%s\\n' '{{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{{\"protocol\":{{\"major\":0,\"minor\":1}},\"id\":\"test\",\"version\":\"0.1.0\",\"capabilities\":[]}}}}'; exit 0\n",
        marker.display()
    );

    let script = format!("IFS= read -r _; {script}");
    let process = Process::start_with("sh", ["-c", &script]).await.unwrap();

    for _ in 0..100 {
        if marker.is_file() {
            break;
        }

        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let pid = std::fs::read_to_string(&marker).unwrap();

    drop(process);

    let mut running = true;

    for _ in 0..200 {
        let status = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", pid.trim()])
            .output()
            .unwrap();

        let state = String::from_utf8_lossy(&status.stdout);

        if !status.status.success()
            || state.trim().is_empty()
            || state.trim_start().starts_with('Z')
        {
            running = false;
            break;
        }

        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    assert!(!running);

    let _ = std::fs::remove_file(marker);
}

#[cfg(unix)]
#[test]
fn reports_survivors_until_the_whole_session_is_gone() {
    use std::os::unix::process::CommandExt;

    let mut leader = std::process::Command::new("sh")
        .args(["-c", "trap '' TERM; sleep 30 >/dev/null 2>&1 & echo $!"])
        .stdout(std::process::Stdio::piped())
        .process_group(0)
        .spawn()
        .unwrap();

    let group = Pid::from_raw(leader.id() as i32).unwrap();
    let mut descendant = String::new();

    std::io::Read::read_to_string(leader.stdout.as_mut().unwrap(), &mut descendant).unwrap();
    leader.wait().unwrap();

    let descendant = descendant.trim();

    assert!(kill_session(group, Signal::TERM), "{descendant} ignores TERM and must remain");

    let mut gone = false;

    for _ in 0..200 {
        if !kill_session(group, Signal::KILL) {
            gone = true;
            break;
        }

        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    assert!(gone, "{descendant} must stop counting once KILL ends it");
}

#[cfg(unix)]
#[test]
fn unreaped_exited_members_are_not_survivors() {
    use std::os::unix::process::CommandExt;

    let mut leader =
        std::process::Command::new("sleep").arg("30").process_group(0).spawn().unwrap();

    let group = Pid::from_raw(leader.id() as i32).unwrap();

    leader.kill().unwrap();

    let mut exited = false;

    for _ in 0..200 {
        let status = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", &leader.id().to_string()])
            .output()
            .unwrap();

        if String::from_utf8_lossy(&status.stdout).trim_start().starts_with('Z') {
            exited = true;
            break;
        }

        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    assert!(exited, "the leader must remain unreaped for this check");

    let survived = kill_session(group, Signal::KILL);

    leader.wait().unwrap();

    assert!(!survived, "an exited, unreaped member must not count as a survivor");
}

#[cfg(any(unix, windows))]
#[tokio::test]
async fn rejects_incompatible_and_malformed_handshakes() {
    for (mode, response) in [
        (
            "bad_version",
            r#"{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":1,"minor":0},"id":"test","version":"0.1.0","capabilities":[]}}"#,
        ),
        (
            "bad_jsonrpc",
            r#"{"jsonrpc":"1.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"test","version":"0.1.0","capabilities":[]}}"#,
        ),
        ("bad_result", r#"{"jsonrpc":"2.0","id":1,"error":{"code":-1,"message":"failed"}}"#),
    ] {
        let script = format!("#!/bin/sh\nprintf '%s\\n' '{}'\nsleep 5\n", response);

        assert!(start_test_plugin(mode, &script).await.is_err());
    }
}

#[cfg(any(unix, windows))]
#[tokio::test]
async fn rejects_invalid_calls_and_responses() {
    let script = "#!/bin/sh\nwhile IFS= read -r line; do case \"$line\" in *hello*) printf '%s\\n' '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"protocol\":{\"major\":0,\"minor\":1},\"id\":\"test\",\"version\":\"0.1.0\",\"capabilities\":[]}}' ;; *ping*) printf '%s\\n' '{\"jsonrpc\":\"1.0\",\"id\":2,\"result\":{}}' ;; *shutdown*) exit 0 ;; esac; done\n";
    let mut process = start_test_plugin("invalid_calls", script).await.unwrap();

    assert!(
        process
            .call(Request::Note { jsonrpc: "2.0".into(), method: "ping".into(), params: json!({}) })
            .await
            .is_err()
    );

    assert!(process.call(Request::call(2, "ping", json!({}))).await.is_err());

    process.stop().await.unwrap();
}

#[cfg(any(unix, windows))]
#[tokio::test]
async fn halted_processes_stop_and_restart_from_the_same_executable() {
    let script = r#"while IFS= read -r line; do case "$line" in *hello*) printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"test","version":"0.1.0","capabilities":[]}}' ;; *ping*) printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"ok":true}}' ;; *shutdown*) printf '%s\n' '{"jsonrpc":"2.0","id":9999,"result":{"ok":true}}' ;; esac; done"#;
    let mut process = start_test_plugin("halt", script).await.unwrap();
    let started = std::time::Instant::now();

    process.halt().await;

    assert!(started.elapsed() < Duration::from_secs(1), "{:?}", started.elapsed());

    assert!(process.call(Request::call(2, "ping", json!({}))).await.is_err());

    process.restart().await.unwrap();

    let response = process.call(Request::call(2, "ping", json!({}))).await.unwrap();

    assert_eq!(response.result.unwrap()["ok"], true);

    process.stop().await.unwrap();
}

#[cfg(any(unix, windows))]
#[tokio::test]
async fn stop_closes_input_so_a_plugin_waiting_for_it_exits_promptly() {
    let script = r#"while IFS= read -r line; do case "$line" in *hello*) printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"test","version":"0.1.0","capabilities":[]}}' ;; *shutdown*) printf '%s\n' '{"jsonrpc":"2.0","id":9999,"result":{"ok":true}}' ;; esac; done"#;
    let process = start_test_plugin("stop_input", script).await.unwrap();
    let started = std::time::Instant::now();

    process.stop().await.unwrap();

    assert!(started.elapsed() < Duration::from_secs(1), "{:?}", started.elapsed());
}

#[cfg(any(unix, windows))]
#[tokio::test]
async fn forwards_stream_notifications_before_response() {
    let script = r#"while IFS= read -r line; do case "$line" in *hello*) printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"test","version":"0.1.0","capabilities":["model"]}}' ;; *generate*) printf '%s\n' '{"jsonrpc":"2.0","method":"event","params":{"kind":"text","text":"part"}}'; printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"ok":true}}' ;; *shutdown*) printf '%s\n' '{"jsonrpc":"2.0","id":9999,"result":{"ok":true}}'; exit 0 ;; esac; done"#;
    let mut process = start_test_plugin("stream", script).await.unwrap();
    let mut notes = Vec::new();

    let response = process
        .call_stream(Request::call(2, "generate", json!({})), |note| notes.push(note))
        .await
        .unwrap();

    assert_eq!(response.result.unwrap()["ok"], true);
    assert_eq!(notes.len(), 1);

    assert!(matches!(
        &notes[0],
        Request::Note { method, .. } if method == "event"
    ));

    process.stop().await.unwrap();
}

#[cfg(any(unix, windows))]
#[tokio::test]
async fn answers_plugin_server_requests() {
    let script = r#"while IFS= read -r line; do case "$line" in *hello*) printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"test","version":"0.1.0","capabilities":["model"]}}' ;; *generate*) printf '%s\n' '{"jsonrpc":"2.0","id":7,"method":"host/tool","params":{"name":"read"}}'; IFS= read -r reply; case "$reply" in *"accepted"*) printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"ok":true}}' ;; *) exit 1 ;; esac ;; *shutdown*) printf '%s\n' '{"jsonrpc":"2.0","id":9999,"result":{"ok":true}}'; exit 0 ;; esac; done"#;
    let mut process = start_test_plugin("server_request", script).await.unwrap();

    let response = process
        .call_full_async(
            Request::call(2, "generate", json!({})),
            |_| async { Ok(()) },
            |request| async move {
                assert!(matches!(
                    request,
                    Request::Call { id: 7, method, params, .. }
                        if method == "host/tool" && params["name"] == "read"
                ));

                Ok(Response::ok(7, json!({"accepted": true})))
            },
        )
        .await
        .unwrap();

    assert_eq!(response.result.unwrap()["ok"], true);

    process.stop().await.unwrap();
}

#[cfg(any(unix, windows))]
#[tokio::test]
async fn listener_budgets_are_per_request_and_handler_errors_are_recoverable() {
    let script = r#"while IFS= read -r line; do
            case "$line" in
                *hello*) printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"test","version":"0.1.0","capabilities":[]}}' ;;
                *command*)
                    count=0
                    while [ "$count" -lt 300 ]; do
                        printf '%s\n' '{"jsonrpc":"2.0","method":"event","params":{}}'
                        printf '%s\n' '{"jsonrpc":"2.0","id":7,"method":"host/model_stream","params":{}}'
                        IFS= read -r reply
                        count=$((count + 1))
                    done
                    printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"done":true}}' ;;
                *shutdown*) printf '%s\n' '{"jsonrpc":"2.0","id":9999,"result":{"ok":true}}'; exit 0 ;;
            esac
        done"#;

    let mut process = start_test_plugin("listener_budget", script).await.unwrap();
    let mut calls = 0;
    let mut notes = 0;

    let response = process
        .listen_stream_async(
            Request::call(2, "command", json!({})),
            |_| {
                notes += 1;
                std::future::ready(Ok(()))
            },
            |_, _| {
                calls += 1;
                std::future::ready(if calls == 1 {
                    Err(crate::Error::Denied("failed run".into()))
                } else {
                    Ok(Response::ok(7, json!({"text":"done"})))
                })
            },
        )
        .await
        .unwrap();

    assert_eq!(calls, 300);
    assert_eq!(notes, 300);
    assert_eq!(response.result.unwrap()["done"], true);

    process.stop().await.unwrap();

    let mut process = start_test_plugin("operation_budget", script).await.unwrap();

    let result = process
        .call_full_timeout_stream_async(
            Request::call(2, "command", json!({})),
            Duration::from_secs(5),
            |_| async { Ok(()) },
            |_, _| async { Ok(Response::ok(7, json!({"text":"done"}))) },
        )
        .await;

    assert!(matches!(result, Err(crate::Error::Limit(_))));

    drop(process);
}

#[cfg(any(unix, windows))]
#[tokio::test]
async fn forwards_host_events_while_answering_a_plugin_server_request() {
    let script = r#"while IFS= read -r line; do id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\),"method".*/\1/p'); case "$line" in *hello*) printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"test","version":"0.1.0","capabilities":[]}}' ;; *command*) printf '%s\n' '{"jsonrpc":"2.0","id":7,"method":"host/model_stream","params":{}}'; IFS= read -r reply; IFS= read -r stream_event; printf '%s\n' '{"jsonrpc":"2.0","id":'"$id"',"result":{"done":true}}' ;; *shutdown*) printf '%s\n' '{"jsonrpc":"2.0","id":9999,"result":{"ok":true}}'; exit 0 ;; esac; done"#;
    let mut process = start_test_plugin("stream_server_request", script).await.unwrap();
    let mut notes = Vec::new();

    let response = process
        .call_full_timeout_stream_async(
            Request::call(2, "command", json!({})),
            Duration::from_secs(5),
            |note| {
                notes.push(note);
                async { Ok(()) }
            },
            |request, events| async move {
                let Some(id) = request.id() else {
                    return Err(crate::Error::Protocol("expected a server call".into()));
                };

                events
                    .send(Request::Note {
                        jsonrpc: "2.0".into(),
                        method: "event".into(),
                        params: json!({"callId":id,"event":{"kind":"text","text":"live"}}),
                    })
                    .map_err(|_| crate::Error::Protocol("event receiver closed".into()))?;

                Ok(Response::ok(id, json!({"accepted":true})))
            },
        )
        .await
        .unwrap();

    assert_eq!(response.result.unwrap()["done"], true);
    assert!(notes.is_empty());

    process.stop().await.unwrap();
}
