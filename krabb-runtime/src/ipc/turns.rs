//! Streams a client's turn: the model answer, its events, and a detached reply.

use super::*;

pub(super) async fn session_answer(
    request: &IpcRequest,
    state: &State,
    output: &mut tokio::net::tcp::OwnedWriteHalf,
) -> io::Result<()> {
    let Some(id) = request.params["id"].as_str() else {
        return write_frame(
            output,
            IpcResponse::fail(request.id, -32602, "session.answer.id is required."),
        )
        .await;
    };

    let client_id = match requester(request, state, "session.answer") {
        Ok(client) => client,

        Err(message) => {
            return write_frame(output, IpcResponse::fail(request.id, -32602, message)).await;
        }
    };

    let source = crate::sharing::Principal::Client(client_id.into());

    let live = match state.client(client_id) {
        Ok(live) => live,

        Err(error) => {
            let message = crate::diagnostic(crate::sentence(error.to_string()));
            return write_frame(output, IpcResponse::fail(request.id, -32000, message)).await;
        }
    };

    let Some(plugin_id) = request.params["plugin"].as_str() else {
        return write_frame(
            output,
            IpcResponse::fail(request.id, -32602, "session.answer.plugin is required."),
        )
        .await;
    };

    match requests::replay(request, state, id, client_id, plugin_id) {
        Ok(Some(saved)) => return write_frame(output, IpcResponse::ok(request.id, saved)).await,

        Ok(None) => {}

        Err(error) => {
            return write_frame(output, IpcResponse::fail(request.id, -32602, error.to_string()))
                .await;
        }
    }

    let Some(provider) = state.plugins.get(plugin_id).await else {
        return write_frame(output, IpcResponse::fail(request.id, -32004, MODEL_NOT_RUNNING)).await;
    };

    if !provider.supports(Capability::Model) {
        return write_frame(
            output,
            IpcResponse::fail(
                request.id,
                -32602,
                "The selected plugin is not an intelligence provider.",
            ),
        )
        .await;
    }

    let snapshot = (|| {
        let mut sessions =
            state.sessions.lock().map_err(|error| (-32000, lock(error).to_string()))?;

        let session =
            sessions.sessions.get_mut(id).ok_or((-32004, "Session was not found.".to_owned()))?;

        if !session.has_live_tui_reservation() || session.reservation_active {
            return Err((-32000, "Session is not reserved for a turn.".to_owned()));
        }

        if !session.conversation().next_back().is_some_and(|message| {
            message.role == Role::User
                && message.sender.as_deref() == Some(client_id)
                && request
                    .params
                    .get("request")
                    .is_none_or(|identity| identity.as_str() == Some(message.id.as_str()))
        }) {
            return Err((-32602, "The client turn has no saved user message.".to_owned()));
        }

        let owner = session
            .reservation_owner
            .clone()
            .ok_or((-32000, "Session reservation owner is unavailable.".to_owned()))?;

        session.reservation_active = true;

        Ok((session.model.clone(), session.workspace.clone(), owner))
    })();

    let (model, workspace, owner) = match snapshot {
        Ok(snapshot) => snapshot,

        Err((code, message)) => {
            return write_frame(output, IpcResponse::fail(request.id, code, message)).await;
        }
    };

    let reservation = Reservation {
        sessions: &state.sessions,
        id,
        owner,
        wake: &state.plugins.tasks.wake,
        release: true,
    };

    let policy = state.config.clients.get(client_id).cloned().unwrap_or_default();

    let prepared = (|| -> io::Result<_> {
        let workspace = attach::workspace(state, id, policy.worktree, workspace)?;

        let mut sessions = state.sessions.lock().map_err(lock)?;
        sessions.client(id, client_id)?;
        sessions.storage(id, workspace.as_deref(), policy.worktree)?;

        Ok((workspace, model_context(&sessions.sessions[id])))
    })();

    let (workspace, messages) = match prepared {
        Ok(prepared) => prepared,

        Err(error) => {
            let message = crate::diagnostic(crate::sentence(error.to_string()));
            return write_frame(output, IpcResponse::fail(request.id, -32000, message)).await;
        }
    };

    let (notices, mut receiver) = tokio::sync::mpsc::channel(32);

    let deadline = tokio::time::Instant::now() + state.config.inference.envelope();

    if request.params[krabb_core::execution::ENVELOPE] == true {
        let budget = krabb_core::execution::Envelope {
            total_millis: state.config.inference.envelope().as_millis() as u64,
        };

        if let Err(error) = budget.validate() {
            let message = crate::diagnostic(crate::sentence(error.to_string()));

            return write_frame(output, IpcResponse::fail(request.id, -32000, message)).await;
        }

        write_frame(
            output,
            IpcResponse::ok(
                request.id,
                json!({
                    "event": krabb_core::execution::ENVELOPE,
                    "budget": budget,
                }),
            ),
        )
        .await?;
    }

    let mut messages = crate::turn_messages(id, &state.config, &state.home, messages);

    let reach = {
        let store = state.sessions.lock().map_err(lock)?;

        crate::access::turn(&state.config, source.clone(), client_id, store.sessions.get(id))
            .reach()
    };

    if !policy.worktree {
        crate::context::append(
            &mut messages,
            &*state.sessions.lock().map_err(lock)?,
            id,
            &crate::sharing::sources(&state.config, &source, crate::sharing::Data::Context, reach),
            reach,
            &state.config,
        );
    }

    let mut call_id = request.id;
    let memory_scope = crate::origin::scope(&source, id, id, None);

    crate::append_conversation_memory(
        &state.plugins,
        &mut messages,
        &memory_scope,
        &source,
        reach,
        if policy.worktree { workspace.as_deref() } else { None },
        &mut call_id,
    )
    .await;

    let cancel = crate::cancellation(&state.cancels, id);

    let media_root = match &workspace {
        Some(workspace) => match crate::worktree::media(workspace, client_id) {
            Ok(root) => root,

            Err(error) => {
                let message = crate::diagnostic(crate::sentence(error.to_string()));
                return write_frame(output, IpcResponse::fail(request.id, -32000, message)).await;
            }
        },

        None => crate::media_root_at(&state.home),
    };

    // From here the turn may run tools, so a crash must never put its message back in the queue.
    if let Err(error) =
        state.sessions.lock().map_err(lock).and_then(|mut store| store.begin_turn(id))
    {
        let message = crate::diagnostic(crate::sentence(error.to_string()));
        return write_frame(output, IpcResponse::fail(request.id, -32000, message)).await;
    }

    let mut failed_tool = None;

    let answer = crate::answer(
        &provider,
        &state.plugins,
        &model,
        messages,
        id,
        client_id,
        id,
        None,
        &state.sessions,
        workspace.as_deref().or(Some(state.root.as_path())),
        &media_root,
        live.tools.load(Ordering::Acquire),
        !policy.worktree,
        !policy.worktree && live.shell.load(Ordering::Acquire),
        crate::sharing::approval(&state.config, &source, state.config.approval_mode()),
        Arc::clone(&state.pending),
        &cancel,
        &state.stop,
        deadline,
        &mut call_id,
        &mut failed_tool,
        None,
        notices,
        None,
        None,
        None,
    );

    // A stalled or disconnected client stops receiving frames, since a failed write may have
    // left one partial, but its turn still finishes and saves the answer, as a chat's would;
    // only an explicit cancellation stops it.
    let mut stalled = false;

    let result = async {
        tokio::pin!(answer);
        let result = loop {
            tokio::select! {
                result = &mut answer => break result,

                notice = receiver.recv() => {
                    let Some(notice) = notice else { continue };

                    if stalled {
                        continue;
                    }

                    if let Err(error) = write_stream_notice(output, request.id, notice).await {
                        detached(id, &error);
                        stalled = true;
                    }
                }
            }
        };

        while let Some(notice) = receiver.recv().await {
            if stalled {
                continue;
            }

            if let Err(error) = write_stream_notice(output, request.id, notice).await {
                detached(id, &error);
                stalled = true;
            }
        }

        Ok::<_, io::Error>(result)
    }
    .await;

    let persist_result = if let Ok(Ok(reply)) = &result {
        persist_client_answer(
            state,
            id,
            client_id,
            request.id,
            &reply.text,
            reply.foreground.as_ref().map(|foreground| foreground.run.id.as_str()),
        )
    } else {
        Ok(())
    };

    let status_result = match state.sessions.lock() {
        Ok(mut sessions) => {
            let _ = sessions.set_status(id, "idle");
            Ok(())
        }

        Err(error) => Err(lock(error).to_string()),
    };

    let _ = crate::acknowledge(&state.cancels, id);
    let result = result?;

    drop(reservation);

    if stalled {
        if let Err(error) = &persist_result {
            warn!(session = id, error = %crate::diagnostic(crate::sentence(error.to_string())),
                "A stalled client's answer could not be saved.");
        }

        return Ok(());
    }

    if let Err(error) = persist_result {
        drop(result);
        return write_frame(output, IpcResponse::fail(request.id, -32000, error.to_string())).await;
    }

    if let Err(message) = status_result {
        drop(result);
        return write_frame(output, IpcResponse::fail(request.id, -32000, message)).await;
    }

    let restart = matches!(&result, Ok(reply) if reply.restart);

    let response = match result {
        Ok(reply) => IpcResponse::ok(request.id, json!({"done": true, "text": reply.text})),

        Err(error) if error.is::<crate::tasks::Failure>() => {
            let failure = error.downcast_ref::<crate::tasks::Failure>().unwrap();
            let published = state.sessions.lock().map_err(lock).and_then(|mut sessions| {
                // A full table may already have given this reply's place away.
                if sessions.tasks.contains_key(&failure.id) {
                    sessions.publish_task_notice(&failure.id)?;
                }

                Ok(sessions.tasks.get(&failure.id).map(|task| task.last_notice.clone()))
            });

            match published {
                // The reason stays out of `text`, since clients that follow the conversation
                // already show the saved notice and would show it twice.
                Ok(reason) => IpcResponse::ok(
                    request.id,
                    json!({"done":true, "text":"", "task":{"id":failure.id,
                        "state":failure.state, "reason":reason.unwrap_or_default()}}),
                ),

                Err(error) => IpcResponse::fail(
                    request.id,
                    -32000,
                    crate::diagnostic(crate::sentence(error.to_string())),
                ),
            }
        }

        Err(error) => {
            warn!(error = %crate::diagnostic(crate::sentence(error.to_string())),
                "Model turn failed.");

            IpcResponse::fail(request.id, -32000, crate::failure::reply(error.as_ref(), false))
        }
    };

    let written = write_frame(output, response).await;

    if restart && written.is_ok() {
        crate::settings::restart();
    }

    written
}

pub(super) fn detached(session: &str, error: &io::Error) {
    if !is_client_disconnect(error.kind()) && error.kind() != io::ErrorKind::TimedOut {
        warn!(session, error = %crate::diagnostic(crate::sentence(error.to_string())),
            "A client stopped receiving its turn, which continues.");
    }
}
