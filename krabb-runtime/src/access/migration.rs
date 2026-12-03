//! The home schema step for 0.1.0-rc.11's presets: `chat` becomes `restricted`, and a home that
//! configured roles without choosing the owner's preset keeps `standard`, the owner's default
//! until then, instead of moving to the new `loose` default on update.

use std::path::Path;

use toml_edit::{DocumentMut, Item, TableLike, Value};

const OLD: &str = "chat";
const NEW: &str = "restricted";

/// The owner's default before 0.1.0-rc.11.
const KEPT: &str = "standard";

/// Applies the step to ROOT's configuration, keeping its comments and layout. A home without a
/// configuration, or one Krabb cannot read, is left as it is.
///
/// The caller owns the home while it migrates, so no other writer runs between the read and
/// the write. The update's recovery point covers the configuration wherever it lives.
pub(crate) fn apply(root: &Path) -> std::io::Result<()> {
    let path = crate::home::at(root, "config.toml");

    let Some(text) = crate::load_metadata(&path, crate::LOCK_LIMIT)? else {
        return Ok(());
    };

    // Loading an unreadable configuration reports the problem, and a rename must never fail an
    // update.
    let Ok(text) = String::from_utf8(text) else {
        return Ok(());
    };

    let Ok(mut document) = text.parse::<DocumentMut>() else {
        return Ok(());
    };

    let renamed = rename(document.as_table_mut());
    let kept = keep(document.as_table_mut());

    if !renamed && !kept {
        return Ok(());
    }

    crate::secure(&path, document.to_string().as_bytes())
}

/// Renames the presets in one configuration scope: its own `preset`, its `roles`, and those of
/// the channels and clients it holds. Returns whether anything changed.
fn rename(table: &mut dyn TableLike) -> bool {
    let mut changed = false;

    if let Some(preset) = table.get_mut("preset") {
        changed |= value(preset);
    }

    if let Some(roles) = table.get_mut("roles").and_then(Item::as_table_like_mut) {
        for (_, role) in roles.iter_mut() {
            changed |= match role.as_table_like_mut() {
                Some(setting) => setting.get_mut("preset").is_some_and(value),
                None => value(role),
            };
        }
    }

    for group in ["channels", "clients"] {
        let Some(places) = table.get_mut(group).and_then(Item::as_table_like_mut) else {
            continue;
        };

        for (_, place) in places.iter_mut() {
            if let Some(place) = place.as_table_like_mut() {
                changed |= rename(place);
            }
        }
    }

    changed
}

/// Renames ITEM when it is the string `chat`, keeping the comments around it.
fn value(item: &mut Item) -> bool {
    let Some(current) = item.as_value_mut() else {
        return false;
    };

    if current.as_str() != Some(OLD) {
        return false;
    }

    let decor = current.decor().clone();
    let mut renamed = Value::from(NEW);

    *renamed.decor_mut() = decor;
    *current = renamed;

    true
}

/// Saves the owner's former default as the top-level preset when the configuration uses
/// presets or roles but never chose the owner's preset. Without any, Krabb keeps its behavior
/// from before presets and no role default applies, so nothing is added.
fn keep(table: &mut dyn TableLike) -> bool {
    if table.contains_key("preset") || owner(table) || !configured(table) {
        return false;
    }

    table.insert("preset", Item::Value(Value::from(KEPT)));

    true
}

/// Whether `[roles]` chooses the owner's preset, bare or in a table.
fn owner(table: &dyn TableLike) -> bool {
    let Some(owner) =
        table.get("roles").and_then(Item::as_table_like).and_then(|roles| roles.get("owner"))
    else {
        return false;
    };

    match owner.as_table_like() {
        Some(setting) => setting.contains_key("preset"),
        None => owner.is_value(),
    }
}

/// Whether any scope sets a preset or a role, as Krabb's presets need. An empty `roles` table
/// sets nothing, as Krabb itself reads it.
fn configured(table: &dyn TableLike) -> bool {
    let own = |scope: &dyn TableLike| {
        let roles = scope.get("roles").and_then(Item::as_table_like);

        scope.contains_key("preset") || roles.is_some_and(|roles| !roles.is_empty())
    };

    if own(table) {
        return true;
    }

    ["channels", "clients"].into_iter().any(|group| {
        table.get(group).and_then(Item::as_table_like).is_some_and(|places| {
            places.iter().any(|(_, place)| place.as_table_like().is_some_and(own))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn migrated(text: &str) -> String {
        let mut document = text.parse::<DocumentMut>().unwrap();

        rename(document.as_table_mut());
        keep(document.as_table_mut());

        document.to_string()
    }

    #[test]
    fn renames_chat_presets_everywhere_and_nothing_else() {
        let text = r#"preset = "chat" # everyone talks only
visibility = "chat"

[roles]
guest = "chat"
member = { preset = "chat", visibility = "chat" }

[roles.admin]
preset = "loose"

[channels.discord]
preset = "chat"

[channels.discord.roles.member]
preset = "chat"

[clients.partner]
preset = "chat"
chat = "chat"
"#;

        let expected = r#"preset = "restricted" # everyone talks only
visibility = "chat"

[roles]
guest = "restricted"
member = { preset = "restricted", visibility = "chat" }

[roles.admin]
preset = "loose"

[channels.discord]
preset = "restricted"

[channels.discord.roles.member]
preset = "restricted"

[clients.partner]
preset = "restricted"
chat = "chat"
"#;

        assert_eq!(migrated(text), expected);
    }

    #[test]
    fn a_home_with_roles_but_no_owner_preset_keeps_standard() {
        let roles =
            "[channels.telegram]\nowner = \"7\"\n\n[channels.telegram.roles]\nadmin = \"loose\"\n";

        assert!(migrated(roles).starts_with("preset = \"standard\"\n"), "{}", migrated(roles));

        for untouched in [
            "[channels.telegram]\nowner = \"7\"\n",
            "preset = \"loose\"\n\n[roles]\nadmin = \"standard\"\n",
            "[roles]\nowner = \"hardened\"\n",
            "[roles.owner]\npreset = \"loose\"\n",
            "roles = { owner = \"loose\" }\n",
            "[roles]\n",
            "[channels.telegram]\nroles = {}\n",
        ] {
            assert_eq!(migrated(untouched), untouched);
        }
    }

    #[test]
    fn an_owner_table_without_a_preset_still_keeps_standard() {
        let text = "[roles.owner]\nelevation = \"packages\"\n";

        assert!(migrated(text).starts_with("preset = \"standard\"\n"), "{}", migrated(text));
    }

    #[test]
    fn migrates_the_file_in_a_home_and_leaves_others_alone() {
        let root = crate::tests::test_root("access-migration");

        std::fs::create_dir_all(&root).unwrap();
        apply(&root).unwrap();

        assert!(!root.join("config.toml").exists());

        std::fs::write(root.join("config.toml"), "not toml\n").unwrap();
        apply(&root).unwrap();

        assert_eq!(std::fs::read_to_string(root.join("config.toml")).unwrap(), "not toml\n");

        std::fs::write(root.join("config.toml"), "[roles]\nguest = \"chat\"\n").unwrap();
        apply(&root).unwrap();

        let saved = std::fs::read_to_string(root.join("config.toml")).unwrap();

        assert_eq!(saved, "preset = \"standard\"\n[roles]\nguest = \"restricted\"\n");
    }
}
