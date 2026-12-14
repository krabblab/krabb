//! Accepts webhook connections and turns each verified request into inbox events.

use std::sync::Arc;

use serde_json::Value;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{Mutex, Semaphore};

use crate::{Answer, Inbox, Limits, Rejection, Request, StageError};

/// The most connections served at once; more wait in the kernel's backlog.
const CONNECTIONS: usize = 64;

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
        let Ok((mut stream, _)) = listener.accept().await else { continue };

        let Ok(permit) = Arc::clone(&connections).try_acquire_owned() else {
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
        eprintln!("{} webhook request refused: {}", provider.name(), rejection.reason());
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

        Err(StageError::Store(error)) => Err(Rejection::Retryable(error.to_string())),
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
