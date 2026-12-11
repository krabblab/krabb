use super::*;

#[cfg(unix)]
#[test]
fn isolates_group_workspaces() {
    use std::os::unix::fs::PermissionsExt;

    let root = std::env::temp_dir().join(format!("krabb-isolate-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();

    let home = root.clone();
    let root = krabb_file::directory(&home, Path::new("data/workspaces/repository")).unwrap();

    assert!(
        git::command()
            .args(["-C", root.to_str().unwrap(), "init", "-q"])
            .status()
            .unwrap()
            .success()
    );

    fs::write(root.join("README"), "test").unwrap();
    fs::write(root.join(".gitattributes"), "README filter=test\n").unwrap();

    for args in [
        vec!["-C", root.to_str().unwrap(), "config", "user.email", "test@example.com"],
        vec!["-C", root.to_str().unwrap(), "config", "user.name", "Krabb Test"],
        vec!["-C", root.to_str().unwrap(), "config", "commit.gpgsign", "false"],
        vec!["-C", root.to_str().unwrap(), "add", "."],
        vec!["-C", root.to_str().unwrap(), "commit", "-qm", "initial"],
    ] {
        assert!(git::command().args(args).status().unwrap().success());
    }

    let hook = root.join(".git/hooks/post-checkout");

    let monitor = root.join("monitor");

    for (script, marker) in [(&hook, "hook-ran"), (&monitor, "monitor-ran")] {
        fs::write(script, format!("#!/bin/sh\ntouch '{}'\n", root.join(marker).display())).unwrap();
        fs::set_permissions(script, fs::Permissions::from_mode(0o700)).unwrap();
    }

    assert!(
        git::command()
            .arg("-C")
            .arg(&root)
            .args(["config", "core.fsmonitor"])
            .arg(&monitor)
            .status()
            .unwrap()
            .success()
    );

    assert!(isolate_at("telegram-7", &home).unwrap().is_some());
    assert!(isolate_at("telegram-7", &home).unwrap().is_some());
    assert!(isolate_at("../escape", &home).unwrap().is_none());
    assert!(!root.join("hook-ran").exists());
    assert!(!root.join("monitor-ran").exists());

    assert_eq!(fs::read_to_string(home.join("worktrees/telegram-7/README")).unwrap(), "test");

    for key in
        ["filter.test.smudge", "filter.test.process", "filter.test.clean", "remote.origin.promisor"]
    {
        assert!(
            git::command()
                .arg("-C")
                .arg(&root)
                .args(["config", key, "true"])
                .status()
                .unwrap()
                .success()
        );

        let error = isolate_at("blocked", &home).unwrap_err().to_string();

        assert!(error.contains("explicitly approved shell"), "{error}");
        assert!(!home.join("worktrees/blocked").exists());

        assert!(
            git::command()
                .arg("-C")
                .arg(&root)
                .args(["config", "--unset", key])
                .status()
                .unwrap()
                .success()
        );
    }

    assert!(
        git::command()
            .arg("-C")
            .arg(&root)
            .args(["config", "--unset", "core.fsmonitor"])
            .status()
            .unwrap()
            .success()
    );

    let filter = root.join(".git/filter-config");

    fs::write(&filter, "[filter \"test\"]\nsmudge = touch filter-ran; cat\n").unwrap();

    let conditional = "includeIf.gitdir:**/worktrees/conditional.path";

    assert!(
        git::command()
            .arg("-C")
            .arg(&root)
            .args(["config", conditional])
            .arg(&filter)
            .status()
            .unwrap()
            .success()
    );

    assert!(super::super::check_checkout(&root).is_ok());

    assert!(
        isolate_at("conditional", &home)
            .unwrap_err()
            .to_string()
            .contains("explicitly approved shell")
    );

    assert!(!home.join("worktrees/conditional").exists());

    assert!(
        git::command()
            .arg("-C")
            .arg(&root)
            .args(["config", "--unset", conditional])
            .status()
            .unwrap()
            .success()
    );

    assert!(isolate_at("conditional", &home).unwrap().is_some());

    fs::write(home.join("worktrees/telegram-7/dirty"), "keep me").unwrap();

    assert!(super::super::state::remove_worktree(&home, "telegram-7").is_err());
    assert!(home.join("worktrees/telegram-7/dirty").is_file());

    fs::remove_file(home.join("worktrees/telegram-7/dirty")).unwrap();
    super::super::state::remove_worktree(&home, "telegram-7").unwrap();

    assert!(!home.join("worktrees/telegram-7").exists());

    let _ = fs::remove_dir_all(home);
}

#[test]
fn validates_selected_code_workspaces() {
    let root =
        std::env::temp_dir().join(format!("krabb-selected-workspace-{}", std::process::id()));

    let child = root.join("repo");

    let outside =
        root.with_file_name(format!("{}-outside", root.file_name().unwrap().to_string_lossy()));

    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&outside);

    std::fs::create_dir_all(&child).unwrap();
    std::fs::create_dir_all(&outside).unwrap();

    let configured = std::fs::canonicalize(&root).unwrap();

    let selected = super::super::selected_workspace(
        &serde_json::json!({"workspace": child.display().to_string()}),
        &configured,
    )
    .unwrap();

    assert_eq!(selected, std::fs::canonicalize(&child).unwrap());

    assert!(
        super::super::selected_workspace(
            &serde_json::json!({"workspace": outside.display().to_string()}),
            &configured,
        )
        .is_err()
    );

    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&outside);
}
