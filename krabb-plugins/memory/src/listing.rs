//! Lists visible memories in pages and renders the list for chat.

use super::*;

pub(super) fn list_memories(
    state: &State,
    params: &serde_json::Value,
) -> krabb_core::Result<serde_json::Value> {
    let record_type = params
        .get("type")
        .filter(|value| !value.is_null())
        .map(|value| {
            value.as_str().ok_or_else(|| {
                krabb_core::Error::Denied("Memory type must be global or session.".into())
            })
        })
        .transpose()?;

    if record_type.is_some_and(|value| !matches!(value, "global" | "session")) {
        return Err(krabb_core::Error::Denied("Memory type must be global or session.".into()));
    }

    let scope = params
        .get("scope")
        .filter(|value| !value.is_null())
        .map(|value| {
            value
                .as_str()
                .ok_or_else(|| krabb_core::Error::Denied("Memory scope must be text.".into()))
        })
        .transpose()?;

    let scopes = params
        .get("scopes")
        .filter(|value| !value.is_null())
        .map(|value| {
            value.as_array().ok_or_else(|| {
                krabb_core::Error::Denied("Memory scopes must be a list of text values.".into())
            })
        })
        .transpose()?;

    if scope.is_some() && scopes.is_some() {
        return Err(krabb_core::Error::Denied(
            "Use scope or scopes when listing memories, not both.".into(),
        ));
    }

    if let Some(scopes) = scopes
        && (scopes.is_empty() || scopes.len() > 8 || scopes.iter().any(|scope| !scope.is_string()))
    {
        return Err(krabb_core::Error::Denied(
            "Memory scopes must contain between one and eight text values.".into(),
        ));
    }

    let page = params
        .get("page")
        .filter(|value| !value.is_null())
        .map(|value| {
            value
                .as_u64()
                .and_then(|page| usize::try_from(page).ok())
                .filter(|page| *page > 0)
                .ok_or_else(|| {
                    krabb_core::Error::Denied("Memory page must be a positive number.".into())
                })
        })
        .transpose()?
        .unwrap_or(1);

    if page == 0 {
        return Err(krabb_core::Error::Denied("Page numbers start at 1.".into()));
    }

    let mut entries = state
        .items
        .values()
        .filter(|entry| {
            scope.is_none_or(|scope| entry.scope == scope)
                && scopes.is_none_or(|scopes| {
                    scopes.iter().any(|scope| scope.as_str() == Some(&entry.scope))
                })
                && record_type.is_none_or(|kind| {
                    if kind == "global" { entry.scope == "global" } else { entry.scope != "global" }
                })
        })
        .collect::<Vec<_>>();

    if let Some(scopes) = scopes {
        entries.sort_by_key(|entry| {
            scopes
                .iter()
                .position(|scope| scope.as_str() == Some(&entry.scope))
                .unwrap_or(usize::MAX)
        });

        let mut session_keys = BTreeSet::new();

        entries.retain(|entry| entry.scope == "global" || session_keys.insert(entry.key.clone()));
    }

    entries.sort_by(|left, right| {
        right.updated.cmp(&left.updated).then_with(|| left.key.cmp(&right.key))
    });

    let total = entries.len();
    let pages = total.div_ceil(LIST_PAGE_SIZE).max(1);

    if page > pages {
        return Err(krabb_core::Error::Denied(format!(
            "Page {page} is out of range, so choose a memory page from 1 to {pages}."
        )));
    }

    let start = (page - 1) * LIST_PAGE_SIZE;
    let end = (start + LIST_PAGE_SIZE).min(total);

    let items = entries[start..end]
        .iter()
        .map(|entry| {
            json!({
                "key": entry.key,
                "value": summary(&entry.value),
                "scope": entry.scope,
                "type": if entry.scope == "global" { "global" } else { "session" },
                "created": entry.created,
                "updated": entry.updated,
            })
        })
        .collect::<Vec<_>>();

    Ok(json!({"items": items, "total": total, "page": page, "pages": pages}))
}

pub(super) fn memory_list_text(result: &serde_json::Value) -> String {
    let Some(items) = result["items"].as_array() else {
        return "Memory list returned an invalid response.".into();
    };

    let total = result["total"].as_u64().unwrap_or(items.len() as u64) as usize;

    if total == 0 || items.is_empty() {
        let page = result["page"].as_u64().unwrap_or(1);
        let pages = result["pages"].as_u64().unwrap_or(1);

        return format!("Memories (0–0 of 0, page {page} of {pages})\nNo memories found.");
    }

    let page = result["page"].as_u64().unwrap_or(1) as usize;
    let pages = result["pages"].as_u64().unwrap_or(total.div_ceil(LIST_PAGE_SIZE) as u64) as usize;
    let start = (page - 1) * LIST_PAGE_SIZE;
    let end = (start + items.len()).min(total);
    let mut output = format!("Memories ({}–{} of {total}, page {page} of {pages})", start + 1, end);

    for (index, item) in items.iter().enumerate() {
        let key = item["key"].as_str().unwrap_or("unknown");
        let record_type = item["type"].as_str().unwrap_or("session");
        let value = item["value"].as_str().unwrap_or_default();
        let root = if index + 1 == items.len() { "└─" } else { "├─" };

        let branch = if index + 1 == items.len() { "   └─" } else { "│  └─" };

        let separator = if index == 0 { "\n" } else { "\n\n" };

        output
            .push_str(&format!("{separator}{root} {key} | type: {record_type}\n{branch} {value}",));
    }

    output
}
