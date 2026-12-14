use toml_edit::DocumentMut;

use super::normalize;

fn moved(text: &str) -> (bool, String) {
    let mut document = text.parse::<DocumentMut>().unwrap();
    let changed = normalize(document.as_table_mut());

    (changed, document.to_string())
}

fn parsed(text: &str) -> toml::Value {
    toml::from_str(text).unwrap()
}

#[test]
fn old_keys_move_to_their_groups_everywhere_they_apply() {
    let old = r#"
name = "Krabb"
update = "auto"
updates = "frequent"
hatch = "admin"
shares = ["*"]

[scheduler]
timezone = "Europe/Rome"
missed = "replay"

[channels.telegram]
updates = "off"

[clients.tui]
updates = "quiet"
"#;

    let (changed, text) = moved(old);

    let expected = parsed(
        r#"
name = "Krabb"
progress = "frequent"
timezone = "Europe/Rome"

[updates]
plugins = "auto"

[schedules]
missed = "replay"

[personality]
role = "admin"

[secrets]
shared = ["*"]

[channels.telegram]
progress = "off"

[clients.tui]
progress = "quiet"
"#,
    );

    assert!(changed);
    assert_eq!(parsed(&text), expected);
}

#[test]
fn a_normalized_configuration_is_left_as_it_is() {
    let (_, once) = moved("update = \"check\"\nupdates = \"off\"\n");
    let (changed, twice) = moved(&once);

    assert!(!changed);
    assert_eq!(once, twice);
}

#[test]
fn a_key_already_at_its_new_place_wins() {
    let (changed, text) = moved("hatch = \"member\"\n\n[personality]\nrole = \"owner\"\n");

    assert!(changed);
    assert_eq!(parsed(&text), parsed("[personality]\nrole = \"owner\"\n"));
}

#[test]
fn comments_and_other_keys_survive_a_move() {
    let (_, text) = moved("# my agent\nname = \"Crab\"\nupdate = \"off\"\n");

    assert!(text.starts_with("# my agent\nname = \"Crab\"\n"), "{text}");
    assert_eq!(parsed(&text), parsed("name = \"Crab\"\n[updates]\nplugins = \"off\"\n"));
}

#[test]
fn a_configuration_with_old_keys_names_where_they_went() {
    let hint = super::hint("update = \"off\"\n[scheduler]\nmissed = \"skip\"\n").unwrap();

    assert!(hint.contains("`update` is now `updates.plugins`"));
    assert!(hint.contains("`scheduler.missed` is now `schedules.missed`"));
    assert_eq!(super::hint("[updates]\nplugins = \"off\"\n"), None);

    let channel = super::hint("[channels.telegram]\nupdates = \"off\"\n").unwrap();

    assert!(channel.contains("`updates` is now `progress`"));
}

#[test]
fn an_invalid_configuration_names_its_real_error_and_the_moved_keys() {
    let error = crate::config::parse("update = \"off\"\nname = 7\n").unwrap_err().to_string();

    assert!(error.contains("name = 7"), "{error}");
    assert!(error.contains("`update` is now `updates.plugins`"), "{error}");
}
