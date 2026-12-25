use super::undo::{Undo, recover};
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

    Plan::new(&file, &held, home, lock, &BTreeSet::new(), &[])
}

/// What the plan says about each plugin it installs.
fn lines(plan: &Plan) -> Vec<&str> {
    plan.plugins.iter().map(|plugin| plugin.line.as_str()).collect()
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
    assert_eq!(lines(&update), ["Plugin tools: 0.2.0, was 0.1.0"]);

    let other = plan(&held("0.1.0", "https://example.com/x"), Some(&home), &locked("official"));
    let other = other.unwrap();

    assert_eq!(other.forgotten, rules);

    assert_eq!(
        lines(&other),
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
    assert_eq!(same.added, std::slice::from_ref(&brought));

    let line = "Approval telegram:42 added: shell_run of \"make deploy\"";

    assert!(same.listing().contains(line), "{}", same.listing());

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

/// HELD with RULES in it, as an export of a home with them has.
fn held_rules(held: String, rules: &[Rule]) -> String {
    let listed = toml::to_string(&BTreeMap::from([("rules", rules)])).unwrap();

    format!("{held}\n{}", listed.replace("[[rules]]", "[[config.rules]]"))
}

#[test]
fn the_copy_of_an_approval_in_the_own_export_never_brings_it_back() {
    let rules = [rule("telegram:42", "cargo test"), rule("tui", "cargo fmt")];
    let home = with_rules(home_text(&token()), &rules);
    let copies = |rules: &[Rule], from, to| held_rules(held_text(from, to), rules);

    for (from, to) in [
        ("owner = \"42\"", "owner = \"42\"\nmember = [\"7\"]"),
        ("owner = \"42\"", "owner = \"42\"\nroles = { owner = \"loose\" }"),
    ] {
        let plan = plan(&copies(&rules, from, to), Some(&home), &locked("official")).unwrap();
        let after: Config = toml::from_str(&plan.text).unwrap();

        assert_eq!(after.rules, rules[1..], "{to}");
        assert_eq!(plan.forgotten, rules[..1], "{to}");
        assert!(plan.added.is_empty() && plan.listing().contains("telegram:42 forgotten"), "{to}");
    }

    // Another ID does not make it another approval.
    let mut renamed = rules.clone();

    renamed[0].id = "another".into();

    let wider = ("owner = \"42\"", "owner = \"42\"\nmember = [\"7\"]");
    let renamed = plan(&copies(&renamed, wider.0, wider.1), Some(&home), &locked("official"));

    assert_eq!(renamed.unwrap().forgotten, rules[..1]);

    // One this home never had, in a chat it has, follows the change of this home too.
    let foreign = [rule("telegram:42", "make deploy")];
    let foreign_plan = plan(&copies(&foreign, wider.0, wider.1), Some(&home), &locked("official"));

    assert!(foreign_plan.unwrap().forgotten.contains(&foreign[0]));

    // The tools behind both changed.
    let other = held_rules(
        format!(
            "{}\n[[plugins]]\nid = \"tools\"\nsource = \"https://example.com/x\"\n\
             revision = \"\"\nversion = \"0.1.0\"\ncapabilities = [\"tool\"]\n",
            held_text("keep = 3", "keep = 3")
        ),
        &rules,
    );

    let other = plan(&other, Some(&home), &locked("official")).unwrap();

    assert_eq!(other.forgotten, rules);
    assert!(!other.text.contains("rules"), "{}", other.text);
}

#[test]
fn a_new_plugin_with_tools_ends_approvals_only_when_it_could_answer_to_them() {
    let rules = [rule("tui", "cargo fmt")];
    let home = with_rules(home_text(&token()), &rules);

    let held = format!(
        "{}\n[[plugins]]\nid = \"runner\"\nsource = \"https://example.com/x\"\nrevision = \"\"\n\
         version = \"0.1.0\"\ncapabilities = [\"tool\"]\n",
        held_text("keep = 3", "keep = 3")
    );

    let owned = plan(&held, Some(&home), &locked("official")).unwrap();

    assert_eq!(owned.kept, rules, "the installed tools plugin owns both names");

    let free = plan(&held, Some(&home), &Lock::default()).unwrap();

    assert_eq!(free.forgotten, rules);
}

#[test]
fn an_approval_saved_during_the_import_follows_the_same_rule() {
    let home = home_text(&token());
    let held = held_text("owner = \"42\"", "owner = \"42\"\nmember = [\"7\"]");
    let mut changed = plan(&held, Some(&home), &locked("official")).unwrap();
    let came = [rule("telegram:42", "cargo test"), rule("tui", "cargo fmt")];

    assert_eq!(changed.came_in(&came), came[..1]);
    assert_eq!((&changed.forgotten[..], &changed.kept[..]), (&came[..1], &came[1..]));
}

#[test]
fn a_plugin_that_is_here_as_described_is_not_installed_again() {
    let held = |revision: &str, version: &str| {
        format!(
            "[config]\n[[plugins]]\nid = \"tools\"\nsource = \"https://example.com/x\"\n\
             revision = \"{revision}\"\nversion = \"{version}\"\ncapabilities = [\"tool\"]\n"
        )
    };

    let mut lock = locked("https://example.com/x");

    lock.plugins.get_mut("tools").unwrap().revision = "abc".into();

    let plan = |text: String| plan(&text, Some("name = \"Krabb\"\n"), &lock).unwrap();

    assert!(plan(held("abc", "0.1.0")).unchanged());
    assert!(plan(held("", "0.1.0")).unchanged(), "it asks for no revision");
    assert_eq!(lines(&plan(held("def", "0.1.0"))), ["Plugin tools: 0.1.0 at def, was at abc"]);

    let update = plan(held("abc", "0.2.0"));

    assert_eq!((update.installs(true).len(), update.installs(false).len()), (0, 1));
    assert!(!update.unchanged());
}

#[test]
fn the_address_of_a_plugin_shows_nothing_secret() {
    for (source, shown) in [
        (
            "https://example.com/x.tar.gz?token=hidden#sha256=ab",
            "https://example.com/x.tar.gz?[redacted]#sha256=ab",
        ),
        ("https://me:hidden@example.com/x", "https://[redacted]@example.com/x"),
        ("index:telegram", "index:telegram"),
        ("/home/me/x", "/home/me/x"),
    ] {
        assert_eq!(super::plan::public_source(source), shown);
    }

    let held = "[config]\n[[plugins]]\nid = \"tools\"\n\
                source = \"https://example.com/new?token=hidden\"\nrevision = \"\"\n\
                version = \"0.1.0\"\ncapabilities = [\"tool\"]\n";

    let plan = plan(held, None, &locked("https://example.com/old?token=hidden")).unwrap();
    let shown = plan.listing() + &json!(plan.plugins).to_string();

    assert!(shown.contains("example.com/old") && !shown.contains("hidden"), "{shown}");
}

#[test]
fn a_chosen_plugin_that_will_not_be_there_is_named() {
    let held = "plugins = []\n[config.plugins.memory]\nprimary = \"zep\"\n";
    let plan = plan(held, None, &Lock::default()).unwrap();

    assert!(plan.listing().contains("No plugin provides memory until `krabb plugin install zep`"));
}

#[test]
fn a_newer_format_is_named_before_its_keys() {
    let text = "version = \"0.9\"\nfuture = true\nplugins = []\n[config]\n";
    let error = parse_krabbfile(text.into(), Path::new("Krabbfile")).unwrap_err().to_string();

    assert!(error.contains("unsupported version 0.9 (expected 0.1)"), "{error}");
}

/// The keys T reads, from the message that refuses any other.
fn keys<T: serde::de::DeserializeOwned>() -> BTreeSet<String> {
    let error = toml::from_str::<T>("not_a_key = 1\n").err().unwrap().to_string();
    let listed = error.split("expected one of").nth(1).unwrap();

    listed.split('`').skip(1).step_by(2).map(str::to_owned).collect()
}

/// A setting, another value for it, and whether approvals end with that.
type Sorted = (&'static str, &'static str, bool);

/// Every setting either ends the approvals of the place it is for, or does not. A new one has to
/// be sorted here before this test passes.
#[test]
fn every_setting_either_ends_approvals_or_does_not() {
    const ROLES: &str = "{ owner = \"loose\" }";

    let config = [
        ("agents", "{ travel = { provider = \"gemini\" } }", true),
        ("approval", "\"auto\"", true),
        ("backups", "{ keep = 9 }", false),
        ("channels", "{ telegram = { owner = \"9\" } }", true),
        ("clients", "{ partner = { search = false } }", true),
        ("concurrency", "{ workers = 2 }", false),
        ("inference", "{ }", false),
        ("model", "\"other\"", false),
        ("name", "\"Pinchy\"", false),
        ("operations", "{ }", false),
        ("personality", "{ role = \"admin\" }", false),
        ("plugins", "{ memory = { primary = \"zep\" } }", false),
        ("preset", "\"loose\"", true),
        ("progress", "\"off\"", false),
        ("provider", "\"gemini\"", false),
        ("roles", ROLES, true),
        ("rules", "[]", false),
        ("schedules", "{ missed = \"coalesce\" }", false),
        ("secrets", "{ shared = [\"*\"] }", false),
        ("shell", "true", true),
        ("timezone", "\"Europe/Rome\"", false),
        ("tools", "true", false),
        ("updates", "{ plugins = \"off\" }", false),
        ("visibility", "[]", false),
    ];

    let channel = [
        ("admin", "[\"7\"]", true),
        ("allow", "[\"-200\"]", true),
        ("approval", "\"auto\"", true),
        ("member", "[\"7\"]", true),
        ("mention", "\"@me\"", false),
        ("model", "\"other\"", false),
        ("owner", "\"9\"", true),
        ("preset", "\"loose\"", true),
        ("progress", "\"off\"", false),
        ("provider", "\"gemini\"", false),
        ("roles", ROLES, true),
        ("search", "false", false),
        ("shell", "true", true),
        ("thread", "[\"7\"]", false),
        ("tools", "true", true),
        ("topic", "[\"7\"]", false),
        ("visibility", "[]", false),
        ("worktree", "true", true),
    ];

    let client = [
        ("agents", "[]", true),
        ("approval", "\"auto\"", true),
        ("conversations", "3", false),
        ("grants", "[]", true),
        ("model", "\"other\"", false),
        ("overflow", "\"refuse\"", false),
        ("preset", "\"loose\"", true),
        ("progress", "\"off\"", false),
        ("provider", "\"gemini\"", false),
        ("roles", ROLES, true),
        ("search", "false", true),
        ("shell", "true", true),
        ("theme", "false", false),
        ("token", "\"0000000000000000000000000000000000000000000000000000000000000000\"", false),
        ("tools", "true", true),
        ("visibility", "[]", true),
        ("worktree", "true", true),
    ];

    let role = [
        ("elevation", "\"full\"", true),
        ("files", "\"system\"", true),
        ("preset", "\"loose\"", true),
        ("search", "false", true),
        ("visibility", "\"chat\"", true),
    ];

    let sorted = |listed: &[Sorted]| {
        listed.iter().map(|(key, ..)| (*key).to_owned()).collect::<BTreeSet<_>>()
    };

    assert_eq!(sorted(&config), keys::<Config>());
    assert_eq!(sorted(&channel), keys::<ChannelConfig>());
    assert_eq!(sorted(&client), keys::<ClientConfig>());

    // A role is read by hand, so its value tells its settings.
    let full: toml::Table = toml::from_str(
        "preset = \"loose\"\nvisibility = \"chat\"\nfiles = \"system\"\nelevation = \"full\"\n\
         search = true\n",
    )
    .unwrap();

    let setting: crate::access::RoleSetting = full.clone().try_into().unwrap();

    let crate::access::RoleSetting { preset, visibility, files, elevation, search } = setting;

    assert!(preset.is_some() && visibility.is_some() && files.is_some());
    assert!(elevation.is_some() && search.is_some());
    assert_eq!(sorted(&role), full.keys().cloned().collect());

    let places: [(&[&str], &[Sorted]); 4] = [
        (&[], &config),
        (&["channels", "telegram"], &channel),
        (&["clients", "partner"], &client),
        (&["roles", "owner"], &role),
    ];

    // Some settings count only without a preset, and some only below one.
    let homes = [home_text(&token()), home_text(&token()).replace("preset = \"standard\"\n", "")];

    for (path, listed) in places {
        for (key, value, counts) in listed {
            let changed = homes.iter().any(|home| {
                let mut table: toml::Table = toml::from_str(home).unwrap();
                let before: Config = table.clone().try_into().unwrap();
                let value: toml::Table = toml::from_str(&format!("value = {value}")).unwrap();
                let mut place = &mut table;

                for part in path {
                    place = place
                        .entry(*part)
                        .or_insert_with(|| toml::Table::new().into())
                        .as_table_mut()
                        .unwrap();
                }

                place.insert((*key).into(), value["value"].clone());

                let after: Config = table.try_into().unwrap();

                ["telegram:-100", "tui", "partner", "agent:travel"].iter().any(|scope| {
                    super::plan::access(&before, scope) != super::plan::access(&after, scope)
                })
            });

            assert_eq!(changed, *counts, "{}.{key}", path.join("."));
        }
    }
}

/// A folder with a plugin's source, which reports NAME and VERSION.
fn plugin_source(folder: &Path, name: &str, version: &str) -> PathBuf {
    let source = folder.join(format!("source-{version}"));

    std::fs::create_dir_all(source.join("bin")).unwrap();

    std::fs::write(
        source.join("krabb-plugin.toml"),
        format!(
            "id = '{name}'\nversion = '{version}'\nprotocol = {{ major = 0, minor = 1 }}\n\
             capabilities = ['memory']\n"
        ),
    )
    .unwrap();

    let binary = source.join("bin").join(plugin_name(name));

    crate::tests::write_test_plugin(&binary, name, "memory", version);

    source
}

/// A Krabbfile with CONFIG and the memory plugin of SOURCE at VERSION.
fn with_plugin(config: &str, source: &Path, version: &str) -> String {
    format!(
        "version = \"0.1\"\n\n{config}\n[[plugins]]\nid = \"memory\"\nsource = '{}'\n\
         revision = \"local\"\nversion = \"{version}\"\ncapabilities = [\"memory\"]\n",
        source.display()
    )
}

/// FILES without locks, which stay behind.
fn unlocked(mut files: BTreeMap<PathBuf, Vec<u8>>) -> BTreeMap<PathBuf, Vec<u8>> {
    files.retain(|path, _| {
        let name = path.file_name().unwrap().to_string_lossy();

        !(name.starts_with('.') && name.ends_with(".lock"))
    });

    files
}

#[tokio::test]
async fn importing_the_own_export_changes_no_file_and_needs_no_force() {
    let folder = crate::tests::test_root("krabbfile-own");
    let root = folder.join("home");
    let path = folder.join("Krabbfile");
    let source = plugin_source(&folder, "memory", "0.1.0");

    init_at(&root).unwrap();

    std::fs::write(
        root.join("config.toml"),
        with_rules(home_text(&token()), &[rule("tui", "cargo fmt")]),
    )
    .unwrap();

    link_at(
        Source {
            id: "memory".into(),
            source: Some(source.display().to_string()),
            revision: None,
            version: None,
            yes: true,
        },
        false,
        &root,
    )
    .unwrap();

    export_krabbfile_at(
        KrabbfileExport { destination: Some(path.clone()), path: None, force: true },
        &root,
    )
    .unwrap();

    let before = files(&root);

    import_krabbfile_at(args(&path, false), &root).await.unwrap();

    assert_eq!(unlocked(files(&root)), unlocked(before));

    // A plugin whose file is gone is not as described.
    std::fs::remove_file(binary_at("memory", &root).unwrap()).unwrap();
    import_krabbfile_at(args(&path, true), &root).await.unwrap();

    assert!(binary_at("memory", &root).is_some_and(|binary| binary.is_file()));

    let _ = std::fs::remove_dir_all(folder);
}

#[tokio::test]
async fn an_import_that_was_cut_off_is_undone_or_kept_whole() {
    let folder = crate::tests::test_root("krabbfile-cut");
    let root = folder.join("home");
    let path = folder.join("Krabbfile");
    let old = plugin_source(&folder, "memory", "0.1.0");
    let new = plugin_source(&folder, "memory", "0.2.0");

    std::fs::write(&path, with_plugin("[config]\nname = \"Krabb\"", &old, "0.1.0")).unwrap();
    import_krabbfile_at(args(&path, false), &root).await.unwrap();
    std::fs::write(&path, with_plugin("[config]\nname = \"Pinchy\"", &new, "0.2.0")).unwrap();

    let before = files(&root);

    let begin = || {
        let (file, held) = load_krabbfile(&path).unwrap();
        let text = load_config_text(&root).unwrap();
        let lock = load_lock_at(&root).unwrap();
        let plan = Plan::new(&file, &held, text.as_deref(), &lock, &BTreeSet::new(), &[]).unwrap();

        (Undo::begin(&root, text, &plan).unwrap(), file, plan)
    };

    // Cut off with everything changed but nothing noted yet, and with a stage folder left.
    let (undo, file, plan) = begin();

    apply(&root, &file, &plan, true).unwrap();
    std::fs::create_dir_all(root.join("plugins/.memory.stage-1")).unwrap();
    std::fs::create_dir_all(root.join("plugins/.memory.check-1")).unwrap();

    assert_ne!(unlocked(files(&root)), unlocked(before.clone()));
    assert!(recover(&root).unwrap().is_none() && !pending(&root), "the import still runs");

    // Another update or import has to wait.
    let text = load_config_text(&root).unwrap();

    assert!(Undo::begin(&root, text, &plan).err().unwrap().to_string().contains("is running"));

    drop(undo);

    assert!(pending(&root));

    let status = crate::status::status_with(&root, None).unwrap();

    assert_eq!(status["import"], "unfinished");
    assert!(crate::status::next_action(&status).unwrap().contains("krabb doctor --fix"));

    // Somebody saved an approval and changed a setting before the cut.
    crate::access::rules::save(&root, &rule("tui", "cargo fmt")).unwrap();
    save_setting(&root, "timezone", "Europe/Rome".into()).unwrap();

    assert_eq!(recover(&root).unwrap(), Some(Settled::Undone));

    let config = load_config_at(&root).unwrap();

    assert_eq!((config.name.as_str(), config.rules.len()), ("Krabb", 1));
    assert_eq!(config.timezone.as_deref(), Some("Europe/Rome"));

    let without = |files: BTreeMap<PathBuf, Vec<u8>>| {
        let mut files = unlocked(files);

        files.remove(&root.join("config.toml"));
        files
    };

    assert_eq!(without(files(&root)), without(before));

    assert!(!root.join("plugins/.memory.check-1").exists());

    assert!(
        !root.join("plugins/.memory.stage-1").exists() && !root.join("updates/import").exists()
    );

    assert!(recover(&root).unwrap().is_none() && !pending(&root));

    // Cut off while Krabb restarts, with everything in place.
    let (mut undo, file, plan) = begin();

    apply(&root, &file, &plan, true).unwrap();
    undo.placed().unwrap();
    drop(undo);

    assert_eq!(recover(&root).unwrap(), Some(Settled::Kept));
    assert_eq!(load_config_at(&root).unwrap().name, "Pinchy");
    assert_eq!(load_lock_at(&root).unwrap().plugins["memory"].version, "0.2.0");
    assert!(!root.join("updates/import").exists());

    // Copies without a record are from before the first change.
    std::fs::create_dir_all(root.join("updates/import/home")).unwrap();

    assert!(recover(&root).unwrap().is_none() && !root.join("updates/import").exists());

    let _ = std::fs::remove_dir_all(folder);
}

#[tokio::test]
async fn the_same_krabbfile_changes_nothing_the_second_time() {
    let folder = crate::tests::test_root("krabbfile-twice");
    let root = folder.join("home");
    let path = folder.join("Krabbfile");
    let rules = [rule("tui", "cargo fmt"), rule("gone", "cargo test")];
    let config = "version = \"0.1\"\nplugins = []\n\n[config]\npreset = \"loose\"\n";

    init_at(&root).unwrap();
    std::fs::write(&path, held_rules(config.into(), &rules)).unwrap();
    import_krabbfile_at(args(&path, true), &root).await.unwrap();

    assert!(load_config_at(&root).unwrap().rules.is_empty(), "the access changed");

    let before = files(&root);

    import_krabbfile_at(args(&path, false), &root).await.unwrap();

    assert_eq!(unlocked(files(&root)), unlocked(before));

    // Only somebody who allows it again brings it back.
    crate::access::rules::save(&root, &rules[0]).unwrap();
    import_krabbfile_at(args(&path, false), &root).await.unwrap();

    assert_eq!(load_config_at(&root).unwrap().rules, rules[..1]);

    let _ = std::fs::remove_dir_all(folder);
}
