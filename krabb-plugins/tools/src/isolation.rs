use super::*;

#[tokio::test]
async fn file_tools_protect_runtime_metadata_and_other_conversations() {
    let root = std::env::temp_dir().join(format!("krabb-tool-isolation-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(root.join(".krabb/worktrees/other")).unwrap();
    std::fs::create_dir_all(root.join(".krabb/media")).unwrap();
    std::fs::write(root.join(".krabb/worktrees/other/private.txt"), "secret needle").unwrap();
    std::fs::write(root.join(".krabb/media/note.txt"), "attachment").unwrap();

    let policy = Arc::new(Policy { root: Some(root.clone()), ..Policy::default() });

    assert!(file_at(&policy, ".krabb/worktrees/other/private.txt", None).is_err());

    for path in [".git/config", ".GIT", ".KrAbB/sessions", ".git.", ".git:stream"] {
        assert!(file_at(&policy, path, None).is_err(), "{path}");
    }

    std::fs::create_dir_all(root.join(".GIT")).unwrap();
    std::fs::write(root.join(".GIT/hidden.txt"), "secret needle").unwrap();

    assert!(file_at(&policy, ".krabb/media/note.txt", None).is_ok());

    let result =
        call(&policy, Request::call(1, "file_search", json!({"path":".","text":"needle"})))
            .await
            .unwrap()
            .unwrap()
            .result
            .unwrap();

    assert!(!result.to_string().contains("private.txt"));
    assert!(!result.to_string().contains("hidden.txt"));

    std::fs::remove_dir_all(root).unwrap();
}
