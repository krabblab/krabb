//! Builds model requests and context, and validates the content and tool calls of replies.

use super::*;

pub(crate) fn context_request(
    call: u64,
    model: &str,
    messages: &[Message],
    tools: &[ToolSpec],
    workspace: Option<&Path>,
) -> Result<Request, Box<dyn std::error::Error + Send + Sync>> {
    Ok(Request::call(
        call,
        "generate",
        serde_json::to_value(ModelRequest {
            generation: None,
            model: model.into(),
            workspace: workspace.map(|path| path.to_string_lossy().into_owned()),
            messages: messages.to_vec(),
            stream: true,
            tools: tools.to_vec(),
        })?,
    ))
}

pub(crate) fn model_request(
    call: u64,
    model: &str,
    messages: &[Message],
    tools: &[ToolSpec],
    workspace: Option<&Path>,
    protocol: Protocol,
) -> Result<Request, Box<dyn std::error::Error + Send + Sync>> {
    let mut history = messages.to_vec();

    loop {
        let request_messages =
            if supports_tool_calls(protocol) { history.clone() } else { legacy_messages(&history) };

        let request = context_request(call, model, &request_messages, tools, workspace)?;

        if serde_json::to_vec(&request)?.len().saturating_add(1) <= krabb_core::jsonl::MAX {
            return Ok(request);
        }

        let required = history
            .iter()
            .rposition(|message| message.role == Role::User)
            .or_else(|| history.iter().rposition(|message| message.role != Role::System));

        if !state::remove_oldest_message_group(&mut history, required) {
            return Err("Model context exceeds the protocol frame limit.".into());
        }
    }
}

pub(crate) fn supports_tool_calls(protocol: Protocol) -> bool {
    protocol.major == Protocol::CURRENT.major && protocol.minor >= TOOL_CALL_PROTOCOL_MINOR
}

pub(crate) fn legacy_messages(messages: &[Message]) -> Vec<Message> {
    messages
        .iter()
        .map(|message| Message {
            id: message.id.clone(),
            session: message.session.clone(),
            role: message.role.clone(),
            sender: message.sender.clone(),
            content: message
                .content
                .iter()
                .map(|content| match content {
                    Content::ToolCall { name, args, .. } => {
                        Content::Text { text: format!("[Tool call {name}]: {args}") }
                    }

                    content => content.clone(),
                })
                .collect(),
        })
        .collect()
}

pub(crate) fn assistant(reply: &ModelReply) -> String {
    let mut text = reply.text.clone();

    for event in &reply.events {
        match event {
            Event::Text { text: delta } | Event::Done { text: delta } => {
                let remaining = TEXT_LIMIT.saturating_sub(text.len());

                if remaining > 0 {
                    text.push_str(&clip(delta.clone(), remaining));
                }
            }

            Event::Tool { .. } | Event::Context { .. } => {}

            Event::Error { .. } => {}
        }
    }

    text
}

pub(crate) fn model_content(reply: &ModelReply) -> Result<Vec<Content>, &'static str> {
    for event in &reply.events {
        if let Event::Context { state } = event
            && !state.valid()
        {
            return Err("Invalid model continuation.");
        }

        if let Event::Tool { name, args, id, thought_signature } = event {
            validate_tool_args(args)?;
            validate_tool_metadata(name, id.as_deref(), thought_signature.as_deref())?;
        }
    }

    let mut content = Vec::new();

    let text = assistant(reply);

    if !text.is_empty() {
        content.push(Content::Text { text });
    }

    content.extend(reply.events.iter().filter_map(|event| {
        if let Event::Context { state } = event {
            return Some(Content::Context { state: state.clone() });
        }

        let Event::Tool { name, args, id, thought_signature } = event else {
            return None;
        };

        Some(Content::ToolCall {
            name: name.clone(),
            args: args.clone(),
            id: id.clone(),
            thought_signature: thought_signature.clone(),
        })
    }));

    if serde_json::to_vec(&content).is_ok_and(|value| value.len() <= TOOL_CONTENT_LIMIT) {
        Ok(content)
    } else {
        Err("Tool content exceeds the size limit.")
    }
}

pub(crate) fn validate_tool_args(args: &serde_json::Value) -> Result<(), &'static str> {
    if serde_json::to_vec(args).is_ok_and(|value| value.len() <= TOOL_ARGS_LIMIT) {
        Ok(())
    } else {
        Err("Tool arguments exceed the size limit.")
    }
}

pub(crate) fn validate_tool_metadata(
    name: &str,
    id: Option<&str>,
    thought_signature: Option<&str>,
) -> Result<(), &'static str> {
    if name.len() <= META_LIMIT
        && id.is_none_or(|value| value.len() <= META_LIMIT)
        && thought_signature.is_none_or(|value| value.len() <= META_LIMIT)
    {
        Ok(())
    } else {
        Err("Tool metadata exceeds the size limit.")
    }
}

pub(crate) fn stream_event(note: Request) -> Option<Event> {
    let Request::Note { method, params, .. } = note else {
        return None;
    };

    if method != "event" {
        return None;
    }

    params
        .get("event")
        .cloned()
        .or(Some(params))
        .and_then(|value| serde_json::from_value(value).ok())
}
