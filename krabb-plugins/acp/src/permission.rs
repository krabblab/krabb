//! Turns an ACP agent's permission request into a Krabb approval.

use krabb_core::plugin::Emitter;
use serde_json::{Value, json};

/// Asks the host, then picks the agent's matching one-time option. Only a host approval
/// allows anything. A host without `host/approve`, an oversized question, and a missing
/// one-time allow option all reject.
pub(crate) async fn answer(params: &Value, emitter: &Emitter) -> krabb_core::Result<Value> {
    let response =
        emitter.call("host/approve", json!({"question": question(&params["toolCall"])})).await?;

    let approved = response.error.is_none()
        && response.result.as_ref().is_some_and(|result| result["approved"] == true);

    Ok(json!({"outcome": choose(&params["options"], approved)}))
}

pub(crate) fn question(tool: &Value) -> String {
    let title = tool["title"].as_str().map(one_line).filter(|title| !title.is_empty());

    let mut question = match title {
        Some(title) => format!("An ACP agent asks to use a tool titled \"{title}\"."),
        None => "An ACP agent asks to use a tool.".to_owned(),
    };

    if let Some(kind) = tool["kind"].as_str() {
        question.push_str(&format!("\nKind: {}.", one_line(kind)));
    }

    // The person approves what the agent will run, so the input is shown whole or the
    // host refuses the question as too long to review.
    match tool.get("rawInput").filter(|input| !input.is_null()) {
        Some(input) => question.push_str(&format!("\nInput: {input}")),
        None => question.push_str("\nInput: the agent gave none."),
    }

    question
}

/// The agent's own words on one line, so they cannot pose as the lines Krabb adds.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn choose(options: &Value, approved: bool) -> Value {
    let kinds: &[&str] = if approved { &["allow_once"] } else { &["reject_once", "reject_always"] };

    let chosen = kinds.iter().find_map(|kind| {
        options.as_array()?.iter().find(|option| option["kind"] == *kind)?["optionId"].as_str()
    });

    match chosen {
        Some(option) => json!({"outcome": "selected", "optionId": option}),
        None if approved => choose(options, false),
        None => json!({"outcome": "cancelled"}),
    }
}
