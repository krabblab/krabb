//! Sends a plugin's events, notes, and host calls, and routes the host's answers back to them.

use super::*;

impl Emitter {
    pub fn new(output: mpsc::Sender<Value>) -> Self {
        Self {
            output,
            events: Arc::new(AtomicUsize::new(0)),
            calls: Arc::new(AtomicU64::new(1)),
            replies: Arc::new(SyncMutex::new(BTreeMap::new())),
            streams: Arc::new(SyncMutex::new(BTreeMap::new())),
            closed: Arc::new(tokio::sync::watch::channel(false).0),
            origin: None,
        }
    }

    /// Resolves once the host closes the plugin's input. A handler that runs until stopped,
    /// such as a server, selects on it so the plugin never outlives its host.
    pub async fn closed(&self) {
        let _ = self.closed.subscribe().wait_for(|closed| *closed).await;
    }

    /// PARAMS with the host call this emitter serves, once the host asked for parallel calls.
    fn tag(&self, mut params: Value) -> Value {
        if let (Some(origin), Some(fields)) = (self.origin, params.as_object_mut()) {
            fields.insert(line::CALL.into(), origin.into());
        }

        params
    }

    /// Writes MESSAGE to stderr, naming the host call this emitter serves when the host asked
    /// for parallel calls, so the host logs it with that call's task or delivery.
    pub fn diagnose(&self, message: impl std::fmt::Display) {
        eprintln!("{}", self.diagnostic(message));
    }

    /// MESSAGE as the stderr line `diagnose` writes.
    pub(crate) fn diagnostic(&self, message: impl std::fmt::Display) -> String {
        diagnostic::prefixed(self.origin, &message.to_string())
    }

    pub async fn event(&mut self, event: Value) -> Result<()> {
        if self.events.fetch_add(1, Ordering::Relaxed) >= EVENTS {
            return Err(Error::Limit("plugin emitted too many events".into()));
        }

        self.stream_event(event).await
    }

    /// Sends EVENT without counting it, for a command that serves until stopped, such as a
    /// server writing each reply. Each event is still bounded by the frame size.
    pub async fn stream_event(&mut self, event: Value) -> Result<()> {
        let note = Request::Note {
            jsonrpc: "2.0".into(),
            method: "event".into(),
            params: self.tag(json!({"event": event})),
        };

        if serde_json::to_vec(&note)?.len().saturating_add(1) > FRAME {
            return Err(Error::Limit("plugin event exceeds the frame limit".into()));
        }

        let value = serde_json::to_value(note)?;

        self.output
            .send(value)
            .await
            .map_err(|_| Error::Protocol("plugin output is unavailable".into()))
    }

    pub async fn call(&self, method: &str, params: Value) -> Result<crate::types::Response> {
        self.call_stream(method, params, |_| std::future::ready(Ok(()))).await
    }

    pub async fn call_stream<F, Fut>(
        &self,
        method: &str,
        params: Value,
        mut event: F,
    ) -> Result<crate::types::Response>
    where
        F: FnMut(Value) -> Fut,
        Fut: Future<Output = Result<()>>,
    {
        let id = self.calls.fetch_add(1, Ordering::Relaxed);

        if id == u64::MAX {
            return Err(Error::Limit("plugin exhausted its request IDs".into()));
        }

        let request = crate::types::Request::call(id, method, self.tag(params));

        if serde_json::to_vec(&request)?.len().saturating_add(1) > FRAME {
            return Err(Error::Limit("plugin request exceeds the frame limit".into()));
        }

        let (sender, mut receiver) = oneshot::channel();

        self.replies.lock().expect("call registry poisoned").insert(id, sender);

        let (event_sender, mut event_receiver) = mpsc::unbounded_channel();

        self.streams.lock().expect("call registry poisoned").insert(id, event_sender);

        let mut registration = Registration { emitter: self.clone(), id, sent: false };
        let value = serde_json::to_value(request)?;

        self.output
            .send(value)
            .await
            .map_err(|_| Error::Protocol("plugin output is unavailable".into()))?;

        registration.sent = true;

        let result = timeout(HOST_CALL_LIMIT, async {
            loop {
                tokio::select! {
                    response = &mut receiver => {
                        let response = match response {
                            Ok(response) if response.valid() && response.id == id => Ok(response),
                            Ok(_) => Err(Error::Protocol("host returned an invalid server response".into())),
                            Err(_) => Err(Error::Protocol("host response channel was closed".into())),
                        }?;

                        while let Ok(event_value) = event_receiver.try_recv() {
                            event(event_value).await?;
                        }

                        return Ok(response);
                    }

                    event_value = event_receiver.recv() => {
                        let Some(event_value) = event_value else {
                            return Err(Error::Protocol("host event channel was closed".into()));
                        };

                        event(event_value).await?;
                    }
                }
            }
        })
        .await
        .unwrap_or_else(|_| Err(Error::Protocol("host response timed out".into())));

        if result.is_ok() {
            registration.sent = false;
        }

        result
    }
}

struct Registration {
    emitter: Emitter,
    id: u64,
    sent: bool,
}

impl Drop for Registration {
    fn drop(&mut self) {
        self.emitter.replies.lock().expect("call registry poisoned").remove(&self.id);
        self.emitter.streams.lock().expect("call registry poisoned").remove(&self.id);

        if self.sent {
            let cancel = json!({"jsonrpc": "2.0", "method": "cancel", "params": {"id": self.id}});

            if let Err(mpsc::error::TrySendError::Full(cancel)) =
                self.emitter.output.try_send(cancel)
            {
                let output = self.emitter.output.clone();
                tokio::spawn(async move {
                    let _ = output.send(cancel).await;
                });
            }
        }
    }
}
