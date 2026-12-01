//! One AG-UI run: the thread it continues, the model generations it streams, the state changes
//! the plugin answers between them, and the thread it leaves behind.

use std::future::Future;

use krabb_core::types::{Event, ModelReply};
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
    let run = match asked.then(|| RunInput::parse(&input)).transpose() {
        Ok(run) => run,

        Err(_) => {
            return write_response(stream, 400, "Bad Request", "application/json", INVALID, origin)
                .await;
        }
    };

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

    let Some(run) = run else {
        let finished = json!({"type":"RUN_FINISHED","threadId":thread_id,"runId":run_id,
                              "outcome":{"type":"success"}});

        write_sse_event(stream, &finished).await?;
        return finish_sse(stream).await;
    };

    let mut current = state.clone().unwrap_or_else(|| json!({}));

    for round in 0..STATE_ROUNDS {
        let run = RunInput::parse(&input)?;
        let last = round + 1 == STATE_ROUNDS;

        let Some(generation) = generate_round(stream, &run, round, last, generate).await? else {
            break;
        };

        let (mut calls, mut results) = (Vec::new(), Vec::new());

        // Every state change is applied, even when the run ends here; only continuing the model
        // depends on whether the frontend has tools to answer first.
        for (id, arguments) in &generation.changes {
            let result = match state::apply(&mut current, arguments, BODY_LIMIT) {
                Ok(delta) => {
                    write_sse_event(stream, &json!({"type":"STATE_DELTA","delta":delta})).await?;
                    state = Some(current.clone());

                    "The state is updated.".to_owned()
                }

                Err(error) => format!("The state was not changed: {error}"),
            };

            calls.push(call(id, state::TOOL, arguments));
            results.push(json!({"id": format!("{id}-result"), "role": "tool",
                                "toolCallId": id, "content": result}));
        }

        calls.extend(generation.frontend.iter().map(|(id, name, args)| call(id, name, args)));

        if !generation.reply.text.is_empty() || !calls.is_empty() {
            let mut message = json!({"id": generation.message_id, "role": "assistant",
                                     "content": generation.reply.text});

            if !calls.is_empty() {
                message["toolCalls"] = Value::Array(calls);
            }

            push_message(&mut input, message);
        }

        for result in results {
            push_message(&mut input, result);
        }

        if !generation.continues {
            break;
        }

        if let Some(state) = &state {
            input["state"] = state.clone();
        }
    }

    let thread = threads::Thread {
        messages: input["messages"].as_array().cloned().unwrap_or_default(),
        state: state.filter(|state| *state != json!({})),
    };

    if let Err(error) = threads.save(&run.thread_id, &thread) {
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

/// What one model generation left for the run.
struct Generation {
    reply: ModelReply,
    message_id: String,
    /// The state changes asked for, by call ID.
    changes: Vec<(String, Value)>,
    /// The frontend's tool calls, by call ID, name, and arguments.
    frontend: Vec<(String, String, Value)>,
    /// The model continues with the results of its state changes.
    continues: bool,
}

/// Streams one model generation of RUN to the frontend; none once the run has ended by an
/// error or the frontend leaving.
async fn generate_round<F, Fut>(
    stream: &mut TcpStream,
    run: &RunInput,
    round: usize,
    last: bool,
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

    loop {
        tokio::select! {
            disconnected = stream.read(&mut disconnect_probe) => {
                if disconnected.is_err() || disconnected.is_ok_and(|read| read == 0) {
                    return Ok(None);
                }
            }

            result = &mut generation => {
                let Ok(reply) = result else {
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

                let calls = stream_state.calls(&reply);

                let (changes, frontend): (Vec<_>, Vec<_>) =
                    calls.into_iter().partition(|(_, name, _)| name == state::TOOL);

                let continues = !last && !changes.is_empty() && frontend.is_empty();

                for event in stream_state.finish(run, &reply, continues) {
                    write_sse_event(stream, &event).await?;
                }

                if stream_state.failed {
                    return Ok(None);
                }

                let changes = changes.into_iter().map(|(id, _, args)| (id, args)).collect();

                return Ok(Some(Generation {
                    message_id: RunStream::message_id(run, round),
                    reply,
                    changes,
                    frontend,
                    continues,
                }));
            }

            Some(event) = event_receiver.recv() => {
                for event in stream_state.push(event)? {
                    write_sse_event(stream, &event).await?;
                }
            }
        }
    }
}

/// The tool calls in EVENTS by ID, name, and arguments, an ID made from PREFIX and the call's
/// place among them standing in for one the model did not give.
pub(crate) fn tool_calls(prefix: &str, events: &[Event]) -> Vec<(String, String, Value)> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::Tool { name, args, id, .. } => Some((id.clone(), name.clone(), args.clone())),
            _ => None,
        })
        .enumerate()
        .map(|(place, (id, name, args))| (id.unwrap_or_else(|| tool_id(prefix, place)), name, args))
        .collect()
}

pub(crate) fn tool_id(prefix: &str, place: usize) -> String {
    format!("{prefix}-tool-{place}")
}
