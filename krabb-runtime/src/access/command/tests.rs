use super::*;

fn config(text: &str) -> Config {
    toml::from_str(text).unwrap()
}

#[test]
fn settings_land_in_the_right_section_and_unknown_places_fail() {
    let config = config("[channels.telegram]\nowner = 'ada'\n");

    assert_eq!(key(&config, "global", Role::Admin).unwrap(), "roles.admin");
    assert_eq!(key(&config, "telegram", Role::Member).unwrap(), "channels.telegram.roles.member");
    assert_eq!(key(&config, "tui", Role::Owner).unwrap(), "clients.tui.roles.owner");

    assert!(
        key(&config, "carrier-pigeon", Role::Guest).unwrap_err().to_string().contains("No channel")
    );
}

#[test]
fn more_than_the_default_states_its_risk_once() {
    assert_eq!(risk(Role::Admin, Preset::Standard, None), None);
    assert_eq!(risk(Role::Member, Preset::Hardened, Some(Elevation::None)), None);

    let loose = risk(Role::Guest, Preset::Loose, None).unwrap();
    let root = risk(Role::Owner, Preset::Standard, Some(Elevation::Full)).unwrap();

    assert!(loose.contains("guest") && loose.contains("default (restricted)"));
    assert!(root.contains("full admin rights"));
}

#[test]
fn the_list_shows_every_role_in_every_place() {
    let config = config("preset = 'standard'\n[channels.telegram.roles]\nadmin = 'loose'\n");
    let text = listing_with(&config, &places(&config), true);

    assert!(text.starts_with(
        "Global access\n├─ owner: standard preset\n│  ├─ Files: the shared workspace, enforced \
         by a sandbox\n│  ├─ Admin rights: none\n│  ├─ Sees: this conversation only\n│  └─ \
         Provider search: allowed\n\n"
    ));

    let telegram = text.split("\n\nAccess in channels.telegram\n").nth(1).unwrap_or_default();

    assert!(telegram.starts_with("├─ owner: standard preset"));
    assert!(telegram.contains("├─ admin: loose preset\n│  ├─ Files: the workspace, and reading"));
    assert!(telegram.contains("│  ├─ Admin rights: system packages\n"));
    assert!(telegram.contains("├─ member: hardened preset\n│  ├─ Files: the conversation's own"));
    assert!(telegram.contains("└─ guest: restricted preset\n   ├─ Files: none\n"));
    assert!(telegram.ends_with("   └─ Provider search: not allowed"));
    assert!(!text.contains("advisory"));

    let quiet = self::config("preset = 'standard'\n[channels.telegram]\nsearch = false\n");
    let quiet = listing_with(&quiet, &places(&quiet), true);
    let telegram = quiet.split("channels.telegram").nth(1).unwrap_or_default();

    assert!(telegram.contains("search: not allowed") && !telegram.contains("search: allowed"));

    let advisory = listing_with(&config, &places(&config), false);

    assert!(advisory.contains("Files: the shared workspace, advisory, no sandbox"));
    assert_eq!(advisory.matches("File limits are advisory").count(), 1, "said once");
    assert!(advisory.ends_with("commands can open any file this user can."));

    let open = self::config(
        "preset = 'standard'\n[roles]\nowner = { preset = 'standard', files = 'system', \
         elevation = 'full' }\n",
    );

    assert!(
        listing_with(&open, &places(&open), true)
            .contains("Files: the workspace, and reading the whole filesystem, unconfined")
    );

    let legacy = Config::default();

    assert!(listing(&legacy, &places(&legacy)).ends_with("Choose one with `krabb init preset`."));
}

#[test]
fn names_are_checked_before_anything_is_saved() {
    assert!(
        parse::<Role>("root", "role", "owner")
            .unwrap_err()
            .to_string()
            .contains("Unknown role root")
    );

    assert_eq!(parse::<Preset>("loose", "preset", "").unwrap(), Preset::Loose);
}

#[test]
fn a_set_role_is_saved_and_read_back() {
    let root = crate::tests::test_root("access-set");

    crate::home::init_at(&root).unwrap();

    let set = |role: &str, preset: &str, elevation: Option<&str>| Command::Set {
        place: "global".into(),
        role: role.into(),
        preset: preset.into(),
        elevation: elevation.map(str::to_owned),
        yes: true,
    };

    run(set("member", "standard", None), &root, true).unwrap();
    run(set("admin", "standard", Some("services")), &root, true).unwrap();

    let config = crate::load_config_at(&root).unwrap();

    assert_eq!(layered(&config, Role::Member, None).preset, Preset::Standard);
    assert_eq!(layered(&config, Role::Admin, None).elevation, Elevation::Services);

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn saving_an_admin_level_keeps_the_rest_of_the_role() {
    let root = crate::tests::test_root("access-elevation");

    crate::home::init_at(&root).unwrap();
    crate::save_setting(&root, "roles.owner", "loose".into()).unwrap();

    save_elevation(&root, Role::Owner, Elevation::Services).unwrap();

    let config = crate::load_config_at(&root).unwrap();
    let grant = layered(&config, Role::Owner, None);

    assert_eq!((grant.preset, grant.elevation), (Preset::Loose, Elevation::Services));

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn setting_a_preset_keeps_the_roles_other_settings() {
    let root = crate::tests::test_root("access-merge");

    crate::home::init_at(&root).unwrap();

    let table = "{ preset = 'hardened', elevation = 'packages', files = 'folder' }";

    crate::save_setting(&root, "roles.admin", table.parse().unwrap()).unwrap();
    save(&root, "global", Role::Admin, Preset::Standard, None).unwrap();

    let config = crate::load_config_at(&root).unwrap();
    let setting = config.roles[&Role::Admin];

    assert_eq!(setting.preset, Some(Preset::Standard));
    assert_eq!(setting.elevation, Some(Elevation::Packages));
    assert_eq!(setting.files, Some(super::super::Files::Folder));

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn the_unrestricted_preset_states_its_reach_and_clears_narrower_settings() {
    let full = risk(Role::Member, Preset::Unrestricted, None).unwrap();
    let lowered = risk(Role::Member, Preset::Unrestricted, Some(Elevation::None)).unwrap();

    assert!(full.contains("whole machine") && full.contains("as root"), "{full}");
    assert!(lowered.contains("whole machine") && !lowered.contains("as root"), "{lowered}");

    let root = crate::tests::test_root("access-unrestricted");

    std::fs::create_dir_all(&root).unwrap();

    std::fs::write(
        root.join("config.toml"),
        "[roles.owner]\npreset = 'loose'\nfiles = 'workspace'\nelevation = 'none'\n",
    )
    .unwrap();

    save(&root, "global", Role::Owner, Preset::Unrestricted, None).unwrap();

    let config = crate::load_config_at(&root).unwrap();
    let owner = config.roles[&Role::Owner];

    assert_eq!(
        (owner.preset, owner.files, owner.elevation),
        (Some(Preset::Unrestricted), Some(Files::System), Some(Elevation::Full))
    );

    assert!(
        presets().starts_with("restricted, hardened") && presets().ends_with("or unrestricted")
    );
}

#[test]
fn a_role_written_back_keeps_its_search_setting() {
    let kept = RoleSetting {
        preset: Some(Preset::Standard),
        search: Some(true),
        ..RoleSetting::default()
    };

    let written = value(kept).to_string();

    assert!(
        written.contains("preset = \"standard\"") && written.contains("search = true"),
        "{written}"
    );

    let bare = RoleSetting { preset: Some(Preset::Standard), ..RoleSetting::default() };

    assert_eq!(value(bare).to_string(), "\"standard\"");
}
