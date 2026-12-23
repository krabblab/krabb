use super::*;

#[cfg(unix)]
#[tokio::test]
async fn direct_terminal_command_streams_output_without_the_tools_plugin() {
    let (notices, mut receiver) = tokio::sync::mpsc::channel(8);
    let workspace = std::env::temp_dir();

    let command = run_terminal_command(
        "printf first; sleep 0.05; printf second",
        &workspace,
        None,
        notices,
        Arc::new(crate::Cancellation::new()),
        tokio::time::Instant::now() + Duration::from_secs(5),
    );

    tokio::pin!(command);

    let mut streamed = String::new();

    let output = loop {
        tokio::select! {
            result = &mut command => break result.unwrap(),

            notice = receiver.recv() => {
                if let Some(crate::StreamNotice::Text(text)) = notice {
                    streamed.push_str(&text);
                }
            }
        }
    };

    while let Some(crate::StreamNotice::Text(text)) = receiver.recv().await {
        streamed.push_str(&text);
    }

    assert_eq!(output, "firstsecond");
    assert_eq!(streamed, "firstsecond");
}

#[cfg(unix)]
#[tokio::test]
async fn terminal_command_deadline_covers_output_drain_and_kills_background_child() {
    let (notices, _receiver) = tokio::sync::mpsc::channel(8);

    let result = tokio::time::timeout(
        Duration::from_secs(2),
        run_terminal_command(
            "sleep 30 &",
            &std::env::temp_dir(),
            None,
            notices,
            Arc::new(crate::Cancellation::new()),
            tokio::time::Instant::now() + Duration::from_millis(100),
        ),
    )
    .await
    .expect("terminal command should be bounded by its deadline");

    assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
}

#[cfg(unix)]
#[tokio::test]
async fn terminal_command_cancellation_kills_background_child() {
    let (notices, _receiver) = tokio::sync::mpsc::channel(8);
    let cancel = Arc::new(crate::Cancellation::new());
    let workspace = std::env::temp_dir();

    let command = run_terminal_command(
        "sleep 30 &",
        &workspace,
        None,
        notices,
        Arc::clone(&cancel),
        tokio::time::Instant::now() + Duration::from_secs(5),
    );

    tokio::pin!(command);

    tokio::time::sleep(Duration::from_millis(100)).await;
    cancel.request();

    let result = tokio::time::timeout(Duration::from_secs(2), command)
        .await
        .expect("cancelled terminal command should finish promptly");

    assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::Interrupted);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn terminal_command_cannot_leave_its_process_group() {
    let (notices, _receiver) = tokio::sync::mpsc::channel(8);

    let marker = std::env::temp_dir().join(format!(
        "krabb-ipc-blocked-setsid-{}-{}",
        std::process::id(),
        crate::now()
    ));

    let _ = std::fs::remove_file(&marker);
    let command = format!("setsid sh -c 'touch {}'", marker.display());

    let output = run_terminal_command(
        &command,
        &std::env::temp_dir(),
        None,
        notices,
        Arc::new(crate::Cancellation::new()),
        tokio::time::Instant::now() + Duration::from_secs(2),
    )
    .await
    .unwrap();

    assert!(output.contains("Operation not permitted"));
    assert!(!marker.exists(), "setsid command escaped its process group");
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn terminal_command_deadline_kills_detached_pipe_holders() {
    let (notices, _receiver) = tokio::sync::mpsc::channel(8);

    let marker = std::env::temp_dir().join(format!(
        "krabb-ipc-detached-{}-{}",
        std::process::id(),
        crate::now()
    ));

    let command = format!("setsid sh -c 'sleep 0.5; touch {}' & sleep 30", marker.display());

    let result = tokio::time::timeout(
        Duration::from_secs(2),
        run_terminal_command(
            &command,
            &std::env::temp_dir(),
            None,
            notices,
            Arc::new(crate::Cancellation::new()),
            tokio::time::Instant::now() + Duration::from_millis(100),
        ),
    )
    .await
    .expect("terminal command should not wait for a detached pipe holder");

    tokio::time::sleep(Duration::from_millis(700)).await;

    assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::TimedOut);

    let continued = marker.exists();
    let _ = std::fs::remove_file(&marker);

    assert!(!continued, "detached command continued after the deadline");
}

#[cfg(unix)]
#[tokio::test]
async fn dropping_terminal_command_kills_descendants() {
    let (notices, _receiver) = tokio::sync::mpsc::channel(8);

    let marker = std::env::temp_dir().join(format!(
        "krabb-ipc-dropped-{}-{}",
        std::process::id(),
        crate::now()
    ));

    let _ = std::fs::remove_file(&marker);
    let command = format!("sh -c 'sleep 0.5; touch {}' & sleep 0.05; exit 0", marker.display());
    let workspace = std::env::temp_dir();

    let task = tokio::spawn(async move {
        run_terminal_command(
            &command,
            &workspace,
            None,
            notices,
            Arc::new(crate::Cancellation::new()),
            tokio::time::Instant::now() + Duration::from_secs(5),
        )
        .await
    });

    tokio::time::sleep(Duration::from_millis(100)).await;
    task.abort();

    let _ = task.await;

    tokio::time::sleep(Duration::from_millis(700)).await;

    let continued = marker.exists();
    let _ = std::fs::remove_file(&marker);

    assert!(!continued, "detached command continued after its task was dropped");
}

#[cfg(unix)]
#[tokio::test]
async fn successful_terminal_command_kills_background_descendants() {
    let (notices, _receiver) = tokio::sync::mpsc::channel(8);

    let marker = std::env::temp_dir().join(format!(
        "krabb-ipc-success-descendant-{}-{}",
        std::process::id(),
        crate::now()
    ));

    let _ = std::fs::remove_file(&marker);

    let command =
        format!("sh -c 'sleep 0.5; touch {}' >/dev/null 2>&1 </dev/null &", marker.display());

    run_terminal_command(
        &command,
        &std::env::temp_dir(),
        None,
        notices,
        Arc::new(crate::Cancellation::new()),
        tokio::time::Instant::now() + Duration::from_secs(2),
    )
    .await
    .unwrap();

    tokio::time::sleep(Duration::from_millis(700)).await;

    let continued = marker.exists();
    let _ = std::fs::remove_file(&marker);

    assert!(!continued, "background descendant continued after successful command");
}

#[test]
fn terminal_commands_drop_credential_variables() {
    for name in [
        "KRABB_TELEGRAM_TOKEN",
        "KRABB_WHATSAPP_VERIFY",
        "KRABB_SIGNAL_ACCOUNT",
        "KRABB_CREDENTIALS_KEY",
        "KRABB_EXAMPLE_TOKEN",
        "krabb_example_key",
        "KRABB_EXAMPLE_SECRET",
    ] {
        assert!(super::super::secret_variable(name), "{name} should be removed");
    }

    for name in ["PATH", "HOME", "KRABB_HOME", "KRABB_MODEL", "GITHUB_TOKEN"] {
        assert!(!super::super::secret_variable(name), "{name} should be kept");
    }

    let mut process = tokio::process::Command::new("sh");

    process.env("KRABB_EXAMPLE_TOKEN", "secret").env("KRABB_MODEL", "default");

    super::super::strip_secrets(
        &mut process,
        ["KRABB_EXAMPLE_TOKEN", "KRABB_MODEL", "KRABB_SLACK_BOT_TOKEN"].map(Into::into),
    );

    let environment = process
        .as_std()
        .get_envs()
        .map(|(name, value)| (name.to_owned(), value.map(ToOwned::to_owned)))
        .collect::<std::collections::BTreeMap<_, _>>();

    assert_eq!(environment[std::ffi::OsStr::new("KRABB_EXAMPLE_TOKEN")], None);
    assert_eq!(environment[std::ffi::OsStr::new("KRABB_SLACK_BOT_TOKEN")], None);

    assert_eq!(
        environment[std::ffi::OsStr::new("KRABB_MODEL")],
        Some(std::ffi::OsString::from("default"))
    );
}

#[cfg(unix)]
#[tokio::test]
async fn terminal_command_runs_in_its_own_process_group() {
    let (notices, _receiver) = tokio::sync::mpsc::channel(8);

    let output = run_terminal_command(
        "echo $$; ps -o pgid= -p $$",
        &std::env::temp_dir(),
        None,
        notices,
        Arc::new(crate::Cancellation::new()),
        tokio::time::Instant::now() + Duration::from_secs(5),
    )
    .await
    .unwrap();

    let lines = output.lines().map(str::trim).collect::<Vec<_>>();
    let own = rustix::process::getpgrp().as_raw_pid().to_string();

    assert_eq!(lines[0], lines[1]);
    assert_ne!(lines[1], own);
}

#[test]
fn a_contained_command_shows_its_output_and_a_failed_status() {
    let done = json!({"status": 0, "stdout": "ok\n", "stderr": "", "truncated": false});
    let failed = json!({"status": 2, "stdout": "", "stderr": "missing", "truncated": true});

    assert_eq!(super::super::contained_text(&done), "ok\n");

    assert_eq!(
        super::super::contained_text(&failed),
        "missing\nProcess exited with status 2.\n[output truncated]"
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test]
async fn terminal_command_stays_in_the_os_sandbox() {
    let base = std::env::temp_dir()
        .join(format!("krabb-terminal-sandbox-{}", super::super::token().unwrap()));

    let root = base.join("workspace");
    let home = base.join("home");

    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("credentials.json"), "secret-token").unwrap();

    if !krabb_process::supports(std::slice::from_ref(&root)) {
        assert_eq!(std::env::consts::OS, "linux", "the macOS sandbox is unavailable");

        let _ = std::fs::remove_dir_all(&base);

        return;
    }

    let confinement =
        krabb_process::Confinement::new(std::slice::from_ref(&root), std::slice::from_ref(&home))
            .unwrap();

    let (notices, _receiver) = tokio::sync::mpsc::channel(8);

    let output = run_terminal_command(
        &format!(
            "printf inside > note; cat note; cat '{}' || printf ' denied'",
            home.join("credentials.json").display()
        ),
        &root,
        Some(&confinement),
        notices,
        Arc::new(crate::Cancellation::new()),
        tokio::time::Instant::now() + Duration::from_secs(5),
    )
    .await
    .unwrap();

    assert!(output.contains("inside"), "{output}");
    assert!(output.contains("denied"), "{output}");
    assert!(!output.contains("secret-token"));

    let _ = std::fs::remove_dir_all(&base);
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn terminal_command_is_refused_when_its_sandbox_cannot_be_built() {
    use crate::access::{Elevation, Files, Grant, Preset, Role, Visibility};

    let state = state_at("terminal-missing-workspace");
    let missing = state.home.join("gone");

    let grant = |files, legacy| Grant {
        role: Role::Admin,
        preset: Preset::Standard,
        visibility: Visibility::Chat,
        files: Some(files),
        elevation: Elevation::None,
        search: None,
        legacy,
    };

    let confined =
        super::super::terminal_confinement(&state, &grant(Files::Workspace, false), &missing);

    let unconfined =
        super::super::terminal_confinement(&state, &grant(Files::Workspace, true), &missing);

    // Without presets the shell runs on the host, so there is no sandbox to build.

    assert!(unconfined.unwrap().is_none());

    if krabb_process::Mechanism::current().is_some() {
        assert!(confined.is_err());
    } else {
        assert!(confined.unwrap().is_none());
    }
}

#[cfg(unix)]
#[tokio::test]
async fn terminal_command_retires_cancellation_after_cleanup_and_pins_reservation() {
    use tokio::io::AsyncWriteExt;

    let mut state = state_at("terminal-lifecycle");

    std::fs::create_dir_all(&state.home).unwrap();
    state.root = state.home.clone();
    state
        .client(krabb_core::client::TUI)
        .unwrap()
        .shell
        .store(true, std::sync::atomic::Ordering::Release);

    state.sessions.lock().unwrap().create("terminal", "fixture").unwrap();

    let state = Arc::new(state);

    for (index, mode) in ["cancel", "success", "disconnect"].iter().enumerate() {
        let command = if *mode == "success" {
            "!printf completed"
        } else {
            "!printf started; sleep 1; touch continued"
        };

        {
            let mut sessions = state.sessions.lock().unwrap();
            sessions.reserve("terminal", "owner".into()).unwrap();
            sessions
                .append_reserved(
                    "terminal",
                    "owner",
                    Message {
                        id: format!("user-{index}"),
                        session: "terminal".into(),
                        role: Role::User,
                        sender: Some("tui".into()),
                        content: vec![Content::Text { text: command.into() }],
                    },
                )
                .unwrap();
        }

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();

        let client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
        let (server, _) = listener.accept().await.unwrap();
        let (_, mut output) = server.into_split();

        if *mode == "disconnect" {
            output.shutdown().await.unwrap();
        }

        let token = crate::cancellation(&state.cancels, "terminal");
        let running = Arc::clone(&state);

        let task = tokio::spawn(async move {
            let request = IpcRequest::call(
                1,
                "secret",
                "session.command",
                json!({"id": "terminal", "owner": "owner"}),
            );

            super::super::session_command(&request, &running, &mut output).await
        });

        let mut input = BufReader::new(client);

        if *mode == "cancel" {
            let notice: IpcResponse =
                tokio::time::timeout(Duration::from_secs(5), jsonl::read(&mut input, FRAME))
                    .await
                    .unwrap()
                    .unwrap()
                    .unwrap();

            assert_eq!(notice.result.unwrap()["text"], "started");

            {
                let mut sessions = state.sessions.lock().unwrap();
                let session = sessions.sessions.get_mut("terminal").unwrap();
                session.reservation_until = Some(0);

                assert!(session.reservation_active);
            }

            assert!(
                dispatch(
                    &IpcRequest::call(2, "secret", "session.reserve", json!({"id": "terminal"})),
                    &state,
                )
                .is_err()
            );

            let response = tokio::time::timeout(
                Duration::from_secs(5),
                cancel_request(
                    &IpcRequest::call(3, "secret", "session.cancel", json!({"id": "terminal"})),
                    &state,
                ),
            )
            .await
            .expect("terminal cancellation must be acknowledged promptly");

            assert_eq!(response.result.unwrap()["status"], "cancelled");
        }

        let result = tokio::time::timeout(Duration::from_secs(5), task).await.unwrap().unwrap();

        assert_eq!(result.is_err(), *mode == "disconnect");

        tokio::time::timeout(Duration::from_secs(1), token.wait()).await.unwrap();

        assert!(!state.cancels.lock().unwrap().contains_key("terminal"));
        assert!(!state.sessions.lock().unwrap().sessions["terminal"].reservation_active);

        if *mode == "success" {
            let sessions = state.sessions.lock().unwrap();
            let reply = sessions.sessions["terminal"].messages.last().unwrap();

            assert_eq!(reply.content[0].render(), "completed");
        } else {
            tokio::time::sleep(Duration::from_millis(1200)).await;

            assert!(!state.home.join("continued").exists());
        }
    }

    std::fs::remove_dir_all(&state.home).unwrap();
}
