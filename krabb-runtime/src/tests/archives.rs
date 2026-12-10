use super::*;

#[cfg(unix)]
#[test]
fn resolves_git_sources_and_verified_archives() {
    let root = std::env::temp_dir().join(format!("krabb-sources-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let repo = root.join("repo");

    fs::create_dir_all(repo.join("bin")).unwrap();

    fs::write(
            repo.join("krabb-plugin.toml"),
            "id = 'memory'\nversion = '0.1.0'\nprotocol = { major = 0, minor = 1 }\ncapabilities = ['memory']\n",
        )
        .unwrap();

    fs::write(repo.join("bin/krabb-plugin-memory"), "plugin").unwrap();

    assert!(
        git::command()
            .args(["-C", repo.to_str().unwrap(), "init", "-q"])
            .status()
            .unwrap()
            .success()
    );

    assert!(
        git::command()
            .args(["-C", repo.to_str().unwrap(), "config", "user.email", "test@example.com"])
            .status()
            .unwrap()
            .success()
    );

    assert!(
        git::command()
            .args(["-C", repo.to_str().unwrap(), "config", "user.name", "Krabb Test"])
            .status()
            .unwrap()
            .success()
    );

    assert!(
        git::command()
            .args(["-C", repo.to_str().unwrap(), "config", "commit.gpgsign", "false"])
            .status()
            .unwrap()
            .success()
    );

    assert!(
        git::command().args(["-C", repo.to_str().unwrap(), "add", "."]).status().unwrap().success()
    );

    assert!(
        git::command()
            .args(["-C", repo.to_str().unwrap(), "commit", "-qm", "initial"])
            .status()
            .unwrap()
            .success()
    );

    let head = revision(&repo);
    let cloned = resolve(&format!("git+file://{}", repo.display()), Some(&head)).unwrap();

    assert!(cloned.path.join("krabb-plugin.toml").is_file());
    assert!(resolve(&format!("git+file://{}", repo.display()), Some("wrong")).is_err());

    assert!(
        git::command()
            .args(["-C", repo.to_str().unwrap(), "commit", "--allow-empty", "-qm", "moved"])
            .status()
            .unwrap()
            .success()
    );

    let pinned = resolve(&format!("git+file://{}", repo.display()), Some(&head)).unwrap();

    assert_eq!(revision(&pinned.path), head);

    let archive = root.join("memory.tar.gz");

    assert!(
        std::process::Command::new("tar")
            .args(["-czf", archive.to_str().unwrap(), "-C", root.to_str().unwrap(), "repo"])
            .status()
            .unwrap()
            .success()
    );

    let mut hash = Sha256::new();

    hash.update(fs::read(&archive).unwrap());

    let checksum = super::super::hex_digest(hash.finalize());

    let extracted =
        resolve(&format!("file://{}#sha256={checksum}", archive.display()), None).unwrap();

    assert!(extracted.path.join("krabb-plugin.toml").is_file());
    assert!(resolve(&format!("file://{}", archive.display()), None).is_err());

    assert!(
        resolve(&format!("file://{}#sha256={}", archive.display(), "0".repeat(64)), None,).is_err()
    );

    assert!(resolve("https://example.com/plugin.zip", None).is_err());
    assert!(resolve(&root.join("plain.txt").display().to_string(), None).is_err());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn rejects_unsafe_archive_inputs() {
    let root = std::env::temp_dir().join(format!("krabb-archive-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("plain.txt"), "plain").unwrap();

    assert_eq!(
        canonical_source(&format!("file://{}", root.join("plain.txt").display())),
        format!("file://{}", root.join("plain.txt").canonicalize().unwrap().display())
    );

    assert!(verify_archive(&root.join("plain.txt"), None).is_err());

    let oversized = root.join("oversized.tar");

    std::fs::File::create(&oversized).unwrap().set_len(ARCHIVE_LIMIT + 1).unwrap();

    assert!(verify_archive(&oversized, Some(&"0".repeat(64))).is_err());
    assert!(download("https://127.0.0.1:1/missing.tar", &root.join("missing")).is_err());
    assert!(!archive_url("https://example.com/plugin.txt"));
    assert!(archive_url("plugin.tar"));
    assert!(archive_url("plugin.tgz"));
    assert!(archive_url("plugin.zip?download=1"));
    assert!(archive(Path::new("plugin.tar.gz")));
    assert!(archive(Path::new("/releases/PLUGIN.ZIP")));
    assert!(archive(Path::new(r"\\?\D:\releases\plugin.zip")));
    assert!(!archive(Path::new("plugin.txt")));
    assert!(!archive(Path::new("plugin.zip?download=1")));

    let redacted = redact(b"https://user:secret@example.com/path Authorization: Bearer token");

    assert!(!redacted.contains("secret"));
    assert!(!redacted.contains("Bearer token"));
    assert!(embedded("https://user@example.com/repo.git"));
    assert!(embedded("ssh://git:secret@example.com/repo.git"));
    assert!(!embedded("ssh://git@example.com/repo.git"));

    let _ = fs::remove_dir_all(root);
}

#[test]
fn validates_archive_roots_and_contents() {
    let root = std::env::temp_dir().join(format!("krabb-archive-root-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(root.join("nested")).unwrap();

    fs::write(
        root.join("krabb-plugin.toml"),
        "id = 'echo'\nversion = '0.1.0'\nprotocol = { major = 0, minor = 1 }\ncapabilities = []\n",
    )
    .unwrap();

    fs::write(root.join("nested/data"), "data").unwrap();

    assert_eq!(archive_root(&root).unwrap(), root);

    safe_archive(&root).unwrap();

    let outer = root.join("outer");

    fs::create_dir_all(outer.join("echo")).unwrap();
    fs::copy(root.join("krabb-plugin.toml"), outer.join("echo/krabb-plugin.toml")).unwrap();

    assert_eq!(archive_root(&outer).unwrap(), outer.join("echo"));

    let empty = root.join("empty");

    fs::create_dir_all(&empty).unwrap();

    assert!(archive_root(&empty).is_err());

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn rejects_archive_links_before_extraction() {
    let root = test_root("archive-links");

    fs::create_dir_all(root.join("symlink")).unwrap();
    fs::write(root.join("symlink/target"), "data").unwrap();
    std::os::unix::fs::symlink("target", root.join("symlink/link")).unwrap();

    let symlink_archive = root.join("symlink.tar");

    assert!(
        std::process::Command::new("tar")
            .args([
                "-cf",
                symlink_archive.to_str().unwrap(),
                "-C",
                root.join("symlink").to_str().unwrap(),
                "target",
                "link",
            ])
            .status()
            .unwrap()
            .success()
    );

    assert!(validate_archive(&symlink_archive).is_err());

    fs::create_dir_all(root.join("hardlink")).unwrap();
    fs::write(root.join("hardlink/source"), "data").unwrap();
    fs::hard_link(root.join("hardlink/source"), root.join("hardlink/link")).unwrap();

    let hardlink_archive = root.join("hardlink.tar");

    assert!(
        std::process::Command::new("tar")
            .args([
                "-cf",
                hardlink_archive.to_str().unwrap(),
                "-C",
                root.join("hardlink").to_str().unwrap(),
                "source",
                "link",
            ])
            .status()
            .unwrap()
            .success()
    );

    assert!(validate_archive(&hardlink_archive).is_err());

    let zip_root = root.join("zip");

    fs::create_dir_all(&zip_root).unwrap();
    fs::write(zip_root.join("target"), "data").unwrap();

    let regular_archive = root.join("regular.zip");

    assert!(
        std::process::Command::new("zip")
            .current_dir(&zip_root)
            .args(["-q", regular_archive.to_str().unwrap(), "target"])
            .status()
            .unwrap()
            .success()
    );

    assert!(validate_archive(&regular_archive).is_ok());

    std::os::unix::fs::symlink("target", zip_root.join("link")).unwrap();

    let symlink_zip = root.join("symlink.zip");

    assert!(
        std::process::Command::new("zip")
            .current_dir(&zip_root)
            .args(["-q", "-y", symlink_zip.to_str().unwrap(), "target", "link"])
            .status()
            .unwrap()
            .success()
    );

    assert!(validate_archive(&symlink_zip).is_err());

    let _ = fs::remove_dir_all(root);
}
