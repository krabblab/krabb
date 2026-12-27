//! Compacts session history into a summary and generates model replies for it.

use super::*;

pub(super) async fn session_compact(
    request: &IpcRequest,
    state: &State,
    output: &mut tokio::net::tcp::OwnedWriteHalf,
) -> io::Result<()> {
    let Some(id) = request.params["id"].as_str() else {
        return write_frame(
            output,
            IpcResponse::fail(request.id, -32602, "session.compact.id is required."),
        )
        .await;
    };

    let Some(plugin_id) = request.params["plugin"].as_str() else {
        return write_frame(
            output,
            IpcResponse::fail(request.id, -32602, "session.compact.plugin is required."),
        )
        .await;
    };

    let Some(owner) = request.params["owner"].as_str() else {
        return write_frame(
            output,
            IpcResponse::fail(request.id, -32602, "session.compact.owner is required."),
        )
        .await;
    };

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

    let _reservation = match Reservation::acquire(state, id, owner) {
        Ok(reservation) => reservation,

        Err(error) => {
            return write_frame(output, IpcResponse::fail(request.id, -32000, error.to_string()))
                .await;
        }
    };

    let deadline = tokio::time::Instant::now() + state.config.limits.turn(crate::TURN_LIMIT);

    let response = match compact_reserved(state, id, owner, &provider, request.id, false, deadline)
        .await
    {
        Ok(CompactOutcome::Compacted(result)) => IpcResponse::ok(
            request.id,
            json!({
                "compacted": true,
                "removed": result.removed,
                "retained": result.messages.len(),
            }),
        ),

        Ok(CompactOutcome::AlreadyCompacted) => {
            IpcResponse::ok(request.id, json!({"compacted": false, "reason": "already_compacted"}))
        }

        Ok(CompactOutcome::InsufficientHistory) => IpcResponse::ok(
            request.id,
            json!({"compacted": false, "reason": "insufficient_history"}),
        ),
        Err(error) => IpcResponse::fail(request.id, -32000, crate::sentence(error.to_string())),
    };

    let _ = crate::acknowledge(&state.cancels, id);

    write_frame(output, response).await
}

pub(super) struct CompactResult {
    pub(super) messages: Vec<Message>,
    pub(super) removed: usize,
}

pub(super) enum CompactOutcome {
    Compacted(CompactResult),
    AlreadyCompacted,
    InsufficientHistory,
}

pub(super) async fn compact_reserved(
    state: &State,
    id: &str,
    owner: &str,
    provider: &crate::Live,
    request_id: u64,
    automatic: bool,
    deadline: tokio::time::Instant,
) -> io::Result<CompactOutcome> {
    let (model, transcript, messages, workspace, compacted_through) = {
        let sessions = state.sessions.lock().map_err(lock)?;
        let session = sessions
            .sessions
            .get(id)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Session was not found."))?;

        if session.inflight.is_some()
            || session.status != "working"
            || session.reservation_owner.as_deref() != Some(owner)
        {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "Session reservation is unavailable.",
            ));
        }

        (
            session.model.clone(),
            session.messages.clone(),
            model_context(session),
            session.workspace.clone(),
            session.compacted_through.clone(),
        )
    };

    if compacted_through.as_deref() == transcript.last().map(|message| message.id.as_str())
        && compacted_through.is_some()
    {
        return Ok(CompactOutcome::AlreadyCompacted);
    }

    if last_interaction_was_compaction(&transcript) {
        return Ok(CompactOutcome::AlreadyCompacted);
    }

    let history_bytes = messages
        .iter()
        .flat_map(|message| &message.content)
        .map(|content| content.render().len())
        .sum::<usize>();

    if automatic && history_bytes < AUTO_COMPACT_HISTORY_BYTES {
        return Ok(CompactOutcome::InsufficientHistory);
    }

    let Some(boundary) = compaction_boundary(&messages) else {
        return Ok(CompactOutcome::InsufficientHistory);
    };

    let older = &messages[..boundary];
    let recent = &messages[boundary..];

    let cleanup = crate::process::Cleanup::default();
    let cancel = crate::cancellation(&state.cancels, id);

    let summary = tokio::select! {
        _ = cancel.cancelled() => Err(io::Error::other("Compaction was cancelled.")),
        _ = state.stop.notified() => Err(io::Error::other("Compaction was interrupted.")),

        result = tokio::time::timeout_at(
            deadline,
            summarize(
                provider,
                &model,
                workspace.as_deref(),
                older,
                request_id,
                &cleanup,
                (&state.config.limits, state.config.inference.task_millis()),
                (&state.plugins.inference, state.config.inference.day_tokens),
            ),
        ) => result
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "Compaction timed out."))
            .and_then(|result| result),
    };

    cleanup.finish().await.map_err(io::Error::other)?;

    let summary = summary?;

    let compacted = summarized(format!("tui-compact-{request_id}"), id, &summary, recent);

    let mut sessions = state.sessions.lock().map_err(lock)?;

    sessions.set_compacted_context_reserved(id, owner, compacted.clone())?;

    Ok(CompactOutcome::Compacted(CompactResult { messages: compacted, removed: older.len() }))
}

/// The model context after compaction: one summary message followed by the recent turns.
pub(crate) fn summarized(
    message: String,
    session: &str,
    summary: &str,
    recent: &[Message],
) -> Vec<Message> {
    let mut compacted = Vec::with_capacity(recent.len() + 1);

    compacted.push(Message {
        id: message,
        session: session.to_owned(),
        role: Role::Assistant,
        sender: Some(crate::compaction::SUMMARY.into()),
        content: vec![Content::Text { text: format!("Earlier conversation summary:\n{summary}") }],
    });

    compacted.extend_from_slice(recent);
    compacted
}

pub(super) fn model_context(session: &crate::state::Session) -> Vec<Message> {
    session.context()
}

pub(super) fn last_interaction_was_compaction(messages: &[Message]) -> bool {
    let Some(last) = messages.last() else {
        return false;
    };

    last.role == Role::Assistant
        && last.content.iter().any(|content| {
            matches!(content, Content::Text { text } if text.starts_with("Compacted ") || text.starts_with("This conversation was just compacted;"))
        })
}

pub(crate) fn compaction_boundary(messages: &[Message]) -> Option<usize> {
    let users = messages
        .iter()
        .enumerate()
        .filter(|(_, message)| message.role == Role::User)
        .map(|(index, _)| index)
        .collect::<Vec<_>>();

    (users.len() > COMPACT_RETAIN_TURNS).then(|| users[users.len() - COMPACT_RETAIN_TURNS])
}

/// How long one host request to a provider may take: the turn limit, or CEILING when shorter.
fn request_limit(limits: &crate::limits::Config, ceiling: Option<u64>) -> Duration {
    let turn = limits.turn(crate::TURN_LIMIT);

    ceiling.map_or(turn, |millis| turn.min(Duration::from_millis(millis)))
}

/// Summarizes MESSAGES for compaction, without streaming or tools.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn summarize(
    provider: &crate::Live,
    model: &str,
    workspace: Option<&str>,
    messages: &[Message],
    request_id: u64,
    cleanup: &crate::process::Cleanup,
    (limits, ceiling): (&crate::limits::Config, Option<u64>),
    tokens: (&crate::inference::History, Option<u64>),
) -> io::Result<String> {
    let limit = request_limit(limits, ceiling);
    let (account, cap) = tokens;
    let estimate = krabb_core::context::estimate(messages, &[]);
    let reserved = account.reserve(cap, estimate).map_err(io::Error::other)?;

    let summary = cleanup
        .compact(
            Arc::clone(&provider.process),
            &provider.turns,
            &ModelRequest {
                generation: None,
                model: model.to_owned(),
                workspace: workspace.map(str::to_owned),
                messages: messages.to_vec(),
                stream: false,
                tools: Vec::new(),
            },
            request_id,
            tokio::time::Instant::now() + limit,
        )
        .await
        .map_err(io::Error::other)?;

    account.settle(&reserved, estimate.saturating_add(krabb_core::context::text_tokens(&summary)));

    Ok(summary)
}

/// Asks PROVIDER for one reply to MESSAGES without tools, for host requests such as hatching
/// that need the model's own answer rather than a summary of it.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn generate(
    provider: &crate::Live,
    model: &str,
    messages: &[Message],
    request_id: u64,
    cleanup: &crate::process::Cleanup,
    (limits, ceiling): (&crate::limits::Config, Option<u64>),
    queue: Duration,
    calls: usize,
) -> io::Result<String> {
    let deadline = tokio::time::Instant::now() + request_limit(limits, ceiling);

    // A busy provider is waited for only as long as a chat turn would wait, so a caller that
    // already holds it, such as a turn asking through a tool, fails fast instead of hanging.
    let queued = deadline.min(tokio::time::Instant::now() + queue);

    let request = if provider.supports(Capability::Context) {
        crate::answer::context_request(request_id, model, messages, &[], None)
    } else {
        crate::answer::model_request(
            request_id,
            model,
            messages,
            &[],
            None,
            provider.hello.protocol,
        )
    }
    .map_err(io::Error::other)?;

    let admission = cleanup
        .admit(
            Arc::clone(&provider.process),
            &provider.turns,
            crate::turns::Class::Interactive,
            model,
            request_id,
            queued,
            deadline,
            calls,
        )
        .await
        .map_err(io::Error::other)?;

    // Hatching needs no web search, which compaction would otherwise turn on.
    let mut request = request;

    if admission.profile.search {
        crate::inference::forbid_search(&mut request, &admission.profile)
            .map_err(|error| io::Error::other(error.to_string()))?;
    }

    // The request offers no tools and no session to act on, so the host refuses whatever the
    // plugin asks of it.
    let response = cleanup
        .call_admitted(
            admission,
            request,
            deadline,
            |_| async { Ok(()) },
            |request| async move {
                Ok(krabb_core::types::Response::fail(
                    request.id().unwrap_or_default(),
                    -32601,
                    "This request accepts no host requests.",
                ))
            },
            None,
        )
        .await
        .map_err(io::Error::other)?;

    let value = response.result.ok_or_else(|| {
        let message =
            response.error.map_or_else(|| "Empty model response.".into(), |error| error.message);

        io::Error::other(message)
    })?;

    let reply = serde_json::from_value::<krabb_core::types::ModelReply>(value)?;

    Ok(reply.text)
}
