use crate::{Entry, Manifest, diagnostic};
use serde_json::{Value, json};

pub(crate) fn declarations(previous: &Entry, next: &Manifest) -> Value {
    let mut changes = serde_json::Map::new();

    for (name, before, after) in [
        ("capabilities", json!(previous.capabilities), json!(next.capabilities)),
        ("permissions", json!(previous.permissions), json!(next.permissions)),
        ("secrets", json!(previous.variables), json!(next.variables)),
        ("settings", json!(previous.settings), json!(next.settings)),
        ("commands", json!(previous.commands), json!(next.commands)),
    ] {
        if before != after {
            changes.insert(name.into(), json!({"before": before, "after": after}));
        }
    }

    let migration = super::state::transition(
        &next.id,
        &next.version,
        previous.state.as_ref(),
        next.state.as_ref(),
    );

    if let Ok(Some(migration)) = migration {
        changes.insert(
            "state".into(),
            json!({"from": migration.from, "to": migration.to, "text": migration.describe()}),
        );
    }

    Value::Object(changes)
}

/// Declaration changes that need no approval, which the preview leaves to `--json` so the
/// bumps and the changes to approve stand out.
const QUIET: &[&str] = &["settings", "commands"];

pub(crate) fn review(changes: &Value) -> Vec<String> {
    changes
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(name, _)| !QUIET.contains(&name.as_str()))
        .map(|(name, change)| {
            if let Some(text) = change["text"].as_str() {
                return text.to_owned();
            }

            if let Some(delta) = delta(&change["before"], &change["after"]) {
                return format!("{name}: {delta}");
            }

            format!(
                "{name}: {} → {}",
                diagnostic(change["before"].to_string()),
                diagnostic(change["after"].to_string())
            )
        })
        .collect()
}

/// What a list gained and lost, by item or by item name, such as `adds KRABB_X, removes Y`, or
/// `None` when the change is not a list of those or only an item's details changed.
fn delta(before: &Value, after: &Value) -> Option<String> {
    let keys = |value: &Value| {
        value
            .as_array()?
            .iter()
            .map(|item| item.as_str().or_else(|| item["name"].as_str()).map(str::to_owned))
            .collect::<Option<Vec<_>>>()
    };

    let (before, after) = (keys(before)?, keys(after)?);
    let added = after.iter().filter(|key| !before.contains(key)).cloned().collect::<Vec<_>>();
    let removed = before.iter().filter(|key| !after.contains(key)).cloned().collect::<Vec<_>>();

    let parts = [("adds", added), ("removes", removed)]
        .into_iter()
        .filter(|(_, keys)| !keys.is_empty())
        .map(|(verb, keys)| diagnostic(format!("{verb} {}", keys.join(", "))))
        .collect::<Vec<_>>();

    (!parts.is_empty()).then(|| parts.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_what_a_list_gains_and_loses_and_leaves_settings_and_commands_to_json() {
        let changes = json!({
            "settings": {
                "before": [{"name": "A", "default": "1"}],
                "after": [{"name": "A", "default": "1"}, {"name": "B", "default": "false"}]
            },
            "permissions": {"before": ["network", "shell"], "after": ["network", "files"]},
            "commands": {"before": [{"name": "x", "about": "old"}], "after": [{"name": "x"}]}
        });

        let lines = review(&changes);

        assert_eq!(lines, ["permissions: adds files, removes shell"]);
    }
}
