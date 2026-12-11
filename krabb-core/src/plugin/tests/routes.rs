//! Tests the served protocol routes: framing, streaming, concurrency, cancellation, and host calls.

use super::*;

#[tokio::test]
async fn every_server_route_preserves_typed_retry_metadata_on_the_wire() {
    for route in 0..3 {
        let (client, server) = duplex(16 * 1024);
        let (client_read, mut client_write) = split(client);
        let (server_read, server_write) = split(server);

        let failure = crate::failure::Failure {
            kind: crate::failure::Kind::Throttled,
            retry_after_seconds: Some(90),
        };

        let expected = failure.clone();

        let task = tokio::spawn(async move {
            let error = move || failure.clone().error("Wait for capacity.");

            match route {
                0 => {
                    serve_io(hello(), BufReader::new(server_read), server_write, move |_| {
                        let failure = error();
                        async move { Err(failure) }
                    })
                    .await
                }

                1 => {
                    let mut handle = move |_, _| {
                        let failure = error();
                        async move { Err(failure) }
                    };

                    serve_io_events(hello(), BufReader::new(server_read), server_write, &mut handle)
                        .await
                }

                _ => {
                    serve_io_events_concurrent(
                        hello(),
                        BufReader::new(server_read),
                        server_write,
                        move |_, _| {
                            let failure = error();
                            async move { Err(failure) }
                        },
                    )
                    .await
                }
            }
        });

        let mut input = BufReader::new(client_read);

        jsonl::write(&mut client_write, &Request::call(1, "generate", json!({}))).await.unwrap();

        let mut line = String::new();

        input.read_line(&mut line).await.unwrap();

        let response: Response = serde_json::from_str(&line).unwrap();

        assert_eq!(response.id, 1);

        match crate::failure::decode(response.error.unwrap()) {
            crate::Error::Failed { message, failure } => {
                assert_eq!(message, "Wait for capacity.");
                assert_eq!(failure, expected);
            }

            other => panic!("Lost failure metadata: {other}"),
        }

        jsonl::write(&mut client_write, &Request::call(2, "shutdown", json!({}))).await.unwrap();

        line.clear();
        input.read_line(&mut line).await.unwrap();

        let response: Response = serde_json::from_str(&line).unwrap();

        assert_eq!(response.id, 2);
        assert!(response.error.is_none());

        task.await.unwrap().unwrap();
    }
}

#[tokio::test]
async fn serves_protocol_and_handler_paths() {
    let (client, server) = duplex(16 * 1024);
    let (mut client_read, mut client_write) = split(client);
    let (server_read, server_write) = split(server);

    let task = tokio::spawn(serve_io(
        hello(),
        BufReader::new(server_read),
        server_write,
        |request| async move {
            match request {
                Request::Call { id, method, .. } if method == "echo" => {
                    Ok(Some(Response::ok(id, json!({"echo": true}))))
                }

                Request::Call { method, .. } if method == "none" => Ok(None),
                Request::Call { .. } => Err(crate::Error::Denied("handler failed".into())),
                Request::Note { .. } => Ok(None),
            }
        },
    ));

    jsonl::write(&mut client_write, &Request::call(1, "hello", json!({}))).await.unwrap();

    jsonl::write(
        &mut client_write,
        &Request::Note { jsonrpc: "2.0".into(), method: "hello".into(), params: json!({}) },
    )
    .await
    .unwrap();

    jsonl::write(&mut client_write, &Request::call(2, "ping", json!({}))).await.unwrap();

    jsonl::write(
        &mut client_write,
        &Request::Note { jsonrpc: "2.0".into(), method: "ping".into(), params: json!({}) },
    )
    .await
    .unwrap();

    jsonl::write(&mut client_write, &Request::call(3, "echo", json!({}))).await.unwrap();
    jsonl::write(&mut client_write, &Request::call(4, "bad", json!({}))).await.unwrap();
    jsonl::write(&mut client_write, &Request::call(7, "none", json!({}))).await.unwrap();

    jsonl::write(
        &mut client_write,
        &Request::Note { jsonrpc: "2.0".into(), method: "note".into(), params: json!({}) },
    )
    .await
    .unwrap();

    client_write.write_all(b"not-json\n").await.unwrap();
    client_write
        .write_all(b"{\"jsonrpc\":\"1.0\",\"id\":5,\"method\":\"ping\",\"params\":{}}\n")
        .await
        .unwrap();

    jsonl::write(&mut client_write, &Request::call(6, "shutdown", json!({}))).await.unwrap();

    let mut input = BufReader::new(&mut client_read);
    let mut responses = Vec::new();

    for _ in 0..7 {
        let mut line = String::new();

        input.read_line(&mut line).await.unwrap();
        responses.push(serde_json::from_str::<Response>(&line).unwrap());
    }

    assert_eq!(responses[0].id, 1);
    assert_eq!(responses[1].id, 2);
    assert_eq!(responses[2].result.as_ref().unwrap()["echo"], true);
    assert_eq!(responses[3].error.as_ref().unwrap().code, -32000);
    assert_eq!(responses[4].error.as_ref().unwrap().code, -32601);
    assert_eq!(responses[5].error.as_ref().unwrap().code, -32600);
    assert_eq!(responses[6].id, 6);

    task.await.unwrap().unwrap();
}

#[tokio::test]
async fn streams_bounded_events_before_the_response() {
    let (client, server) = duplex(16 * 1024);
    let (mut client_read, mut client_write) = split(client);
    let (server_read, server_write) = split(server);

    let mut handle = |request: Request, mut emitter: Emitter| async move {
        let Request::Call { id, .. } = request else {
            return Ok(None);
        };

        emitter.event(json!({"kind": "text", "text": "part"})).await?;
        Ok(Some(Response::ok(id, json!({"done": true}))))
    };

    let task = tokio::spawn(async move {
        serve_io_events(hello(), BufReader::new(server_read), server_write, &mut handle).await
    });

    jsonl::write(&mut client_write, &Request::call(1, "generate", json!({}))).await.unwrap();

    let mut input = BufReader::new(&mut client_read);
    let mut line = String::new();

    input.read_line(&mut line).await.unwrap();

    let event: Request = serde_json::from_str(&line).unwrap();

    assert!(matches!(event, Request::Note { method, .. } if method == "event"));

    line.clear();
    input.read_line(&mut line).await.unwrap();

    let response: Response = serde_json::from_str(&line).unwrap();

    assert_eq!(response.id, 1);
    assert_eq!(response.result.unwrap()["done"], true);

    jsonl::write(&mut client_write, &Request::call(2, "shutdown", json!({}))).await.unwrap();
    line.clear();
    input.read_line(&mut line).await.unwrap();

    let shutdown: Response = serde_json::from_str(&line).unwrap();

    assert_eq!(shutdown.id, 2);

    task.await.unwrap().unwrap();
}

#[tokio::test]
async fn concurrent_handlers_return_responses_by_request_id() {
    let (client, server) = duplex(16 * 1024);
    let (mut client_read, mut client_write) = split(client);
    let (server_read, server_write) = split(server);

    let handle = |request: Request, _emitter: Emitter| async move {
        let Request::Call { id, .. } = request else {
            return Ok(None);
        };

        if id == 1 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        Ok(Some(Response::ok(id, json!({"done": true}))))
    };

    let task = tokio::spawn(async move {
        serve_io_events_concurrent(hello(), BufReader::new(server_read), server_write, handle).await
    });

    jsonl::write(&mut client_write, &Request::call(1, "generate", json!({}))).await.unwrap();
    jsonl::write(&mut client_write, &Request::call(2, "generate", json!({}))).await.unwrap();

    let mut input = BufReader::new(&mut client_read);
    let mut line = String::new();

    input.read_line(&mut line).await.unwrap();

    let first: Response = serde_json::from_str(&line).unwrap();

    line.clear();
    input.read_line(&mut line).await.unwrap();

    let second: Response = serde_json::from_str(&line).unwrap();

    assert_eq!((first.id, second.id), (2, 1));

    jsonl::write(&mut client_write, &Request::call(3, "shutdown", json!({}))).await.unwrap();
    line.clear();
    input.read_line(&mut line).await.unwrap();

    let shutdown: Response = serde_json::from_str(&line).unwrap();

    assert_eq!(shutdown.id, 3);

    task.await.unwrap().unwrap();
}

#[tokio::test]
async fn concurrent_handlers_accept_sequential_id_reuse() {
    use std::{future::Future, task::Poll};

    let (client, server) = duplex(16 * 1024);
    let (client_read, mut client_write) = split(client);
    let (server_read, server_write) = split(server);

    let server = serve_io_events_concurrent(
        hello(),
        BufReader::new(server_read),
        server_write,
        |request, _| async move { Ok(Some(Response::ok(request.id().unwrap(), json!({"done": true})))) },
    );

    tokio::pin!(server);

    let mut input = BufReader::new(client_read);

    std::future::poll_fn(|cx| {
        assert!(server.as_mut().poll(cx).is_pending());
        Poll::Ready(())
    })
    .await;

    for _ in 0..64 {
        jsonl::write(&mut client_write, &Request::call(1, "generate", json!({}))).await.unwrap();

        tokio::task::yield_now().await;

        // Leave completed workers unjoined until the next request is queued.
        std::future::poll_fn(|cx| {
            assert!(server.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;

        let response: Response =
            timeout(Duration::from_secs(1), jsonl::read(&mut input, super::super::FRAME))
                .await
                .unwrap()
                .unwrap()
                .unwrap();

        assert!(response.error.is_none(), "{response:?}");
        assert_eq!(response.result.unwrap()["done"], true);
    }

    jsonl::write(&mut client_write, &Request::call(2, "shutdown", json!({}))).await.unwrap();
    timeout(Duration::from_secs(1), server).await.unwrap().unwrap();
}

#[tokio::test]
async fn cancellation_aborts_a_request_without_stopping_the_plugin() {
    let (client, server) = duplex(16 * 1024);
    let (mut client_read, mut client_write) = split(client);
    let (server_read, server_write) = split(server);

    let handle = |request: Request, _emitter: Emitter| async move {
        let Request::Call { id, .. } = request else {
            return Ok(None);
        };

        if id == 1 {
            std::future::pending::<()>().await;
        }

        Ok(Some(Response::ok(id, json!({"done": true}))))
    };

    let task = tokio::spawn(async move {
        serve_io_events_concurrent(hello(), BufReader::new(server_read), server_write, handle).await
    });

    jsonl::write(&mut client_write, &Request::call(1, "run", json!({}))).await.unwrap();

    jsonl::write(
        &mut client_write,
        &Request::Note { jsonrpc: "2.0".into(), method: "cancel".into(), params: json!({"id": 1}) },
    )
    .await
    .unwrap();

    jsonl::write(&mut client_write, &Request::call(2, "shutdown", json!({}))).await.unwrap();

    let mut input = BufReader::new(&mut client_read);
    let mut line = String::new();

    timeout(Duration::from_secs(1), input.read_line(&mut line)).await.unwrap().unwrap();

    let shutdown: Response = serde_json::from_str(&line).unwrap();

    assert_eq!(shutdown.id, 2);

    task.await.unwrap().unwrap();
}

#[tokio::test]
async fn dropped_host_calls_release_registrations_and_accept_late_responses() {
    let (output, mut sent) = tokio::sync::mpsc::channel(1);
    let emitter = Emitter::new(output);
    let task_emitter = emitter.clone();

    let call = tokio::spawn(async move { task_emitter.call("host/model_stream", json!({})).await });

    let request = sent.recv().await.unwrap();
    let id = request["id"].as_u64().unwrap();

    call.abort();

    assert!(call.await.unwrap_err().is_cancelled());

    assert!(emitter.replies.lock().unwrap().is_empty());
    assert!(emitter.streams.lock().unwrap().is_empty());

    let cancel = sent.recv().await.unwrap();

    assert_eq!(cancel["method"], "cancel");
    assert_eq!(cancel["params"]["id"], id);

    let mut input = Vec::new();

    jsonl::write(&mut input, &Response::ok(id, json!({}))).await.unwrap();
    jsonl::write(&mut input, &Request::call(90, "ping", json!({}))).await.unwrap();
    jsonl::write(&mut input, &Response::ok(id + 1, json!({}))).await.unwrap();

    let (incoming, mut received) = tokio::sync::mpsc::channel(8);

    super::super::read_input(
        BufReader::new(input.as_slice()),
        incoming,
        emitter.replies.clone(),
        emitter.streams.clone(),
        emitter.calls.clone(),
        emitter.closed.clone(),
    )
    .await;

    // The input ended, so a handler waiting on it may stop.
    tokio::time::timeout(Duration::from_secs(1), emitter.closed()).await.unwrap();

    assert!(matches!(
        received.recv().await,
        Some(super::super::Incoming::Request(Request::Call { id: 90, .. }))
    ));

    assert!(matches!(received.recv().await, Some(super::super::Incoming::Error(_))));
}

#[tokio::test]
async fn recovers_after_malformed_and_oversized_frames() {
    let (mut writer, reader) = duplex(64 * 1024);
    let mut input = BufReader::new(reader);
    let mut frame = Vec::new();

    let writing = tokio::spawn(async move {
        writer.write_all(b"not json\n").await.unwrap();
        writer.write_all(&vec![b'x'; super::super::FRAME + 1]).await.unwrap();
        writer.write_all(b"\n{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{}}\n").await.unwrap();
    });

    assert!(super::super::read_frame(&mut input, &mut frame).await.is_err());
    assert!(frame.is_empty());

    assert!(matches!(
        super::super::read_frame(&mut input, &mut frame).await,
        Err(super::super::Error::Limit(_))
    ));

    assert!(frame.is_empty());
    assert!(super::super::read_frame(&mut input, &mut frame).await.is_err());

    let value = super::super::read_frame(&mut input, &mut frame).await.unwrap();

    assert_eq!(value["id"], 2);

    writing.await.unwrap();
}

#[tokio::test]
async fn preserves_partial_frames_when_reading_is_interrupted() {
    let (mut writer, reader) = duplex(1024);
    let mut input = BufReader::new(reader);
    let mut frame = Vec::new();

    writer.write_all(b"{\"jsonrpc\":").await.unwrap();

    assert!(
        timeout(Duration::from_millis(10), super::super::read_frame(&mut input, &mut frame))
            .await
            .is_err()
    );

    writer.write_all(b"\"2.0\",\"id\":1,\"result\":{}}\n").await.unwrap();

    let value = super::super::read_frame(&mut input, &mut frame).await.unwrap();

    assert_eq!(value["id"], 1);
    assert!(frame.is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn cancels_active_and_queued_host_requests_while_listening() {
    let script = r#"while IFS= read -r line; do
            case "$line" in
                *hello*) printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"test","version":"0.1.0","capabilities":[]}}' ;;
                *command*)
                    printf '%s\n' '{"jsonrpc":"2.0","id":7,"method":"host/model_stream","params":{}}'
                    IFS= read -r event
                    printf '%s\n' '{"jsonrpc":"2.0","id":8,"method":"host/model_stream","params":{}}'
                    printf '%s\n' '{"jsonrpc":"2.0","method":"cancel","params":{"id":8}}'
                    printf '%s\n' '{"jsonrpc":"2.0","method":"cancel","params":{"id":7}}'
                    IFS= read -r cancelled
                    printf '%s\n' '{"jsonrpc":"2.0","id":9,"method":"host/model_stream","params":{}}'
                    IFS= read -r reply
                    printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"done":true}}' ;;
                *shutdown*) printf '%s\n' '{"jsonrpc":"2.0","id":9999,"result":{}}'; exit 0 ;;
            esac
        done"#;

    let mut process = start_test_plugin("host_cancel", script).await.unwrap();
    let (dropped, mut cancelled) = tokio::sync::oneshot::channel::<()>();
    let mut dropped = Some(dropped);
    let mut calls = Vec::new();

    let result = timeout(
        Duration::from_secs(5),
        process.listen_stream_async(
            Request::call(2, "command", json!({})),
            |_| async { Ok(()) },
            |request, events| {
                let id = request.id().unwrap();
                calls.push(id);
                let guard = dropped.take();
                async move {
                    if id == 7 {
                        let _guard = guard;
                        events
                            .send(Request::Note {
                                jsonrpc: "2.0".into(),
                                method: "event".into(),
                                params: json!({}),
                            })
                            .unwrap();
                        std::future::pending::<()>().await;
                    }

                    Ok(Response::ok(id, json!({})))
                }
            },
        ),
    )
    .await
    .unwrap()
    .unwrap();

    assert_eq!(calls, vec![7, 9]);

    assert!(matches!(cancelled.try_recv(), Err(tokio::sync::oneshot::error::TryRecvError::Closed)));

    assert_eq!(result.result.unwrap()["done"], true);

    process.stop().await.unwrap();
}

#[tokio::test]
async fn concurrent_handlers_use_distinct_ids_for_host_calls() {
    let (client, server) = duplex(16 * 1024);
    let (mut client_read, mut client_write) = split(client);
    let (server_read, server_write) = split(server);

    let handle = |request: Request, emitter: Emitter| async move {
        let Request::Call { id, .. } = request else {
            return Ok(None);
        };

        let response = emitter.call("host/tool", json!({"request": id})).await?;
        Ok(Some(Response::ok(id, response.result.unwrap())))
    };

    let task = tokio::spawn(async move {
        serve_io_events_concurrent(hello(), BufReader::new(server_read), server_write, handle).await
    });

    jsonl::write(&mut client_write, &Request::call(1, "generate", json!({}))).await.unwrap();
    jsonl::write(&mut client_write, &Request::call(2, "generate", json!({}))).await.unwrap();

    let mut input = BufReader::new(&mut client_read);
    let mut line = String::new();

    input.read_line(&mut line).await.unwrap();

    let first: Request = serde_json::from_str(&line).unwrap();

    line.clear();
    input.read_line(&mut line).await.unwrap();

    let second: Request = serde_json::from_str(&line).unwrap();

    let Request::Call { id: first_id, params: first_params, .. } = first else {
        panic!("plugin server call must be a JSON-RPC request");
    };

    let Request::Call { id: second_id, params: second_params, .. } = second else {
        panic!("plugin server call must be a JSON-RPC request");
    };

    assert_ne!(first_id, second_id);

    jsonl::write(&mut client_write, &Response::ok(second_id, second_params)).await.unwrap();
    jsonl::write(&mut client_write, &Response::ok(first_id, first_params)).await.unwrap();

    let mut responses = std::collections::BTreeMap::new();

    for _ in 0..2 {
        line.clear();
        input.read_line(&mut line).await.unwrap();

        let response: Response = serde_json::from_str(&line).unwrap();

        responses.insert(response.id, response.result.unwrap());
    }

    assert_eq!(responses[&1]["request"], 1);
    assert_eq!(responses[&2]["request"], 2);

    jsonl::write(&mut client_write, &Request::call(3, "shutdown", json!({}))).await.unwrap();
    line.clear();
    input.read_line(&mut line).await.unwrap();

    assert_eq!(serde_json::from_str::<Response>(&line).unwrap().id, 3);

    task.await.unwrap().unwrap();
}

#[tokio::test]
async fn forwards_host_stream_events_to_the_matching_plugin_call() {
    let (client, server) = duplex(16 * 1024);
    let (mut client_read, mut client_write) = split(client);
    let (server_read, server_write) = split(server);
    let captured = Arc::new(std::sync::Mutex::new(Vec::new()));

    let handle = {
        let captured = Arc::clone(&captured);
        move |request: Request, emitter: Emitter| {
            let captured = Arc::clone(&captured);
            async move {
                let Request::Call { id, .. } = request else {
                    return Ok(None);
                };

                let response = emitter
                    .call_stream("host/model_stream", json!({}), move |event| {
                        let captured = Arc::clone(&captured);
                        async move {
                            captured.lock().unwrap().push(event);
                            Ok(())
                        }
                    })
                    .await?;

                Ok(Some(Response::ok(id, response.result.unwrap())))
            }
        }
    };

    let task = tokio::spawn(async move {
        serve_io_events_concurrent(hello(), BufReader::new(server_read), server_write, handle).await
    });

    jsonl::write(&mut client_write, &Request::call(1, "run", json!({}))).await.unwrap();

    let mut input = BufReader::new(&mut client_read);
    let mut line = String::new();

    input.read_line(&mut line).await.unwrap();

    let Request::Call { id, .. } = serde_json::from_str(&line).unwrap() else {
        panic!("host stream must start with a request");
    };

    jsonl::write(
        &mut client_write,
        &Request::Note {
            jsonrpc: "2.0".into(),
            method: "event".into(),
            params: json!({"callId":id,"event":{"kind":"text","text":"piece"}}),
        },
    )
    .await
    .unwrap();

    jsonl::write(&mut client_write, &Response::ok(id, json!({"done":true}))).await.unwrap();

    line.clear();
    input.read_line(&mut line).await.unwrap();

    let response: Response = serde_json::from_str(&line).unwrap();

    assert_eq!(response.result.unwrap()["done"], true);
    assert_eq!(*captured.lock().unwrap(), vec![json!({"kind":"text","text":"piece"})]);

    jsonl::write(&mut client_write, &Request::call(2, "shutdown", json!({}))).await.unwrap();
    line.clear();
    input.read_line(&mut line).await.unwrap();
    task.await.unwrap().unwrap();
}

#[tokio::test]
async fn waits_for_plugin_server_call_responses() {
    let (client, server) = duplex(16 * 1024);
    let (mut client_read, mut client_write) = split(client);
    let (server_read, server_write) = split(server);

    let mut handle = |request: Request, emitter: Emitter| async move {
        let Request::Call { id, .. } = request else {
            return Ok(None);
        };

        let response = emitter.call("host/tool", json!({"name": "read"})).await?;
        Ok(Some(Response::ok(id, response.result.unwrap())))
    };

    let task = tokio::spawn(async move {
        serve_io_events(hello(), BufReader::new(server_read), server_write, &mut handle).await
    });

    jsonl::write(&mut client_write, &Request::call(1, "generate", json!({}))).await.unwrap();

    let mut input = BufReader::new(&mut client_read);
    let mut line = String::new();

    input.read_line(&mut line).await.unwrap();

    let call: Request = serde_json::from_str(&line).unwrap();

    let Request::Call { id, method, params, .. } = call else {
        panic!("plugin server call must be a JSON-RPC request");
    };

    assert_eq!(method, "host/tool");
    assert_eq!(params["name"], "read");

    jsonl::write(&mut client_write, &Response::ok(id, json!({"text": "contents"}))).await.unwrap();

    line.clear();
    input.read_line(&mut line).await.unwrap();

    let response: Response = serde_json::from_str(&line).unwrap();

    assert_eq!(response.id, 1);
    assert_eq!(response.result.unwrap()["text"], "contents");

    jsonl::write(&mut client_write, &Request::call(2, "shutdown", json!({}))).await.unwrap();
    line.clear();
    input.read_line(&mut line).await.unwrap();

    assert_eq!(serde_json::from_str::<Response>(&line).unwrap().id, 2);

    task.await.unwrap().unwrap();
}
