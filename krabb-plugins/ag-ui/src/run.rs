//! One AG-UI run: the thread it continues, the model generations it streams, the state changes
//! the plugin answers between them, and the thread it leaves behind.

use std::future::Future;

use krabb_core::types::ModelReply;
use serde_json::{Value, json};
use tokio::{io::AsyncReadExt, net::TcpStream, sync::mpsc};

use crate::{
    BODY_LIMIT, RunInput, RunStream, finish_sse, state, threads, write_response, write_sse_event,
    write_sse_headers,
};

/// How many times one run may continue the model after it changed the state.
pub(crate) const STATE_ROUNDS: usize = 4;

const INVALID: &str = "{\"error\":\"Invalid AG-UI run input.\"}";

/// A run's input with its thread filled in.
struct Prepared {
    input: Value,
    /// The stored thread added messages the frontend did not send.
    replayed: bool,
    /// The frontend sent at least one message, so the model has something to answer.
    asked: bool,
}

/// Answers the run INPUT on STREAM, continuing its thread in THREADS.
pub(crate) async fn respond<F, Fut>(
    stream: &mut TcpStream,
    origin: Option<&str>,
    threads: &threads::Threads,
    input: Value,
    generate: &mut F,
) -> krabb_core::Result<()>
where
    F: FnMut(Value, mpsc::UnboundedSender<Value>) -> Fut,
    Fut: Future<Output = krabb_core::Result<ModelReply>>,
{
    let thread_id = input["threadId"].as_str().filter(|id| !id.is_empty()).map(str::to_owned);
    let run_id = input["runId"].as_str().filter(|id| !id.is_empty()).map(str::to_owned);

    let (Some(thread_id), Some(run_id), Some(prepared)) =
        (thread_id, run_id, prepare(threads, input))
    else {
        return write_response(stream, 400, "Bad Request", "application/json", INVALID, origin)
            .await;
    };

    let Prepared { mut input, replayed, asked } = prepared;

    // A reconnecting frontend gets its thread back, empty for one never kept, without a model
    // run; only a run with something to answer must parse.
    if asked && RunInput::parse(&input).is_err() {
        return write_response(stream, 400, "Bad Request", "application/json", INVALID, origin)
            .await;
    }

    write_sse_headers(stream, origin).await?;
    write_sse_event(stream, &json!({"type":"RUN_STARTED","threadId":thread_id,"runId":run_id}))
        .await?;

    if replayed || !asked {
        write_sse_event(stream, &json!({"type":"MESSAGES_SNAPSHOT","messages":input["messages"]}))
            .await?;
    }

    let mut state = input.get("state").filter(|state| !state.is_null()).cloned();

    if let Some(state) = &state {
        write_sse_event(stream, &json!({"type":"STATE_SNAPSHOT","snapshot":state})).await?;
    }

    if !asked {
        let finished = json!({"type":"RUN_FINISHED","threadId":thread_id,"runId":run_id,
                              "outcome":{"type":"success"}});

        write_sse_event(stream, &finished).await?;
        return finish_sse(stream).await;
    }

    let mut current = state.clone().unwrap_or_else(|| json!({}));

    for round in 0..STATE_ROUNDS {
        // Every message added since the first round is the plugin's own, so this only fails
        // on a fault; the run then ends with an error rather than in silence.
        let Ok(run) = RunInput::parse(&input) else {
            let failed = json!({"type":"RUN_ERROR","threadId":thread_id,"runId":run_id,
                                "message":"The run could not continue.","code":"RUN_INVALID"});

            write_sse_event(stream, &failed).await?;
            break;
        };

        let last = round + 1 == STATE_ROUNDS;

        let Some(generation) =
            generate_round(stream, &run, round, last, &mut current, generate).await?
        else {
            break;
        };

        if generation.changed {
            state = Some(current.clone());
        }

        if !generation.text.is_empty() || !generation.calls.is_empty() {
            let mut message = json!({"id": generation.message_id, "role": "assistant",
                                     "content": generation.text});

            if !generation.calls.is_empty() {
                message["toolCalls"] = Value::Array(generation.calls);
            }

            push_message(&mut input, message);
        }

        for result in generation.results {
            push_message(&mut input, result);
        }

        if !generation.continues {
            break;
        }

        input["state"] = current.clone();
    }

    let thread = threads::Thread {
        messages: input["messages"].as_array().cloned().unwrap_or_default(),
        state: state.filter(|state| *state != json!({})),
    };

    if let Err(error) = threads.save(&thread_id, &thread) {
        tracing::warn!(%error, "AG-UI thread could not be kept");
    }

    finish_sse(stream).await
}

/// INPUT with its thread's stored messages and state filled in; none when its thread ID
/// cannot name a thread.
fn prepare(threads: &threads::Threads, mut input: Value) -> Option<Prepared> {
    let id = input["threadId"].as_str().unwrap_or_default();

    let stored = match threads.load(id) {
        Ok(stored) => stored,

        Err(error) if error.kind() == std::io::ErrorKind::InvalidInput => return None,

        // A thread that cannot be read starts again rather than blocking the frontend.
        Err(error) => {
            tracing::warn!(%error, "AG-UI thread could not be read");
            threads::Thread::default()
        }
    };

    let incoming = input["messages"].as_array().cloned().unwrap_or_default();
    let messages = threads::merge(&stored.messages, &incoming);
    let replayed = messages.len() > incoming.len();

    input["messages"] = Value::Array(messages);

    // AG-UI clients send an empty state by default, which must not hide the kept one.
    let sent = input.get("state").filter(|state| !state.is_null() && **state != json!({}));

    if sent.is_none()
        && let Some(state) = stored.state
    {
        input["state"] = state;
    }

    Some(Prepared { input, replayed, asked: !incoming.is_empty() })
}

fn push_message(input: &mut Value, message: Value) {
    if let Some(messages) = input["messages"].as_array_mut() {
        messages.push(message);
    }
}

fn call(id: &str, name: &str, arguments: &Value) -> Value {
    json!({"id": id, "type": "function",
           "function": {"name": name, "arguments": arguments.to_string()}})
}

/// What one model generation left for the thread.
struct Generation {
    /// The assistant message as the frontend has it.
    message_id: String,
    text: String,
    /// Every tool call in AG-UI's format, the state changes' first.
    calls: Vec<Value>,
    /// The plugin's answers to the state changes.
    results: Vec<Value>,
    changed: bool,
    /// The model continues with the results of its state changes.
    continues: bool,
}

/// Streams one model generation of RUN to the frontend and applies its state changes to STATE
/// before the generation's closing events; none once the run has ended by an error or the
/// frontend leaving.
async fn generate_round<F, Fut>(
    stream: &mut TcpStream,
    run: &RunInput,
    round: usize,
    last: bool,
    current: &mut Value,
    generate: &mut F,
) -> krabb_core::Result<Option<Generation>>
where
    F: FnMut(Value, mpsc::UnboundedSender<Value>) -> Fut,
    Fut: Future<Output = krabb_core::Result<ModelReply>>,
{
    let mut params = run.model_request();
    let spec = serde_json::to_value(state::spec())?;

    // An empty tool list is left out of the request, so the state tool may start one.
    match params["tools"].as_array_mut() {
        Some(tools) => tools.push(spec),
        None => params["tools"] = json!([spec]),
    }

    let (event_sender, mut event_receiver) = mpsc::unbounded_channel();
    let generation = generate(params, event_sender);
    tokio::pin!(generation);
    let mut stream_state = RunStream::new(run, round);
    let mut disconnect_probe = [0_u8; 1];

    let reply = loop {
        tokio::select! {
            disconnected = stream.read(&mut disconnect_probe) => {
                if disconnected.is_err() || disconnected.is_ok_and(|read| read == 0) {
                    return Ok(None);
                }
            }

            result = &mut generation => break result,

            Some(event) = event_receiver.recv() => {
                for event in stream_state.push(event)? {
                    write_sse_event(stream, &event).await?;
                }
            }
        }
    };

    let Ok(reply) = reply else {
        // A message already started is closed, so the frontend sees a complete one.
        if let Some(end) = stream_state.close() {
            write_sse_event(stream, &end).await?;
        }

        let event = json!({
            "type":"RUN_ERROR",
            "threadId":run.thread_id,
            "runId":run.run_id,
            "message":"The configured model request failed.",
            "code":"MODEL_REQUEST_FAILED"
        });

        write_sse_event(stream, &event).await?;
        return Ok(None);
    };

    while let Ok(event) = event_receiver.try_recv() {
        for event in stream_state.push(event)? {
            write_sse_event(stream, &event).await?;
        }
    }

    for event in stream_state.fallback(&reply)? {
        write_sse_event(stream, &event).await?;
    }

    let (changes, frontend): (Vec<_>, Vec<_>) =
        stream_state.calls.iter().cloned().partition(|(_, name, _)| name == state::TOOL);

    // A failed round applies nothing, as the run's error tells the frontend.
    let failed = stream_state.fail(&reply);
    let changes = if failed { Vec::new() } else { changes };

    let continues = !last && !changes.is_empty() && frontend.is_empty();
    let mut changed = false;
    let mut calls = Vec::new();
    let mut results = Vec::new();

    // Each change reaches the frontend after the text message and before the run's closing
    // events, which end its stream.
    if !changes.is_empty()
        && let Some(end) = stream_state.close()
    {
        write_sse_event(stream, &end).await?;
    }

    for (id, _, arguments) in &changes {
        let result = match state::apply(current, arguments, BODY_LIMIT) {
            Ok(delta) => {
                write_sse_event(stream, &json!({"type":"STATE_DELTA","delta":delta})).await?;
                changed = true;

                "The state is updated.".to_owned()
            }

            Err(error) => format!("The state was not changed: {error}"),
        };

        calls.push(call(id, state::TOOL, arguments));
        results.push(json!({"id": format!("{id}-result"), "role": "tool",
                            "toolCallId": id, "content": result}));
    }

    calls.extend(frontend.iter().map(|(id, name, arguments)| call(id, name, arguments)));

    for event in stream_state.finish(run, &reply, continues) {
        write_sse_event(stream, &event).await?;
    }

    if stream_state.failed {
        return Ok(None);
    }

    Ok(Some(Generation {
        message_id: stream_state.message_id.clone(),
        text: stream_state.text.clone(),
        calls,
        results,
        changed,
        continues,
    }))
}
