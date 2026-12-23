//! Accepts webhook connections and turns each verified request into inbox events.

use std::sync::Arc;

use serde_json::Value;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{Mutex, Semaphore};

use crate::{Answer, Inbox, Limits, Rejection, Request, StageError};

/// The most connections served at once; more wait in the kernel's backlog until one ends.
const CONNECTIONS: usize = 64;

/// How long the listener waits after it could not accept a connection.
const ACCEPT_PAUSE: std::time::Duration = std::time::Duration::from_millis(50);

/// What one channel's provider adds to the shared listener.
pub trait Provider: Send + Sync + 'static {
    /// The channel's name, as logs and messages show it.
    fn name(&self) -> &str;

    /// The answer to a verification handshake, such as Meta's `hub.challenge`, for a request
    /// that is one. None treats it as an ordinary request.
    fn handshake(&self, _request: &Request) -> Option<Result<Answer, Rejection>> {
        None
    }

    /// Checks the request's signature, with secrets the provider reads when it is called, so a
    /// rotated secret applies at once.
    fn verify(&self, request: &Request) -> Result<(), Rejection>;

    /// The normalized events a verified payload carries.
    fn events(&self, payload: &Value) -> Vec<Value>;
}

/// Serves LISTENER until the process ends, one task per connection within the limit.
pub async fn serve<P: Provider>(
    listener: TcpListener,
    provider: Arc<P>,
    inbox: Arc<Mutex<Inbox>>,
    limits: Limits,
) {
    let connections = Arc::new(Semaphore::new(CONNECTIONS));

    loop {
        let Ok(permit) = Arc::clone(&connections).acquire_owned().await else { return };

        let Ok((mut stream, _)) = listener.accept().await else {
            // Accepting fails at once while the process is out of file descriptors, so a
            // retry without a pause would spin until some are free.
            tokio::time::sleep(ACCEPT_PAUSE).await;

            continue;
        };

        let (provider, inbox) = (Arc::clone(&provider), Arc::clone(&inbox));

        tokio::spawn(async move {
            let _permit = permit;
            let reply = handle(&mut stream, provider.as_ref(), &inbox, limits).await;

            respond(&mut stream, reply, limits).await;
        });
    }
}

/// Reads one request from STREAM and answers it: a handshake, or a verified payload saved in
/// INBOX. A refused request is logged by its reason only, never its payload.
pub async fn handle(
    stream: &mut (impl AsyncRead + Unpin),
    provider: &impl Provider,
    inbox: &Mutex<Inbox>,
    limits: Limits,
) -> Answer {
    let answered = match crate::read(stream, limits).await {
        Ok(request) => accept(&request, provider, inbox).await,
        Err(rejection) => Err(rejection),
    };

    answered.unwrap_or_else(|rejection| {
        // A connection that sent nothing, such as a port scan, is not worth a log line.
        if rejection.reason() != crate::http::INCOMPLETE {
            eprintln!("{} webhook request refused: {}", provider.name(), rejection.reason());
        }

        rejection.reply()
    })
}

async fn accept(
    request: &Request,
    provider: &impl Provider,
    inbox: &Mutex<Inbox>,
) -> Result<Answer, Rejection> {
    if let Some(answer) = provider.handshake(request) {
        return answer;
    }

    if request.method != "POST" {
        return Err("Webhook method is not supported.".into());
    }

    provider.verify(request)?;

    let payload: Value =
        serde_json::from_slice(&request.body).map_err(|_| "Webhook JSON was invalid.")?;

    let events = provider.events(&payload);
    let mut inbox = inbox.lock().await;

    match inbox.stage(events) {
        Ok(()) => Ok((200, "OK".into())),

        Err(StageError::TooLarge) => {
            Err(Rejection::Invalid("Webhook event exceeds the JSONL frame limit.".into()))
        }

        Err(StageError::Full) => {
            Err(Rejection::Retryable(format!("{} webhook queue is full.", provider.name())))
        }

        // The sender learns only to retry; the cause, which names local paths, stays in the log.
        Err(StageError::Store(error)) => {
            eprintln!("{} webhook event was not saved: {error}", provider.name());
            Err(Rejection::Retryable("Webhook event could not be saved.".into()))
        }
    }
}

async fn respond(stream: &mut (impl AsyncWrite + Unpin), (status, body): Answer, limits: Limits) {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: \
         close\r\n\r\n",
        body.len()
    );

    let _ = tokio::time::timeout(limits.time, async {
        stream.write_all(header.as_bytes()).await?;
        stream.write_all(body.as_bytes()).await
    })
    .await;
}
