//! One plugin process's pipes, shared by every call in flight. A reader task routes each frame
//! the plugin writes to the call it belongs to, so several calls can run at once without one
//! reading another's frames.

use super::*;

use tokio::io::AsyncWriteExt;

/// Frames one call may leave unread; a call that falls further behind ends, so a slow reader
/// never holds up the other calls on the line.
const WAITING: usize = 1_024;

/// How long after a call ends its plugin's stderr is still attributed to it, since stderr is
/// read apart from the answer and a line written just before answering can arrive after it.
const LATE: Duration = Duration::from_millis(500);

/// What the host attaches to each call when it opens, such as the task it belongs to, so the
/// plugin's stderr lines can be traced back to that call.
pub type Tag = Arc<dyn std::any::Any + Send + Sync>;

/// Makes the tag of each call as it opens, on the task that makes the call.
pub type Tagger = Arc<dyn Fn() -> Option<Tag> + Send + Sync>;

/// Where a call's frames go, how many of them it has not read yet, and its tag.
#[derive(Clone)]
struct Sender {
    frames: mpsc::UnboundedSender<Value>,
    unread: Arc<AtomicUsize>,
    tag: Option<Tag>,
}

/// The key a plugin that runs calls in parallel adds to each event and host request, naming the
/// call it belongs to.
pub(super) const CALL: &str = "call";

/// A handle to one plugin process that several calls can use at once.
#[derive(Clone)]
pub struct Line {
    output: Arc<tokio::sync::Mutex<Option<Output>>>,
    routes: Arc<SyncMutex<Routes>>,
    next: Arc<AtomicU64>,
    /// Whether calls may run at once, so each needs its own wire ID.
    parallel: bool,
}

type Output = Box<dyn AsyncWrite + Unpin + Send>;

#[derive(Default)]
struct Routes {
    /// Calls in flight, oldest first, with where their frames go.
    calls: Vec<(u64, Sender)>,
    /// The call each request from the plugin belongs to, so a later cancellation finds it.
    requests: BTreeMap<u64, u64>,
    /// Why the plugin's output ended, once it has.
    ended: Option<String>,
    /// Makes each new call's tag, once the host asks for tags.
    tagger: Option<Tagger>,
    /// The call that ended last, when, and its tag, for stderr that arrives after the answer.
    last: Option<(u64, std::time::Instant, Tag)>,
    /// How long `last` still owns stderr: `LATE`, which tests widen to stay apart from timing.
    late: Option<Duration>,
}

/// The frames for one call, which stops receiving them when dropped and asks the plugin to
/// stop a call nobody waits for any more.
pub(super) struct Frames {
    id: u64,
    receiver: mpsc::UnboundedReceiver<Value>,
    unread: Arc<AtomicUsize>,
    routes: Arc<SyncMutex<Routes>>,
    output: Arc<tokio::sync::Mutex<Option<Output>>>,
    done: bool,
}

impl Frames {
    pub async fn next(&mut self) -> Result<Value> {
        if let Some(value) = self.receiver.recv().await {
            self.unread.fetch_sub(1, Ordering::Relaxed);
            return Ok(value);
        }

        let reason = lock(&self.routes)
            .ended
            .clone()
            .unwrap_or_else(|| "the plugin sent this call more frames than it can hold".into());

        Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, reason).into())
    }
}

impl Drop for Frames {
    fn drop(&mut self) {
        let mut routes = lock(&self.routes);

        if let Some(index) = routes.calls.iter().position(|(id, _)| *id == self.id) {
            let tag = routes.calls.remove(index).1.tag;

            // An untagged call clears it too, so an older call never claims this call's lines.
            routes.last = tag.map(|tag| (self.id, std::time::Instant::now(), tag));
        }

        routes.requests.retain(|_, call| *call != self.id);

        if self.done || routes.ended.is_some() {
            return;
        }

        let output = Arc::clone(&self.output);
        let note = Request::Note {
            jsonrpc: "2.0".into(),
            method: "cancel".into(),
            params: json!({"id": self.id}),
        };

        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                if let Some(output) = output.lock().await.as_mut() {
                    let _ = jsonl::write(output, &note).await;
                }
            });
        }
    }
}

fn lock(routes: &SyncMutex<Routes>) -> std::sync::MutexGuard<'_, Routes> {
    routes.lock().unwrap_or_else(|error| error.into_inner())
}

impl Line {
    pub(super) fn start(
        input: impl AsyncBufRead + Unpin + Send + 'static,
        output: impl AsyncWrite + Unpin + Send + 'static,
        parallel: bool,
    ) -> Self {
        let line = Self {
            output: Arc::new(tokio::sync::Mutex::new(Some(Box::new(output)))),
            routes: Arc::default(),
            // Far above the numbers callers use, so a renumbered call never meets theirs.
            next: Arc::new(AtomicU64::new(1 << 52)),
            parallel,
        };

        tokio::spawn(route(input, Arc::clone(&line.routes)));

        line
    }

    /// Starts receiving the frames of the call CALLER numbered. Calls that run at once get
    /// the line's own wire IDs, since callers number their calls independently and a late
    /// reply to a call given up on must never reach a newer one. A plugin that runs one call
    /// at a time keeps the caller's number, as it always has.
    fn open(&self, caller: u64) -> Result<Frames> {
        let mut routes = lock(&self.routes);

        if let Some(reason) = &routes.ended {
            return Err(
                std::io::Error::new(std::io::ErrorKind::UnexpectedEof, reason.clone()).into()
            );
        }

        let mut id = if self.parallel { self.next.fetch_add(1, Ordering::Relaxed) } else { caller };

        while routes.calls.iter().any(|(open, _)| *open == id) {
            id = self.next.fetch_add(1, Ordering::Relaxed);
        }

        let (frames, receiver) = mpsc::unbounded_channel();
        let unread = Arc::new(AtomicUsize::new(0));
        let tag = routes.tagger.as_ref().and_then(|tagger| tagger());

        routes.calls.push((id, Sender { frames, unread: Arc::clone(&unread), tag }));

        Ok(Frames {
            id,
            receiver,
            unread,
            routes: Arc::clone(&self.routes),
            output: Arc::clone(&self.output),
            done: false,
        })
    }

    /// Writes VALUE as one frame. Waiting for the input stays with the caller, so a call given
    /// up on while it waits is never sent. Once the input is held, the write runs on its own
    /// task, so a call dropped mid-write, such as a paused task's, never leaves half a frame
    /// for the next call to be glued onto, and a cancel note queues behind its request.
    pub(super) async fn write(&self, value: &impl serde::Serialize) -> Result<()> {
        let frame = jsonl::frame(value)?;
        let mut held = Arc::clone(&self.output).lock_owned().await;

        let written = tokio::spawn(async move {
            let output =
                held.as_mut().ok_or_else(|| Error::Protocol("Plugin input is closed.".into()))?;

            output.write_all(&frame).await?;
            output.flush().await?;

            Ok(())
        });

        written.await.map_err(|error| Error::Protocol(format!("Plugin write failed: {error}.")))?
    }

    /// Calls the plugin within LIMIT, as `Process::call_full_timeout_async` does, forwarding
    /// INBOUND notes mid-call when given.
    pub async fn call<F, Fut, C, Cfut>(
        &self,
        request: Request,
        limit: Duration,
        note: F,
        mut call: C,
        inbound: Option<mpsc::UnboundedReceiver<Request>>,
    ) -> Result<Response>
    where
        F: FnMut(Request) -> Fut,
        Fut: Future<Output = Result<()>>,
        C: FnMut(Request) -> Cfut,
        Cfut: Future<Output = Result<Response>>,
    {
        self.exchange(request, Some(limit), note, move |request, _| call(request), inbound).await
    }

    /// Tags every call opened from now on with what TAGGER makes on the calling task.
    pub fn tag_calls(&self, tagger: Tagger) {
        lock(&self.routes).tagger = Some(tagger);
    }

    /// The tag of the call a stderr line belongs to: the call it names, or else the only call
    /// in flight, or else the call that just ended. A line two calls could own gets none, since
    /// an untagged diagnostic is better than one that points at the wrong call.
    pub fn tag_of(&self, call: Option<u64>) -> Option<Tag> {
        let mut routes = lock(&self.routes);
        let late = routes.late.unwrap_or(LATE);

        // Dropped once stale, so a finished task's span does not outlive it once stderr moves on.
        if routes.last.as_ref().is_some_and(|(_, ended, _)| ended.elapsed() > late) {
            routes.last = None;
        }

        let recent = routes.last.as_ref().map(|(id, _, tag)| (*id, tag));

        if let Some(call) = call {
            let open = routes.calls.iter().find(|(id, _)| *id == call);
            let open = open.and_then(|(_, sender)| sender.tag.clone());

            return open
                .or_else(|| recent.filter(|(id, _)| *id == call).map(|(_, tag)| tag.clone()));
        }

        match (routes.calls.as_slice(), recent) {
            ([(_, only)], None) => only.tag.clone(),
            ([], Some((_, tag))) => Some(tag.clone()),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn widen(&self, late: Duration) {
        lock(&self.routes).late = Some(late);
    }

    /// Whether the plugin's output has ended, so the process needs a restart.
    pub fn ended(&self) -> bool {
        lock(&self.routes).ended.is_some()
    }

    /// Closes the plugin's input, so a plugin waiting on it exits.
    pub(super) async fn close(&self) {
        *self.output.lock().await = None;
    }

    pub(super) async fn exchange<F, Fut, C, Cfut>(
        &self,
        mut request: Request,
        limit: Option<Duration>,
        mut note: F,
        mut call: C,
        mut inbound: Option<mpsc::UnboundedReceiver<Request>>,
    ) -> Result<Response>
    where
        F: FnMut(Request) -> Fut,
        Fut: Future<Output = Result<()>>,
        C: FnMut(Request, mpsc::UnboundedSender<Request>) -> Cfut,
        Cfut: Future<Output = Result<Response>>,
    {
        if !request.valid() {
            return Err(Error::Protocol("requests must use JSON-RPC 2.0".into()));
        }

        let caller = request.id().ok_or_else(|| Error::Protocol("calls need an id".into()))?;

        let mut frames = self.open(caller)?;
        let id = frames.id;

        if let Request::Call { id: wire, .. } = &mut request {
            *wire = id;
        }

        let (outgoing, mut outgoing_events) = mpsc::unbounded_channel();

        let operation = async {
            self.write(&request).await?;
            let mut notes = 0_usize;
            let mut calls = 0_usize;
            let mut events_closed = false;
            let mut queued = VecDeque::new();
            let mut forwarded = 0_usize;

            loop {
                let (value, received) = match queued.pop_front() {
                    Some(value) => value,

                    None => loop {
                        tokio::select! {
                            biased;

                            frame = frames.next() => {
                                break (frame?, tokio::time::Instant::now());
                            }

                            event = async { inbound.as_mut()?.recv().await },
                                if inbound.is_some() =>
                            {
                                let Some(mut event) = event else {
                                    inbound = None;
                                    continue;
                                };

                                // Host notes about this call, such as a renewal, name it as its
                                // caller knows it.
                                if let Request::Note { params, .. } = &mut event
                                    && params["id"].as_u64() == Some(caller)
                                {
                                    params["id"] = id.into();
                                }

                                forwarded += 1;

                                // A call's notes are counted, while a listen serves until it is
                                // stopped, so only each note's size bounds it.
                                if !matches!(event, Request::Note { .. })
                                    || !event.valid()
                                    || (limit.is_some() && forwarded > NOTES)
                                    || serde_json::to_vec(&event)?.len().saturating_add(1) > FRAME
                                {
                                    return Err(Error::Protocol(
                                        "host emitted an invalid or excessive call notification"
                                            .into(),
                                    ));
                                }

                                self.write(&event).await?;
                            }
                        }
                    },
                };

                if value.get("method").is_some() {
                    let request: Request = serde_json::from_value(value)?;

                    if !request.valid() {
                        return Err(Error::Protocol("plugin sent an invalid request".into()));
                    }

                    if let Request::Note { method, params, .. } = &request
                        && method == "cancel"
                    {
                        if let Some(cancelled) = params["id"].as_u64() {
                            queued.retain(|(value, _)| value["id"].as_u64() != Some(cancelled));
                        }

                        continue;
                    }

                    if let Some(server_id) = request.id() {
                        let deadline = received + limit.unwrap_or(TURN_LIMIT);

                        if tokio::time::Instant::now() >= deadline {
                            self.write(&Response::fail(server_id, -32800, "host request expired"))
                                .await?;
                            continue;
                        }

                        calls = calls.saturating_add(1);

                        if limit.is_some() && calls > NOTES {
                            return Err(Error::Limit(
                                "plugin sent too many server requests".into(),
                            ));
                        }

                        let handler = async {
                            let result =
                                tokio::time::timeout_at(deadline, call(request, outgoing.clone()))
                                    .await
                                    .unwrap_or_else(|_| {
                                        Err(Error::Protocol("host request timed out".into()))
                                    });

                            if limit.is_none() {
                                Ok(result.unwrap_or_else(|error| {
                                    Response::fail(server_id, -32000, error.to_string())
                                }))
                            } else {
                                result
                            }
                        };

                        let mut emitted = 0_usize;
                        tokio::pin!(handler);
                        let response = loop {
                            tokio::select! {
                                biased;

                                incoming = frames.next() => {
                                    let value = incoming?;

                                    if value["method"] == "cancel" && value.get("id").is_none() {
                                        let cancel: Request = serde_json::from_value(value)?;

                                        if !cancel.valid() {
                                            return Err(Error::Protocol("plugin sent an invalid cancellation".into()));
                                        }

                                        if let Request::Note { params, .. } = cancel
                                            && let Some(cancelled) = params["id"].as_u64()
                                        {
                                            queued.retain(|(value, _)| value["id"].as_u64() != Some(cancelled));

                                            if cancelled == server_id {
                                                break Response::fail(server_id, -32800, "host request cancelled");
                                            }
                                        }
                                    } else {
                                        if queued.len() >= OUTPUT {
                                            return Err(Error::Limit("plugin sent too many queued requests".into()));
                                        }

                                        queued.push_back((value, tokio::time::Instant::now()));
                                    }
                                }

                                event = outgoing_events.recv(), if !events_closed => {
                                    match event {
                                        Some(event) => {
                                            if !matches!(event, Request::Note { .. }) || !event.valid() {
                                                return Err(Error::Protocol(
                                                    "host emitted an invalid stream notification".into(),
                                                ));
                                            }

                                            if serde_json::to_vec(&event)?.len().saturating_add(1) > FRAME {
                                                return Err(Error::Limit(
                                                    "host stream notification exceeds the frame limit".into(),
                                                ));
                                            }

                                            emitted += 1;

                                            if emitted > NOTES {
                                                return Err(Error::Limit(
                                                    "host emitted too many stream notifications".into(),
                                                ));
                                            }

                                            self.write(&event).await?;
                                        }

                                        None => events_closed = true,
                                    }
                                }

                                response = &mut handler => break response?,
                            }
                        };

                        while let Ok(event) = outgoing_events.try_recv() {
                            if !matches!(event, Request::Note { .. }) || !event.valid() {
                                return Err(Error::Protocol(
                                    "host emitted an invalid stream notification".into(),
                                ));
                            }

                            if serde_json::to_vec(&event)?.len().saturating_add(1) > FRAME {
                                return Err(Error::Limit(
                                    "host stream notification exceeds the frame limit".into(),
                                ));
                            }

                            emitted += 1;

                            if emitted > NOTES {
                                return Err(Error::Limit(
                                    "host emitted too many stream notifications".into(),
                                ));
                            }

                            self.write(&event).await?;
                        }

                        if !response.valid() || response.id != server_id {
                            return Err(Error::Protocol(
                                "server request handler returned an invalid response".into(),
                            ));
                        }

                        self.write(&response).await?;
                        lock(&self.routes).requests.remove(&server_id);

                        if limit.is_none() {
                            notes = 0;
                        }
                    } else {
                        notes = notes.saturating_add(1);

                        // A listen serves until it is stopped, so only each note's size bounds it.
                        if limit.is_some() && notes > NOTES {
                            return Err(Error::Limit(
                                "plugin emitted too many stream notifications".into(),
                            ));
                        }

                        note(request).await?;
                    }

                    continue;
                }

                let response: Response = serde_json::from_value(value)?;

                if !response.valid() {
                    return Err(Error::Protocol("plugin sent an invalid response".into()));
                }

                if response.id == id {
                    frames.done = true;

                    return Ok(Response { id: caller, ..response });
                }
            }
        };

        match limit {
            Some(limit) => timeout(limit, operation).await.map_err(|_| {
                Error::Io(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "plugin response timed out",
                ))
            })?,
            None => operation.await,
        }
    }
}

/// Reads the plugin's frames until its output ends, handing each to its call.
async fn route(mut input: impl AsyncBufRead + Unpin, routes: Arc<SyncMutex<Routes>>) {
    let mut frame = Vec::new();

    let reason = loop {
        match read_frame(&mut input, &mut frame).await {
            Ok(value) => {
                let Some((call, value, sender)) = deliver(&routes, value) else { continue };

                let full = sender.unread.fetch_add(1, Ordering::Relaxed) >= WAITING;

                if full || sender.frames.send(value).is_err() {
                    let mut routes = lock(&routes);

                    routes.calls.retain(|(id, _)| *id != call);

                    // An earlier call must not claim the stderr of the call that just went.
                    routes.last = None;
                }
            }

            Err(error) => break error.to_string(),
        }
    };

    let mut routes = lock(&routes);

    routes.ended = Some(reason);

    // Dropping the senders wakes every waiting call with the reason above.
    routes.calls.clear();
}

/// Hands VALUE to the call it names: a response by its ID, and a plugin event or request by the
/// call key, or by the request it cancels. A plugin that does not name calls runs one call at a
/// time, so its frames go to the oldest call.
fn deliver(routes: &SyncMutex<Routes>, mut value: Value) -> Option<(u64, Value, Sender)> {
    let mut routes = lock(routes);

    let target = if value.get("method").is_some() {
        let named = value
            .get_mut("params")
            .and_then(Value::as_object_mut)
            .and_then(|params| params.remove(CALL))
            .and_then(|call| call.as_u64());

        let cancelled = (value["method"] == "cancel" && value.get("id").is_none())
            .then(|| value["params"]["id"].as_u64())
            .flatten()
            .and_then(|request| routes.requests.get(&request).copied());

        named.or(cancelled).or_else(|| routes.calls.first().map(|(id, _)| *id))
    } else {
        value.get("id").and_then(Value::as_u64)
    };

    // A frame for a call that already finished has nobody to read it.
    let target = target?;
    let sender = routes.calls.iter().find(|(id, _)| *id == target)?.1.clone();

    // Requests are remembered only for open calls, until the host answers them.
    if value.get("method").is_some()
        && let Some(request) = value.get("id").and_then(Value::as_u64)
    {
        routes.requests.insert(request, target);
    }

    Some((target, value, sender))
}
