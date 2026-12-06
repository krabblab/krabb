use super::*;

use crate::{Error, plugin::Line};
use serde_json::Value;

use tokio::io::{duplex, split};

/// Serves a plugin whose `generate` emits an event, asks the host one question, waits, and
/// answers with the host's reply, so concurrent calls show whether their frames stay apart.
async fn plugin(concurrent: bool) -> (Line, tokio::task::JoinHandle<crate::Result<()>>) {
    let (host, plugin) = duplex(64 * 1024);
    let (host_read, host_write) = split(host);
    let (plugin_read, plugin_write) = split(plugin);

    let hello = Hello {
        formats: Vec::new(),
        protocol: Protocol::CURRENT,
        id: "fixture".into(),
        version: "0.1.0".into(),
        capabilities: Vec::new(),
        commands: Vec::new(),
    };

    let handle = |request: Request, mut emitter: Emitter| async move {
        let Request::Call { id, params, .. } = request else { return Ok(None) };

        let label = params["label"].as_str().unwrap_or_default().to_owned();

        emitter.event(json!({"label": label})).await?;

        let answer = emitter.call("host/echo", json!({"label": label})).await?;

        tokio::time::sleep(Duration::from_millis(200)).await;

        Ok(Some(Response::ok(id, json!({"label": label, "host": answer.result}))))
    };

    let server = if concurrent {
        tokio::spawn(serve_io_events_concurrent(
            hello,
            BufReader::new(plugin_read),
            plugin_write,
            handle,
        ))
    } else {
        tokio::spawn(async move {
            let mut handle = handle;
            serve_io_events(hello, BufReader::new(plugin_read), plugin_write, &mut handle).await
        })
    };

    (Line::start(BufReader::new(host_read), host_write, concurrent), server)
}

/// Asks the plugin for parallel calls, returning how many it accepts.
async fn greet(line: &Line) -> Option<u64> {
    let request =
        Request::call(1, "hello", json!({"protocol": Protocol::CURRENT, "parallel": true}));

    let answer = line.call(request, Duration::from_secs(2), noop, refuse, None).await.unwrap();

    answer.result.unwrap()["parallel"].as_u64()
}

async fn noop(_: Request) -> crate::Result<()> {
    Ok(())
}

async fn refuse(request: Request) -> crate::Result<Response> {
    Err(Error::Protocol(format!("unexpected host request {:?}", request.id())))
}

/// Runs `generate` call ID for LABEL, returning the labels its events and host requests carried.
async fn generate(line: &Line, id: u64, label: &str) -> (Value, Vec<String>) {
    let seen = std::sync::Mutex::new(Vec::new());
    let request = Request::call(id, "generate", json!({"label": label}));

    let note = |request: Request| {
        if let Request::Note { params, .. } = &request {
            seen.lock().unwrap().push(params["event"]["label"].as_str().unwrap().to_owned());
        }

        std::future::ready(Ok(()))
    };

    let answer = |request: Request| {
        let Request::Call { id, params, .. } = request else { unreachable!() };

        seen.lock().unwrap().push(params["label"].as_str().unwrap().to_owned());

        std::future::ready(Ok(Response::ok(id, params["label"].clone())))
    };

    let response = line.call(request, Duration::from_secs(5), note, answer, None).await.unwrap();

    (response.result.unwrap(), seen.into_inner().unwrap())
}

#[tokio::test]
async fn parallel_calls_receive_only_their_own_events_and_host_requests() {
    let (line, _server) = plugin(true).await;

    assert_eq!(greet(&line).await, Some(crate::plugin::CONCURRENT_HANDLERS as u64));

    let started = tokio::time::Instant::now();

    let ((first, first_seen), (second, second_seen)) =
        tokio::join!(generate(&line, 2, "first"), generate(&line, 3, "second"));

    // Each call waits 200 ms inside the plugin, so overlapping calls finish well under 400 ms.

    assert!(started.elapsed() < Duration::from_millis(380), "{:?}", started.elapsed());

    assert_eq!(first, json!({"label": "first", "host": "first"}));
    assert_eq!(second, json!({"label": "second", "host": "second"}));
    assert_eq!(first_seen, ["first", "first"]);
    assert_eq!(second_seen, ["second", "second"]);
}

#[tokio::test]
async fn plugins_that_run_one_call_keep_working_without_naming_calls() {
    let (line, _server) = plugin(false).await;

    assert_eq!(greet(&line).await, None);

    let (result, seen) = generate(&line, 2, "only").await;

    assert_eq!(result, json!({"label": "only", "host": "only"}));
    assert_eq!(seen, ["only", "only"]);
}

#[tokio::test]
async fn a_call_given_up_mid_way_leaves_the_line_usable() {
    let (line, _server) = plugin(true).await;

    greet(&line).await;

    let abandoned = generate(&line, 2, "abandoned");

    assert!(tokio::time::timeout(Duration::from_millis(50), abandoned).await.is_err());

    let (result, seen) = generate(&line, 3, "next").await;

    assert_eq!(result, json!({"label": "next", "host": "next"}));
    assert_eq!(seen, ["next", "next"]);
}

#[tokio::test]
async fn calls_with_the_same_caller_id_run_apart() {
    let (line, _server) = plugin(true).await;

    greet(&line).await;

    let ((first, _), (second, _)) =
        tokio::join!(generate(&line, 7, "first"), generate(&line, 7, "second"));

    assert_eq!(first["label"], "first");
    assert_eq!(second["label"], "second");
}

#[tokio::test]
async fn a_closed_plugin_ends_waiting_calls_with_its_reason() {
    let (host, plugin) = duplex(1024);
    let (host_read, host_write) = split(host);

    let line = Line::start(BufReader::new(host_read), host_write, true);

    let call = line.call(
        Request::call(1, "generate", json!({})),
        Duration::from_secs(2),
        noop,
        refuse,
        None,
    );

    drop(plugin);

    assert!(call.await.is_err());

    // The reader notices the closed output on its own, possibly after the failed write.
    tokio::time::timeout(Duration::from_secs(1), async {
        while !line.ended() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the line ends once the plugin's output closes");
}

#[tokio::test]
async fn a_late_reply_never_reaches_a_newer_call_with_the_same_caller_id() {
    let (line, _server) = plugin(true).await;

    greet(&line).await;

    let abandoned = generate(&line, 5, "abandoned");

    assert!(tokio::time::timeout(Duration::from_millis(50), abandoned).await.is_err());

    let (result, seen) = generate(&line, 5, "newer").await;

    assert_eq!(result["label"], "newer");
    assert_eq!(seen, ["newer", "newer"]);
}
