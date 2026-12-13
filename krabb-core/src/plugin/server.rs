//! Serves the plugin side of the protocol: the handshake, framed reads and writes, and concurrent handlers.

use super::*;

pub async fn serve(hello: Hello) -> Result<()> {
    let stdin = tokio::io::stdin();

    let stdout = tokio::io::stdout();

    serve_io(hello, BufReader::new(stdin), stdout, |_| async { Ok(None) }).await
}

pub async fn serve_with<F, Fut>(hello: Hello, handle: F) -> Result<()>
where
    F: FnMut(Request) -> Fut,
    Fut: Future<Output = Result<Option<Response>>>,
{
    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();
    serve_io(hello, BufReader::new(stdin), stdout, handle).await
}

pub async fn serve_events<F, Fut>(hello: Hello, mut handle: F) -> Result<()>
where
    F: FnMut(Request, Emitter) -> Fut,
    Fut: Future<Output = Result<Option<Response>>>,
{
    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();
    serve_io_events(hello, BufReader::new(stdin), stdout, &mut handle).await
}

pub async fn serve_events_concurrent<F, Fut>(hello: Hello, handle: F) -> Result<()>
where
    F: Fn(Request, Emitter) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<Option<Response>>> + Send + 'static,
{
    serve_events_parallel(hello, CONCURRENT_HANDLERS, handle).await
}

/// Serves like `serve_events_concurrent`, but tells the host to send at most PARALLEL calls at
/// once, such as 1 for a local engine that answers one request at a time.
pub async fn serve_events_parallel<F, Fut>(hello: Hello, parallel: usize, handle: F) -> Result<()>
where
    F: Fn(Request, Emitter) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<Option<Response>>> + Send + 'static,
{
    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();
    let parallel = parallel.clamp(1, CONCURRENT_HANDLERS);

    serve_io_events_parallel(hello, BufReader::new(stdin), stdout, handle, parallel).await
}

pub async fn serve_io_events<R, W, F, Fut>(
    hello: Hello,
    input: R,
    output: W,
    handle: &mut F,
) -> Result<()>
where
    R: AsyncBufRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
    F: FnMut(Request, Emitter) -> Fut,
    Fut: Future<Output = Result<Option<Response>>>,
{
    let (sender, mut receiver) = mpsc::channel::<Value>(OUTPUT);
    let (incoming, mut requests) = mpsc::channel::<Incoming>(OUTPUT);
    let replies = Arc::new(SyncMutex::new(BTreeMap::new()));
    let streams = Arc::new(SyncMutex::new(BTreeMap::new()));
    let calls = Arc::new(AtomicU64::new(1));
    let closed = Arc::new(tokio::sync::watch::channel(false).0);
    let reader = tokio::spawn(read_input(
        input,
        incoming,
        Arc::clone(&replies),
        Arc::clone(&streams),
        Arc::clone(&calls),
        Arc::clone(&closed),
    ));

    let writer = tokio::spawn(async move {
        let mut output = output;

        while let Some(value) = receiver.recv().await {
            jsonl::write(&mut output, &value).await?;
        }

        Ok::<(), Error>(())
    });

    let result = async {
        loop {
            let request = match requests.recv().await {
                Some(Incoming::Request(request)) => request,
                Some(Incoming::Error(error)) => return Err(error),
                None => break,
            };

            let id = request.id();

            if !request.valid() {
                if let Some(id) = id {
                    write_output(&sender, Response::fail(id, -32600, "invalid request")).await?;
                }

                continue;
            }

            let method = match &request {
                Request::Call { method, .. } | Request::Note { method, .. } => method.as_str(),
            };

            match method {
                "hello" => {
                    if let Some(id) = id {
                        write_output(&sender, Response::ok(id, serde_json::to_value(&hello)?))
                            .await?;
                    }
                }

                "ping" => {
                    if let Some(id) = id {
                        write_output(&sender, Response::ok(id, json!({"ok": true}))).await?;
                    }
                }

                "shutdown" => {
                    if let Some(id) = id {
                        write_output(&sender, Response::ok(id, json!({"ok": true}))).await?;
                    }

                    break;
                }

                _ => {
                    let emitter = Emitter {
                        output: sender.clone(),
                        events: Arc::new(AtomicUsize::new(0)),
                        calls: Arc::clone(&calls),
                        replies: Arc::clone(&replies),
                        streams: Arc::clone(&streams),
                        closed: Arc::clone(&closed),
                        origin: None,
                    };

                    match handle(request, emitter).await {
                        Ok(Some(response)) => write_output(&sender, response).await?,

                        Ok(None) => {
                            if let Some(id) = id {
                                write_output(
                                    &sender,
                                    Response::fail(id, -32601, "method not found"),
                                )
                                .await?;
                            }
                        }

                        Err(error) => {
                            if let Some(id) = id {
                                write_output(&sender, crate::failure::response(id, error)).await?;
                            }
                        }
                    }
                }
            }
        }

        Ok(())
    }
    .await;

    reader.abort();
    drop(sender);

    let written = writer
        .await
        .map_err(|error| Error::Protocol(format!("plugin output task failed: {error}")))?;

    result?;
    written
}

pub async fn serve_io_events_concurrent<R, W, F, Fut>(
    hello: Hello,
    input: R,
    output: W,
    handle: F,
) -> Result<()>
where
    R: AsyncBufRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
    F: Fn(Request, Emitter) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<Option<Response>>> + Send + 'static,
{
    serve_io_events_parallel(hello, input, output, handle, CONCURRENT_HANDLERS).await
}

async fn serve_io_events_parallel<R, W, F, Fut>(
    hello: Hello,
    input: R,
    output: W,
    handle: F,
    limit: usize,
) -> Result<()>
where
    R: AsyncBufRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
    F: Fn(Request, Emitter) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<Option<Response>>> + Send + 'static,
{
    let (sender, mut receiver) = mpsc::channel::<Value>(OUTPUT);
    let (incoming, mut requests) = mpsc::channel::<Incoming>(OUTPUT);
    let replies = Arc::new(SyncMutex::new(BTreeMap::new()));
    let streams = Arc::new(SyncMutex::new(BTreeMap::new()));
    let calls = Arc::new(AtomicU64::new(1));
    let closed = Arc::new(tokio::sync::watch::channel(false).0);
    let reader = tokio::spawn(read_input(
        input,
        incoming,
        Arc::clone(&replies),
        Arc::clone(&streams),
        Arc::clone(&calls),
        Arc::clone(&closed),
    ));

    let writer = tokio::spawn(async move {
        let mut output = output;

        while let Some(value) = receiver.recv().await {
            jsonl::write(&mut output, &value).await?;
        }

        Ok::<(), Error>(())
    });

    let handle = Arc::new(handle);

    // Set when the host asks for parallel calls, so this plugin names the call of each event.
    let parallel = std::sync::atomic::AtomicBool::new(false);
    let mut workers = tokio::task::JoinSet::new();
    let mut active = BTreeMap::<u64, tokio::task::AbortHandle>::new();
    let (notes, mut queued) = mpsc::unbounded_channel::<Request>();

    let ordered = {
        let handle = Arc::clone(&handle);
        let sender = sender.clone();
        let calls = Arc::clone(&calls);
        let replies = Arc::clone(&replies);
        let streams = Arc::clone(&streams);
        let closed = Arc::clone(&closed);

        tokio::spawn(async move {
            while let Some(note) = queued.recv().await {
                let emitter = Emitter {
                    output: sender.clone(),
                    events: Arc::new(AtomicUsize::new(0)),
                    calls: Arc::clone(&calls),
                    replies: Arc::clone(&replies),
                    streams: Arc::clone(&streams),
                    closed: Arc::clone(&closed),
                    origin: None,
                };

                // A note has no reply, so its failure has nobody to report to.
                let _ = handle(note, emitter).await;
            }
        })
    };

    let result = async {
        loop {
            tokio::select! {
                request = requests.recv() => {
                    let Some(request) = request else {
                        break;
                    };

                    let request = match request {
                        Incoming::Request(request) => request,
                        Incoming::Error(error) => return Err(error),
                    };

                    let id = request.id();

                    if !request.valid() {
                        if let Some(id) = id {
                            write_output(&sender, Response::fail(id, -32600, "invalid request"))
                                .await?;
                        }

                        continue;
                    }

                    if let Request::Note { method, params, .. } = &request
                        && method == "cancel"
                    {
                        if let Some(handle) = params["id"].as_u64().and_then(|id| active.get(&id)) {
                            handle.abort();
                        }

                        continue;
                    }

                    // Notes carry no reply and may depend on their order, such as relayed input
                    // lines, so they go in order to one task and are never dropped.
                    if matches!(request, Request::Note { .. }) {
                        // The note task ends only when a handler panicked, which ends the plugin
                        // as a failed request would.
                        if notes.send(request).is_err() {
                            return Err(Error::Protocol("plugin note task failed".into()));
                        }

                        continue;
                    }

                    let method = match &request {
                        Request::Call { method, .. } | Request::Note { method, .. } => method.as_str(),
                    };

                    // Handlers that already replied still count until collected, which would
                    // refuse the next call to a plugin that takes one at a time, and a cancelled
                    // one may still be stopping, so a full plugin waits a moment before refusing.
                    while workers.try_join_next().is_some() {}

                    if workers.len() >= limit && !matches!(method, "hello" | "ping" | "shutdown") {
                        let _ = timeout(Duration::from_secs(1), workers.join_next()).await;
                    }

                    if workers.len() >= limit
                        && !matches!(method, "hello" | "ping" | "shutdown")
                    {
                        if let Some(id) = id {
                            write_output(
                                &sender,
                                Response::fail(id, -32000, "plugin is at its concurrent request limit"),
                            )
                            .await?;
                        }

                        continue;
                    }

                    active.retain(|_, handle| !handle.is_finished());

                    if id.is_some_and(|id| active.contains_key(&id)) {
                        if let Some(id) = id {
                            write_output(
                                &sender,
                                Response::fail(id, -32600, "request ID is already active"),
                            )
                            .await?;
                        }

                        continue;
                    }

                    match method {
                        "hello" => {
                            let mut answer = serde_json::to_value(&hello)?;

                            // Hosts that predate parallel calls never ask, and see the old answer.
                            if let Request::Call { params, .. } = &request
                                && params["parallel"] == true
                            {
                                parallel.store(true, Ordering::Relaxed);
                                answer["parallel"] = limit.into();
                            }

                            if let Some(id) = id {
                                write_output(&sender, Response::ok(id, answer)).await?;
                            }
                        }

                        "ping" => {
                            if let Some(id) = id {
                                write_output(&sender, Response::ok(id, json!({"ok": true})))
                                    .await?;
                            }
                        }

                        "shutdown" => {
                            if let Some(id) = id {
                                write_output(&sender, Response::ok(id, json!({"ok": true})))
                                    .await?;
                            }

                            break;
                        }

                        _ => {
                            let handle = Arc::clone(&handle);
                            let sender = sender.clone();
                            let emitter = Emitter {
                                output: sender.clone(),
                                events: Arc::new(AtomicUsize::new(0)),
                                calls: Arc::clone(&calls),
                                replies: Arc::clone(&replies),
                                streams: Arc::clone(&streams),
                                closed: Arc::clone(&closed),
                                origin: parallel.load(Ordering::Relaxed).then_some(id).flatten(),
                            };

                            let worker = workers.spawn(async move {
                                match handle(request, emitter).await {
                                    Ok(Some(response)) => write_output(&sender, response).await,

                                    Ok(None) => {
                                        if let Some(id) = id {
                                            write_output(
                                                &sender,
                                                Response::fail(id, -32601, "method not found"),
                                            )
                                            .await?;
                                        }

                                        Ok(())
                                    }

                                    Err(error) => {
                                        if let Some(id) = id {
                                            write_output(
                                                &sender,
                                                crate::failure::response(id, error),
                                            )
                                            .await?;
                                        }

                                        Ok(())
                                    }
                                }
                            });

                            if let Some(id) = id {
                                active.insert(id, worker);
                            }
                        }
                    }
                }

                result = workers.join_next(), if !workers.is_empty() => {
                    match result {
                        Some(Ok(Ok(()))) => {}
                        Some(Ok(Err(error))) => return Err(error),

                        Some(Err(error)) => {
                            if error.is_cancelled() {
                                active.retain(|_, handle| !handle.is_finished());
                                continue;
                            }

                            return Err(Error::Protocol(format!("plugin request task failed: {error}")));
                        }

                        None => {}
                    }

                    active.retain(|_, handle| !handle.is_finished());
                }
            }
        }

        while let Some(result) = workers.join_next().await {
            match result {
                Ok(Ok(())) => {}
                Ok(Err(error)) => return Err(error),

                Err(error) => {
                    if error.is_cancelled() {
                        continue;
                    }

                    return Err(Error::Protocol(format!("plugin request task failed: {error}")));
                }
            }
        }

        Ok(())
    }
    .await;

    drop(notes);
    ordered.abort();
    reader.abort();
    workers.shutdown().await;
    drop(sender);

    let written = writer
        .await
        .map_err(|error| Error::Protocol(format!("plugin output task failed: {error}")))?;

    result?;
    written
}

pub(super) enum Incoming {
    Request(Request),
    Error(Error),
}

pub(super) async fn read_input<R>(
    input: R,
    incoming: mpsc::Sender<Incoming>,
    replies: Arc<SyncMutex<BTreeMap<u64, oneshot::Sender<crate::types::Response>>>>,
    streams: Arc<SyncMutex<BTreeMap<u64, mpsc::UnboundedSender<Value>>>>,
    calls: Arc<AtomicU64>,
    closed: Arc<tokio::sync::watch::Sender<bool>>,
) where
    R: AsyncBufRead + Unpin,
{
    read_frames(input, incoming, replies, streams, calls).await;
    closed.send_replace(true);
}

async fn read_frames<R>(
    mut input: R,
    incoming: mpsc::Sender<Incoming>,
    replies: Arc<SyncMutex<BTreeMap<u64, oneshot::Sender<crate::types::Response>>>>,
    streams: Arc<SyncMutex<BTreeMap<u64, mpsc::UnboundedSender<Value>>>>,
    calls: Arc<AtomicU64>,
) where
    R: AsyncBufRead + Unpin,
{
    loop {
        let value = match jsonl::read::<Value>(&mut input, FRAME).await {
            Ok(Some(value)) => value,

            Ok(None) => {
                let _ = incoming
                    .send(Incoming::Error(Error::Protocol("plugin input is closed".into())))
                    .await;

                return;
            }

            // One bad frame must not end the plugin, but a call lost with it must leave a trace.
            Err(Error::Json(error)) => {
                eprintln!("Skipped a host frame that is not valid JSON: {error}");
                continue;
            }

            Err(error) => {
                let _ = incoming.send(Incoming::Error(error)).await;
                return;
            }
        };

        if value.get("method").is_some() {
            match serde_json::from_value::<Request>(value) {
                Ok(request) if request.valid() => {
                    if let Request::Note { method, params, .. } = &request
                        && method == "event"
                        && let Some(id) = params["callId"].as_u64()
                        && let Some(stream) =
                            streams.lock().expect("call registry poisoned").get(&id).cloned()
                    {
                        let _ = stream.send(params["event"].clone());
                        continue;
                    }

                    if incoming.send(Incoming::Request(request)).await.is_err() {
                        return;
                    }
                }

                _ => {
                    let _ = incoming
                        .send(Incoming::Error(Error::Protocol(
                            "host sent an invalid request".into(),
                        )))
                        .await;

                    return;
                }
            }

            continue;
        }

        let response = match serde_json::from_value::<crate::types::Response>(value) {
            Ok(response) if response.valid() => response,

            _ => {
                let _ = incoming
                    .send(Incoming::Error(Error::Protocol("host sent an invalid response".into())))
                    .await;
                return;
            }
        };

        let reply = replies.lock().expect("call registry poisoned").remove(&response.id);
        let Some(reply) = reply else {
            // IDs are never reused. An issued ID without a registration is retired.
            if response.id > 0 && response.id < calls.load(Ordering::Relaxed) {
                continue;
            }

            let _ = incoming
                .send(Incoming::Error(Error::Protocol(
                    "host sent an unknown server response".into(),
                )))
                .await;
            return;
        };

        let _ = reply.send(response);
    }
}

async fn write_output(sender: &mpsc::Sender<Value>, value: impl serde::Serialize) -> Result<()> {
    let value = serde_json::to_value(value)?;
    sender.send(value).await.map_err(|_| Error::Protocol("plugin output is unavailable".into()))
}

pub async fn serve_io<R, W, F, Fut>(
    hello: Hello,
    mut input: R,
    mut output: W,
    mut handle: F,
) -> Result<()>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
    F: FnMut(Request) -> Fut,
    Fut: Future<Output = Result<Option<Response>>>,
{
    loop {
        let request = match jsonl::read::<Request>(&mut input, FRAME).await {
            Ok(Some(request)) => request,
            Ok(None) => break,

            Err(Error::Json(error)) => {
                eprintln!("Skipped a host frame that is not a valid request: {error}");
                continue;
            }

            Err(error) => return Err(error),
        };

        let id = request.id();

        if !request.valid() {
            if let Some(id) = id {
                jsonl::write(&mut output, &Response::fail(id, -32600, "invalid request")).await?;
            }

            continue;
        }

        let method = match &request {
            Request::Call { method, .. } | Request::Note { method, .. } => method.as_str(),
        };

        match method {
            "hello" => {
                if let Some(id) = id {
                    jsonl::write(&mut output, &Response::ok(id, serde_json::to_value(&hello)?))
                        .await?;
                }
            }

            "ping" => {
                if let Some(id) = id {
                    jsonl::write(&mut output, &Response::ok(id, serde_json::json!({"ok": true})))
                        .await?;
                }
            }

            "shutdown" => {
                if let Some(id) = id {
                    jsonl::write(&mut output, &Response::ok(id, serde_json::json!({"ok": true})))
                        .await?;
                }

                break;
            }

            _ => match handle(request).await {
                Ok(Some(response)) => jsonl::write(&mut output, &response).await?,

                Ok(None) => {
                    if let Some(id) = id {
                        jsonl::write(&mut output, &Response::fail(id, -32601, "method not found"))
                            .await?;
                    }
                }

                Err(error) => {
                    if let Some(id) = id {
                        jsonl::write(&mut output, &crate::failure::response(id, error)).await?;
                    }
                }
            },
        }
    }

    Ok(())
}

pub(super) async fn read_frame(
    input: &mut (impl AsyncBufRead + Unpin),
    frame: &mut Vec<u8>,
) -> Result<Value> {
    let remaining = FRAME.saturating_add(1).saturating_sub(frame.len());
    let count = input.take(remaining as u64).read_until(b'\n', frame).await?;

    if frame.len() > FRAME {
        frame.clear();
        return Err(Error::Limit("plugin frame exceeds the size limit".into()));
    }

    if count == 0 || frame.last() != Some(&b'\n') {
        return Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "plugin closed stdout during a frame",
        )
        .into());
    }

    let value = serde_json::from_slice(frame);

    frame.clear();
    Ok(value?)
}
