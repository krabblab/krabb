//! Assembles turn answers, commentary, tool replies, and streamed text.

use super::*;

/// Whether the owner chose to show images from tools as turn input.
pub(super) fn show_tool_images() -> bool {
    std::env::var("KRABB_CODEX_SHOW_TOOL_IMAGES").is_ok_and(|value| value.trim() == "true")
}

/// The images a successful tool RESPONSE carries that Codex accepts as turn input; others stay
/// in the tool result, where they were before.
pub(super) fn tool_images(response: &Response) -> Vec<String> {
    let Some(value) = response.result.as_ref().filter(|_| response.error.is_none()) else {
        return Vec::new();
    };

    value["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|content| {
            serde_json::from_value::<krabb_core::types::ToolContent>(content.clone()).ok()
        })
        .filter_map(|content| match content {
            krabb_core::types::ToolContent::Image { uri, .. } => {
                codex_image_url(&uri).ok().map(str::to_owned)
            }

            krabb_core::types::ToolContent::Text { .. } => None,
        })
        .collect()
}

/// The reply to a Codex tool call. STEERED images went out as turn input, so only a note stands
/// for them; any others stay in the result.
pub(super) fn tool_reply(
    id: Value,
    response: Response,
    steered: usize,
) -> krabb_core::Result<Value> {
    let success = response.error.is_none();

    let mut items = Vec::new();

    if let Some(error) = response.error {
        items.push(json!({"type": "inputText", "text": error.message}));
    } else {
        let value = response.result.unwrap_or(Value::Null);

        items
            .push(json!({"type": "inputText", "text": value["text"].as_str().unwrap_or_default()}));

        if steered > 0 {
            items.push(json!({
                "type": "inputText",
                "text": format!("The tool returned {steered} image(s), which follow as turn input.")
            }));
        }

        for content in value["content"].as_array().into_iter().flatten() {
            if content["kind"] != "image" {
                continue;
            }

            let image: krabb_core::types::ToolContent = serde_json::from_value(content.clone())?;

            // Steered images went out as turn input; ones Codex refuses there stay here.
            if let krabb_core::types::ToolContent::Image { uri, .. } = image
                && (steered == 0 || codex_image_url(&uri).is_err())
            {
                items.push(json!({"type": "inputImage", "imageUrl": uri}));
            }
        }
    }

    let mut reply = json!({"id": id, "result": {"success": success, "contentItems": items}});

    if serde_json::to_vec(&reply)?.len().saturating_add(1) > jsonl::MAX {
        reply["result"] = json!({
            "success": false,
            "contentItems": [{
                "type": "inputText",
                "text": "Tool output exceeded the Codex protocol limit."
            }]
        });
    }

    Ok(reply)
}

/// The answer text in TURN: its agent messages without commentary, the progress narration
/// newer models send before an answer.
pub(super) fn final_text(turn: &Value) -> Option<String> {
    messages(turn, false)
}

/// The agent messages in TURN, with or without COMMENTARY, joined as the stream joins them.
pub(super) fn messages(turn: &Value, commentary: bool) -> Option<String> {
    let messages = turn["items"]
        .as_array()?
        .iter()
        .filter(|item| item["type"] == "agentMessage")
        .filter(|item| commentary || item["phase"] != "commentary")
        .filter_map(|item| item["text"].as_str().filter(|text| !text.is_empty()))
        .collect::<Vec<_>>();

    (!messages.is_empty()).then(|| messages.join("\n\n"))
}

/// The id of the commentary agent message VALUE starts or completes in the active turn.
pub(super) fn commentary_item<'a>(value: &'a Value, thread: &str, turn: &str) -> Option<&'a str> {
    let params = &value["params"];
    let item = &params["item"];

    let announced = matches!(value["method"].as_str(), Some("item/started" | "item/completed"));

    (announced
        && params["threadId"] == thread
        && params["turnId"] == turn
        && item["type"] == "agentMessage"
        && item["phase"] == "commentary")
        .then(|| item["id"].as_str())
        .flatten()
}

/// Adds DELTA of message ITEM to PARTS, one part per message in the order they streamed.
/// The response limit already bounds PARTS, which never outgrow the streamed text.
pub(super) fn collect(item: Option<&str>, delta: &str, parts: &mut Vec<(Option<String>, String)>) {
    match parts.last_mut() {
        Some((last, text)) if last.as_deref() == item => text.push_str(delta),
        _ => parts.push((item.map(str::to_owned), delta.to_owned())),
    }
}

/// The streamed messages without COMMENTARY, whose phase may arrive only once a message
/// completes, joined as the stream joins them.
pub(super) fn answer(
    parts: &[(Option<String>, String)],
    commentary: &BTreeSet<String>,
) -> Option<String> {
    let kept = parts
        .iter()
        .filter(|(item, _)| !item.as_ref().is_some_and(|item| commentary.contains(item)))
        .map(|(_, text)| text.as_str())
        .collect::<Vec<_>>();

    (!kept.is_empty()).then(|| kept.join("\n\n"))
}

pub(super) fn tool_denial(
    request: &Value,
    thread: &str,
    turn: &str,
    allowed: &BTreeSet<String>,
) -> Option<&'static str> {
    let params = &request["params"];

    if params["threadId"] != thread || params["turnId"] != turn {
        return Some("The tool request does not match the active turn.");
    }

    let Some(name) = params["tool"].as_str() else {
        return Some("A tool name is required.");
    };

    if !allowed.contains(name) {
        return Some("The requested tool was not declared by Krabb.");
    }

    if !params["arguments"].is_object() {
        return Some("Tool arguments must be an object.");
    }

    None
}

/// Whether VALUE adds text to the active turn, which the response size limit already bounds.
pub(super) fn streamed_text(value: &Value, thread: &str, turn: &str) -> bool {
    let params = &value["params"];

    value["method"] == "item/agentMessage/delta"
        && params["threadId"] == thread
        && params["turnId"] == turn
        && params["delta"].as_str().is_some_and(|delta| !delta.is_empty())
}

pub(super) fn append(
    part: &str,
    text: &mut String,
    pending: &mut String,
) -> krabb_core::Result<()> {
    if part.len() > BODY.saturating_sub(text.len()) {
        return Err(denied("Codex response exceeded the response limit."));
    }

    text.push_str(part);
    pending.push_str(part);
    Ok(())
}

pub(super) async fn emit(
    pending: &mut String,
    events: &mut usize,
    emitter: &mut Emitter,
) -> krabb_core::Result<()> {
    if !pending.is_empty() {
        let text = std::mem::take(pending);

        if *events < STREAM_EVENTS {
            emitter.event(json!({"kind": "text", "text": text})).await?;
            *events += 1;
        }
    }

    Ok(())
}
