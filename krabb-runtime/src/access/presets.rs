//! The home schema step that renames the `chat` preset to `restricted` in `config.toml`.

use super::*;

use toml_edit::{DocumentMut, Item, TableLike, Value};

const OLD: &str = "chat";
const NEW: &str = "restricted";

/// Rewrites every preset named `chat` in ROOT's configuration, keeping its comments and layout.
/// A home without a configuration, or with no such preset, is left as it is.
pub(crate) fn rename(root: &Path) -> std::io::Result<()> {
    let path = crate::home::at(root, "config.toml");

    let Some(text) = crate::load_metadata(&path, crate::LOCK_LIMIT)? else {
        return Ok(());
    };

    // A configuration Krabb cannot read stays as it is: loading it reports the problem, and a
    // rename must never fail an update.
    let Ok(text) = String::from_utf8(text) else {
        return Ok(());
    };

    let Ok(mut document) = text.parse::<DocumentMut>() else {
        return Ok(());
    };

    if !scope(document.as_table_mut()) {
        return Ok(());
    }

    crate::secure(&path, document.to_string().as_bytes())
}

/// Renames the presets in one configuration scope: its own `preset`, its `roles`, and those of
/// the channels and clients it holds. Returns whether anything changed.
fn scope(table: &mut dyn TableLike) -> bool {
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
                changed |= scope(place);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn renamed(text: &str) -> String {
        let mut document = text.parse::<DocumentMut>().unwrap();

        scope(document.as_table_mut());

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

        assert_eq!(renamed(text), expected);
    }

    #[test]
    fn leaves_a_configuration_without_chat_presets_untouched() {
        let text = "preset = \"loose\"\n\n[channels.telegram]\nowner = \"7\"\n";
        let mut document = text.parse::<DocumentMut>().unwrap();

        assert!(!scope(document.as_table_mut()));
        assert_eq!(document.to_string(), text);
    }

    #[test]
    fn renames_the_file_in_a_home_and_skips_a_home_without_one() {
        let root = std::env::temp_dir().join(format!("krabb-presets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);

        std::fs::create_dir_all(&root).unwrap();
        rename(&root).unwrap();

        assert!(!root.join("config.toml").exists());

        std::fs::write(root.join("config.toml"), "not toml\n").unwrap();
        rename(&root).unwrap();

        assert_eq!(std::fs::read_to_string(root.join("config.toml")).unwrap(), "not toml\n");

        std::fs::write(root.join("config.toml"), "preset = \"chat\"\n").unwrap();
        rename(&root).unwrap();

        let saved = std::fs::read_to_string(root.join("config.toml")).unwrap();

        assert_eq!(saved, "preset = \"restricted\"\n");

        std::fs::remove_dir_all(root).unwrap();
    }
}
