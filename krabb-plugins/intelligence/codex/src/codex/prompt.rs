//! Builds the Codex developer instructions, dynamic tools, and prompt input.

use super::*;

const AUTHORITY: &str = "Codex's own sandbox and shell settings do not limit Krabb's tools; \
                         Krabb's permission summary in these instructions is authoritative \
                         about which Krabb tools are available.";

pub(super) fn summarized(messages: &[Message]) -> bool {
    messages.iter().any(|message| {
        message.role == Role::System && message.id == krabb_core::context::PERMISSIONS
    })
}

pub(super) fn developer_instructions(
    tool_guidance: &str,
    instructions: &str,
    summary: bool,
) -> String {
    if summary {
        format!("{AUTHORITY}\n\n{tool_guidance}\n\n{instructions}")
    } else {
        format!("{tool_guidance}\n\n{instructions}")
    }
}

pub(super) fn tool_guidance(tools: &[ToolSpec]) -> String {
    if tools.is_empty() {
        return "Workspace tools are unavailable. Say so for workspace tasks; don't claim access or tool failures, and don't suggest Codex's shell instead.".into();
    }

    let names = tools.iter().map(|tool| tool.name.as_str()).collect::<Vec<_>>().join(", ");

    format!(
        "Available Krabb tools: {names}. Use workspace-relative paths inside the active workspace. Use relevant tools for workspace tasks; say a tool is unavailable only after an error. Make one mutating call at a time and wait for its result. Report failures; don't retry unchanged. Never claim success without confirmation or repeat confirmed work through another tool. Don't suggest Codex's shell as a substitute."
    )
}

pub(super) fn dynamic_tools(tools: &[ToolSpec]) -> krabb_core::Result<Vec<Value>> {
    let mut names = std::collections::BTreeSet::new();

    tools
        .iter()
        .map(|tool| {
            if tool.name.trim().is_empty() || !names.insert(tool.name.as_str()) {
                return Err(denied("Krabb supplied invalid or duplicate tool names."));
            }

            Ok(json!({
                "type": "function",
                "name": tool.name,
                "description": tool.description.as_deref().unwrap_or(""),
                "inputSchema": tool.schema
            }))
        })
        .collect()
}

pub(super) fn prompt(messages: &[Message]) -> krabb_core::Result<Vec<Value>> {
    let mut output = Vec::new();

    for message in messages {
        if message.role == Role::System {
            continue;
        }

        let tag = match message.role {
            Role::System => continue,
            Role::User => "\n<User>\n",
            Role::Assistant => "\n<Assistant>\n",
            Role::Tool => "\n<Tool Result>\n",
        };

        output.push(json!({"type": "text", "text": tag}));

        for content in &message.content {
            match content {
                Content::Context { .. } => {}

                Content::Text { text } => {
                    output.push(json!({"type": "text", "text": format!("{text}\n")}));
                }

                Content::Image { uri, alt } => {
                    let url = codex_image_url(uri)?;

                    output.push(json!({"type": "image", "url": url}));

                    if let Some(alt) = alt {
                        output.push(json!({"type": "text", "text": alt}));
                    }
                }

                Content::File { name, .. } => output.push(json!({
                    "type": "text",
                    "text": format!("[File attachment: {name}]\n")
                })),

                Content::Audio { .. } => output.push(json!({
                    "type": "text",
                    "text": "[Audio attachment omitted.]\n"
                })),

                Content::ToolCall { .. } => output.push(json!({
                    "type": "text",
                    "text": format!("{}\n", content.render())
                })),
            }
        }
    }

    if output.is_empty() {
        return Err(denied("Codex input is empty."));
    }

    if serde_json::to_vec(&output)
        .map_err(|_| denied("Codex input could not be serialized."))?
        .len()
        > jsonl::MAX
    {
        return Err(denied("Codex input exceeded the request limit."));
    }

    Ok(output)
}

pub(super) fn codex_image_url(uri: &str) -> krabb_core::Result<&str> {
    let Some((mime, encoded)) =
        uri.strip_prefix("data:").and_then(|value| value.split_once(";base64,"))
    else {
        return Err(denied("Codex requires images as inline data URLs."));
    };

    if !matches!(mime, "image/png" | "image/jpeg" | "image/gif" | "image/webp")
        || encoded.is_empty()
        || !encoded
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'='))
    {
        return Err(denied("Codex received an invalid image data URL."));
    }

    Ok(uri)
}

pub(super) fn instructions(messages: &[Message]) -> krabb_core::Result<String> {
    let mut output = String::new();

    for message in messages.iter().filter(|message| message.role == Role::System) {
        for content in &message.content {
            if let Content::Text { text } = content {
                if text.len() > BODY.saturating_sub(output.len()) {
                    return Err(denied("Codex instructions exceeded the request limit."));
                }

                output.push_str(text);
                output.push('\n');
            }
        }
    }

    Ok(output)
}
