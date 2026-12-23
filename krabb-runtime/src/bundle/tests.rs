use super::*;

fn home(name: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("krabb-bundle-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();

    root
}

#[test]
fn health_names_every_reason_it_is_not_healthy() {
    let local = json!({"health": {"status": "healthy"}});

    // The shape the daemon's `plugin.active` reply has.
    let running = json!({
        "failures": {"telegram": {"reason": "The token was rejected.", "setup": true}},
        "missing": {"signal": "Install signal-cli."}
    });

    let degraded = health(Some(&local), Some(&running), true);

    assert_eq!(degraded["status"], "degraded");

    assert_eq!(
        degraded["reasons"],
        json!([
            "telegram did not start: The token was rejected.",
            "signal needs a program that is not installed."
        ])
    );

    let unreadable = health(Some(&local), Some(&json!({})), false);

    assert_eq!(unreadable["reasons"][0], "The saved conversations and tasks could not be read.");

    let stopped = health(Some(&local), None, true);

    assert_eq!(stopped["status"], "degraded");
    assert!(stopped["reasons"][0].as_str().unwrap().contains("daemon is not running"));

    let clean = health(Some(&local), Some(&json!({"failures": {}, "missing": {}})), true);

    assert_eq!(clean, json!({"status": "healthy", "reasons": []}));
}

#[test]
fn configuration_shows_only_harmless_values() {
    let table: toml::Table = toml::from_str(
        "provider = 'codex'\nmodel = 'gpt'\nname = 'Ada'\n\n[channels.telegram]\nowner = '42'\nadmin = ['7', '8']\nmodel = 'small'\n",
    )
    .unwrap();

    let shown = masked(&toml::Value::Table(table), "");

    assert_eq!(shown["provider"], "codex");
    assert_eq!(shown["model"], "gpt");
    assert_eq!(shown["name"], "set");
    assert_eq!(shown["channels"]["telegram"]["owner"], "set");
    assert_eq!(shown["channels"]["telegram"]["admin"], "2 entries");
    assert_eq!(shown["channels"]["telegram"]["model"], "small");
}

#[test]
fn deliveries_and_logs_carry_ids_but_no_message_text() {
    let root = home("contents");
    let logs = krabb_file::Layout::of(&root).state().join("logs");

    fs::create_dir_all(&logs).unwrap();

    fs::write(
        logs.join("2026-12-05.log"),
        "WARN Channel delivery is uncertain. delivery=telegram-42 token=sk-abcdefghijklmnopqrstuvwxyz0123\nDEBUG Plugin stderr. line=a-private-message\n",
    )
    .unwrap();

    let mut store = state::Store::default();

    store.queue_delivery("telegram-42", "telegram", "7", true, None, "a private reply").unwrap();

    let bundle = json!({"deliveries": deliveries(&store), "logs": super::logs(&root)});
    let text = bundle.to_string();

    assert!(text.contains("telegram-42"), "{text}");
    assert!(!text.contains("a private reply") && !text.contains("a-private-message"), "{text}");
    assert!(!text.contains("sk-abcdefghijklmnopqrstuvwxyz0123"), "{text}");
    assert_eq!(bundle["deliveries"][0].get("chat"), None);

    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_bundle_too_large_drops_its_oldest_log_lines_first() {
    let line = "x".repeat(1024);
    let lines = (0..(LIMIT / 1024 + 64)).map(|index| format!("{index} {line}")).collect::<Vec<_>>();

    let mut bundle =
        json!({"health": {"status": "healthy"}, "logs": [{"file": "a.log", "lines": lines}]});

    let text = fit(&mut bundle).unwrap();

    assert!(text.len() <= LIMIT);

    let kept = bundle["logs"][0]["lines"].as_array().unwrap();

    assert!(!kept.is_empty());
    assert!(!kept[0].as_str().unwrap().starts_with("0 "), "the oldest line stayed");
    assert!(kept.last().unwrap().as_str().unwrap().starts_with(&format!("{} ", lines_count())));
}

fn lines_count() -> usize {
    LIMIT / 1024 + 63
}

#[test]
fn the_home_folder_is_shown_as_a_tilde_only_as_a_whole_path() {
    let Some(home) = std::env::home_dir() else { return };

    let home = home.to_string_lossy().into_owned();

    let shown = scrub(&json!({
        "data": format!("{home}/krabb"),
        "nested": [format!("failed at {home}")],
        "longer": format!("{home}ed/x"),
        "secret": "token=sk-abcdefghijklmnopqrstuvwxyz0123",
    }));

    assert_eq!(shown["data"], "~/krabb");
    assert_eq!(shown["nested"][0], "failed at ~");
    assert_eq!(shown["longer"], format!("{home}ed/x"));
    assert!(!shown["secret"].as_str().unwrap().contains("sk-abcdefghijklmnopqrstuvwxyz0123"));
}

#[tokio::test]
async fn crash_reports_keep_their_function_names() {
    let root = home("crashes");
    let folder = krabb_log::crash::folder(krabb_file::Layout::of(&root).state());

    fs::create_dir_all(&folder).unwrap();

    let frame = "3: krabb_core::token::refresh";

    let report = json!({"backtrace": [frame]}).to_string();

    krabb_file::save(folder.join("2026-12-05-krabb-1.json"), report).unwrap();
    krabb_file::save(folder.join("2026-12-06-krabb-1.json"), "cut off").unwrap();

    let path = root.join("bundle.json");

    write(&root, &path).await.unwrap();

    let bundle = serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap();

    assert_eq!(bundle["crashes"], json!([{"backtrace": [frame]}]));

    let _ = fs::remove_dir_all(root);
}
