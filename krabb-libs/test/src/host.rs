//! A host for plugin unit tests: it serves a plugin over in-memory pipes and answers its host
//! calls, so code that asks the host can run without Krabb.

use krabb_core::{
    plugin::{Emitter, serve_io_events},
    types::{Hello, Response},
};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// The host's answer to one call: a result, or a JSON-RPC error code and message.
pub type Answer = Result<Value, (i64, String)>;

/// Like `emitter`, and also the events the plugin emits, in order.
pub async fn emitter_with_events(
    hello: Hello,
    answer: impl FnMut(&str, &Value) -> Answer + Send + 'static,
) -> (Emitter, tokio::sync::mpsc::UnboundedReceiver<Value>) {
    let (events, received) = tokio::sync::mpsc::unbounded_channel();

    (serve(hello, answer, Some(events)).await, received)
}

/// An emitter for the plugin that HELLO describes, whose host calls ANSWER answers by method
/// and params.
pub async fn emitter(
    hello: Hello,
    answer: impl FnMut(&str, &Value) -> Answer + Send + 'static,
) -> Emitter {
    serve(hello, answer, None).await
}

async fn serve(
    hello: Hello,
    mut answer: impl FnMut(&str, &Value) -> Answer + Send + 'static,
    events: Option<tokio::sync::mpsc::UnboundedSender<Value>>,
) -> Emitter {
    let (plugin, host) = tokio::io::duplex(1 << 20);
    let (plugin_read, plugin_write) = tokio::io::split(plugin);
    let (host_read, mut host_write) = tokio::io::split(host);
    let (sender, mut receiver) = tokio::sync::mpsc::channel(1);

    // The plugin hands out the emitter of a note, which stays live while it serves.
    tokio::spawn(async move {
        let mut handle = move |_, emitter| {
            let sender = sender.clone();

            async move {
                let _ = sender.send(emitter).await;
                Ok::<Option<Response>, krabb_core::Error>(None)
            }
        };

        let _ =
            serve_io_events(hello, BufReader::new(plugin_read), plugin_write, &mut handle).await;
    });

    host_write
        .write_all(b"{\"jsonrpc\":\"2.0\",\"method\":\"test\",\"params\":{}}\n")
        .await
        .unwrap();

    let emitter = receiver.recv().await.unwrap();

    tokio::spawn(async move {
        let mut lines = BufReader::new(host_read).lines();

        while let Ok(Some(line)) = lines.next_line().await {
            let message: Value = serde_json::from_str(&line).unwrap();

            if message["method"] == "event"
                && let Some(events) = &events
            {
                let _ = events.send(message["params"]["event"].clone());
                continue;
            }

            let (Some(method), Some(id)) = (message["method"].as_str(), message.get("id")) else {
                continue;
            };

            let reply = match answer(method, &message["params"]) {
                Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),

                Err((code, text)) => {
                    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": text}})
                }
            };

            host_write.write_all(format!("{reply}\n").as_bytes()).await.unwrap();
        }
    });

    emitter
}
