use super::*;

use crate::plugin::Line;

use std::{
    pin::Pin,
    sync::atomic::{AtomicBool, Ordering},
    task::{Context, Poll},
};

use tokio::io::{AsyncWrite, DuplexStream};

/// The host's side of the plugin's input, which takes half of the first frame written once
/// STALL is set and then waits a moment, as a Windows pipe write handed to a blocking thread
/// does, so a call can be dropped in the middle of its frame.
struct Stalling {
    inner: DuplexStream,
    stall: Arc<AtomicBool>,
    stalled: bool,
}

impl AsyncWrite for Stalling {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        if self.stalled {
            self.stalled = false;

            let waker = context.waker().clone();

            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(100)).await;
                waker.wake();
            });

            return Poll::Pending;
        }

        if bytes.len() > 1 && self.stall.swap(false, Ordering::SeqCst) {
            self.stalled = true;

            let half = bytes.len() / 2;

            return Pin::new(&mut self.inner).poll_write(context, &bytes[..half]);
        }

        Pin::new(&mut self.inner).poll_write(context, bytes)
    }

    fn poll_flush(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(context)
    }

    fn poll_shutdown(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(context)
    }
}

async fn ignore(_: Request) -> crate::Result<()> {
    Ok(())
}

async fn refuse(request: Request) -> crate::Result<Response> {
    Err(crate::Error::Protocol(format!("unexpected host request {:?}", request.id())))
}

// A paused clock makes the steps below happen in order on any runner.
#[tokio::test(start_paused = true)]
async fn a_call_dropped_mid_frame_never_swallows_the_next_call() {
    let (output, plugin_output) = duplex(64 * 1024);
    let (input, plugin_input) = duplex(64 * 1024);

    let handle = |request: Request, _: Emitter| async move {
        let Request::Call { id, params, .. } = request else { return Ok(None) };

        Ok(Some(Response::ok(id, params)))
    };

    tokio::spawn(serve_io_events_concurrent(
        hello(),
        BufReader::new(plugin_input),
        plugin_output,
        handle,
    ));

    let stall = Arc::new(AtomicBool::new(false));
    let input = Stalling { inner: input, stall: Arc::clone(&stall), stalled: false };
    let line = Line::start(BufReader::new(output), input, true);

    let greeting =
        Request::call(1, "hello", json!({"protocol": Protocol::CURRENT, "parallel": true}));

    line.call(greeting, Duration::from_secs(2), ignore, refuse, None).await.unwrap();

    stall.store(true, Ordering::SeqCst);

    let first = line.clone();
    let second = line.clone();

    // The first call holds the input while its frame is half written.
    let dropped = tokio::spawn(async move {
        let request = Request::call(2, "generate", json!({"label": "dropped"}));

        first.call(request, Duration::from_secs(2), ignore, refuse, None).await
    });

    tokio::time::sleep(Duration::from_millis(20)).await;

    // The next call waits for the input, then the first one gives up, as a paused task's does.
    let next = tokio::spawn(async move {
        let request = Request::call(3, "generate", json!({"label": "next"}));

        second.call(request, Duration::from_secs(2), ignore, refuse, None).await
    });

    tokio::time::sleep(Duration::from_millis(20)).await;
    dropped.abort();

    let response = next.await.unwrap().unwrap();

    assert_eq!(response.result.unwrap(), json!({"label": "next"}));
}
