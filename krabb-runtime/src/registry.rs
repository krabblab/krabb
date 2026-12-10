//! Discovers plugin tools into a registry and validates their specs and arguments.

use super::*;

pub(crate) async fn tool_registry(
    plugins: &Plugins,
    enabled: bool,
    shell_enabled: bool,
) -> Result<ToolRegistry, Box<dyn std::error::Error + Send + Sync>> {
    let mut registry = ToolRegistry::default();

    if !enabled {
        return Ok(registry);
    }

    // The built-in tools plugin registers first, so no other plugin can take its tool names.
    let mut listed = plugins.all().await;

    listed.sort_by_key(|(plugin_id, _)| plugin_id != "tools");

    for (plugin_id, plugin) in listed {
        if !plugin.supports(Capability::Tool) {
            continue;
        }

        let process = Arc::clone(&plugin.process).lock_owned().await;
        let response = tokio::time::timeout(
            Duration::from_secs(2),
            registry
                .cleanup
                .call_locked(process, Request::call(1, "tools/list", serde_json::json!({}))),
        )
        .await;

        registry.cleanup.finish().await?;

        let builtin = plugin_id == "tools";

        let definitions = match response {
            Ok(Ok(response)) if response.error.is_none() => {
                let result = match response.result {
                    Some(result) => result,
                    None if builtin => return Err("Tool listing returned no result.".into()),

                    None => {
                        warn!(plugin = %plugin_id, "A plugin's tool listing had no result.");
                        continue;
                    }
                };

                match serde_json::from_value::<Vec<ToolSpec>>(result["tools"].clone()) {
                    Ok(definitions) => definitions,
                    Err(error) if builtin => return Err(error.into()),

                    Err(error) => {
                        warn!(plugin = %plugin_id, %error, "A plugin's tool listing was invalid.");
                        continue;
                    }
                }
            }

            Ok(Ok(response))
                if builtin && response.error.as_ref().is_some_and(|error| error.code == -32601) =>
            {
                tools(shell_enabled)
            }

            Ok(Ok(_)) if builtin => tools(shell_enabled),
            Ok(Err(_)) | Err(_) if builtin => tools(shell_enabled),

            // Another plugin's failure leaves its tools out of this turn, never the whole turn.
            Ok(Ok(_)) | Ok(Err(_)) | Err(_) => {
                warn!(plugin = %plugin_id, "A plugin's tools could not be listed, so this turn skips them.");
                continue;
            }
        };

        if builtin && definitions.len() > 128 {
            return Err(format!("Plugin {plugin_id} listed too many tools.").into());
        }

        for definition in definitions.into_iter().take(128) {
            let checked = validate_tool_spec(&definition);
            let taken = registry.owners.contains_key(&definition.name)
                || HOST_TOOLS.contains(&definition.name.as_str());

            if builtin {
                checked?;

                if taken {
                    return Err(
                        format!("Multiple plugins registered tool `{}`.", definition.name).into()
                    );
                }
            } else if checked.is_err() || taken {
                warn!(plugin = %plugin_id, tool = %definition.name, "A plugin's tool was invalid or \
                    taken, so this turn skips it.");
                continue;
            }

            registry.owners.insert(definition.name.clone(), plugin_id.clone());
            registry.specs.push(definition);
        }
    }

    Ok(registry)
}

pub(crate) fn validate_tool_spec(
    spec: &ToolSpec,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    spec.validate().map_err(Into::into)
}

pub(crate) fn validate_registered_args(
    registry: &ToolRegistry,
    name: &str,
    args: &Value,
) -> Result<(), String> {
    let Some(schema) =
        registry.specs.iter().find(|spec| spec.name == name).map(|spec| &spec.schema)
    else {
        return Ok(());
    };

    let mut model_args = args.clone();

    approval::purpose::take(&registry.specs, name, &mut model_args);

    if let Value::Object(values) = &mut model_args {
        values.remove("approve");
    }

    validate_schema_value(schema, &model_args, 0)
}

fn validate_schema_value(schema: &Value, value: &Value, depth: usize) -> Result<(), String> {
    if depth > 8 {
        return Err("Tool arguments exceed the schema depth limit.".into());
    }

    if let Some(expected) = schema.get("const")
        && value != expected
    {
        return Err("Tool arguments do not match the declared constant.".into());
    }

    if let Some(choices) = schema.get("enum")
        && !choices.as_array().is_some_and(|choices| choices.contains(value))
    {
        return Err("Tool arguments do not match an allowed value.".into());
    }

    let kind = schema["type"].as_str().ok_or("Tool schema must declare a type.")?;
    let valid = match kind {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "integer" => value.as_i64().is_some() || value.as_u64().is_some(),
        "number" => value.is_number(),
        "boolean" => value.is_boolean(),
        _ => false,
    };

    if !valid {
        return Err(format!("Tool argument must be {kind}."));
    }

    if let Some(object) = value.as_object() {
        let properties = schema["properties"].as_object();

        if let Some(required) = schema["required"].as_array() {
            for required in required.iter().filter_map(Value::as_str) {
                if !object.contains_key(required) {
                    return Err(format!("Tool argument `{required}` is required."));
                }
            }
        }

        if schema["additionalProperties"] == false
            && properties
                .is_some_and(|properties| object.keys().any(|key| !properties.contains_key(key)))
        {
            return Err("Tool arguments contain an undeclared property.".into());
        }

        if let Some(properties) = properties {
            for (key, value) in object {
                if let Some(property) = properties.get(key) {
                    validate_schema_value(property, value, depth + 1)?;
                }
            }
        }
    }

    if let Some(array) = value.as_array() {
        if let Some(items) = schema.get("items") {
            for item in array {
                validate_schema_value(items, item, depth + 1)?;
            }
        }

        if schema["minItems"].as_u64().is_some_and(|minimum| (array.len() as u64) < minimum)
            || schema["maxItems"].as_u64().is_some_and(|maximum| (array.len() as u64) > maximum)
        {
            return Err("Tool array argument is outside its allowed size.".into());
        }
    }

    if let Some(string) = value.as_str() {
        let length = string.chars().count() as u64;

        if schema["minLength"].as_u64().is_some_and(|minimum| length < minimum)
            || schema["maxLength"].as_u64().is_some_and(|maximum| length > maximum)
        {
            return Err("Tool text argument is outside its allowed length.".into());
        }
    }

    if let Some(number) = value.as_f64()
        && (schema["minimum"].as_f64().is_some_and(|minimum| number < minimum)
            || schema["maximum"].as_f64().is_some_and(|maximum| number > maximum))
    {
        return Err("Tool numeric argument is outside its allowed range.".into());
    }

    Ok(())
}
