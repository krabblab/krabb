use super::*;

const TOKEN: &str = "KRABB_TELEGRAM_TOKEN";

fn entry(capability: &str, variables: &[&str]) -> crate::Entry {
    crate::Entry {
        source: "fixture".into(),
        revision: String::new(),
        pinned: false,
        default: false,
        hash: String::new(),
        version: "0.1.0".into(),
        protocol: krabb_core::types::Protocol::CURRENT,
        capabilities: vec![capability.into()],
        permissions: vec![],
        variables: variables.iter().map(|name| (*name).into()).collect(),
        settings: Vec::new(),
        linked: false,
        commands: Vec::new(),
        state: None,
    }
}

/// A daemon over a home with CONFIG, two providers, and a Telegram channel that is not running.
fn home(label: &str, config: &str) -> State {
    let mut state = state_at(label);

    let _ = std::fs::remove_dir_all(&state.home);

    for id in ["codex", "openai", "telegram"] {
        let bin = state.home.join("plugins").join(id).join("bin");

        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join(crate::plugin_name(id)), "must never be executed").unwrap();
    }

    let plugins = BTreeMap::from([
        ("codex".into(), entry("model", &[])),
        ("openai".into(), entry("model", &["KRABB_OPENAI_KEY"])),
        ("telegram".into(), entry("channel", &[TOKEN])),
    ]);

    crate::save_lock_at(&state.home, &crate::Lock { plugins }).unwrap();
    krabb_file::save(state.home.join("config.toml"), config).unwrap();
    state.config = crate::load_config_at(&state.home).unwrap();

    state
}

async fn read(state: &State) -> serde_json::Value {
    let request = IpcRequest::call(1, "secret", "settings.read", json!({}));

    super::super::settings::read(&request, state).await.result.unwrap()
}

async fn write(state: &State, params: serde_json::Value) -> Result<serde_json::Value, String> {
    let request = IpcRequest::call(1, "secret", "settings.write", params);
    let response = super::super::settings::write(&request, state).await;

    response.error.map_or_else(|| Ok(response.result.unwrap()), |error| Err(error.message))
}

fn saved(state: &State) -> String {
    std::fs::read_to_string(state.home.join("config.toml")).unwrap()
}

#[tokio::test]
async fn settings_say_what_is_set_without_ever_showing_a_secret() {
    let state = home("settings-secret", "[channels.telegram]\nowner = \"42\"\n");

    crate::credentials::update(
        &crate::credentials::path(&state.home),
        &crate::credentials::key_path(&state.home),
        BTreeMap::from([(TOKEN.to_owned(), "123:very-secret-token".to_owned())]),
        &[],
        Some(false),
    )
    .unwrap();

    let value = read(&state).await;
    let text = value.to_string();

    assert!(!text.contains("very-secret") && !text.contains("123:"), "{text}");
    assert_eq!(value["channels"][0]["secrets"][0], json!({"name": TOKEN, "set": true}));
    assert!(value["text"].as_str().unwrap().contains("KRABB_TELEGRAM_TOKEN: set."));
    assert_eq!(value["restart"], false);

    let _ = std::fs::remove_dir_all(&state.home);
}

#[tokio::test]
async fn the_checklist_ticks_off_a_provider_and_a_real_first_chat() {
    let state = home("settings-steps", "provider = \"missing\"\n");

    let done = |value: &serde_json::Value| {
        value["steps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|step| step["done"] == true)
            .collect::<Vec<_>>()
    };

    let value = read(&state).await;

    assert_eq!(done(&value), [false, false, false]);
    assert_eq!(value["steps"][0]["next"], "krabb init provider");

    // Installed but not running, so its setup is what is left.

    assert_eq!(value["steps"][1]["next"], "krabb plugin setup telegram");

    write(&state, json!({"setting": "provider", "value": "openai"})).await.unwrap();

    let message = |id: &str, role, text: &str| Message {
        id: id.into(),
        session: "tui-main".into(),
        role,
        sender: None,
        content: vec![Content::Text { text: text.into() }],
    };

    let append = |message| {
        let mut store = state.sessions.lock().unwrap();

        store.ensure("tui-main", "default").unwrap();
        store.append("tui-main", message).unwrap();
    };

    append(message("one", Role::User, "/status"));
    append(message("two", Role::Assistant, "Running."));

    assert_eq!(done(&read(&state).await), [true, false, false], "a command is not a chat");

    append(message("three", Role::User, "Hello"));
    append(message("four", Role::Assistant, "Hi."));

    assert_eq!(done(&read(&state).await), [true, false, true]);

    let _ = std::fs::remove_dir_all(&state.home);
}

#[tokio::test]
async fn a_new_model_is_checked_saved_and_used_without_a_restart() {
    let state = home("settings-model", "provider = \"openai\"\n");
    let before = saved(&state);

    for bad in ["", "two words", "line\nbreak"] {
        let error = write(&state, json!({"setting": "model", "value": bad})).await.unwrap_err();

        assert!(error.contains("model ID"), "{error}");
    }

    assert_eq!(saved(&state), before);

    let value = write(&state, json!({"setting": "model", "value": "gpt-next"})).await.unwrap();

    assert_eq!(value["provider"], "openai");
    assert!(saved(&state).contains("model = \"gpt-next\""));

    let policy = state.plugins.selection.lock().unwrap().clone().unwrap();

    assert_eq!(policy.channel("telegram"), ("openai".into(), "gpt-next".into()));
    assert_eq!(read(&state).await["restart"], false);

    let _ = std::fs::remove_dir_all(&state.home);
}

#[tokio::test]
async fn a_new_provider_must_be_installed_and_never_keeps_the_old_model() {
    let state = home("settings-provider", "provider = \"openai\"\nmodel = \"gpt-next\"\n");
    let error = write(&state, json!({"setting": "provider", "value": "gemini"})).await.unwrap_err();

    assert!(error.contains("Ready providers: codex, openai"), "{error}");
    assert!(saved(&state).contains("gpt-next"));

    write(&state, json!({"setting": "provider", "value": "codex"})).await.unwrap();

    let config = crate::load_config_at(&state.home).unwrap();

    assert_eq!(config.provider.as_deref(), Some("codex"));
    assert_eq!(config.model.as_deref(), Some("default"));

    let _ = std::fs::remove_dir_all(&state.home);
}

#[tokio::test]
async fn risky_access_waits_for_a_yes_and_leaving_it_takes_the_admin_rights_back() {
    use crate::access::{Elevation, Preset, Role};

    let state = home("settings-access", "preset = \"standard\"\n");

    let owner =
        || crate::access::layered(&crate::load_config_at(&state.home).unwrap(), Role::Owner, None);

    let risky = json!({"setting": "access", "value": "unrestricted"});
    let asked = write(&state, risky).await.unwrap();

    assert_eq!(asked["saved"], false);
    assert!(asked["text"].as_str().unwrap().contains("/settings access unrestricted confirm"));
    assert_eq!(owner().preset, Preset::Standard);

    let agreed = json!({"setting": "access", "value": "unrestricted", "confirmed": true});

    write(&state, agreed).await.unwrap();

    assert_eq!((owner().preset, owner().elevation), (Preset::Unrestricted, Elevation::Full));
    assert_eq!(read(&state).await["restart"], true);

    write(&state, json!({"setting": "access", "value": "hardened"})).await.unwrap();

    assert_eq!(
        (owner().preset, owner().elevation),
        (Preset::Hardened, Preset::Hardened.elevation())
    );

    assert_ne!(owner().elevation, Elevation::Full);

    let unknown = write(&state, json!({"setting": "access", "value": "root"})).await.unwrap_err();

    assert!(unknown.contains("restricted, hardened"), "{unknown}");

    let _ = std::fs::remove_dir_all(&state.home);
}

#[tokio::test]
async fn channels_change_their_owner_chats_and_model_and_keep_the_rest() {
    let config = "[channels.telegram]\nallow = [\"-100\"]\nmention = \"@krabb\"\n";
    let state = home("settings-channel", config);

    let change = |field: &str, value: &str| json!({"setting": "channel", "channel": "telegram", "field": field, "value": value});

    write(&state, change("owner", "42")).await.unwrap();
    write(&state, change("allow", "-200")).await.unwrap();
    write(&state, change("allow", "-200")).await.unwrap();
    write(&state, change("remove", "-100")).await.unwrap();

    let config = crate::load_config_at(&state.home).unwrap();
    let telegram = &config.channels["telegram"];

    assert_eq!(telegram.owner.as_deref(), Some("42"));
    assert_eq!(telegram.allow, ["-200"]);
    assert_eq!(telegram.mention.as_deref(), Some("@krabb"));
    assert_eq!(read(&state).await["restart"], true);

    write(&state, change("model", "gpt-small")).await.unwrap();

    let policy = state.plugins.selection.lock().unwrap().clone().unwrap();

    assert_eq!(policy.channel("telegram").1, "gpt-small");

    let before = saved(&state);

    for (params, expected) in [
        (change("token", "x"), "owner, allow, remove, or model"),
        (
            json!({"setting": "channel", "channel": "slack", "field": "owner", "value": "1"}),
            "No channel is named slack",
        ),
        (json!({"setting": "shell", "value": "true"}), "Unknown setting"),
    ] {
        let error = write(&state, params).await.unwrap_err();

        assert!(error.contains(expected), "{error}");
    }

    assert_eq!(saved(&state), before);

    let _ = std::fs::remove_dir_all(&state.home);
}
