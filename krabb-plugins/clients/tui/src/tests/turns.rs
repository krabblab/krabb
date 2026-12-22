use super::*;

#[tokio::test]
async fn a_reply_to_a_busy_session_is_not_queued_without_its_reference() {
    async fn host(
        home: String,
        method: String,
        params: serde_json::Value,
    ) -> krabb_core::Result<serde_json::Value> {
        match method.as_str() {
            "session.reserve" => {
                Err(krabb_core::Error::Denied(krabb_core::types::SESSION_BUSY.into()))
            }

            "session.enqueue" => panic!("a reply was queued without its reference"),
            _ => mock_control(home, method, params).await,
        }
    }

    use tokio::io::duplex;

    let root = std::env::temp_dir().join(format!("krabb-tui-busy-reply-{}", super::schedule_id()));

    std::fs::create_dir_all(&root).unwrap();

    let (mut input, receiver) = duplex(4096);
    let (output, _rendered) = duplex(16 * 1024);
    let (_interrupt, interrupts) = tokio::sync::mpsc::unbounded_channel();
    let (events, mut notifications) = tokio::sync::mpsc::unbounded_channel();

    let engine = tokio::spawn(super::run_with(
        receiver,
        output,
        super::EngineConfig {
            home: root.display().to_string(),
            plugin: "codex".into(),
            model: "base".into(),
            model_override: None,
            session: "default".into(),
        },
        host,
        super::EngineEvents { engine: Some(events), ..Default::default() },
        interrupts,
    ));

    input.write_all(b"/reply last what about this one?\n").await.unwrap();

    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(2), notifications.recv())
            .await
            .unwrap(),
        Some(super::EngineEvent::SystemNotice(
            "Krabb is already working in this session.\nWait for the current turn to finish."
                .into()
        ))
    );

    input.write_all(b"/quit\n").await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(2), engine)
        .await
        .unwrap()
        .unwrap()
        .unwrap();

    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn an_interrupt_left_from_an_earlier_turn_does_not_cancel_the_next() {
    async fn host(
        home: String,
        method: String,
        params: serde_json::Value,
    ) -> krabb_core::Result<serde_json::Value> {
        if method == "session.answer" {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }

        mock_control(home, method, params).await
    }

    use tokio::io::duplex;

    let root =
        std::env::temp_dir().join(format!("krabb-tui-late-interrupt-{}", super::schedule_id()));

    std::fs::create_dir_all(&root).unwrap();

    let (mut input, receiver) = duplex(4096);
    let (output, _rendered) = duplex(16 * 1024);
    let (interrupt, interrupts) = tokio::sync::mpsc::unbounded_channel();
    let (events, mut notifications) = tokio::sync::mpsc::unbounded_channel();

    interrupt.send(()).unwrap();

    let engine = tokio::spawn(super::run_with(
        receiver,
        output,
        super::EngineConfig {
            home: root.display().to_string(),
            plugin: "codex".into(),
            model: "base".into(),
            model_override: None,
            session: "default".into(),
        },
        host,
        super::EngineEvents { engine: Some(events), ..Default::default() },
        interrupts,
    ));

    input.write_all(b"hello\n").await.unwrap();

    let finished = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if let Some(super::EngineEvent::GenerationFinished { interrupted }) =
                notifications.recv().await
            {
                break interrupted;
            }
        }
    })
    .await
    .unwrap();

    assert!(!finished);

    input.write_all(b"/quit\n").await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(2), engine)
        .await
        .unwrap()
        .unwrap()
        .unwrap();

    drop(interrupt);
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn ordinary_text_in_any_language_is_left_for_the_model() {
    async fn host(
        _home: String,
        method: String,
        _params: serde_json::Value,
    ) -> krabb_core::Result<serde_json::Value> {
        panic!("ordinary text reached {method}");
    }

    let mut sequence = 0;

    for text in ["continue", "metti in pausa il report", "pause the report"] {
        assert!(
            super::task_message("/tmp/krabb", "default", text, &mut sequence, host).await.is_none()
        );
    }

    assert_eq!(sequence, 0);
}

#[tokio::test]
async fn one_shot_task_status_returns_the_saved_receipt_without_model_discovery() {
    async fn host(
        home: String,
        method: String,
        params: serde_json::Value,
    ) -> krabb_core::Result<serde_json::Value> {
        assert!(!matches!(method.as_str(), "plugin.list" | "session.answer"));

        if method == "task.message" {
            assert_eq!(params["text"], "/task");

            return Ok(json!({"handled":true,"text":"The report is paused."}));
        }

        mock_control(home, method, params).await
    }

    let receipt = super::run_once(
        "/tmp/krabb".into(),
        "missing".into(),
        "model".into(),
        None,
        "default".into(),
        "/task".into(),
        host,
    )
    .await
    .unwrap();

    assert_eq!(receipt, "The report is paused.");
}

#[tokio::test]
async fn a_refused_one_shot_prompt_fails_with_the_saved_reason() {
    async fn host(
        home: String,
        method: String,
        params: serde_json::Value,
    ) -> krabb_core::Result<serde_json::Value> {
        if method == "session.answer" {
            let mut task = json!({"id":"task-1", "state":"blocked"});

            // Older daemons send only the state.
            if home.ends_with("current") {
                task["reason"] = "Turn limit reached: Raise the limit.".into();
            }

            return Ok(json!({"done":true, "text":"", "task":task}));
        }

        mock_control(home, method, params).await
    }

    for (home, expected) in [
        ("/tmp/krabb/current", "Turn limit reached: Raise the limit."),
        (
            "/tmp/krabb/older",
            "The request ended without an answer, and its task is blocked.\nRun `krabb doctor` to \
             check the setup.",
        ),
    ] {
        let error = super::run_once(
            home.into(),
            "codex".into(),
            "model".into(),
            None,
            "default".into(),
            "Say hello.".into(),
            host,
        )
        .await
        .unwrap_err();

        assert!(matches!(error, krabb_core::Error::Denied(reason) if reason == expected));
    }
}

#[tokio::test]
async fn a_lost_answer_reply_recovers_the_stable_request_without_generating_again() {
    async fn host(
        home: String,
        method: String,
        params: serde_json::Value,
    ) -> krabb_core::Result<serde_json::Value> {
        let root = std::path::Path::new(&home);

        if method == "session.answer" {
            assert!(!root.join("generated").exists());

            let request = params["request"].as_str().unwrap();

            std::fs::write(root.join("request"), request).unwrap();
            std::fs::write(root.join("generated"), "1").unwrap();
            return Err(krabb_core::Error::Denied("The connection was lost.".into()));
        }

        if method == "task.receipt" {
            assert_eq!(params["request"], std::fs::read_to_string(root.join("request")).unwrap());

            let state = std::fs::read_to_string(root.join("state")).unwrap();
            let text = (state == "completed").then_some("The exact saved report.");

            return Ok(json!({"found":true,"task":{"id":"task-1","state":state},"text":text}));
        }

        mock_control(home, method, params).await
    }

    let root = std::env::temp_dir().join(format!("krabb-tui-recover-{}", super::schedule_id()));

    for state in ["completed", "running", "blocked"] {
        let home = root.join(state);

        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("state"), state).unwrap();

        let reply = super::run_once(
            home.display().to_string(),
            "codex".into(),
            "model".into(),
            None,
            "default".into(),
            "Prepare the report.".into(),
            host,
        )
        .await;

        assert_eq!(reply.is_err(), state == "blocked");

        let reply = reply.unwrap_or_else(|error| error.to_string());

        if state == "completed" {
            assert_eq!(reply, "The exact saved report.");
        } else {
            assert!(reply.contains(state));
            assert!(reply.contains("task-1"));
        }

        assert_eq!(std::fs::read_to_string(home.join("generated")).unwrap(), "1");
    }

    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn a_streamed_turn_shows_the_recovered_final_answer_after_its_stream_fails() {
    fn streaming(
        _home: String,
        _method: String,
        _params: serde_json::Value,
        events: tokio::sync::mpsc::UnboundedSender<super::EngineEvent>,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = krabb_core::Result<serde_json::Value>> + Send>,
    > {
        Box::pin(async move {
            let _ = events.send(super::EngineEvent::AssistantText("The exact".into()));

            Err(krabb_core::Error::Denied("The connection was lost.".into()))
        })
    }

    async fn host(
        home: String,
        method: String,
        params: serde_json::Value,
    ) -> krabb_core::Result<serde_json::Value> {
        if method == "task.receipt" {
            return Ok(json!({"found":true,"task":{"id":"task-1","state":"completed"},
                "text":"The exact saved report."}));
        }

        mock_control(home, method, params).await
    }

    let root =
        std::env::temp_dir().join(format!("krabb-tui-stream-recover-{}", super::schedule_id()));

    std::fs::create_dir_all(&root).unwrap();

    let (mut input, receiver) = tokio::io::duplex(4096);
    let (output, _rendered) = tokio::io::duplex(16 * 1024);
    let (_interrupt, interrupts) = tokio::sync::mpsc::unbounded_channel();
    let (events, mut notifications) = tokio::sync::mpsc::unbounded_channel();

    let engine = tokio::spawn(super::run_with(
        receiver,
        output,
        super::EngineConfig {
            home: root.display().to_string(),
            plugin: "codex".into(),
            model: "base".into(),
            model_override: None,
            session: "default".into(),
        },
        host,
        super::EngineEvents {
            engine: Some(events),
            streaming_host: Some(streaming),
            ..Default::default()
        },
        interrupts,
    ));

    input.write_all(b"Prepare the report.\n").await.unwrap();

    let recovered = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            if let Some(super::EngineEvent::AssistantText(text)) = notifications.recv().await
                && text == "The exact saved report."
            {
                break;
            }
        }
    })
    .await;

    input.write_all(b"/quit\n").await.unwrap();
    drop(input);

    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), engine).await;

    std::fs::remove_dir_all(root).unwrap();

    assert!(recovered.is_ok(), "the recovered answer must be shown");
}

#[tokio::test]
async fn a_fresh_client_recovers_saved_work_from_host_history_without_starting_inference() {
    async fn host(
        home: String,
        method: String,
        params: serde_json::Value,
    ) -> krabb_core::Result<serde_json::Value> {
        assert_ne!(method, "session.answer");

        if method == "session.get" {
            return Ok(json!({"id":params["id"],"model":"base","workspace":null,
                "status":"working","inflight":false,"messages":[{
                    "id":"stable-1","session":"default","role":"user","sender":"tui",
                    "content":[{"kind":"text","text":"Prepare the report."}]}, {
                    "id":"control-1","session":"default","role":"user","sender":"tui",
                    "content":[{"kind":"text","text":"pause the report"}]}]}));
        }

        if method == "task.receipt" {
            if params["request"] == "control-1" {
                return Ok(json!({"found":false}));
            }

            assert_eq!(params["request"], "stable-1");

            return Ok(json!({"found":true,"task":{"id":"task-42","state":"waiting"},"text":null}));
        }

        mock_control(home, method, params).await
    }

    let root = std::env::temp_dir().join(format!("krabb-tui-reconnect-{}", super::schedule_id()));

    std::fs::create_dir_all(&root).unwrap();

    let (mut input, reader) = tokio::io::duplex(1024);
    let (output, _rendered) = tokio::io::duplex(4096);
    let (_interrupt, interrupts) = tokio::sync::mpsc::unbounded_channel();
    let (events, mut notifications) = tokio::sync::mpsc::unbounded_channel();

    let engine = tokio::spawn(super::run_with(
        reader,
        output,
        super::EngineConfig {
            home: root.display().to_string(),
            plugin: "codex".into(),
            model: "base".into(),
            model_override: None,
            session: "default".into(),
        },
        host,
        super::EngineEvents { engine: Some(events), ..Default::default() },
        interrupts,
    ));

    let notice = tokio::time::timeout(std::time::Duration::from_secs(1), notifications.recv())
        .await
        .unwrap()
        .unwrap();

    assert!(matches!(notice, super::EngineEvent::ControlNotice(text)
        if text.contains("task-42") && text.contains("waiting")));

    input.write_all(b"/quit\n").await.unwrap();
    engine.await.unwrap().unwrap();
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn plain_output_prints_control_notices_while_inference_is_busy() {
    use tokio::io::duplex;

    let root =
        std::env::temp_dir().join(format!("krabb-tui-plain-control-{}", super::schedule_id()));

    std::fs::create_dir_all(&root).unwrap();

    let (mut input, receiver) = duplex(4096);
    let (output, mut rendered) = duplex(16 * 1024);
    let (interrupt, interrupts) = tokio::sync::mpsc::unbounded_channel();

    let engine = tokio::spawn(super::run_with(
        receiver,
        output,
        super::EngineConfig {
            home: root.display().to_string(),
            plugin: "codex".into(),
            model: "base".into(),
            model_override: None,
            session: "default".into(),
        },
        controls_fixture,
        super::EngineEvents::default(),
        interrupts,
    ));

    input.write_all(b"prepare the report\n").await.unwrap();

    while !root.join("inference-busy").exists() {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }

    input.write_all(b"/task pause task-42\n").await.unwrap();

    let mut text = String::new();

    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while !text.contains("Pause requested. The current step is stopping safely.\n") {
            let mut chunk = [0; 1024];
            let read = rendered.read(&mut chunk).await.unwrap();

            text.push_str(&String::from_utf8_lossy(&chunk[..read]));
        }
    })
    .await
    .unwrap();

    interrupt.send(()).unwrap();
    drop(input);

    let drain = tokio::spawn(async move { rendered.read_to_string(&mut text).await });

    tokio::time::timeout(std::time::Duration::from_secs(2), engine)
        .await
        .unwrap()
        .unwrap()
        .unwrap();

    drain.await.unwrap().unwrap();
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn exact_task_commands_are_received_while_inference_is_busy() {
    use tokio::io::duplex;

    let root =
        std::env::temp_dir().join(format!("krabb-tui-task-control-{}", super::schedule_id()));

    std::fs::create_dir_all(&root).unwrap();

    let (mut input, receiver) = duplex(4096);
    let (output, mut rendered) = duplex(16 * 1024);
    let (interrupt, interrupts) = tokio::sync::mpsc::unbounded_channel();
    let (events, mut notifications) = tokio::sync::mpsc::unbounded_channel();

    let engine = tokio::spawn(super::run_with(
        receiver,
        output,
        super::EngineConfig {
            home: root.display().to_string(),
            plugin: "codex".into(),
            model: "base".into(),
            model_override: None,
            session: "default".into(),
        },
        controls_fixture,
        super::EngineEvents { engine: Some(events), ..Default::default() },
        interrupts,
    ));

    input.write_all(b"prepare the report\n").await.unwrap();

    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(2), notifications.recv())
            .await
            .unwrap(),
        Some(super::EngineEvent::UserSaved("prepare the report".into()))
    );

    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(2), notifications.recv())
            .await
            .unwrap(),
        Some(super::EngineEvent::GenerationStarted)
    );

    input.write_all(b"Explain the second dataset\n").await.unwrap();

    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(2), notifications.recv())
            .await
            .unwrap(),
        Some(super::EngineEvent::InputQueued {
            input: "Explain the second dataset".into(),
            receipt: "Request saved as task-queued.".into(),
        })
    );

    assert!(!engine.is_finished());

    input.write_all(b"/task pause task-42\n").await.unwrap();

    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(2), notifications.recv())
            .await
            .unwrap(),
        Some(super::EngineEvent::ControlNotice(
            "Pause requested. The current step is stopping safely.".into()
        ))
    );

    assert!(!engine.is_finished());

    input.write_all(b"/task defer task-42 2030-11-12T09:00 Europe/Rome\n").await.unwrap();

    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(2), notifications.recv())
            .await
            .unwrap(),
        Some(super::EngineEvent::ControlNotice(
            "Resume saved for 2030-11-12 09:00 Europe/Rome.".into()
        ))
    );

    assert!(!engine.is_finished());

    interrupt.send(()).unwrap();

    loop {
        if matches!(notifications.recv().await, Some(super::EngineEvent::GenerationFinished { .. }))
        {
            break;
        }
    }

    input.write_all(b"/quit\n").await.unwrap();

    tokio::time::timeout(std::time::Duration::from_secs(2), engine)
        .await
        .unwrap()
        .unwrap()
        .unwrap();

    let mut text = String::new();

    rendered.read_to_string(&mut text).await.unwrap();

    assert!(!text.contains("A turn is still running"));

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_reason_printed_as_an_error_cannot_drive_the_terminal() {
    let error = krabb_core::Error::Denied("Refused.\u{1b}]0;title\u{7}".into());

    let shown = super::printable(&super::cli_error_message(&error));

    assert_eq!(shown, "Refused.\u{fffd}]0;title\u{fffd}");
}

#[tokio::test]
async fn a_one_shot_prompt_shows_the_error_that_kept_it_from_starting() {
    async fn host(
        home: String,
        method: String,
        params: serde_json::Value,
    ) -> krabb_core::Result<serde_json::Value> {
        if method == "session.answer" {
            return Err(krabb_core::Error::Denied("The model plugin is not running.".into()));
        }

        mock_control(home, method, params).await
    }

    let error = super::run_once(
        "/tmp/krabb".into(),
        "codex".into(),
        "model".into(),
        None,
        "tui-once-error".into(),
        "Say hello.".into(),
        host,
    )
    .await
    .unwrap_err();

    assert!(error.to_string().contains("The model plugin is not running."), "{error}");
}
