//! Paces a turn's progress and status notices into a channel's progress message.

use super::*;

pub(crate) struct StreamOutput {
    pub(crate) dirty: bool,
    pub(crate) disabled: bool,
    pub(crate) sent: u32,
    pub(crate) updated: tokio::time::Instant,
    pub(crate) message: Option<String>,
}

impl StreamOutput {
    pub(crate) fn new() -> Self {
        Self {
            dirty: false,
            disabled: false,
            sent: 0,
            updated: tokio::time::Instant::now(),
            message: None,
        }
    }

    pub(crate) fn apply(&mut self, notice: StreamNotice) {
        if let StreamNotice::Progress(message) | StreamNotice::Status(message) = notice {
            self.message = Some(message);
            self.dirty = true;
        }
    }

    pub(crate) fn ready(&self) -> bool {
        self.dirty && self.updated.elapsed() >= Duration::from_millis(500)
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn flush_stream(
    output: &mut StreamOutput,
    channel: &Live,
    channel_id: &str,
    sessions: &Arc<Mutex<state::Store>>,
    session: &str,
    delivery_id: &str,
    chat: &str,
    thread: Option<&str>,
    call: &mut u64,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    if !output.dirty || output.disabled {
        return Ok(());
    }

    let progress_id = match output.sent {
        0 => format!("{delivery_id}{}", state::PROGRESS),
        sent => format!("{delivery_id}-{sent}{}", state::PROGRESS),
    };

    let Some(text) = output.message.as_deref() else {
        return Ok(());
    };

    let request = {
        let mut store = sessions.lock().map_err(|_| state::POISONED)?;
        let private = store.sessions.get(session).ok_or("Session was not found.")?.private;
        let request = send_request(channel_id, *call, &progress_id, chat, private, text, thread)?;

        store.queue_delivery(
            &progress_id,
            channel_id,
            chat,
            private,
            thread.map(str::to_owned),
            text,
        )?;
        store.sending(&progress_id)?;
        request
    };

    *call = call.saturating_add(1);
    output.sent = output.sent.saturating_add(1);
    output.dirty = false;

    let result = channel.call(request).await;
    let mut store = sessions.lock().map_err(|_| state::POISONED)?;

    match result {
        Ok(response) => {
            if let Some(error) = &response.error {
                let message = error.message.clone();

                store.forget_delivery(&progress_id)?;
                return Err(message.into());
            }

            if let Some(result) = &response.result {
                store.delivered(&progress_id, result)?;
            } else {
                store.forget_delivery(&progress_id)?;
                return Err(channels::intake::UNACKNOWLEDGED.into());
            }
        }

        Err(error) => {
            store.forget_delivery(&progress_id)?;
            return Err(error.to_string().into());
        }
    }

    output.updated = tokio::time::Instant::now();

    Ok(())
}
