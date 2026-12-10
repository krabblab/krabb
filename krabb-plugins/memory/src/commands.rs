//! Runs the chat memory command and renders its replies.

use super::*;

pub(super) fn summary(value: &str) -> String {
    let mut summary = value.split_whitespace().collect::<Vec<_>>().join(" ");

    if summary.len() > 240 {
        let mut boundary = 240;

        while !summary.is_char_boundary(boundary) {
            boundary -= 1;
        }

        summary.truncate(boundary);
        summary.push('…');
    }

    summary
}

pub(super) fn command_inner_at(
    items: &Arc<Mutex<State>>,
    id: u64,
    params: &serde_json::Value,
    location: Option<&Path>,
) -> krabb_core::Result<Option<Response>> {
    let args = params["args"]
        .as_array()
        .ok_or_else(|| krabb_core::Error::Denied("Memory command arguments are required.".into()))?
        .iter()
        .map(|value| {
            value.as_str().map(str::to_owned).ok_or_else(|| {
                krabb_core::Error::Denied("Memory command arguments must be text.".into())
            })
        })
        .collect::<krabb_core::Result<Vec<_>>>()?;

    let Some(command) = args.first().map(String::as_str) else {
        return Ok(Some(Response::ok(id, json!(memory_help()))));
    };

    let json_output = params["json"] == true;
    let mut scope = None;
    let mut record_type = None;
    let mut values = Vec::new();
    let mut index = 1;

    while index < args.len() {
        if args[index] == "--scope" {
            scope = Some(
                args.get(index + 1)
                    .ok_or_else(|| krabb_core::Error::Denied("--scope requires an ID.".into()))?
                    .clone(),
            );

            index += 2;
        } else if args[index] == "--type" {
            record_type = Some(
                args.get(index + 1)
                    .ok_or_else(|| {
                        krabb_core::Error::Denied("--type requires global or session.".into())
                    })?
                    .clone(),
            );

            index += 2;
        } else if args[index].starts_with('-') {
            return Err(krabb_core::Error::Denied(format!(
                "Unknown memory option {}.",
                args[index]
            )));
        } else {
            values.push(args[index].clone());
            index += 1;
        }
    }

    if record_type.as_deref().is_some_and(|value| !matches!(value, "global" | "session")) {
        return Err(krabb_core::Error::Denied("Memory type must be global or session.".into()));
    }

    if record_type.is_some() && command != "list" {
        return Err(krabb_core::Error::Denied("--type is available only with memory list.".into()));
    }

    if command == "converge" {
        let state = items
            .lock()
            .map_err(|_| krabb_core::Error::Denied("Memory lock is poisoned.".into()))?;

        let result = detect_conflicts(&state, scope.as_deref().unwrap_or("global"));
        let result = if json_output { result } else { json!(command_text(command, &result)) };

        let response = Response::ok(id, result);

        ensure_response_fits(&response)?;

        return Ok(Some(response));
    }

    let (method, operation) = match command {
        "help" => return Ok(Some(Response::ok(id, json!(memory_help())))),

        "status" => {
            let state = items
                .lock()
                .map_err(|_| krabb_core::Error::Denied("Memory lock is poisoned.".into()))?;
            let result = json!({"learning": state.learning, "records": state.items.len()});

            return Ok(Some(Response::ok(
                id,
                if json_output {
                    result
                } else {
                    json!(format!(
                        "{:<width$}{}\n{:<width$}{}",
                        "Learning:",
                        state.learning,
                        "Memories:",
                        state.items.len(),
                        width = "Learning:".len().max("Memories:".len()) + 1
                    ))
                },
            )));
        }

        "list" => {
            let page = match values.as_slice() {
                [] => 1,

                [value] => {
                    value.parse::<usize>().ok().filter(|page| *page > 0).ok_or_else(|| {
                        krabb_core::Error::Denied(
                            "Memory list page must be a positive number.".into(),
                        )
                    })?
                }

                _ => {
                    return Err(krabb_core::Error::Denied(
                        "Usage: memory list [page] [--type global|session] [--scope ID].".into(),
                    ));
                }
            };

            let mut params = json!({"page": page});

            if let Some(scope) = &scope {
                params["scope"] = json!(scope);
            }

            if let Some(record_type) = &record_type {
                params["type"] = json!(record_type);
            }

            ("list", params)
        }

        "search" => {
            if values.is_empty() {
                return Err(krabb_core::Error::Denied(
                    "Usage: memory search <text> [--scope ID].".into(),
                ));
            }

            (
                "search",
                json!({"query": values.join(" "), "scope": scope.as_deref().unwrap_or("global")}),
            )
        }

        "show" => {
            let key = values.first().ok_or_else(|| {
                krabb_core::Error::Denied("Usage: memory show <key> [--scope ID].".into())
            })?;

            ("recall", json!({"key": key, "scope": scope.as_deref().unwrap_or("global")}))
        }

        "remember" | "edit" => {
            if values.len() < 2 {
                return Err(krabb_core::Error::Denied(format!(
                    "Usage: memory {command} <key> <text> [--scope ID]."
                )));
            }

            (
                "remember",
                json!({"key": values[0], "value": values[1..].join(" "), "scope": scope.as_deref().unwrap_or("global"), "approved": true}),
            )
        }

        "forget" => {
            let key = values.first().ok_or_else(|| {
                krabb_core::Error::Denied("Usage: memory forget <key> [--scope ID].".into())
            })?;

            ("forget", json!({"key": key, "scope": scope.as_deref().unwrap_or("global")}))
        }

        "audit" => ("audit", json!({"key": values.first()})),

        "learning" => {
            let mode = values.first().ok_or_else(|| {
                krabb_core::Error::Denied("Usage: memory learning <guided|autonomous>.".into())
            })?;

            ("learning", json!({"mode": mode}))
        }

        _ => {
            return Err(krabb_core::Error::Denied(format!("Unknown memory command {command}.")));
        }
    };

    let response = call_inner_at(items, Request::call(id, method, operation), location)?
        .ok_or_else(|| krabb_core::Error::Denied("Memory command is unavailable.".into()))?;

    let result = response
        .result
        .ok_or_else(|| krabb_core::Error::Denied("Memory command returned no result.".into()))?;

    let result = if json_output { result } else { json!(command_text(command, &result)) };

    Ok(Some(Response::ok(id, result)))
}

pub(super) fn memory_help() -> &'static str {
    r#"Manage scoped agent memories.

Usage: krabb memory <COMMAND> [ARGUMENTS]...

Commands:
  status                           Show learning mode and memory count.
  search <TEXT> [OPTIONS]          Search saved memories.
  list [PAGE] [OPTIONS]            List saved memories.
  show <KEY> [OPTIONS]             Show one memory.
  remember <KEY> <TEXT> [OPTIONS]  Save a memory.
  edit <KEY> <TEXT> [OPTIONS]      Replace a memory.
  forget <KEY> [OPTIONS]           Delete a memory.
  audit [KEY]                      Show memory change history.
  converge [OPTIONS]               Review likely conflicting memories.
  learning <MODE>                  Set the learning mode: guided or autonomous.
  help                             Show this help.

Options:
  --scope <ID>   Select scope for supported commands.
  --type <TYPE>  Filter list by global or session.
  -h, --help     Print help.

Notes:
  Use --scope with search, list, show, remember, edit, forget, or converge.
  Scope defaults to global for scoped commands. List shows both global and
  session memories unless filtered with --type. Converge uses text matching,
  reports candidates without changing memories, and suggests a forget command
  for the older record. Guided learning saves only when you explicitly ask
  Krabb to remember something."#
}

pub(super) fn shell_word(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

pub(super) fn command_text(command: &str, result: &serde_json::Value) -> String {
    match command {
        "list" => memory_list_text(result),

        "search" => {
            let items = result["items"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|item| {
                    format!(
                        "{}: {}",
                        item["key"].as_str().unwrap_or(""),
                        item["value"].as_str().unwrap_or("")
                    )
                })
                .collect::<Vec<_>>();

            if items.is_empty() { "No memories found.".into() } else { items.join("\n") }
        }

        "show" => result["item"]["value"].as_str().unwrap_or("Memory not found.").into(),
        "remember" | "edit" => "Memory saved.".into(),

        "forget" => {
            if result["deleted"] == true { "Memory forgotten." } else { "Memory not found." }.into()
        }

        "learning" => {
            format!("Learning mode: {}.", result["learning"].as_str().unwrap_or("guided"))
        }

        "audit" => {
            let count = result["items"].as_array().map_or(0, Vec::len);
            let noun = if count == 1 { "record" } else { "records" };

            format!("{count} memory audit {noun}.")
        }

        "converge" => {
            let conflicts = result["items"].as_array().cloned().unwrap_or_default();

            if conflicts.is_empty() {
                return "No memory conflicts found to converge.".into();
            }

            let scope = conflicts[0]["scope"].as_str().unwrap_or("selected scope");

            let heading = if conflicts.len() == 1 {
                format!("Found 1 possible memory conflict in {scope}:")
            } else {
                format!("Found {} possible memory conflicts in {scope}:", conflicts.len())
            };

            let details = conflicts
                .iter()
                .map(|conflict| {
                    if conflict["ordering"] == "ambiguous" {
                        return format!(
                            "Ordering is ambiguous because both memories have the same timestamp:\n  {first_key}:\n    {first_value}\n  {second_key}:\n    {second_value}",
                            first_key = conflict["memories"][0]["key"].as_str().unwrap_or(""),
                            first_value = conflict["memories"][0]["value"].as_str().unwrap_or(""),
                            second_key = conflict["memories"][1]["key"].as_str().unwrap_or(""),
                            second_value = conflict["memories"][1]["value"].as_str().unwrap_or(""),
                        );
                    }

                    format!(
                        "Newer memory (takes precedence):\n  {newer_key}:\n    {newer_value}\n\nOlder memory (kept for review):\n  {older_key}:\n    {older_value}\n\nTo remove the older memory, run:\n  {forget_command}",
                        newer_key = conflict["newer"]["key"].as_str().unwrap_or(""),
                        newer_value = conflict["newer"]["value"].as_str().unwrap_or(""),
                        older_key = conflict["older"]["key"].as_str().unwrap_or(""),
                        older_value = conflict["older"]["value"].as_str().unwrap_or(""),
                        forget_command = forget_suggestion(
                            conflict["scope"].as_str().unwrap_or("global"),
                            conflict["older"]["key"].as_str().unwrap_or(""),
                        ),
                    )
                })
                .collect::<Vec<_>>()
                .join("\n\n---\n\n");

            let truncation = if result["truncated"] == true {
                "\n\nAdditional conflicts were omitted.\nNarrow the scope or review the memory list."
            } else {
                ""
            };

            format!("{heading}\n\n{details}{truncation}\n\nNo records changed.")
        }

        _ => result.to_string(),
    }
}
