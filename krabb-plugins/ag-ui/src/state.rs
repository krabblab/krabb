//! The shared state an AG-UI frontend shows, which the model changes through one tool the
//! plugin answers itself: each change reaches the frontend as a `STATE_DELTA` of JSON Patch
//! operations, the format AG-UI uses.

use krabb_core::types::ToolSpec;
use serde_json::{Value, json};

/// The tool the model calls to change the state.
pub(crate) const TOOL: &str = "update_state";

/// The most operations one call may make.
const OPERATIONS: usize = 64;

pub(crate) fn spec() -> ToolSpec {
    ToolSpec {
        name: TOOL.into(),
        description: Some(
            "Change the shared state the user's app shows, with JSON Patch operations: add, \
             replace, or remove a value at a JSON Pointer path such as /items/0/done."
                .into(),
        ),
        schema: json!({
            "type": "object",
            "properties": {
                "operations": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "op": {"enum": ["add", "replace", "remove"]},
                            "path": {"type": "string"},
                            "value": {}
                        },
                        "required": ["op", "path"]
                    }
                }
            },
            "required": ["operations"]
        }),
    }
}

/// Applies the OPERATIONS of one call to STATE, all or none, within LIMIT bytes, and returns
/// them as the delta the frontend applies in turn.
pub(crate) fn apply(state: &mut Value, arguments: &Value, limit: usize) -> Result<Value, String> {
    let operations = arguments["operations"]
        .as_array()
        .filter(|operations| !operations.is_empty() && operations.len() <= OPERATIONS)
        .ok_or(format!("operations must list 1 to {OPERATIONS} changes."))?;

    let mut changed = state.clone();

    for operation in operations {
        change(&mut changed, operation)?;
    }

    let size = serde_json::to_vec(&changed).map_err(|error| error.to_string())?.len();

    if size > limit {
        return Err(format!("The state would exceed {limit} bytes."));
    }

    *state = changed;

    Ok(Value::Array(operations.clone()))
}

fn change(state: &mut Value, operation: &Value) -> Result<(), String> {
    let path = operation["path"].as_str().ok_or("Each operation needs a path.")?;
    let kind = operation["op"].as_str().unwrap_or_default();

    // The empty path names the whole state.
    if path.is_empty() {
        return match kind {
            "add" | "replace" => {
                *state = operation.get("value").cloned().ok_or("add and replace need a value.")?;
                Ok(())
            }

            _ => Err("The whole state cannot be removed; replace it instead.".into()),
        };
    }

    let (parent, key) = split(path)?;

    let container = state
        .pointer_mut(&parent)
        .ok_or_else(|| format!("{parent} does not exist in the state."))?;

    match (kind, container) {
        ("add" | "replace", Value::Object(map)) => {
            let value = operation.get("value").cloned().ok_or("add and replace need a value.")?;

            if kind == "replace" && !map.contains_key(&key) {
                return Err(format!("{path} does not exist to replace."));
            }

            map.insert(key, value);
            Ok(())
        }

        ("remove", Value::Object(map)) => {
            map.remove(&key).map(|_| ()).ok_or_else(|| format!("{path} does not exist."))
        }

        (_, Value::Array(items)) => {
            let value = operation.get("value").cloned();

            change_item(items, kind, &key, value).map_err(|error| format!("{path}: {error}"))
        }

        _ => Err(format!("{parent} is not an object or a list.")),
    }
}

fn change_item(
    items: &mut Vec<Value>,
    kind: &str,
    key: &str,
    value: Option<Value>,
) -> Result<(), String> {
    let index = if kind == "add" && key == "-" {
        items.len()
    } else {
        key.parse::<usize>().map_err(|_| "a list index must be a number.".to_owned())?
    };

    let last = if kind == "add" { items.len() } else { items.len().saturating_sub(1) };

    if index > last || (kind != "add" && items.is_empty()) {
        return Err("the index is past the end of the list.".into());
    }

    match kind {
        "add" => items.insert(index, value.ok_or("add needs a value.")?),
        "replace" => items[index] = value.ok_or("replace needs a value.")?,
        "remove" => drop(items.remove(index)),
        _ => return Err("op must be add, replace, or remove.".into()),
    }

    Ok(())
}

/// The pointer to PATH's parent and PATH's last key, unescaped.
fn split(path: &str) -> Result<(String, String), String> {
    if !path.starts_with('/') {
        return Err(format!("{path} must start with /."));
    }

    let (parent, key) = path.rsplit_once('/').unwrap_or(("", path));
    let key = key.replace("~1", "/").replace("~0", "~");

    Ok((parent.to_owned(), key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn applies_patches_and_returns_them_as_the_delta() {
        let mut state = json!({"items": [{"name": "milk", "done": false}], "title": "Shopping"});

        let delta = apply(
            &mut state,
            &json!({"operations": [
                {"op": "replace", "path": "/items/0/done", "value": true},
                {"op": "add", "path": "/items/-", "value": {"name": "bread", "done": false}},
                {"op": "remove", "path": "/title"},
                {"op": "add", "path": "/a~1b", "value": 1}
            ]}),
            1024,
        )
        .unwrap();

        assert_eq!(
            state,
            json!({"items": [
                {"name": "milk", "done": true},
                {"name": "bread", "done": false}
            ], "a/b": 1})
        );

        assert_eq!(delta.as_array().unwrap().len(), 4);
    }

    #[test]
    fn a_failed_operation_leaves_the_state_unchanged() {
        let mut state = json!({"items": []});
        let before = state.clone();

        let refused = [
            json!({"operations": [{"op": "add", "path": "/count", "value": 1},
                                  {"op": "replace", "path": "/missing", "value": 2}]}),
            json!({"operations": [{"op": "remove", "path": "/items/0"}]}),
            json!({"operations": [{"op": "add", "path": "/items/5", "value": 1}]}),
            json!({"operations": [{"op": "move", "path": "/items/0"}]}),
            json!({"operations": [{"op": "remove", "path": ""}]}),
            json!({"operations": [{"op": "add", "path": "items", "value": 1}]}),
            json!({"operations": []}),
            json!({"operations": [{"op": "add", "path": "/big", "value": "x".repeat(64)}]}),
        ];

        for arguments in refused {
            assert!(apply(&mut state, &arguments, 48).is_err(), "{arguments}");
            assert_eq!(state, before);
        }
    }

    #[test]
    fn the_empty_path_replaces_the_whole_state() {
        let mut state = Value::Null;

        apply(&mut state, &json!({"operations": [{"op": "add", "path": "", "value": {}}]}), 64)
            .unwrap();

        assert_eq!(state, json!({}));
    }
}
