use super::*;
use crate::access::Role;
use crate::access::rules::Rule;
use serde_json::json;

/// The configuration of a home with a client that has a token, a comment, and settings no
/// Krabbfile below holds.
fn home_text(token: &str) -> String {
    format!(
        "# Mine.\n\
         name = \"Krabb\"\n\
         provider = \"openai\"\n\
         model = \"gpt-next\"\n\
         preset = \"standard\"\n\n\
         [backups]\n\
         keep = 3\n\n\
         [channels.telegram]\n\
         owner = \"42\"\n\
         allow = [\"-100\"]\n\n\
         [agents.travel]\n\
         provider = \"openai\"\n\n\
         [clients.partner]\n\
         agents = [\"travel\"]\n\
         token = \"{token}\"\n"
    )
}

/// A Krabbfile that holds what HOME does, without its token and with FROM replaced by TO.
fn held_text(from: &str, to: &str) -> String {
    let home = home_text("").replace("token = \"\"\n", "");

    assert!(home.contains(from), "{from}");

    let table: toml::Table = toml::from_str(&home.replace(from, to)).unwrap();

    toml::to_string(&toml::Table::from_iter([("config".to_owned(), table.into())])).unwrap()
}

fn token() -> String {
    crate::remote::hash("not-a-real-token")
}

fn rule(scope: &str, command: &str) -> Rule {
    Rule::new(scope, "shell_run", &json!({"command": command}), Role::Owner).unwrap()
}

fn entry(version: &str, source: &str) -> Entry {
    serde_json::from_value(json!({
        "source": source, "revision": "", "hash": "", "version": version,
        "protocol": Protocol::CURRENT, "capabilities": ["tool"], "permissions": [],
    }))
    .unwrap()
}

fn locked(source: &str) -> Lock {
    Lock { plugins: BTreeMap::from([("tools".to_owned(), entry("0.1.0", source))]) }
}

/// The plan for importing a Krabbfile with TEXT below its version into a home with HOME.
fn plan(text: &str, home: Option<&str>, lock: &Lock) -> Result<Plan, PluginError> {
    let source = format!("version = \"0.1\"\n{text}");

    let source =
        if source.contains("plugins") { source } else { format!("plugins = []\n{source}") };

    let folder = crate::tests::test_root("krabbfile-plan");
    let path = folder.join("Krabbfile");

    std::fs::create_dir_all(&folder)?;
    std::fs::write(&path, source)?;

    let (file, held) = load_krabbfile(&path)?;
    let _ = std::fs::remove_dir_all(folder);

    Plan::new(&file, &held, home, lock)
}

/// HOME with RULES saved in it.
fn with_rules(home: String, rules: &[Rule]) -> String {
    let listed = toml::to_string(&BTreeMap::from([("rules", rules)])).unwrap();

    format!("{home}\n{listed}")
}

#[test]
fn an_import_changes_the_settings_and_keeps_approvals_and_tokens() {
    let rules = [rule("telegram:42", "cargo test"), rule("tui", "cargo fmt")];
    let home = with_rules(home_text(&token()), &rules);
    let held = held_text("name = \"Krabb\"", "name = \"Pinchy\"\ntimezone = \"Europe/Rome\"");
    let plan = plan(&held, Some(&home), &locked("official")).unwrap();
    let after: Config = toml::from_str(&plan.text).unwrap();

    assert_eq!(after.name, "Pinchy");
    assert_eq!(after.timezone.as_deref(), Some("Europe/Rome"));
    assert_eq!(after.clients["partner"].token, Some(token()));
    assert_eq!(after.rules, rules);
    assert!(plan.text.starts_with("# Mine.\n"), "{}", plan.text);

    assert_eq!((plan.kept.len(), plan.forgotten.len()), (2, 0));
    assert_eq!(plan.clients, ["partner"]);
    assert!(plan.reaching.is_empty() && plan.revoked.is_empty());

    let listing = plan.listing();

    assert!(listing.contains("name: Pinchy, was Krabb"), "{listing}");
    assert!(listing.contains("timezone: added"), "{listing}");
    assert!(!listing.contains("backups"), "{listing}");
    assert!(listing.contains("stay installed: tools."), "{listing}");

    assert!(
        plan.outcome().contains("2 saved approvals for telegram:42, tui, the token of partner")
    );
}

#[test]
fn what_the_krabbfile_no_longer_names_goes_with_its_approvals_and_token() {
    let rules = [
        rule("telegram:42", "cargo test"),
        rule("partner", "cargo doc"),
        rule("discord:7", "make"),
        rule("tui", "cargo fmt"),
    ];

    let home = with_rules(
        home_text(&token())
            .replace("[backups]", "[roles.member]\npreset = \"standard\"\n\n[backups]"),
        &rules,
    );

    let mut lock = locked("official");

    lock.plugins.insert(
        "telegram".into(),
        Entry { capabilities: vec!["channel".into()], ..entry("0.1.0", "official") },
    );

    let gone = plan("[config]\nprovider = \"openai\"\npreset = \"standard\"\n", Some(&home), &lock)
        .unwrap();

    let after: Config = toml::from_str(&gone.text).unwrap();

    assert!(after.channels.is_empty() && after.clients.is_empty() && after.roles.is_empty());
    assert!(!gone.text.contains(&token()));

    // Nobody ever configured Discord here, so its approval has no place to apply either.

    assert_eq!(gone.revoked, ["partner"]);
    assert!(gone.kept.is_empty(), "the rights of a role changed, so even the terminal asks again");

    let same_roles = "[config]\nprovider = \"openai\"\npreset = \"standard\"\n\n\
                      [config.roles.member]\npreset = \"standard\"\n";

    let quiet = plan(same_roles, Some(&home), &lock).unwrap();

    assert_eq!(quiet.kept, rules[3..], "the terminal is always there");
    assert_eq!(after.rules, gone.kept);
    assert_eq!(gone.closed, ["telegram"]);
    assert_eq!(gone.unnamed, ["telegram", "tools"]);

    let listing = gone.listing();

    for line in [
        "channels.telegram: removed",
        "clients.partner: removed",
        "roles.member: removed",
        "agents.travel: removed",
        "The token of client partner ends",
        "Approval telegram:42 forgotten",
        "Approval partner forgotten",
        "Approval discord:7 forgotten",
        "Channel telegram accepts no messages until",
        "stay installed: telegram, tools.",
    ] {
        assert!(listing.contains(line), "{line}\n{listing}");
    }

    let shown = json!(gone.changes).to_string();

    assert!(shown.contains(r#""change":"removed""#) && !shown.contains("gpt-next"), "{shown}");

    // A client that comes with a token of its own is named without it.
    let held = format!(
        "[config]\nprovider = \"openai\"\n\n[config.clients.partner]\ntoken = \"{}\"\n",
        token()
    );

    let brought = plan(&held, Some(&gone.text), &lock).unwrap();
    let shown = json!(brought.changes).to_string() + &brought.listing() + &brought.outcome();

    assert!(brought.text.contains(&token()), "the token itself is imported");
    assert!(shown.contains("clients.partner") && !shown.contains(&token()), "{shown}");

    // The same names again bring neither back.
    let again = plan(&held_text("keep = 3", "keep = 4"), Some(&gone.text), &lock).unwrap();
    let after: Config = toml::from_str(&again.text).unwrap();

    assert_eq!(after.clients["partner"].token, None);
    assert!(after.rules.is_empty(), "{:?}", after.rules);
}

#[test]
fn an_approval_goes_with_the_group_chat_it_was_given_in() {
    let rules = [rule("telegram:-100", "cargo test"), rule("telegram:42", "cargo test")];
    let home = with_rules(home_text(&token()), &rules);
    let held = held_text("allow = [\"-100\"]", "allow = [\"-200\"]");
    let plan = plan(&held, Some(&home), &locked("official")).unwrap();

    assert_eq!(plan.forgotten, rules[..1]);
    assert_eq!(plan.kept, rules[1..]);
}

#[test]
fn a_client_token_of_this_home_wins_and_is_never_shown() {
    let other = crate::remote::hash("another-made-up-token");

    let held = held_text(
        "provider = \"openai\"\n\n[clients.partner]\n",
        &format!("provider = \"anthropic\"\n\n[clients.partner]\ntoken = \"{other}\"\n"),
    );

    let plan = plan(&held, Some(&home_text(&token())), &Lock::default()).unwrap();
    let after: Config = toml::from_str(&plan.text).unwrap();

    assert_eq!(after.clients["partner"].token, Some(token()));
    assert_eq!(plan.reaching, ["partner"], "its agent answers with another provider now");

    let listing = plan.listing();

    assert!(listing.contains("Client partner keeps its token"), "{listing}");
    assert!(!listing.contains(&other) && !listing.contains(&token()), "{listing}");
    assert!(!json!(plan.changes).to_string().contains(&token()));
}

#[test]
fn an_approval_goes_when_the_access_it_was_given_under_changes() {
    let rules = [rule("telegram:42", "cargo test"), rule("tui", "cargo fmt")];
    let home = with_rules(home_text(&token()), &rules);

    for (from, to) in [
        ("owner = \"42\"", "owner = \"99\""),
        ("owner = \"42\"", "owner = \"42\"\nmember = [\"7\"]"),
        ("owner = \"42\"", "owner = \"42\"\nshell = false"),
        ("owner = \"42\"", "owner = \"42\"\nroles = { owner = \"loose\" }"),
    ] {
        let held = held_text(from, to);
        let plan = plan(&held, Some(&home), &locked("official")).unwrap();
        let after: Config = toml::from_str(&plan.text).unwrap();

        assert_eq!(after.rules, rules[1..], "{to}");
        assert_eq!(plan.forgotten, rules[..1], "{to}");
        assert!(plan.listing().contains("Approval telegram:42 forgotten"), "{to}");
        assert!(plan.outcome().contains("Forgot 1 saved approval"), "{to}");
    }

    // The preset is behind every place, so no approval outlives a new one.
    let held = held_text("preset = \"standard\"", "preset = \"loose\"");

    let wider = plan(&held, Some(&home), &locked("official")).unwrap();

    assert_eq!(wider.forgotten, rules);
    assert!(!wider.text.contains("rules"), "{}", wider.text);
}

#[test]
fn an_approval_goes_when_its_tools_come_from_another_source() {
    let rules = [rule("tui", "cargo fmt")];
    let home = with_rules(home_text(&token()), &rules);

    let held = |version: &str, source: &str| {
        format!(
            "{}\n[[plugins]]\nid = \"tools\"\nsource = \"{source}\"\nrevision = \"\"\n\
             version = \"{version}\"\ncapabilities = [\"tool\"]\n",
            held_text("keep = 3", "keep = 3")
        )
    };

    let update = plan(&held("0.2.0", "official"), Some(&home), &locked("official")).unwrap();

    assert_eq!((update.kept.len(), update.forgotten.len()), (1, 0), "an update keeps approvals");
    assert_eq!(update.plugins, ["Plugin tools: 0.2.0, was 0.1.0"]);

    let other = plan(&held("0.1.0", "https://example.com/x"), Some(&home), &locked("official"));
    let other = other.unwrap();

    assert_eq!(other.forgotten, rules);

    assert_eq!(
        other.plugins,
        ["Plugin tools: 0.1.0 from https://example.com/x, was from official"]
    );
}

#[test]
fn an_approval_in_the_krabbfile_applies_only_under_its_own_access() {
    let brought = rule("telegram:42", "make deploy");

    let held = |channel: &str| {
        let rules = toml::to_string(&BTreeMap::from([("rules", [&brought])])).unwrap();
        let rules = rules.replace("[[rules]]", "[[config.rules]]");

        format!("[config]\npreset = \"standard\"\n\n[config.channels.telegram]\n{channel}\n{rules}")
    };

    let home = Some(home_text(&token()));
    let same = plan(&held("owner = \"42\""), home.as_deref(), &Lock::default()).unwrap();
    let after: Config = toml::from_str(&same.text).unwrap();

    assert_eq!(after.rules, std::slice::from_ref(&brought));
    assert!(same.kept.is_empty(), "it is new here");

    // The Krabbfile holds the approval of a chat that nobody may write in.
    let nobody = plan(&held("provider = \"openai\""), home.as_deref(), &Lock::default()).unwrap();

    assert_eq!(nobody.forgotten, [brought]);
}

#[test]
fn a_setting_the_krabbfile_leaves_out_goes_back_to_its_default() {
    let home = "provider = \"openai\"\nmodel = \"gpt-next\"\n\n[roles.member]\npreset = \
                \"restricted\"\nelevation = \"full\"\n";

    let held = "[config]\nprovider = \"anthropic\"\n\n[config.roles.member]\npreset = \
                \"standard\"\n";

    let plan = plan(held, Some(home), &Lock::default()).unwrap();
    let after: Config = toml::from_str(&plan.text).unwrap();

    assert_eq!(after.roles[&Role::Member].elevation, None);
    assert_eq!(after.model, None, "it was chosen for another provider");
    assert!(plan.listing().contains("model: removed"), "{}", plan.listing());
}

#[test]
fn a_krabbfile_that_does_not_fit_changes_nothing() {
    // Valid on its own, but the client in this home is a remote one.
    let error = plan(
        "[config.clients.partner]\nworktree = true\n",
        Some(&home_text(&token())),
        &Lock::default(),
    )
    .err()
    .unwrap()
    .to_string();

    assert!(error.contains("does not fit this configuration"), "{error}");
}

#[test]
fn an_import_names_the_channels_that_are_closed_or_open_to_everybody_afterwards() {
    let held = "[config.channels.line]\nallow = [\"C1\"]\n\n\
                [config.channels.slack]\nallow = []\n\n[config.channels.telegram]\n\
                provider = \"openai\"\n\n[[plugins]]\nid = \"discord\"\nsource = \"official\"\n\
                revision = \"\"\nversion = \"0.1.0\"\ncapabilities = [\"channel\"]\n";

    let mut lock = locked("official");

    lock.plugins.insert(
        "telegram".into(),
        Entry { capabilities: vec!["channel".into()], ..entry("0.1.0", "official") },
    );

    let plan = plan(held, Some(&home_text(&token())), &lock).unwrap();
    let listing = plan.listing();

    assert_eq!(plan.closed, ["discord", "telegram"]);
    assert_eq!(plan.open, ["slack"], "as every export of 0.1.x writes it");
    assert_eq!(plan.grouped, ["line"]);

    for line in [
        "channels.telegram.owner: removed",
        "channels.discord.owner",
        "Channel slack takes direct messages from anybody",
        "Channel line answers in its listed groups but no direct messages until",
    ] {
        assert!(listing.contains(line), "{line}\n{listing}");
    }
}

/// Every file below ROOT with its content, to tell whether anything changed.
fn files(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();

    let mut folders = vec![root.to_path_buf()];

    while let Some(folder) = folders.pop() {
        for item in std::fs::read_dir(folder).unwrap().map(Result::unwrap) {
            let path = item.path();

            if path.is_dir() {
                folders.push(path);
            } else {
                let content = std::fs::read(&path).unwrap();

                found.insert(path, content);
            }
        }
    }

    found
}

fn args(path: &Path, force: bool) -> KrabbfileImport {
    KrabbfileImport { path: Some(path.to_path_buf()), yes: true, force }
}

#[tokio::test]
async fn a_client_needs_no_token_in_the_file_when_it_has_one_here() {
    let folder = crate::tests::test_root("krabbfile-token");
    let root = folder.join("home");
    let path = folder.join("Krabbfile");

    init_at(&root).unwrap();
    std::fs::write(root.join("config.toml"), home_text(&token())).unwrap();

    std::fs::write(
        &path,
        "version = \"0.1\"\nplugins = []\n\n[config.clients.partner]\nconversations = 5\n",
    )
    .unwrap();

    import_krabbfile_at(args(&path, true), &root).await.unwrap();

    let client = load_config_at(&root).unwrap().clients.remove("partner").unwrap();

    assert_eq!((client.token, client.conversations), (Some(token()), Some(5)));

    // Without one here the limit has nothing to apply to, and the import says so.
    let error = import_krabbfile_at(args(&path, true), &folder.join("fresh")).await.unwrap_err();

    assert!(error.to_string().contains("krabb client token partner"), "{error}");

    let _ = std::fs::remove_dir_all(folder);
}

#[tokio::test]
async fn an_import_that_fails_or_lacks_force_leaves_every_file_as_it_was() {
    let folder = crate::tests::test_root("krabbfile-undo");
    let root = folder.join("home");
    let path = folder.join("Krabbfile");

    init_at(&root).unwrap();

    std::fs::write(
        root.join("config.toml"),
        with_rules(home_text(&token()), &[rule("tui", "cargo fmt")]),
    )
    .unwrap();

    std::fs::write(
        &path,
        "version = \"0.1\"\n\n[config]\nname = \"Pinchy\"\n\n[[plugins]]\nid = \"missing\"\n\
         source = \"/nowhere/at/all\"\nrevision = \"local\"\nversion = \"0.1.0\"\n\
         capabilities = [\"tool\"]\n",
    )
    .unwrap();

    let before = files(&root);
    let error = import_krabbfile_at(args(&path, false), &root).await.unwrap_err().to_string();

    assert!(error.contains("use --force to import into it"), "{error}");
    assert!(error.contains("name: Pinchy, was Krabb"), "{error}");
    assert!(error.contains("Plugin missing: 0.1.0 added"), "{error}");
    assert_eq!(files(&root), before);

    import_krabbfile_at(args(&path, true), &root).await.unwrap_err();

    let unlocked = |mut files: BTreeMap<PathBuf, Vec<u8>>| {
        files.retain(|path, _| !path.to_string_lossy().ends_with(".lock"));
        files
    };

    assert_eq!(unlocked(files(&root)), unlocked(before));

    // A home the import had to create goes again.
    let fresh = folder.join("fresh");

    import_krabbfile_at(args(&path, false), &fresh).await.unwrap_err();

    assert!(!fresh.exists());

    let _ = std::fs::remove_dir_all(folder);
}
