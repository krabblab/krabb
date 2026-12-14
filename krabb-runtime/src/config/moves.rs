//! Configuration keys that moved, and the home schema step that moves them in existing homes,
//! so each normalization is one entry here instead of a deprecation users act on.

use std::path::Path;

use toml_edit::{DocumentMut, Item, Table, TableLike};

/// One key's old dotted path and its new one. A shared key lives at the top level and in every
/// channel and client too. A text-only move applies when the old value is a string, so a name
/// that now holds a table, such as `updates`, is never moved again.
struct Move {
    from: &'static str,
    to: &'static str,
    shared: bool,
    text: bool,
}

/// In order: `updates` must leave for `progress` before `update` makes it a table.
static MOVES: &[Move] = &[
    Move { from: "updates", to: "progress", shared: true, text: true },
    Move { from: "update", to: "updates.plugins", shared: false, text: false },
    Move { from: "scheduler.timezone", to: "timezone", shared: false, text: false },
    Move { from: "scheduler.missed", to: "schedules.missed", shared: false, text: false },
    Move { from: "hatch", to: "personality.role", shared: false, text: false },
    Move { from: "shares", to: "secrets.shared", shared: false, text: false },
];

/// Moves every old key in ROOT's configuration, keeping its comments and layout. A home
/// without a configuration, or one Krabb cannot read, is left as it is.
///
/// The caller owns the home while it migrates, so no other writer runs between the read and
/// the write. The update's recovery point covers the configuration wherever it lives.
pub(crate) fn apply(root: &Path) -> std::io::Result<()> {
    let path = crate::home::at(root, "config.toml");

    let Some(bytes) = crate::load_metadata(&path, crate::LOCK_LIMIT)? else {
        return Ok(());
    };

    // Loading an unreadable configuration reports the problem, and a move must never fail an
    // update.
    let Ok(text) = String::from_utf8(bytes) else {
        return Ok(());
    };

    let Ok(mut document) = text.parse::<DocumentMut>() else {
        return Ok(());
    };

    if !normalize(document.as_table_mut()) {
        return Ok(());
    }

    crate::secure(&path, document.to_string().as_bytes())
}

/// TEXT, a whole configuration, with its old keys moved, so every reader understands a home
/// whose file has not been migrated yet, such as one whose binary was replaced by an installer.
pub(crate) fn normalized(text: String) -> String {
    let Ok(mut document) = text.parse::<DocumentMut>() else {
        return text;
    };

    if normalize(document.as_table_mut()) { document.to_string() } else { text }
}

/// Moves every old key in TABLE, a whole configuration. Returns whether anything changed.
pub(crate) fn normalize(table: &mut dyn TableLike) -> bool {
    let mut changed = false;

    for step in MOVES {
        changed |= relocate(table, step);

        if !step.shared {
            continue;
        }

        for group in ["channels", "clients"] {
            let Some(places) = table.get_mut(group).and_then(Item::as_table_like_mut) else {
                continue;
            };

            for (_, place) in places.iter_mut() {
                if let Some(place) = place.as_table_like_mut() {
                    changed |= relocate(place, step);
                }
            }
        }
    }

    changed
}

/// Moves STEP's key within TABLE. A key already at the new place wins, as the newer setting.
fn relocate(table: &mut dyn TableLike, step: &Move) -> bool {
    if !movable(table, step) {
        return false;
    }

    let Some(item) = take(table, step.from) else {
        return false;
    };

    if find(table, step.to).is_none() {
        put(table, step.to, item);
    }

    true
}

/// The moves TEXT still needs, as a hint for a configuration that no longer loads, such as one
/// edited by hand from older instructions after its home was normalized.
pub(crate) fn hint(text: &str) -> Option<String> {
    let document = text.parse::<DocumentMut>().ok()?;
    let table = document.as_table();

    let pending = MOVES
        .iter()
        .filter(|step| places(table, step).any(|place| movable(place, step)))
        .map(|step| format!("`{}` is now `{}`", step.from, step.to))
        .collect::<Vec<_>>();

    (!pending.is_empty()).then(|| format!("Configuration keys moved: {}.", pending.join(", ")))
}

/// The scopes STEP applies in: the top level, and each channel and client for a shared key.
fn places<'a>(table: &'a dyn TableLike, step: &Move) -> impl Iterator<Item = &'a dyn TableLike> {
    let groups = ["channels", "clients"].into_iter().filter(|_| step.shared);

    let nested = groups
        .filter_map(|group| table.get(group).and_then(Item::as_table_like))
        .flat_map(|places| places.iter().filter_map(|(_, place)| place.as_table_like()));

    std::iter::once(table).chain(nested)
}

fn movable(table: &dyn TableLike, step: &Move) -> bool {
    find(table, step.from).is_some_and(|item| !step.text || item.is_str())
}

fn find<'a>(table: &'a dyn TableLike, path: &str) -> Option<&'a Item> {
    let (parents, key) = split(path);
    let mut current = table;

    for parent in parents {
        current = current.get(parent)?.as_table_like()?;
    }

    current.get(key)
}

/// Removes the item at PATH, and a parent table it leaves empty, such as `[scheduler]`.
fn take(table: &mut dyn TableLike, path: &str) -> Option<Item> {
    let Some((parent, rest)) = path.split_once('.') else {
        return table.remove(path);
    };

    let child = table.get_mut(parent)?.as_table_like_mut()?;
    let item = take(child, rest);

    if child.is_empty() {
        table.remove(parent);
    }

    item
}

fn put(table: &mut dyn TableLike, path: &str, item: Item) {
    let Some((parent, rest)) = path.split_once('.') else {
        table.insert(path, item);
        return;
    };

    if table.get(parent).and_then(Item::as_table_like).is_none() {
        table.insert(parent, Item::Table(Table::new()));
    }

    if let Some(child) = table.get_mut(parent).and_then(Item::as_table_like_mut) {
        put(child, rest, item);
    }
}

fn split(path: &str) -> (Vec<&str>, &str) {
    let mut parts = path.split('.').collect::<Vec<_>>();
    let key = parts.pop().unwrap_or(path);

    (parts, key)
}

#[cfg(test)]
mod tests;
