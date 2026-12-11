//! Proxies supported capability calls from clients to their plugins.

use super::*;

pub(super) async fn capability_call(request: &IpcRequest, state: &State) -> IpcResponse {
    let Some(service) = request.params["service"].as_str() else {
        return IpcResponse::fail(request.id, -32602, "capability.call.service is required.");
    };

    let Some(method) = request.params["method"].as_str() else {
        return IpcResponse::fail(request.id, -32602, "capability.call.method is required.");
    };

    let Some(params) = request.params.get("params") else {
        return IpcResponse::fail(request.id, -32602, "capability.call.params is required.");
    };

    if serde_json::to_vec(params).map_or(true, |value| value.len() > DETAIL_LIMIT) {
        return IpcResponse::fail(request.id, -32602, "Capability request exceeds its size limit.");
    }

    let (capability, allowed) = match service {
        "scheduler" => (
            Capability::Scheduler,
            ["add", "approve", "list", "pause", "remove", "resume", "run", "retry", "update"]
                .as_slice(),
        ),
        "memory" => (
            Capability::Memory,
            ["audit", "forget", "index", "learning", "list", "recall", "remember", "search"]
                .as_slice(),
        ),
        "sqlite" => (Capability::Store, ["data", "delete", "get", "put"].as_slice()),

        _ => {
            return IpcResponse::fail(
                request.id,
                -32602,
                "Capability is not available to the TUI.",
            );
        }
    };

    if !allowed.contains(&method) {
        return IpcResponse::fail(
            request.id,
            -32602,
            "Capability method is not available to the TUI.",
        );
    }

    let target = match request.params.get("plugin") {
        None | Some(Value::Null) => None,
        Some(Value::String(id)) => Some(id.as_str()),

        Some(_) => {
            return IpcResponse::fail(request.id, -32602, "capability.call.plugin must be an ID.");
        }
    };

    let plugins = &state.plugins;
    let members = plugins.members(&capability).await;
    let merged = target.is_none() && !members.also.is_empty();

    if merged && service == "scheduler" && method == "list" {
        return match crate::schedules::owners::list(plugins, request.id, "list", params.clone())
            .await
        {
            Ok(value) => IpcResponse::ok(request.id, value),
            Err(error) => IpcResponse::fail(request.id, -32000, error),
        };
    }

    let chosen = match target {
        Some(id) => plugins.named(&capability, id).await.map(|plugin| (id.to_owned(), plugin)),

        None if merged && service == "scheduler" && method != "add" => {
            match params["id"].as_u64() {
                Some(id) => crate::schedules::owners::owner(plugins, id).await,
                None => members.primary.clone(),
            }
            .ok_or_else(|| "The requested capability plugin is not loaded.".into())
        }

        None => members
            .primary
            .clone()
            .ok_or_else(|| "The requested capability plugin is not loaded.".into()),
    };

    let plugin = match chosen {
        Ok((_, plugin)) => plugin,
        Err(error) => return IpcResponse::fail(request.id, -32000, error),
    };

    let result = match plugin.call(Request::call(request.id, method, params.clone())).await {
        Ok(response) => {
            if let Some(error) = response.error {
                return IpcResponse::fail(request.id, error.code, error.message);
            }

            let Some(result) = response.result else {
                return IpcResponse::fail(request.id, -32000, "Capability returned no result.");
            };

            result
        }

        Err(error) => return IpcResponse::fail(request.id, -32000, error.to_string()),
    };

    let mut result = result;

    let items = result.get_mut("items").filter(|_| service == "memory");

    if let Some(items) = items.and_then(Value::as_array_mut) {
        for entry in items.iter_mut() {
            *entry = crate::sourced(std::mem::take(entry), None);
        }
    }

    // Memory reads also search every additional memory plugin, each entry naming its source.
    if merged && service == "memory" && matches!(method, "index" | "search") {
        for (source, plugin) in &members.also {
            let request = Request::call(request.id, method, params.clone());
            let answer = plugin.call_within(request, crate::dispatch::ADDITIONAL_LIMIT).await;

            let Some(Ok(Some(found))) =
                answer.map(|response| response.map(|response| response.result))
            else {
                continue;
            };

            let items = found["items"].as_array().into_iter().flatten();
            let items =
                items.map(|entry| crate::sourced(entry.clone(), Some(source.as_str()))).collect();

            crate::merge_items(&mut result, items);
        }
    }

    if serde_json::to_vec(&result).map_or(true, |value| value.len().saturating_add(1024) > FRAME) {
        return IpcResponse::fail(
            request.id,
            -32000,
            "Capability response exceeds the IPC frame limit.",
        );
    }

    IpcResponse::ok(request.id, result)
}
