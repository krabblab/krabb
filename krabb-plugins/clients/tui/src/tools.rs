//! The read-only workspace tools the TUI offers in tests.

use super::*;

#[cfg(test)]
pub(super) fn read_only_tools() -> Vec<ToolSpec> {
    [
        (
            "file_read",
            "Read a text file inside the active workspace.",
            serde_json::json!({"path": {"type": "string"}}),
            vec!["path"],
        ),
        (
            "file_list",
            "List entries in a workspace directory.",
            serde_json::json!({"path": {"type": "string"}}),
            Vec::new(),
        ),
        (
            "file_search",
            "Search workspace text for a phrase.",
            serde_json::json!({
                "path": {"type": "string"},
                "text": {"type": "string"}
            }),
            vec!["text"],
        ),
        (
            "web_fetch",
            "Fetch bounded text from a public HTTPS URL.",
            serde_json::json!({"url": {"type": "string"}}),
            vec!["url"],
        ),
    ]
    .into_iter()
    .map(|(name, description, properties, required)| ToolSpec {
        name: name.into(),
        description: Some(description.into()),
        schema: serde_json::json!({
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        }),
    })
    .collect()
}

#[cfg(test)]
pub(super) async fn serve_read_only_tool(
    tools: Arc<Mutex<Option<ToolsProcess>>>,
    request: Request,
    workspace: Option<String>,
) -> krabb_core::Result<Response> {
    let Request::Call { id, method, params, .. } = request else {
        return Err(krabb_core::Error::Protocol("Tool requests require an ID.".into()));
    };

    if method != "host/tool" {
        return Ok(Response::fail(id, -32601, "Method not found."));
    }

    let Some(name) = params["name"]
        .as_str()
        .filter(|name| matches!(*name, "file_read" | "file_list" | "file_search" | "web_fetch"))
    else {
        return Ok(Response::fail(id, -32000, "Only read-only tools are available in the TUI."));
    };

    let mut arguments = params.get("args").cloned().unwrap_or_else(|| serde_json::json!({}));
    let Some(arguments) = arguments.as_object_mut() else {
        return Ok(Response::fail(id, -32602, "Tool arguments must be an object."));
    };

    if let Some(workspace) = workspace {
        arguments.insert("workspace".into(), Value::String(workspace));
    }

    let mut tools = tools.lock().await;
    let Some(tools) = tools.as_mut() else {
        return Ok(Response::fail(id, -32000, "The tools plugin is unavailable."));
    };

    let response =
        tools.process.call(Request::call(id, name, Value::Object(arguments.clone()))).await?;

    if let Some(error) = response.error {
        return Ok(Response::fail(id, error.code, error.message));
    }

    let result = response.result.unwrap_or(Value::Null);
    let text = match name {
        "file_read" => result["text"].as_str().unwrap_or_default().to_owned(),
        "file_list" => result["items"]
            .as_array()
            .map(|items| items.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("\n"))
            .unwrap_or_default(),

        "file_search" => {
            serde_json::to_string_pretty(&result["hits"]).unwrap_or_else(|_| "[]".into())
        }

        "web_fetch" => {
            let status = result["status"].as_u64().unwrap_or_default();
            let content_type = result["content_type"].as_str().unwrap_or("unknown");
            let text = result["text"].as_str().unwrap_or_default();
            let truncated = result["truncated"].as_bool().unwrap_or(false);
            let suffix = if truncated { "\n[response truncated at the text limit]" } else { "" };

            format!("HTTP {status} ({content_type})\n{text}{suffix}")
        }

        _ => unreachable!(),
    };

    Ok(Response::ok(id, serde_json::json!({"text": text})))
}
