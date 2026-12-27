//! Terminal access and host control requests, streamed or not.

use super::*;

pub(super) fn terminal(mode: &str) -> krabb_core::Result<std::fs::File> {
    let path = match (cfg!(windows), mode) {
        (true, "r") => "CONIN$",
        (true, _) => "CONOUT$",
        (false, _) => "/dev/tty",
    };

    let mut options = std::fs::OpenOptions::new();

    if mode == "r" {
        options.read(true);
    } else {
        options.write(true);
    }

    options.open(path).map_err(krabb_core::Error::from)
}

pub(super) async fn control(
    home: &str,
    method: &str,
    params: Value,
) -> std::result::Result<Value, ControlError> {
    control_with_stream(home, method, params, None).await
}

pub(super) async fn control_with_stream(
    home: &str,
    method: &str,
    params: Value,
    events: Option<mpsc::UnboundedSender<EngineEvent>>,
) -> std::result::Result<Value, ControlError> {
    control_as(home, method, params, events, false).await
}

/// Sends one control request, streaming a turn's events to EVENTS. An UNATTENDED turn denies
/// each approval it is asked for, because no person sees it.
pub(super) async fn control_as(
    home: &str,
    method: &str,
    mut params: Value,
    events: Option<mpsc::UnboundedSender<EngineEvent>>,
    unattended: bool,
) -> std::result::Result<Value, ControlError> {
    let token = tokio::fs::read_to_string(daemon_file(home, "ipc.token"))
        .await
        .map_err(unavailable_before_delivery)?;

    let port = tokio::fs::read_to_string(daemon_file(home, "ipc.port"))
        .await
        .map_err(unavailable_before_delivery)?
        .trim()
        .parse::<u16>()
        .map_err(|error| {
            krabb_core::Error::Denied(format!("The daemon port is invalid: {error}."))
        })?;

    let streaming_turn = matches!(method, "session.answer" | "session.command");
    let asks = matches!(method, "session.compact" | "command.run");
    let negotiate = asks || method == "session.answer";

    if negotiate && let Some(params) = params.as_object_mut() {
        params.insert(krabb_core::execution::ENVELOPE.into(), Value::Bool(true));
    }

    let wait = if streaming_turn {
        STREAMING_TURN_TIMEOUT
    } else if asks {
        COMPACTION_TIMEOUT
    } else {
        CONTROL_TIMEOUT
    };

    let mut deadline = transport::Deadline::new(wait);

    let exchange = async {
        let stream = timeout(CONTROL_TIMEOUT, TcpStream::connect(("127.0.0.1", port)))
            .await
            .map_err(|_| ControlError::Unavailable(transport::expired()))?
            .map_err(|error| ControlError::Unavailable(error.into()))?;

        let (input, output) = stream.into_split();
        let mut input = BufReader::new(input);
        let mut output = output;
        timeout(
            CONTROL_TIMEOUT,
            jsonl::write(&mut output, &IpcRequest::call(1, token.trim(), method, params)),
        )
        .await
        .map_err(|_| ControlError::Failed(transport::expired()))?
        .map_err(|error| ControlError::Failed(krabb_core::Error::Denied(error.to_string())))?;

        let system_output = method == "session.command";
        let mut streamed = String::new();
        let mut echo = Echo::default();
        let mut denied = 0;

        loop {
            deadline.check().map_err(ControlError::Failed)?;

            let response: IpcResponse =
                tokio::time::timeout_at(deadline.expires(), jsonl::read(&mut input, jsonl::MAX))
                    .await
                    .map_err(|_| ControlError::Failed(transport::expired()))?
                    .map_err(ControlError::Failed)?
                    .ok_or_else(|| {
                        ControlError::Failed(krabb_core::Error::Denied(
                            "The daemon closed the IPC connection.".into(),
                        ))
                    })?;

            deadline.check().map_err(ControlError::Failed)?;

            if !response.valid() || response.id != 1 {
                return Err(ControlError::Failed(krabb_core::Error::Denied(
                    "The daemon returned an invalid response.".into(),
                )));
            }

            if let Some(error) = response.error {
                return Err(ControlError::Failed(krabb_core::Error::Denied(error.message)));
            }

            let Some(value) = response.result else {
                return Err(ControlError::Failed(krabb_core::Error::Denied(
                    "The daemon returned an empty response.".into(),
                )));
            };

            if negotiate && value["event"] == krabb_core::execution::ENVELOPE {
                deadline.accept(&value["budget"]).map_err(ControlError::Failed)?;
                continue;
            }

            if streaming_turn {
                if value["event"] == "approval" {
                    let id = value["id"].as_str().unwrap_or("unknown");
                    let text = value["text"].as_str().unwrap_or("a tool action");
                    let tool = value["tool"].as_str().unwrap_or("tool");
                    let arguments = value["arguments"].as_str().unwrap_or("{}");
                    let command = value["command"].as_str();

                    if unattended {
                        let params = serde_json::json!({"id": id, "approved": false});

                        let _ = Box::pin(control(home, "approval.resolve", params)).await;
                        denied += 1;
                        continue;
                    }

                    if let Some(events) = &events {
                        // What runs, never the sentence the model wrote about it.
                        let summary = command.map_or_else(
                            || format!("{} {}", single_line(tool), single_line(arguments)),
                            single_line,
                        );

                        let notice = format_approval_notice(id, tool, arguments, command, text);

                        let life =
                            value["seconds"].as_u64().map_or(APPROVAL_LIFE, Duration::from_secs);

                        let _ = events.send(EngineEvent::Approval {
                            id: id.into(),
                            summary,
                            notice,
                            life,
                        });
                    }

                    continue;
                }

                if value["event"] == "tool" {
                    // The daemon keeps no text from tool steps, so the client drops it too.
                    if !streamed.is_empty()
                        && let Some(events) = &events
                    {
                        let _ = events.send(EngineEvent::DraftDiscarded);
                    }

                    streamed.clear();
                    echo.step(value["name"] == ROUTING);
                    continue;
                }

                if value["event"] == "system" {
                    if let (Some(events), Some(text)) = (&events, value["text"].as_str()) {
                        let notice = if value["progress"] == true {
                            echo.progress.push(text.to_owned());
                            EngineEvent::Progress(text.to_owned())
                        } else if value["status"] == true {
                            EngineEvent::Status(text.to_owned())
                        } else if system_output {
                            EngineEvent::SystemText(text.to_owned())
                        } else {
                            // A notice during a reply is the host's own line, never reply text.
                            EngineEvent::ControlNotice(text.to_owned())
                        };

                        let _ = events.send(notice);
                    }

                    continue;
                }

                if value["event"] == "text" {
                    if let Some(text) = value["text"].as_str() {
                        let text = if system_output { text.to_owned() } else { echo.shown(text) };

                        let text = text.as_str();

                        streamed.push_str(text);

                        if !text.is_empty()
                            && let Some(events) = &events
                        {
                            let event = if system_output {
                                EngineEvent::SystemText(text.to_owned())
                            } else {
                                EngineEvent::AssistantText(text.to_owned())
                            };

                            let _ = events.send(event);
                        }
                    }

                    continue;
                }

                if value["replayed"] == true && value["done"] != true {
                    return Ok(value);
                }

                if value["done"] == true {
                    let tail = if system_output { String::new() } else { echo.finish() };

                    if !tail.is_empty() {
                        streamed.push_str(&tail);

                        if let Some(events) = &events {
                            let _ = events.send(EngineEvent::AssistantText(tail));
                        }
                    }

                    let final_text = value["text"].as_str().unwrap_or(&streamed);

                    if let Some(events) = &events {
                        let mut suffix = final_reply_suffix(&streamed, final_text);

                        // Streamed text the reply does not continue was a draft. The reply takes
                        // its place at once, since typing out what was already read again looks
                        // like the whole answer is being redone.
                        if !system_output
                            && !streamed.is_empty()
                            && krabb_core::types::continuation(&streamed, final_text).is_none()
                        {
                            let _ = events.send(EngineEvent::DraftReplaced(final_text.to_owned()));
                            suffix.clear();
                        }

                        if !suffix.is_empty() {
                            let event = if system_output {
                                EngineEvent::SystemText(suffix)
                            } else {
                                EngineEvent::AssistantText(suffix)
                            };

                            let _ = events.send(event);
                        }

                        return Ok(serde_json::json!({"text": ""}));
                    }

                    let mut reply =
                        serde_json::json!({"text": unattended_reply(final_text, denied)});

                    // A turn that stopped names its task, which tells a refusal from an answer.
                    if value["task"].is_object() {
                        reply["task"] = value["task"].clone();
                    }

                    return Ok(reply);
                }

                continue;
            }

            return Ok(value);
        }
    };

    exchange.await
}

pub(super) fn daemon_streaming_control(
    home: String,
    method: String,
    params: Value,
    events: mpsc::UnboundedSender<EngineEvent>,
) -> Pin<Box<dyn Future<Output = krabb_core::Result<Value>> + Send>> {
    Box::pin(async move {
        control_with_stream(&home, &method, params, Some(events))
            .await
            .map_err(ControlError::into_core)
    })
}

pub(super) async fn delivery_action<C, F>(home: &str, method: &str, id: &str, host: C) -> String
where
    C: Fn(String, String, Value) -> F + Copy,
    F: Future<Output = krabb_core::Result<Value>>,
{
    let id = id.trim();

    if id.is_empty()
        || !id.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
        })
    {
        return "Delivery ID is invalid.".into();
    }

    match host(home.into(), method.into(), serde_json::json!({"id": id, "yes": true})).await {
        Ok(value) => format!("Delivery {}.", value["status"].as_str().unwrap_or("updated")),
        Err(error) => format!("{}.", sentence(error.to_string())),
    }
}
