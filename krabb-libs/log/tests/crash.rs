//! Runs a process that panics and reads what it left behind.

use std::path::{Path, PathBuf};
use std::process::Command;

const SECRET: &str = "synthetic-credential-73155";
const CHILD: &str = "KRABB_CRASH_CHILD";

fn quietly(action: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new().name("worker".into()).spawn(action).unwrap().join();
}

fn child() {
    krabb_log::initialize(krabb_log::Mode::Plugin);

    let secret = SECRET.to_owned();
    let empty = Vec::<u8>::new();

    quietly(|| panic!("A fixed message."));
    quietly(move || panic!("The token {secret} was refused."));
    quietly(move || assert_eq!(empty[std::hint::black_box(3)], 0));

    // One place that keeps failing is reported once.
    for _ in 0..20 {
        quietly(|| panic!("Again."));
    }
}

fn run(root: &Path) -> String {
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "a_crash_leaves_a_private_report_without_data", "--nocapture"])
        .env("KRABB_HOME", root)
        .env(CHILD, "1")
        .output()
        .unwrap();

    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));

    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn reports(root: &Path) -> Vec<PathBuf> {
    let mut files = std::fs::read_dir(krabb_log::crash::folder(root))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect::<Vec<_>>();

    files.sort();
    files
}

#[test]
fn a_crash_leaves_a_private_report_without_data() {
    if std::env::var_os(CHILD).is_some() {
        child();
        return;
    }

    let root = std::env::temp_dir().join(format!("krabb-crash-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(&root).unwrap();

    let shown = run(&root);
    let files = reports(&root);

    assert_eq!(files.len(), 4, "{files:?}");
    assert!(shown.contains(files[0].to_str().unwrap()), "{shown}");

    let texts = files.iter().map(|path| std::fs::read_to_string(path).unwrap()).collect::<Vec<_>>();

    assert!(texts.iter().all(|text| !text.contains(SECRET)), "{texts:?}");

    let values = texts
        .iter()
        .map(|text| serde_json::from_str::<serde_json::Value>(text).unwrap())
        .collect::<Vec<_>>();

    assert_eq!(values[0]["message"], "A fixed message.");
    assert!(values[1]["message"].as_str().unwrap().starts_with("Left out"));
    assert_eq!(values[2]["message"], "index out of bounds: the len is 0 but the index is 3");

    for value in &values {
        assert_eq!(value["format"], "krabb.crash.v1");
        assert_eq!(value["thread"], "worker");
        assert!(value["location"].as_str().unwrap().contains("crash.rs:"), "{value}");
        assert!(!value["backtrace"].as_array().unwrap().is_empty());
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        assert_eq!(files[0].metadata().unwrap().permissions().mode() & 0o777, 0o600);
    }

    // A failure at the same place replaces its report, so restarts never push out the others.
    let folder = krabb_log::crash::folder(&root);

    for index in 0..9 {
        std::fs::write(folder.join(format!("older-{index}.json")), "{}").unwrap();
    }

    run(&root);

    let kept = reports(&root);

    assert_eq!(kept.len(), 10, "{kept:?}");
    assert!(files.iter().all(|file| kept.contains(file)), "{kept:?}");

    let _ = std::fs::remove_dir_all(root);
}
