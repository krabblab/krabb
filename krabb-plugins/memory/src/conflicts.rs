//! Detects contradicting preference memories and suggests which one to forget.

use super::*;

pub(super) fn detect_conflicts(state: &State, scope: &str) -> serde_json::Value {
    let mut entries = state.items.values().filter(|entry| entry.scope == scope).collect::<Vec<_>>();

    entries.sort_by_key(|entry| std::cmp::Reverse(entry.updated));

    let words = entries.iter().map(|entry| preference_words(&entry.value)).collect::<Vec<_>>();
    let negated = entries.iter().map(|entry| has_negation(&entry.value)).collect::<Vec<_>>();

    let mut conflicts = Vec::new();
    let mut truncated = false;

    for newer_index in 0..entries.len() {
        for older_index in newer_index + 1..entries.len() {
            let newer = entries[newer_index];
            let older = entries[older_index];

            if !memories_conflict(
                newer,
                &words[newer_index],
                negated[newer_index],
                older,
                &words[older_index],
                negated[older_index],
            ) {
                continue;
            }

            if conflicts.len() == CONFLICT_LIMIT {
                truncated = true;
                break;
            }

            if newer.updated == older.updated {
                conflicts.push(json!({
                    "scope": summary(scope),
                    "ordering": "ambiguous",
                    "memories": [
                        {"key": summary(&newer.key), "value": summary(&newer.value), "updated": newer.updated},
                        {"key": summary(&older.key), "value": summary(&older.value), "updated": older.updated},
                    ],
                }));
            } else {
                conflicts.push(json!({
                    "scope": summary(scope),
                    "newer": {"key": summary(&newer.key), "value": summary(&newer.value), "updated": newer.updated},
                    "older": {"key": summary(&older.key), "value": summary(&older.value), "updated": older.updated},
                }));
            }
        }

        if truncated {
            break;
        }
    }

    json!({"items": conflicts, "truncated": truncated})
}

pub(super) fn memories_conflict(
    left: &Entry,
    left_words: &std::collections::BTreeSet<String>,
    left_negated: bool,
    right: &Entry,
    right_words: &std::collections::BTreeSet<String>,
    right_negated: bool,
) -> bool {
    if left.key == right.key && left.value != right.value {
        return true;
    }

    let shared_words = left_words.intersection(right_words).count();

    let polarity_differs = left_negated != right_negated;

    polarity_differs && shared_words >= 2
}

pub(super) fn preference_words(value: &str) -> std::collections::BTreeSet<String> {
    value
        .split(|character: char| !character.is_alphanumeric())
        .map(str::to_lowercase)
        .filter(|word| {
            word.len() > 2
                && !matches!(
                    word.as_str(),
                    "the"
                        | "and"
                        | "for"
                        | "with"
                        | "that"
                        | "this"
                        | "from"
                        | "into"
                        | "when"
                        | "every"
                        | "after"
                        | "before"
                        | "response"
                        | "answer"
                )
        })
        .collect()
}

pub(super) fn has_negation(value: &str) -> bool {
    value
        .split(|character: char| !character.is_alphanumeric() && character != '\'')
        .map(str::to_lowercase)
        .any(|word| {
            matches!(word.as_str(), "not" | "never" | "don't" | "dont" | "avoid" | "without")
        })
}

pub(super) fn forget_suggestion(scope: &str, key: &str) -> String {
    let mut command = format!("krabb memory forget {}", shell_word(key));

    if scope != "global" {
        command.push_str(&format!(" --scope {}", shell_word(scope)));
    }

    command
}
