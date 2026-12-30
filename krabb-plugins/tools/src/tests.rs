mod git;

use super::{
    ENTRY_LIMIT, Placement, Policy, Reach, Sandbox, Shell, apply, call, call_with_sandbox,
    confined, denied, fetch_url_parse, file, git, list_confined, patch_paths, placement, public_ip,
    search, shell, shell_with, tool_specs,
};

use krabb_core::types::{Request, Response};
use serde_json::json;

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

static TEST_TEMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

fn test_root(prefix: &str) -> PathBuf {
    let nonce = TEST_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);

    std::env::temp_dir().join(format!("{prefix}-{}-{nonce}", std::process::id()))
}

fn policy(root: &Path) -> Policy {
    Policy { shell: Shell::Off, root: Some(root.to_path_buf()) }
}

#[cfg(windows)]
#[test]
fn directory_guards_prevent_parent_replacement() {
    let root = test_root("windows-directory-guards");

    std::fs::create_dir_all(root.join("parent")).unwrap();

    let guards = super::lock_parents(&root.join("parent/note"), false).unwrap();

    assert!(std::fs::rename(root.join("parent"), root.join("moved")).is_err());

    drop(guards);
    std::fs::rename(root.join("parent"), root.join("moved")).unwrap();
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn validates_container_sandbox_configuration() {
    assert_eq!(Sandbox::parse(None, None).unwrap(), None);
    assert_eq!(Sandbox::parse(Some("off"), None).unwrap(), None);
    assert!(Sandbox::parse(None, Some("image:latest")).is_err());
    assert!(Sandbox::parse(Some("docker"), None).is_err());
    assert!(Sandbox::parse(Some("containerd"), Some("image:latest")).is_err());
    assert!(Sandbox::parse(Some("podman"), Some("unsafe image")).is_err());

    assert_eq!(
        Sandbox::parse(Some("docker"), Some("local/tool:latest")).unwrap(),
        Some(Sandbox { runtime: "docker".into(), image: "local/tool:latest".into() })
    );
}

#[cfg(unix)]
#[test]
fn command_output_fits_the_frame_after_escaping() {
    use std::os::unix::process::ExitStatusExt;

    let output = std::process::Output {
        status: std::process::ExitStatus::from_raw(0),
        stdout: vec![0; super::OUTPUT_LIMIT],
        stderr: vec![0xff; super::OUTPUT_LIMIT],
    };

    let value = super::command_output(&output);

    assert_eq!(value["truncated"], true);
    assert_eq!(value["status"], 0);
    assert!(serde_json::to_vec(&value).unwrap().len() <= super::RESULT_LIMIT);
    assert!(!value["stdout"].as_str().unwrap().is_empty());

    let small = std::process::Output { stdout: b"ok".to_vec(), stderr: vec![], ..output };

    assert_eq!(super::command_output(&small)["truncated"], false);
}

#[test]
fn rejects_krabb_state_inside_a_wider_workspace() {
    let home = Path::new("/home/user/.config/krabb");

    let homes = [home.to_path_buf()];
    let config = Path::new("/home/user/.config/krabb");
    let split = [home.to_path_buf(), config.to_path_buf()];

    assert!(super::state(&home.join("credentials.key"), Path::new("/home/user"), &homes));
    assert!(!super::state(&home.join("workspace/a"), &home.join("workspace"), &homes));
    assert!(!super::state(Path::new("/home/user/a"), Path::new("/home/user"), &homes));
    assert!(!super::state(&home.join("credentials.key"), Path::new("/home/user"), &[]));
    assert!(super::state(&config.join("config.toml"), Path::new("/home/user"), &split));
}

#[cfg(unix)]
#[tokio::test]
async fn file_read_refuses_special_files_without_blocking() {
    let root = test_root("tools-read-fifo");

    fs::create_dir_all(&root).unwrap();

    let made = std::process::Command::new("mkfifo").arg(root.join("pipe")).status().unwrap();

    assert!(made.success());

    let result = tokio::time::timeout(
        Duration::from_secs(5),
        call(&policy(&root), Request::call(1, "file_read", json!({"path": "pipe"}))),
    )
    .await
    .unwrap();

    assert!(result.unwrap_err().to_string().contains("not a regular file"));

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn sandbox_mounts_repository_state_read_only() {
    let root = test_root("tools-sandbox-mounts");

    fs::create_dir_all(root.join(".git")).unwrap();

    let sandbox = Sandbox { runtime: "docker".into(), image: "local/tool:latest".into() };
    let process = sandbox.process("true", &root, &root.join("id")).unwrap();

    let args = process
        .as_std()
        .get_args()
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect::<Vec<_>>();

    assert!(args.contains(&format!(
        "type=bind,source={},target=/workspace/.git,readonly",
        root.join(".git").display()
    )));

    assert!(!args.iter().any(|argument| argument.contains("/workspace/.krabb")));

    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn advertises_tool_schemas_for_enabled_operations() {
    let root = test_root("tools-list");

    fs::create_dir_all(&root).unwrap();

    let response =
        call(&policy(&root), Request::call(1, "tools/list", json!({}))).await.unwrap().unwrap();

    let definitions = &response.result.unwrap()["tools"];

    assert!(definitions.as_array().unwrap().iter().any(|tool| tool["name"] == "file_read"));
    assert!(definitions.as_array().unwrap().iter().any(|tool| tool["name"] == "web_fetch"));
    assert!(!definitions.as_array().unwrap().iter().any(|tool| tool["name"] == "shell_run"));
    assert!(tool_specs(true).iter().any(|tool| tool.name == "shell_run"));

    assert_eq!(
        definitions.as_array().unwrap().iter().find(|tool| tool["name"] == "file_write").unwrap()["schema"]
            ["required"],
        json!(["path", "text"])
    );

    let _ = fs::remove_dir_all(root);
}

#[test]
fn web_fetch_requires_safe_https_urls_and_public_addresses() {
    assert!(fetch_url_parse("https://example.com/article").is_ok());
    assert!(fetch_url_parse("https://example.com:444/article").is_err());
    assert!(fetch_url_parse("http://example.com/article").is_err());
    assert!(fetch_url_parse("https://user@example.com/").is_err());
    assert!(fetch_url_parse("https://localhost/").is_err());
    assert!(fetch_url_parse("https://service.internal/").is_err());

    assert!(public_ip("8.8.8.8".parse().unwrap()));
    assert!(public_ip("2606:4700:4700::1111".parse().unwrap()));
    assert!(!public_ip("127.0.0.1".parse().unwrap()));
    assert!(!public_ip("10.0.0.4".parse().unwrap()));
    assert!(!public_ip("169.254.169.254".parse().unwrap()));
    assert!(!public_ip("100.100.100.200".parse().unwrap()));
    assert!(!public_ip("::1".parse().unwrap()));
    assert!(!public_ip("fd00::1".parse().unwrap()));
    assert!(!public_ip("2001:db8::1".parse().unwrap()));
}

#[tokio::test]
async fn web_fetch_rejects_non_https_requests_without_network_access() {
    let root = test_root("krabb-tools-fetch");

    fs::create_dir_all(&root).unwrap();

    assert!(
        call(&policy(&root), Request::call(9, "web_fetch", json!({"url": "http://example.com/"})))
            .await
            .is_err()
    );

    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn web_fetch_denies_private_ip_literals_before_connecting() {
    assert!(super::fetch_url("https://127.0.0.1/").await.is_err());
    assert!(super::fetch_url("https://[::1]/").await.is_err());
}

#[test]
fn restricts_sandbox_command_to_the_active_workspace() {
    let root = test_root("krabb-tools-sandbox");
    let sandbox = Sandbox { runtime: "docker".into(), image: "local/tool:latest".into() };
    let command = sandbox.process("touch note", &root, Path::new("/tmp/container-id")).unwrap();

    let args = command
        .as_std()
        .get_args()
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect::<Vec<_>>();

    for argument in [
        "--pull=never",
        "--read-only",
        "--network=none",
        "--cap-drop=ALL",
        "--security-opt=no-new-privileges",
        "--pids-limit=128",
        "--memory=1g",
        "--cpus=2",
        "--tmpfs=/tmp:rw,noexec,nosuid,size=64m",
        "--entrypoint=sh",
        &format!("type=bind,source={},target=/workspace", root.display()),
        "local/tool:latest",
        "-lc",
        "touch note",
    ] {
        assert!(args.iter().any(|value| value == argument), "Missing argument: {argument}");
    }

    assert!(!args.iter().any(|value| value.contains("/var/run/docker.sock")));

    assert!(sandbox.process("true", Path::new("/tmp/work,space"), Path::new("/tmp/id")).is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn configured_sandbox_does_not_fall_back_to_host_shell() {
    let root = test_root("krabb-tools-sandbox");
    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();

    let sandbox = Sandbox {
        runtime: "krabb-missing-container-runtime".into(),
        image: "local/tool:latest".into(),
    };

    assert!(
        shell_with(
            "touch host-marker",
            &root,
            Placement::Container(&sandbox),
            false,
            None,
            crate::COMMAND_LIMIT
        )
        .await
        .is_err()
    );

    assert!(!root.join("host-marker").exists());

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn sandbox_smoke_runs_through_the_configured_runtime() {
    use std::os::unix::fs::PermissionsExt;

    let root = test_root("krabb-tools-sandbox-smoke");
    let runtime = root.join("runtime");
    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();

    fs::write(
        &runtime,
        "#!/bin/sh\ncase \"$1\" in\ncreate) while [ \"$#\" -gt 0 ]; do\n  case \"$1\" in\n    --cidfile) printf '%s\\n' 0123456789abcdef > \"$2\"; shift 2 ;;\n    -lc) shift; printf '%s' \"$1\" > script; exit 0 ;;\n    *) shift ;;\n  esac\ndone ;;\nstart) /bin/sh script ;;\nrm) exit 0 ;;\nesac\n",
    )
    .unwrap();

    fs::set_permissions(&runtime, fs::Permissions::from_mode(0o700)).unwrap();

    let sandbox =
        Sandbox { runtime: runtime.display().to_string(), image: "local/tool:latest".into() };

    let output = shell_with(
        "printf sandboxed",
        &root,
        Placement::Container(&sandbox),
        false,
        None,
        crate::COMMAND_LIMIT,
    )
    .await
    .unwrap();

    assert_eq!(String::from_utf8_lossy(&output.stdout), "sandboxed");
    assert!(!root.join("host-marker").exists());

    let _ = fs::remove_dir_all(root);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn retries_launch_while_an_executable_is_open_for_writing() {
    use std::{fs::OpenOptions, os::unix::fs::PermissionsExt, thread};

    let root = test_root("krabb-tools-executable-busy");
    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();

    let executable = root.join("runtime");

    fs::write(&executable, "#!/bin/sh\nprintf launched\n").unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();

    let writable = OpenOptions::new().write(true).open(&executable).unwrap();

    let release = thread::spawn(move || {
        thread::sleep(Duration::from_millis(30));
        drop(writable);
    });

    let output = super::capture(
        super::Command::new(&executable),
        None,
        super::Group::Child,
        crate::COMMAND_LIMIT,
    )
    .await
    .unwrap();

    release.join().unwrap();

    assert_eq!(String::from_utf8_lossy(&output.stdout), "launched");

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn writes_preserve_ordinary_permissions_and_keep_new_files_private() {
    use std::os::unix::fs::PermissionsExt;

    let root = test_root("write-permissions");

    fs::create_dir_all(&root).unwrap();

    let policy = policy(&root);
    let path = root.join("script");

    for mode in [None, Some(0o755), Some(0o640), Some(0o200), Some(0o6755)] {
        if let Some(mode) = mode {
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        }

        call(
            &policy,
            Request::call(
                1,
                "file_write",
                json!({
                    "path": "script", "text": "#!/bin/sh\nexit 0\n", "approve": true
                }),
            ),
        )
        .await
        .unwrap();

        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o7777,
            mode.unwrap_or(0o600) & 0o777
        );

        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();

        assert_eq!(fs::read_to_string(&path).unwrap(), "#!/bin/sh\nexit 0\n");
    }

    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn tools_read_write_list_and_search_within_root() {
    let root = test_root("krabb-tools");
    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();

    let policy = Arc::new(policy(&root));

    let write = call(
        &policy,
        Request::call(
            1,
            "file_write",
            json!({"path": "note.txt", "text": "hello", "approve": true}),
        ),
    )
    .await
    .unwrap()
    .unwrap();

    assert_eq!(write.result.unwrap()["ok"], true);

    call(
        &policy,
        Request::call(
            11,
            "file_write",
            json!({"path": "a/b/note.txt", "text": "nested", "approve": true}),
        ),
    )
    .await
    .unwrap()
    .unwrap();

    assert_eq!(fs::read_to_string(root.join("a/b/note.txt")).unwrap(), "nested");

    let read = call(&policy, Request::call(2, "file_read", json!({"path": "note.txt"})))
        .await
        .unwrap()
        .unwrap();

    assert_eq!(read.result.unwrap()["text"], "hello");

    let nested = root.join("nested");

    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join("nested.txt"), "nested").unwrap();

    let nested_read = call(
        &policy,
        Request::call(
            8,
            "file_read",
            json!({"path": "nested.txt", "workspace": nested.display().to_string()}),
        ),
    )
    .await
    .unwrap()
    .unwrap();

    assert_eq!(nested_read.result.unwrap()["text"], "nested");

    assert!(call(
        &policy,
        Request::call(
            9,
            "file_read",
            json!({"path": "nested.txt", "workspace": root.parent().unwrap().display().to_string()}),
        ),
    )
    .await
    .is_err());

    let listed =
        call(&policy, Request::call(3, "file_list", json!({"path": "."}))).await.unwrap().unwrap();

    assert!(
        listed.result.unwrap()["items"]
            .as_array()
            .is_some_and(|items| { items.iter().any(|item| item == "note.txt") })
    );

    let mut hits = Vec::new();

    search(&root, &policy, "ell", &mut hits).unwrap();

    assert_eq!(hits.len(), 1);

    assert!(file(&policy, "../outside").is_err());

    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn names_and_text_in_any_script_survive_every_file_tool() {
    let root = test_root("krabb-tools-unicode");
    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();

    let policy = policy(&root);

    let samples = [
        ("caf\u{e9} \u{fc}ber.txt", "na\u{ef}ve r\u{e9}sum\u{e9}"),
        (
            "\u{65e5}\u{672c}\u{8a9e} \u{30e1}\u{30e2}.txt",
            "\u{4f1a}\u{8b70}\u{306f}\u{4e5d}\u{6642}",
        ),
        ("\u{639}\u{631}\u{628}\u{64a}.txt", "\u{645}\u{631}\u{62d}\u{628}\u{627}"),
        (
            "\u{939}\u{93f}\u{928}\u{94d}\u{926}\u{940}.txt",
            "\u{928}\u{92e}\u{938}\u{94d}\u{924}\u{947}",
        ),
        ("\u{1f468}\u{200d}\u{1f4bb}.txt", "\u{1f980} \u{1f1ee}\u{1f1f9}"),
    ];

    for (name, text) in samples {
        fs::write(root.join(name), text).unwrap();

        let mut hits = Vec::new();

        search(&root, &policy, text, &mut hits).unwrap();

        assert_eq!(hits.len(), 1, "{name}: {hits:?}");
        assert!(hits[0].contains(name), "{name}: {hits:?}");
    }

    for args in [vec!["init", "--quiet"], vec!["add", "--intent-to-add", "."]] {
        let args = args.into_iter().map(str::to_owned).collect::<Vec<_>>();

        assert!(git(&args, &root).await.unwrap().status.success());
    }

    let status = git(&["status".into(), "--short".into()], &root).await.unwrap();
    let status = String::from_utf8_lossy(&status.stdout).into_owned();

    let diff = git(&["diff".into()], &root).await.unwrap();
    let diff = String::from_utf8_lossy(&diff.stdout).into_owned();

    for (name, text) in samples {
        assert!(status.contains(name), "{status}");
        assert!(diff.contains(&format!("b/{name}")) && diff.contains(text), "{diff}");
    }

    let _ = fs::remove_dir_all(root);
}

#[test]
fn list_enforces_entry_limit_while_reading() {
    let root = test_root("krabb-tools-list");
    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();

    for index in 0..=ENTRY_LIMIT {
        fs::File::create(root.join(format!("entry-{index}"))).unwrap();
    }

    let path = confined(&policy(&root), ".", None, false).unwrap();
    let error = list_confined(&path).unwrap_err();

    assert_eq!(error.to_string(), "List exceeds the entry limit");

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[test]
fn search_skips_symlinks() {
    use std::os::unix::fs::symlink;

    let root = test_root("krabb-tools-link");
    let outside = test_root("krabb-tools-outside");
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_file(&outside);

    fs::create_dir_all(&root).unwrap();
    fs::write(&outside, "secret").unwrap();
    symlink(&outside, root.join("outside")).unwrap();

    let mut hits = Vec::new();

    search(&root, &policy(&root), "secret", &mut hits).unwrap();

    assert!(hits.is_empty());

    let _ = fs::remove_dir_all(root);
    let _ = fs::remove_file(outside);
}

#[cfg(unix)]
#[test]
fn search_passes_over_entries_it_cannot_open() {
    use std::os::unix::{ffi::OsStrExt, fs::PermissionsExt};

    let root = test_root("krabb-tools-closed");
    let _ = fs::remove_dir_all(&root);
    let closed = root.join("closed");
    let odd = root.join(std::ffi::OsStr::from_bytes(b"odd-\xff.txt"));

    fs::create_dir_all(&closed).unwrap();
    fs::write(closed.join("inside.txt"), "needle").unwrap();
    fs::write(root.join("open.txt"), "needle").unwrap();
    fs::write(&odd, "needle").unwrap();
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();

    let mut hits = Vec::new();
    let result = search(&root, &policy(&root), "needle", &mut hits);

    fs::set_permissions(&closed, fs::Permissions::from_mode(0o700)).unwrap();

    result.unwrap();

    // The closed folder holds a third match, which only root would reach.

    assert!(hits.len() >= 2, "{hits:?}");
    assert!(hits.iter().any(|hit| hit.contains("open.txt")));
    assert!(hits.iter().any(|hit| hit.contains("odd-")));

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn rejects_dangling_write_symlinks() {
    use std::os::unix::fs::symlink;

    let root = test_root("krabb-tools-dangling");
    let outside = test_root("krabb-tools-dangling-target");
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_file(&outside);

    fs::create_dir_all(&root).unwrap();
    symlink(&outside, root.join("dangling")).unwrap();

    let result = call(
        &Arc::new(policy(&root)),
        Request::call(
            1,
            "file_write",
            json!({"path": "dangling", "text": "secret", "approve": true}),
        ),
    )
    .await;

    assert!(result.is_err());
    assert!(!outside.exists());

    let _ = fs::remove_dir_all(root);
    let _ = fs::remove_file(outside);
}

#[test]
fn search_enforces_workload_limits() {
    let cancel = Arc::new(super::AtomicBool::new(true));
    let mut budget = super::Search::with_cancel(cancel);

    assert!(budget.visit(0, false).is_err());

    let mut budget = super::Search::new();

    budget.nodes = super::SEARCH_NODES;

    assert!(budget.visit(0, false).is_err());

    let mut budget = super::Search::new();

    budget.bytes = super::SEARCH_BYTES;

    assert!(budget.read(1).is_err());

    let mut budget = super::Search::new();

    assert!(budget.visit(super::SEARCH_DEPTH + 1, false).is_err());

    let mut budget = super::Search::new();

    budget.files = super::SEARCH_FILES;

    assert!(budget.visit(0, false).is_err());

    let mut budget = super::Search::new();

    budget.directories = super::SEARCH_DIRECTORIES;

    assert!(budget.visit(0, true).is_err());
}

#[tokio::test]
async fn shell_requires_approval() {
    let root = test_root("krabb-tools-shell");

    fs::create_dir_all(&root).unwrap();

    let policy = Arc::new(policy(&root));

    let error =
        call(&policy, Request::call(1, "shell_run", json!({"command": "pwd"}))).await.unwrap_err();

    assert!(error.to_string().contains("disabled"));

    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn tools_validate_requests_and_can_run_approved_shell() {
    let root = test_root("krabb-tools-approved");
    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();

    let mut approved = policy(&root);

    approved.shell = Shell::On;

    let output =
        call(&approved, Request::call(1, "shell_run", json!({"command": "pwd", "approve": true})))
            .await;

    assert_eq!(output.unwrap().unwrap().result.unwrap()["status"], 0);

    assert!(call(&approved, Request::call(2, "file_read", json!({}))).await.is_err());

    assert!(call(&approved, Request::call(3, "file_write", json!({"path": "x"}))).await.is_err());

    assert!(
        call(
            &approved,
            Request::call(3, "file_write", json!({"path": "blocked/file", "text": "x"}))
        )
        .await
        .is_err()
    );

    assert!(!root.join("blocked").exists());

    assert!(
        call(&approved, Request::call(4, "file_write", json!({"path": "x", "text": "x"})))
            .await
            .is_err()
    );

    assert!(call(&approved, Request::call(5, "file_search", json!({}))).await.is_err());

    assert!(
        call(&approved, Request::call(6, "file_list", json!({"path": "missing"}))).await.is_err()
    );

    for args in [vec!["status"], vec!["diff"], vec!["worktree", "list"]] {
        let git =
            call(&approved, Request::call(7, "git_run", json!({"args": args, "approve": true})))
                .await;

        assert!(git.unwrap().unwrap().result.unwrap()["status"].is_number());
    }

    assert!(
        call(
            &approved,
            Request::call(
                7,
                "git_run",
                json!({"args": ["worktree", "add", "../copy"], "approve": true})
            )
        )
        .await
        .is_err()
    );

    assert!(
        call(
            &approved,
            Request::call(
                7,
                "git_run",
                json!({"args": ["worktree", "add", "--detach", "../copy"], "approve": true})
            )
        )
        .await
        .is_err()
    );

    assert!(
        call(
            &approved,
            Request::call(
                7,
                "git_run",
                json!({"args": ["worktree", "remove", "../copy"], "approve": true})
            )
        )
        .await
        .is_err()
    );

    let active = root.join("active");
    let sibling = root.join("sibling");

    fs::create_dir_all(&active).unwrap();
    fs::create_dir_all(&sibling).unwrap();

    assert!(
        call(
            &approved,
            Request::call(
                7,
                "git_run",
                json!({
                    "args": ["worktree", "remove", sibling.display().to_string()],
                    "workspace": active.display().to_string(),
                    "approve": true
                }),
            ),
        )
        .await
        .is_err()
    );

    assert!(
        call(
            &approved,
            Request::call(7, "git_run", json!({"args": ["status", 1], "approve": true}))
        )
        .await
        .is_err()
    );

    assert!(
        call(&approved, Request::call(8, "git_run", json!({"args": ["reset"], "approve": true})))
            .await
            .is_err()
    );

    assert!(call(&approved, Request::call(9, "unknown", json!({}))).await.unwrap().is_none());

    let note = Request::Note { jsonrpc: "2.0".into(), method: "list".into(), params: json!({}) };

    assert!(call(&approved, note).await.unwrap().is_none());
    assert!(file(&Policy { root: None, ..approved }, ".").is_err());

    let _ = fs::remove_dir_all(root);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn approved_worktrees_do_not_run_hooks() {
    use std::os::unix::fs::PermissionsExt;

    let root = test_root("krabb-tools-worktree");
    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("README"), "test\n").unwrap();

    for args in [
        vec!["init".into()],
        vec!["config".into(), "user.email".into(), "test@example.com".into()],
        vec!["config".into(), "user.name".into(), "Krabb Test".into()],
        vec!["config".into(), "commit.gpgsign".into(), "false".into()],
        vec!["add".into(), "README".into()],
        vec!["commit".into(), "-qm".into(), "initial".into()],
    ] {
        let output = git(&args, &root).await.unwrap();

        assert!(
            output.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let marker = root.join("hook-ran");

    let hook = root.join(".git/hooks/post-checkout");

    fs::write(&hook, format!("#!/bin/sh\nprintf ran > '{}'\n", marker.display())).unwrap();

    let mut permissions = fs::metadata(&hook).unwrap().permissions();

    permissions.set_mode(0o700);
    fs::set_permissions(&hook, permissions).unwrap();

    let target = root.join("copy");

    let result = call(
        &Arc::new(Policy { shell: Shell::On, ..policy(&root) }),
        Request::call(
            1,
            "git_run",
            json!({
                "args": ["worktree", "add", target.display().to_string()],
                "approve": true
            }),
        ),
    )
    .await
    .unwrap()
    .unwrap();

    let payload = result.result.unwrap();

    assert_eq!(
        payload["status"], 0,
        "git worktree add failed: stdout={} stderr={}",
        payload["stdout"], payload["stderr"]
    );

    assert!(target.join("README").is_file());
    assert!(!marker.exists());

    let outside = test_root("krabb-tools-outside").join("elsewhere");

    let added = git(&["worktree".into(), "add".into(), outside.display().to_string()], &root)
        .await
        .unwrap();

    assert!(added.status.success(), "{}", String::from_utf8_lossy(&added.stderr));

    let removed = call(
        &Arc::new(Policy { shell: Shell::On, ..policy(&root) }),
        Request::call(
            2,
            "git_run",
            json!({"args": ["worktree", "remove", "elsewhere"], "approve": true}),
        ),
    )
    .await
    .unwrap()
    .unwrap()
    .result
    .unwrap();

    assert_ne!(removed["status"], 0);
    assert!(outside.join("README").is_file());

    let _ = fs::remove_dir_all(outside.parent().unwrap());
    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn tools_cover_command_helpers_and_missing_workspace() {
    let root = test_root("krabb-tools-helpers");
    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();

    assert!(shell("printf hello", &root).await.unwrap().status.success());
    assert!(git(&["status".into()], &root).await.is_ok());

    assert!(denied("Already denied.").to_string().ends_with("Already denied."));

    assert!(file(&Policy { root: Some(root.join("missing")), shell: Shell::Off }, ".").is_err());

    assert!(search(&root.join("missing"), &policy(&root), "x", &mut Vec::new()).is_ok());

    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn selected_workspace_replaces_the_default_root_without_escaping_it() {
    let default_root = test_root("krabb-tools-default-root");
    let selected_root = test_root("krabb-tools-selected-root");
    let outside_file = test_root("krabb-tools-outside-file");
    let _ = fs::remove_dir_all(&default_root);
    let _ = fs::remove_dir_all(&selected_root);
    let _ = fs::remove_file(&outside_file);

    fs::create_dir_all(&default_root).unwrap();
    fs::create_dir_all(&selected_root).unwrap();
    fs::write(selected_root.join("README.md"), "session workspace").unwrap();
    fs::write(&outside_file, "outside session workspace").unwrap();

    let selected = call(
        &policy(&default_root),
        Request::call(
            1,
            "file_list",
            json!({"path": ".", "workspace": selected_root.display().to_string()}),
        ),
    )
    .await
    .unwrap()
    .unwrap();

    assert_eq!(selected.result.unwrap()["items"], json!(["README.md"]));

    let outside = call(
        &policy(&default_root),
        Request::call(
            2,
            "file_read",
            json!({
                "path": outside_file.display().to_string(),
                "workspace": selected_root.display().to_string(),
            }),
        ),
    )
    .await;

    assert!(outside.is_err());

    let _ = fs::remove_dir_all(default_root);
    let _ = fs::remove_dir_all(selected_root);
    let _ = fs::remove_file(outside_file);
}

#[cfg(unix)]
#[tokio::test]
async fn shell_starts_with_pwd_naming_its_directory() {
    let root = test_root("krabb-tools-pwd");

    fs::create_dir_all(&root).unwrap();

    let output = shell("printf %s \"$PWD\"", &root).await.unwrap();

    assert_eq!(String::from_utf8_lossy(&output.stdout), root.display().to_string());
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));

    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn shell_stops_background_processes_after_completion() {
    let root = test_root("krabb-tools-group");
    let marker = root.join("marker");
    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();

    #[cfg(unix)]
    let command = "(sleep 1; touch marker) >/dev/null 2>&1 &";

    #[cfg(windows)]
    let command = {
        fs::write(
            root.join("background.cmd"),
            "@echo off\r\necho ready > ready\r\nping -n 20 127.0.0.1 > nul\r\necho leaked > marker\r\n",
        )
        .unwrap();
        fs::write(
            root.join("parent.cmd"),
            "@echo off\r\nstart \"\" /b cmd /c .\\background.cmd >nul 2>&1\r\n:wait\r\nif not exist ready goto wait\r\n",
        )
        .unwrap();

        // The shell never runs programs from the workspace by bare name, so name the path.
        r".\parent.cmd"
    };

    assert!(shell(command, &root).await.unwrap().status.success());

    tokio::time::sleep(Duration::from_millis(2_500)).await;

    assert!(!marker.exists());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn shell_placement_prefers_a_configured_container() {
    let sandbox = Sandbox::parse(Some("docker"), Some("local/tool:latest")).unwrap().unwrap();

    let reach = Reach { hidden: vec!["/home/user/.ssh".into()], home: None };

    assert_eq!(placement(Some(&sandbox), Some(&reach)), Placement::Container(&sandbox));
    assert_eq!(placement(Some(&sandbox), None), Placement::Container(&sandbox));
    assert_eq!(placement(None, Some(&reach)), Placement::Sandbox(&reach));
    assert_eq!(placement(None, None), Placement::Host);
    assert_eq!(Placement::Container(&sandbox).reach(), Err(&sandbox));
    assert_eq!(Placement::Sandbox(&reach).reach(), Ok(Some(&reach)));
    assert_eq!(Placement::Host.reach(), Ok(None));
}

#[test]
fn each_level_adds_its_folders_and_only_host_runs_unconfined() {
    let reach = Reach { hidden: Vec::new(), home: Some("/home/ada".into()) };
    let root = Path::new("/work");
    let roots = |level| reach.bound(root, level).map(|bound| bound.roots);

    assert_eq!(roots(None), Some(vec![root.to_path_buf()]));
    assert_eq!(roots(Some("workspace")), Some(vec![root.to_path_buf()]));
    assert_eq!(roots(Some("system")), Some(vec![root.to_path_buf(), "/".into()]));
    assert_eq!(roots(Some("host")), None);

    assert_eq!(roots(Some("home")), Some(vec![root.to_path_buf(), "/home/ada".into()]));
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test]
async fn os_sandbox_keeps_shell_and_git_inside_the_workspace() {
    let base = test_root("krabb-tools-confined");
    let root = base.join("workspace");
    let home = base.join("home");
    let _ = fs::remove_dir_all(&base);

    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::write(home.join("credentials.json"), "secret-token").unwrap();

    let reach = Reach { hidden: vec![home.clone()], home: None };

    if krabb_process::Mechanism::current().is_none() {
        assert_eq!(std::env::consts::OS, "linux", "the macOS sandbox is unavailable");

        eprintln!("Landlock is unavailable; skipping the OS sandbox test.");
        return;
    }

    fs::write(base.join("readable"), "public").unwrap();

    let policy = Policy { shell: Shell::On, ..policy(&root) };

    let run_at = |command: String, level: &'static str| {
        let policy = policy.clone();
        let reach = reach.clone();

        async move {
            let request = Request::call(
                1,
                "shell_run",
                json!({"command": command, "approve": true, "reach": level}),
            );

            call_with_sandbox(&policy, request, Placement::Sandbox(&reach))
                .await
                .unwrap()
                .unwrap()
                .result
                .unwrap()
        }
    };

    let run = |command: String| run_at(command, "workspace");
    let written = run("printf inside > note && cat note".into()).await;

    assert_eq!(written["status"], 0, "{written}");
    assert_eq!(written["stdout"], "inside");

    let secret = run(format!("cat '{}'", home.join("credentials.json").display())).await;

    assert_ne!(secret["status"], 0);
    assert!(!secret["stdout"].as_str().unwrap().contains("secret-token"));

    let outside = run(format!("printf x > '{}'", base.join("escaped").display())).await;

    assert_ne!(outside["status"], 0);
    assert!(!base.join("escaped").exists());

    let credentials = format!("cat '{}'", home.join("credentials.json").display());
    let wide = run_at(credentials, "system").await;

    assert_ne!(wide["status"], 0);
    assert!(!wide["stdout"].as_str().unwrap().contains("secret-token"));

    let public = run_at(format!("cat '{}'", base.join("readable").display()), "system").await;

    assert_eq!(public["stdout"], "public", "{public}");

    let planted = run_at(format!("printf x > '{}'", base.join("planted").display()), "system");

    assert_ne!(planted.await["status"], 0);
    assert!(!base.join("planted").exists(), "a wider level must stay read-only");

    let open = run_at(format!("cat '{}'", home.join("credentials.json").display()), "host");

    assert_eq!(open.await["stdout"], "secret-token");

    if cfg!(target_os = "linux") {
        assert_git_runs_confined(&policy, &reach, &root).await;
    }

    let _ = fs::remove_dir_all(base);
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test]
async fn a_member_shell_in_its_conversation_folder_cannot_read_another_channel() {
    let base = test_root("krabb-tools-folders");
    let own = base.join("folders/telegram-1");
    let other = base.join("folders/discord-2");
    let _ = fs::remove_dir_all(&base);

    fs::create_dir_all(&own).unwrap();
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("plan.txt"), "discord plan").unwrap();

    if krabb_process::Mechanism::current().is_none() {
        assert_eq!(std::env::consts::OS, "linux", "the macOS sandbox is unavailable");

        return;
    }

    let reach = Reach { hidden: vec![base.join("credentials.json")], home: None };
    let policy = Policy { shell: Shell::On, ..policy(&base) };
    let command = format!("cat '{}'", other.join("plan.txt").display());

    let params = json!({
        "command": command, "approve": true, "reach": "workspace",
        "workspace": own.display().to_string()
    });

    let output = call_with_sandbox(
        &policy,
        Request::call(1, "shell_run", params),
        Placement::Sandbox(&reach),
    )
    .await
    .unwrap()
    .unwrap()
    .result
    .unwrap();

    assert_ne!(output["status"], 0, "{output}");
    assert!(!output["stdout"].as_str().unwrap().contains("discord plan"));

    let _ = fs::remove_dir_all(base);
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn assert_git_runs_confined(policy: &Policy, reach: &Reach, root: &Path) {
    assert!(git(&["init".into()], root).await.unwrap().status.success());

    let status = call_with_sandbox(
        policy,
        Request::call(2, "git_run", json!({"args": ["status"], "approve": true})),
        Placement::Sandbox(reach),
    )
    .await
    .unwrap()
    .unwrap()
    .result
    .unwrap();

    assert_eq!(status["status"], 0, "{status}");

    let patch = "diff --git a/new.txt b/new.txt\nnew file mode 100644\n--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1 @@\n+patched\n";

    let patched = call_with_sandbox(
        policy,
        Request::call(3, "file_patch", json!({"text": patch, "approve": true})),
        Placement::Sandbox(reach),
    )
    .await
    .unwrap()
    .unwrap();

    assert_eq!(patched.result.unwrap()["ok"], true);
    assert_eq!(fs::read_to_string(root.join("new.txt")).unwrap(), "patched\n");
}

#[cfg(unix)]
#[tokio::test]
async fn host_shell_runs_as_the_user_in_its_own_process_group() {
    let root = test_root("krabb-tools-host-shell");
    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();

    let output = shell("echo $$; ps -o pgid= -p $$; id -u; pwd -P", &root).await.unwrap();

    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));

    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines = stdout.lines().map(str::trim).collect::<Vec<_>>();

    let own = rustix::process::getpgrp().as_raw_pid().to_string();
    let user = rustix::process::getuid().as_raw().to_string();
    let workspace = fs::canonicalize(&root).unwrap();

    assert_eq!(lines[0], lines[1]);
    assert_ne!(lines[1], own);
    assert_eq!(lines[2], user);
    assert_eq!(Path::new(lines[3]), workspace);

    let _ = fs::remove_dir_all(root);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn only_an_elevated_shell_may_gain_privileges_and_it_has_no_terminal() {
    let root = test_root("krabb-tools-elevated-shell");
    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();

    let probe = "echo $$; cut -d' ' -f6 /proc/$$/stat; grep NoNewPrivs /proc/$$/status; \
                 echo ${SUDO_ASKPASS:-unset}; echo ${LC_MESSAGES:-unset} ${LC_ALL:-unset} ${LANGUAGE:-unset}";

    let status = fs::read_to_string("/proc/self/status").unwrap();
    let inherited = status.lines().find(|line| line.starts_with("NoNewPrivs")).unwrap();

    let elevated =
        shell_with(probe, &root, Placement::Host, true, None, crate::COMMAND_LIMIT).await.unwrap();

    let locked =
        shell_with(probe, &root, Placement::Host, false, None, crate::COMMAND_LIMIT).await.unwrap();

    assert!(elevated.status.success(), "{}", String::from_utf8_lossy(&elevated.stderr));

    let stdout = String::from_utf8_lossy(&elevated.stdout);
    let lines = stdout.lines().map(str::trim).collect::<Vec<_>>();

    assert_eq!(lines[0], lines[1], "the shell leads its own session, so it has no terminal");
    assert_eq!(lines[2], inherited.trim());
    assert_eq!(lines[3], "unset");
    assert_eq!(lines[4], "C unset unset", "sudo must refuse in the language Krabb recognizes");
    assert!(String::from_utf8_lossy(&locked.stdout).contains("NoNewPrivs:\t1"));

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn a_shell_command_ends_when_the_time_it_got_is_over() {
    let root = test_root("krabb-tools-shell-limit");
    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();

    let limit = Duration::from_millis(200);
    let started = std::time::Instant::now();

    let error =
        shell_with("sleep 60", &root, Placement::Host, false, None, limit).await.unwrap_err();

    assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
    assert!(started.elapsed() < Duration::from_secs(30));

    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn host_shell_timeout_stops_its_process_group() {
    let root = test_root("krabb-tools-host-timeout");
    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();

    let command = "sleep 60 & echo $! > child; echo ready > ready; wait";
    let call = shell(command, &root);

    tokio::pin!(call);

    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            tokio::select! {
                result = &mut call => panic!("shell ended before timeout: {result:?}"),

                _ = tokio::time::sleep(Duration::from_millis(10)) => {
                    if root.join("ready").is_file() {
                        break;
                    }
                }
            }
        }
    })
    .await
    .unwrap();

    let child = fs::read_to_string(root.join("child")).unwrap().trim().to_owned();

    tokio::time::pause();
    tokio::time::advance(super::COMMAND_LIMIT + Duration::from_secs(1)).await;
    tokio::time::resume();

    let error = call.await.unwrap_err();

    assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);

    let mut stopped = false;

    for _ in 0..300 {
        let state =
            std::process::Command::new("ps").args(["-o", "stat=", "-p", &child]).output().unwrap();

        let state = String::from_utf8_lossy(&state.stdout);

        if state.trim().is_empty() || state.trim_start().starts_with('Z') {
            stopped = true;
            break;
        }

        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    assert!(stopped, "background child {child} outlived the timeout");

    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn process_cleanup_rejects_its_own_group() {
    let group = u32::try_from(rustix::process::getpgrp().as_raw_pid()).unwrap();

    assert!(super::external_group(group).is_none());
    assert!(super::external_group(u32::MAX).is_none());
}

#[cfg(unix)]
#[tokio::test]
async fn bounds_command_output() {
    let mut command = tokio::process::Command::new("sh");

    command.args(["-c", "yes output"]);

    let error =
        super::capture(command, None, super::Group::Child, crate::COMMAND_LIMIT).await.unwrap_err();

    assert_eq!(error.kind(), std::io::ErrorKind::FileTooLarge);

    let response =
        Response::ok(1, json!({"stdout": "x".repeat(super::OUTPUT_LIMIT), "stderr": ""}));

    assert!(serde_json::to_vec(&response).unwrap().len() < krabb_core::jsonl::MAX);
    assert!(super::response(1, json!({"stdout": "x"})).unwrap().is_some());
}

#[cfg(unix)]
#[tokio::test]
async fn git_filters_require_shell_authorization_and_approval() {
    let root = test_root("git-filter-authorization");

    fs::create_dir_all(&root).unwrap();

    for args in [vec!["init"], vec!["config", "filter.probe.clean", "touch filter-ran; cat"]] {
        assert!(
            git(&args.into_iter().map(str::to_owned).collect::<Vec<_>>(), &root)
                .await
                .unwrap()
                .status
                .success()
        );
    }

    fs::write(root.join("note"), "before\n").unwrap();

    assert!(git(&["add".into(), "note".into()], &root).await.unwrap().status.success());

    fs::write(root.join(".gitattributes"), "note filter=probe\n").unwrap();
    fs::write(root.join("note"), "after\n").unwrap();

    for (shell, approved) in [(Shell::Off, true), (Shell::Ask, false), (Shell::On, false)] {
        let policy = Policy { shell, ..policy(&root) };

        assert!(
            call(
                &policy,
                Request::call(1, "git_run", json!({"args": ["diff"], "approve": approved}))
            )
            .await
            .is_err()
        );

        assert!(!root.join("filter-ran").exists());
    }

    let policy = Policy { shell: Shell::On, ..policy(&root) };
    let sandbox = Sandbox { runtime: "unused".into(), image: "unused".into() };

    for name in ["git_run", "file_patch"] {
        assert!(
            super::call_with_sandbox(
                &policy,
                Request::call(2, name, json!({"args": ["diff"], "approve": true})),
                Placement::Container(&sandbox),
            )
            .await
            .is_err()
        );

        assert!(!root.join("filter-ran").exists());
    }

    assert!(
        call(&policy, Request::call(2, "git_run", json!({"args": ["diff"], "approve": true})))
            .await
            .is_ok()
    );

    assert!(root.join("filter-ran").exists());

    fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn applies_patches_from_a_workspace_inside_a_repository() {
    let repository = test_root("krabb-tools-nested-patch");
    let root = repository.join("workspace");
    let _ = fs::remove_dir_all(&repository);

    fs::create_dir_all(&root).unwrap();
    fs::write(repository.join("note.txt"), "outer\n").unwrap();
    fs::write(root.join("note.txt"), "before\n").unwrap();

    assert!(git(&["init".into()], &repository).await.unwrap().status.success());

    let patch = "diff --git a/note.txt b/note.txt\n--- a/note.txt\n+++ b/note.txt\n@@ -1 +1 @@\n-before\n+after\n";
    let from_top = patch.replace(" a/", " a/workspace/").replace(" b/", " b/workspace/");

    // Read from the repository's top, this path would name the workspace's own note.

    assert!(!apply(&root, &from_top, true).await.unwrap().status.success());
    assert!(patch_paths(&policy(&root), patch).is_ok());

    let applied = apply(&root, patch, false).await.unwrap();

    assert!(applied.status.success(), "{}", String::from_utf8_lossy(&applied.stderr));
    assert_eq!(fs::read_to_string(root.join("note.txt")).unwrap(), "after\n");
    assert_eq!(fs::read_to_string(repository.join("note.txt")).unwrap(), "outer\n");

    fs::remove_dir_all(repository).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn a_program_that_stops_reading_its_input_reports_its_own_error() {
    let mut command = tokio::process::Command::new("sh");

    command.args(["-c", "echo refused >&2; exit 3"]);

    let input = vec![b'x'; 4 * 1024 * 1024];

    let output = super::capture(command, Some(&input), super::Group::Child, crate::COMMAND_LIMIT)
        .await
        .unwrap();

    assert_eq!(output.status.code(), Some(3));
    assert_eq!(String::from_utf8_lossy(&output.stderr).trim(), "refused");
}

#[tokio::test]
async fn applies_approved_patches() {
    let root = test_root("krabb-tools-patch");
    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("note.txt"), "before\n").unwrap();

    assert!(git(&["init".into()], &root).await.unwrap().status.success());
    assert!(git(&["add".into(), "note.txt".into()], &root).await.unwrap().status.success());

    let patch = "diff --git a/note.txt b/note.txt\nindex 8f6f5f0..9d5e3f4 100644\n--- a/note.txt\n+++ b/note.txt\n@@ -1 +1 @@\n-before\n+after\n";

    assert!(apply(&root, patch, true).await.unwrap().status.success());

    let policy = Arc::new(Policy { shell: Shell::On, ..policy(&root) });

    assert!(call(&policy, Request::call(1, "file_patch", json!({"text": patch}))).await.is_err());

    assert!(
        patch_paths(
            &policy,
            "diff --git a/note.txt b/../../outside\n--- a/note.txt\n+++ b/../../outside\n"
        )
        .is_err()
    );

    for mode in [
        "new file mode 120000",
        "new mode 120000",
        "new file mode 160000",
        "new file mode 100120000",
    ] {
        let link = format!(
            "diff --git a/link b/link\n{mode}\n--- /dev/null\n+++ b/link\n@@ -0,0 +1 @@\n+/etc\n"
        );

        assert!(
            patch_paths(&policy, &link).unwrap_err().to_string().contains("regular files"),
            "{mode}"
        );
    }

    assert!(
        patch_paths(&policy, "diff --git a/f b/f\nrename old note.txt\nrename new ../out\n")
            .is_err()
    );

    let comment = concat!(
        "diff --git a/q.sql b/q.sql\n--- a/q.sql\n+++ b/q.sql\n@@ -1,2 +1,2 @@\n",
        "--- drop /etc/old\n+++ ../kept\n select 1;\n"
    );

    assert!(patch_paths(&policy, comment).is_ok());

    // Lines past the hunk's counts are headers again.
    let past = format!("{comment}--- a/../../outside\n+++ b/../../outside\n");

    assert!(patch_paths(&policy, &past).is_err());

    // Git does not take these as hunk headers, so the file header after one is a header to it.
    for broken in ["@@ -1,2 +1,2", "@@ -1,2 +1,2 @", "@@ -1,+2 +1,2 @@"] {
        let hidden = format!(
            "{comment}{broken}\n--- /dev/null\n+++ b/../../outside\n@@ -0,0 +1 @@\n+data\n"
        );

        assert!(patch_paths(&policy, &hidden).is_err(), "{broken}");
    }

    // Git reads a name with spaces whole, so its first word must not pass for the path.
    for spaced in [
        "--- /dev/null\n+++ b/note.txt x/../../outside\n",
        "--- /dev/null\n+++ /dev/null\u{a0}q\n",
        "--- /dev/null\n+++ b/ok\t/.env 2020-01-01 00:00:00.000000000 +0000\n",
        "--- a/note.txt\t2026-01-01\n+++ b/note.txt\t2026-01-01\n",
        "diff --git a/note.txt b/note.txt x\n",
        "diff --git a/note.txt b/note.txt\nrename from note.txt\nrename to note.txt\tz\n",
    ] {
        let error = patch_paths(&policy, spaced).unwrap_err().to_string();

        assert!(error.contains("spaces"), "{spaced}: {error}");
    }

    assert_eq!(super::hunk("@@ -3,2 +3 @@ fn main() {"), Some((2, 1)));

    assert!(
        patch_paths(&policy, "--- x/note.txt\n+++ x/note.txt\n")
            .unwrap_err()
            .to_string()
            .contains("a/ or b/")
    );

    assert!(
        patch_paths(
            &policy,
            "diff --git a/run.sh b/run.sh\nnew file mode 100755\n--- /dev/null\n+++ b/run.sh\n"
        )
        .is_ok()
    );

    assert!(
        patch_paths(
            &policy,
            concat!(
                "diff --git \"a/\\056krabb/x\" \"b/\\056krabb/x\"\n",
                "--- /dev/null\n+++ \"b/\\056krabb/x\"\n"
            )
        )
        .unwrap_err()
        .to_string()
        .contains("unquoted")
    );

    let result =
        call(&policy, Request::call(2, "file_patch", json!({"text": patch, "approve": true})))
            .await
            .unwrap()
            .unwrap();

    assert_eq!(result.result.unwrap()["ok"], true);
    assert_eq!(fs::read_to_string(root.join("note.txt")).unwrap(), "after\n");

    let _ = fs::remove_dir_all(root);
}
