mod persistence;
mod replies;

#[test]
fn media_cache_reserves_bytes_and_files_preserving_pinned_images() {
    krabb_test::cache::check(super::reserve_media);
}

use super::*;

#[test]
fn normalizes_text_images_audio_and_files() {
    let value = json!({
        "envelope": {
            "sourceNumber": "+1",
            "timestamp": 42,
            "dataMessage": {
                "message": "hello",
                "attachments": [
                    {"id": "img", "storedFilename": "/tmp/diagram.png", "contentType": "image/png", "filename": "diagram.png"},
                    {"id": "voice", "contentType": "audio/ogg", "filename": "voice.ogg"},
                    {"id": "note", "contentType": "text/plain", "filename": "note.txt"}
                ]
            }
        }
    });

    let event = normalize(&value).unwrap();

    assert_eq!(event["id"], "+1:+1:42");
    assert_eq!(event["content"][0]["kind"], "text");
    assert_eq!(event["content"][1]["kind"], "image");
    assert_eq!(event["content"][1]["uri"], "signal://attachment/img?recipient=KzE");
    assert_eq!(event["content"][2]["kind"], "audio");
    assert_eq!(event["content"][3]["kind"], "file");

    let sticker = json!({
        "envelope": {
            "sourceNumber": "+1",
            "timestamp": 44,
            "dataMessage": {"sticker": {"packId": "ab12", "packKey": "key", "stickerId": 3}}
        }
    });

    assert_eq!(
        normalize(&sticker).unwrap()["content"],
        json!([{"kind": "image", "uri": "signal://sticker/ab12/3", "alt": "Sticker"}])
    );

    let group = json!({
        "envelope": {
            "source": "+2",
            "timestamp": 43,
            "dataMessage": {
                "groupInfo": {"groupId": "group"},
                "attachments": [{"id": 7, "contentType": "application/octet-stream"}]
            }
        }
    });

    let group = normalize(&group).unwrap();

    assert_eq!(group["id"], "+2:group:43");
    assert_eq!(group["chat"], "group");
    assert_eq!(group["content"][0]["kind"], "file");
    assert_eq!(group["content"][0]["uri"], "signal://attachment/7?group=Z3JvdXA");
    assert!(normalize(&json!({"envelope":{"dataMessage":{}}})).is_none());
}

#[test]
fn distinguishes_same_timestamp_across_senders() {
    let first = json!({
        "envelope": {
            "sourceNumber": "+1",
            "timestamp": 42,
            "dataMessage": {"message": "one"}
        }
    });

    let second = json!({
        "envelope": {
            "sourceNumber": "+2",
            "timestamp": 42,
            "dataMessage": {"message": "two"}
        }
    });

    assert_ne!(normalize(&first).unwrap()["id"], normalize(&second).unwrap()["id"]);
}

#[test]
fn rejects_unsafe_media_paths() {
    assert!(local_media("file://../outside.txt").is_err());
    assert!(local_media("signal://attachment/1").is_err());
}

#[test]
fn retains_events_until_host_acknowledgement() {
    let mut inbox = Inbox::default();

    inbox.stage([json!({"id": "event", "chat": "chat"})]).unwrap();

    assert_eq!(inbox.events(1).unwrap()[0]["gateway_sequence"], 1);

    inbox.acknowledge(1).unwrap();
    inbox.acknowledge(1).unwrap();

    assert!(inbox.events(1).unwrap().is_empty());
}

#[test]
fn stages_received_events_idempotently() {
    let mut inbox = Inbox::default();
    let event = json!({"id": "event", "chat": "chat"});

    inbox.stage([event.clone()]).unwrap();
    inbox.stage([event]).unwrap();

    assert_eq!(inbox.pending.len(), 1);
}

#[test]
fn includes_a_bounded_receive_limit() {
    assert_eq!(
        receive_args("+1000", &[]),
        vec![
            "-a",
            "+1000",
            "--output",
            "json",
            "receive",
            "--ignore-attachments",
            "--max-messages",
            "32"
        ]
    );
}

#[test]
fn passes_attachment_origin_to_signal_cli() {
    assert_eq!(
        attachment_args("+1000", "7", &AttachmentOrigin::Recipient("+1".into()), &[]),
        vec!["-a", "+1000", "getAttachment", "--id", "7", "--recipient", "+1"]
    );

    assert_eq!(
        attachment_args("+1000", "7", &AttachmentOrigin::Group("group".into()), &[]),
        vec!["-a", "+1000", "getAttachment", "--id", "7", "--group-id", "group"]
    );
}

#[cfg(unix)]
#[tokio::test]
async fn bounds_signal_cli_output() {
    let value = run_with("printf", &["%s".into(), "[{\"ok\":true}]".into()]).await.unwrap();

    assert_eq!(value[0]["ok"], true);

    let value = run_with("printf", &["%s".into(), "plain".into()]).await.unwrap();

    assert_eq!(value["output"], "plain");
    assert!(run_with("sh", &["-c".into(), "exit 1".into()]).await.is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn resolves_signal_media_into_the_private_root() {
    let root = std::env::temp_dir().join(format!("krabb-signal-fetch-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(&root).unwrap();

    let root = std::fs::canonicalize(&root).unwrap();

    let value = signal_media_at(
        "+1000",
        "signal://attachment/7?recipient=KzEwMDA",
        &root,
        "sh",
        &["-c".into(), "printf '%s' 'aGVsbG8='".into()],
    )
    .await
    .unwrap();

    let path = value["uri"].as_str().unwrap().strip_prefix("file://").unwrap();

    assert!(std::path::Path::new(path).starts_with(&root));
    assert_eq!(std::fs::read(path).unwrap(), b"hello");

    let cached =
        signal_media_at("+1000", "signal://attachment/7?recipient=KzEwMDA", &root, "false", &[])
            .await
            .unwrap();

    assert_eq!(cached, value);

    let script = r#"[ "$3" = getSticker ] && [ "$5" = ab12 ] && [ "$7" = 3 ] && printf 'aGk='"#;

    let sticker = signal_media_at(
        "+1000",
        "signal://sticker/ab12/3",
        &root,
        "sh",
        &["-c".into(), script.into(), "sh".into()],
    )
    .await
    .unwrap();

    let path = sticker["uri"].as_str().unwrap().strip_prefix("file://").unwrap();

    assert_eq!(std::fs::read(path).unwrap(), b"hi");

    for invalid in ["signal://sticker/zz/3", "signal://sticker/ab12/x", "signal://sticker/ab12"] {
        assert!(signal_media_at("+1000", invalid, &root, "false", &[]).await.is_err());
    }

    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn incoming_attachments_respect_cache_budgets() {
    let root = std::env::temp_dir().join(format!("krabb-signal-capacity-{}", std::process::id()));

    std::fs::create_dir_all(&root).unwrap();

    let source = root.join("fixture.rs");

    std::fs::write(&source, "fn main() { println!(\"aGVsbG8=\"); }").unwrap();

    let executable = root.join(if cfg!(windows) { "fixture.exe" } else { "fixture" });

    let compiled = std::process::Command::new("rustc")
        .arg(&source)
        .arg("-o")
        .arg(&executable)
        .output()
        .unwrap();

    assert!(compiled.status.success(), "{}", String::from_utf8_lossy(&compiled.stderr));

    for case in ["bytes", "files", "protected-bytes", "protected-files"] {
        let fixture = krabb_test::cache::WriteFixture::new(case);

        let result = signal_media_at(
            "+1000",
            "signal://attachment/7?recipient=KzEwMDA",
            &fixture.root,
            executable.to_str().unwrap(),
            &[],
        )
        .await;

        fixture.verify(result, "signal-Nw.bin", b"hello");
    }

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn expires_and_bounds_media_cache() {
    let root = std::env::temp_dir().join(format!("krabb-signal-cleanup-{}", std::process::id()));

    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();

    let expired = root.join("expired.bin");
    let oldest = root.join("oldest.bin");
    let newest = root.join("newest.bin");

    fs::write(&expired, b"expired").unwrap();
    fs::write(&oldest, b"oldest").unwrap();
    fs::write(&newest, b"newest").unwrap();

    let now = SystemTime::now();

    OpenOptions::new()
        .write(true)
        .open(&expired)
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(now - MEDIA_TTL - Duration::from_secs(1)))
        .unwrap();

    OpenOptions::new()
        .write(true)
        .open(&oldest)
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(now - Duration::from_secs(2)))
        .unwrap();

    trim_media(&root, 10, MEDIA_CACHE_FILES).unwrap();

    assert!(!expired.exists());
    assert!(!oldest.exists());
    assert!(newest.exists());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn rejects_an_oversized_pending_event() {
    let mut inbox = Inbox::default();

    inbox
        .pending
        .push(Pending { sequence: 1, event: json!({"text": "x".repeat(krabb_core::jsonl::MAX)}) });

    assert!(inbox.events(1).is_err());
}

#[test]
fn stops_before_an_event_that_would_exceed_the_frame_limit() {
    let inbox = Inbox {
        pending: vec![
            Pending { sequence: 1, event: json!({"text": "small"}) },
            Pending { sequence: 2, event: json!({"text": "x".repeat(krabb_core::jsonl::MAX)}) },
        ],
        ..Default::default()
    };

    assert_eq!(inbox.events(1).unwrap().len(), 1);
}

#[test]
fn rejects_a_full_inbox() {
    let mut inbox = Inbox {
        pending: (0..QUEUE_LIMIT)
            .map(|sequence| Pending { sequence: sequence as u64, event: json!({"id": sequence}) })
            .collect(),
        ..Default::default()
    };

    assert!(inbox.stage([json!({"id": "new"})]).is_err());
}

#[test]
fn rejects_an_oversized_staged_event() {
    let mut inbox = Inbox::default();
    let event = json!({"text": "x".repeat(krabb_core::jsonl::MAX)});

    assert!(inbox.stage([event]).is_err());
}

#[test]
fn rejects_an_acknowledgement_for_a_future_sequence() {
    assert!(Inbox::default().acknowledge(1).is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn the_connection_test_needs_signal_cli_to_list_the_configured_account() {
    use std::os::unix::fs::PermissionsExt;

    let root = std::env::temp_dir().join(format!("krabb-signal-check-{}", std::process::id()));
    let script = root.join("signal-cli");

    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(&script, "#!/bin/sh\nprintf '%s' '[{\"number\":\"+15551234567\"}]'\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

    let command = script.to_str().unwrap();

    assert_eq!(check_with("+15551234567", command).await.unwrap(), json!({}));

    let other = check_with("+15550000000", command).await.unwrap_err().to_string();

    assert!(other.contains("no account matching KRABB_SIGNAL_ACCOUNT"), "{other}");

    assert!(check_with("+15551234567", &root.join("missing").display().to_string()).await.is_err());

    let _ = std::fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn polls_and_sends_through_a_configured_cli() {
    let poll = poll_with(
        "+1000",
        "sh",
        &["-c".into(), "printf '%s\\n' '{\"envelope\":{\"sourceNumber\":\"+1\",\"timestamp\":7,\"dataMessage\":{\"message\":\"hello\"}}}' '{\"envelope\":{\"sourceNumber\":\"+2\",\"timestamp\":8,\"dataMessage\":{\"message\":\"world\"}}}'".into()],
    )
    .await
    .unwrap();

    assert_eq!(poll["events"][0]["text"], "hello");
    assert_eq!(poll["events"][1]["text"], "world");

    // The message arrives on standard input, line breaks included.
    let sent = send_with(
        "+1000",
        &json!({"chat":"+2000","text":"hello\nworld"}),
        "sh",
        &[
            "-c".into(),
            "test \"$(cat)\" = \"$(printf 'hello\\nworld')\" && printf '%s' '{\"sent\":true}'"
                .into(),
        ],
    )
    .await
    .unwrap();

    assert_eq!(sent["sent"], true);

    let sent = send_with(
        "+1000",
        &json!({"chat":"group","private":false,"text":"hello"}),
        "sh",
        &["-c".into(), "printf '%s\\n' \"$@\"".into(), "signal-cli".into()],
    )
    .await
    .unwrap();

    assert_eq!(sent["output"], "-a\n+1000\nsend\n--message-from-stdin\n--group-id\ngroup\n");

    let sent = send_with(
        "+1000",
        &json!({"chat":"+2000","format":"markdown","text":"👋 **bold** *italic* ~~old~~ `code` [repo](https://example.com)\n\n> quote"}),
        "sh",
        &["-c".into(), "printf '%s\\n' \"$(cat)\" \"$@\"".into(), "signal-cli".into()],
    ).await.unwrap();

    let output = sent["output"].as_str().unwrap();

    assert!(output.contains("👋 bold italic old code repo (https://example.com)"));

    assert!(
        output.contains("--text-style\n3:4:BOLD\n8:6:ITALIC\n15:3:STRIKETHROUGH\n19:4:MONOSPACE")
    );

    assert!(output.ends_with("--\n+2000\n"));
}

#[cfg(unix)]
#[tokio::test]
async fn persists_received_output_before_parsing() {
    let root = std::env::temp_dir().join(format!("krabb-signal-spool-{}", std::process::id()));

    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();

    let path = root.join("signal-receive.jsonl");

    receive_to_spool(
        "+1000",
        "sh",
        &[
            "-c".into(),
            "printf '%s\\n' '{\"envelope\":{\"sourceNumber\":\"+1\",\"timestamp\":7,\"dataMessage\":{\"message\":\"hello\"}}}'".into(),
        ],
        &path,
    )
    .await
    .unwrap();

    let values = load_receive_spool(&path).unwrap().unwrap();

    assert_eq!(values.len(), 1);
    assert_eq!(normalize(&values[0]).unwrap()["text"], "hello");

    assert!(fs::read_dir(&root).unwrap().flatten().all(|entry| {
        !entry.file_name().to_string_lossy().starts_with(".signal-receive.jsonl.tmp-")
    }));

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn failed_receive_preserves_the_previous_spool() {
    let root =
        std::env::temp_dir().join(format!("krabb-signal-failed-spool-{}", std::process::id()));

    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();

    let path = root.join("signal-receive.jsonl");

    fs::write(
        &path,
        br#"{"envelope":{"sourceNumber":"+1","timestamp":7,"dataMessage":{"message":"old"}}}"#,
    )
    .unwrap();

    krabb_file::private(&path).unwrap();

    assert!(
        receive_to_spool("+1000", "sh", &["-c".into(), "printf partial; exit 1".into()], &path,)
            .await
            .is_err()
    );

    let values = load_receive_spool(&path).unwrap().unwrap();

    assert_eq!(normalize(&values[0]).unwrap()["text"], "old");

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn oversized_receive_output_terminates_and_preserves_the_previous_spool() {
    let root =
        std::env::temp_dir().join(format!("krabb-signal-oversized-spool-{}", std::process::id()));

    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();

    let path = root.join("signal-receive.jsonl");

    fs::write(
        &path,
        br#"{"envelope":{"sourceNumber":"+1","timestamp":7,"dataMessage":{"message":"old"}}}"#,
    )
    .unwrap();

    krabb_file::private(&path).unwrap();

    for stream in ["", " >&2"] {
        let script = format!("head -c {} /dev/zero{}; exec sleep 30", OUTPUT_LIMIT + 1, stream);

        let result = tokio::time::timeout(
            Duration::from_secs(3),
            receive_to_spool("+1000", "sh", &["-c".into(), script], &path),
        )
        .await
        .expect("oversized receive should terminate promptly");

        assert!(result.is_err());

        let values = load_receive_spool(&path).unwrap().unwrap();

        assert_eq!(normalize(&values[0]).unwrap()["text"], "old");
    }

    let _ = fs::remove_dir_all(root);
}

#[test]
fn removes_invalid_existing_spools() {
    let root =
        std::env::temp_dir().join(format!("krabb-signal-invalid-spool-{}", std::process::id()));

    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();

    let path = root.join("signal-receive.jsonl");

    fs::write(&path, b"partial json").unwrap();
    krabb_file::private(&path).unwrap();

    assert_eq!(load_or_clear_receive_spool(&path).unwrap(), None);
    assert!(!path.exists());

    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn resolves_media_inside_the_configured_root() {
    let root = std::env::temp_dir().join(format!("krabb-signal-media-{}", std::process::id()));

    let _ = std::fs::remove_dir_all(&root);

    std::fs::create_dir_all(&root).unwrap();

    let path = root.join("voice.ogg");

    std::fs::write(&path, b"voice").unwrap();

    let value = media_at(&format!("file://{}", path.display()), &root).await.unwrap();

    assert!(value["uri"].as_str().unwrap().ends_with("voice.ogg"));
    assert!(media_at("file://missing", &root).await.is_err());
    assert!(media_at("signal://attachment/1", &root).await.is_err());

    let outside = std::env::temp_dir().join(format!("krabb-signal-outside-{}", std::process::id()));

    std::fs::write(&outside, b"outside").unwrap();

    assert!(media_at(&format!("file://{}", outside.display()), &root).await.is_err());

    let _ = std::fs::remove_file(outside);
    let _ = std::fs::remove_dir_all(root);
}

fn spool_root(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("krabb-signal-{name}-{}", std::process::id()));

    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();

    root
}

#[cfg(unix)]
fn leftover_temporaries(root: &Path) -> usize {
    fs::read_dir(root)
        .unwrap()
        .flatten()
        .filter(|entry| {
            entry.file_name().to_string_lossy().starts_with(".signal-receive.jsonl.tmp-")
        })
        .count()
}

#[cfg(unix)]
const OLD_SPOOL: &[u8] =
    br#"{"envelope":{"sourceNumber":"+1","timestamp":7,"dataMessage":{"message":"old"}}}"#;

#[cfg(unix)]
#[tokio::test]
async fn receive_refuses_a_symlinked_spool_and_a_missing_signal_cli() {
    let root = spool_root("spool-refusals");
    let target = root.join("elsewhere.jsonl");
    let path = root.join("signal-receive.jsonl");

    fs::write(&target, b"kept").unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();

    let error = receive_to_spool("+1000", "sh", &["-c".into(), "exit 0".into()], &path)
        .await
        .unwrap_err()
        .to_string();

    assert!(error.contains("cannot be a symbolic link"), "{error}");
    assert_eq!(fs::read(&target).unwrap(), b"kept");

    fs::remove_file(&path).unwrap();

    let missing = root.join("no-such-signal-cli");

    let error = receive_to_spool("+1000", missing.to_str().unwrap(), &[], &path)
        .await
        .unwrap_err()
        .to_string();

    assert!(error.contains("signal-cli failed: "), "{error}");
    assert!(!path.exists());
    assert_eq!(leftover_temporaries(&root), 0);

    let error = receive_to_spool("+1000", "sh", &[], Path::new("/")).await.unwrap_err().to_string();

    assert!(error.contains("spool path is invalid"), "{error}");

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn receive_output_that_does_not_parse_leaves_the_previous_spool_in_place() {
    let root = spool_root("spool-garbled");
    let path = root.join("signal-receive.jsonl");

    fs::write(&path, OLD_SPOOL).unwrap();
    krabb_file::private(&path).unwrap();

    for (script, expected) in [
        ("printf 'not json\\n'", "JSONL output was invalid"),
        ("printf '\\377\\n'", "invalid UTF-8"),
    ] {
        let error = receive_to_spool("+1000", "sh", &["-c".into(), script.into()], &path)
            .await
            .unwrap_err()
            .to_string();

        assert!(error.contains(expected), "{script}: {error}");

        let values = load_receive_spool(&path).unwrap().unwrap();

        assert_eq!(normalize(&values[0]).unwrap()["text"], "old");
        assert_eq!(leftover_temporaries(&root), 0);
    }

    let _ = fs::remove_dir_all(root);
}

#[test]
fn spools_flatten_json_arrays_and_skip_blank_lines() {
    let root = spool_root("spool-arrays");
    let path = root.join("signal-receive.jsonl");

    krabb_file::save(&path, b"[{\"a\":1},{\"b\":2}]\n\n   \n{\"c\":3}\n").unwrap();

    let values = load_receive_spool(&path).unwrap().unwrap();

    assert_eq!(values, vec![json!({"a": 1}), json!({"b": 2}), json!({"c": 3})]);
    assert_eq!(load_receive_spool(&root.join("absent.jsonl")).unwrap(), None);

    let _ = fs::remove_dir_all(root);
}

#[test]
fn spools_that_are_not_utf8_are_reported_and_then_cleared() {
    let root = spool_root("spool-encoding");
    let path = root.join("signal-receive.jsonl");

    krabb_file::save(&path, [0xff, 0xfe, b'\n']).unwrap();

    let error = load_receive_spool(&path).unwrap_err().to_string();

    assert!(error.contains("invalid UTF-8"), "{error}");
    assert_eq!(load_or_clear_receive_spool(&path).unwrap(), None);
    assert!(!path.exists());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn an_unreadable_spool_that_cannot_be_removed_is_reported() {
    let root = spool_root("spool-directory");
    let path = root.join("signal-receive.jsonl");

    fs::create_dir_all(path.join("occupied")).unwrap();

    let error = load_or_clear_receive_spool(&path).unwrap_err().to_string();

    assert!(error.contains("could not be removed"), "{error}");
    assert!(path.is_dir());

    let _ = fs::remove_dir_all(root);
}

#[cfg(unix)]
#[tokio::test]
async fn polling_reports_failed_and_undecodable_signal_cli_output() {
    let failed = poll_with("+1000", "sh", &["-c".into(), "exit 3".into()]).await.unwrap_err();

    assert!(failed.to_string().contains("exited unsuccessfully (code Some(3))"), "{failed}");

    let binary =
        poll_with("+1000", "sh", &["-c".into(), "printf '\\377'".into()]).await.unwrap_err();

    assert!(binary.to_string().contains("output was invalid UTF-8"), "{binary}");

    let empty =
        poll_with("+1000", "sh", &["-c".into(), "printf '{\"other\":1}\\n'".into()]).await.unwrap();

    assert_eq!(empty["events"], json!([]));
}

#[tokio::test]
async fn attachment_uris_are_validated_before_signal_cli_runs() {
    let root = std::env::temp_dir().join(format!("krabb-signal-unused-{}", std::process::id()));

    let _ = fs::remove_dir_all(&root);

    for uri in [
        "https://example.com/a.png".to_owned(),
        "signal://attachment/".to_owned(),
        "signal://attachment/?recipient=KzE".to_owned(),
        format!("signal://attachment/{}", "a".repeat(129)),
        "signal://attachment/a\u{7}b".to_owned(),
        "signal://attachment/a#b".to_owned(),
    ] {
        let error = signal_media_at("+1000", &uri, &root, "false", &[]).await.unwrap_err();

        assert!(error.to_string().contains("Signal media URI is invalid"), "{uri:?}: {error}");
    }

    assert!(!root.exists());
}

#[test]
fn local_media_must_be_a_file_uri_without_parent_segments() {
    let remote = local_media("https://example.com/a.png").unwrap_err().to_string();

    assert!(remote.contains("must be a local file"), "{remote}");

    let escape = local_media("file:///tmp/media/../secret").unwrap_err().to_string();

    assert!(escape.contains("Signal media path is invalid"), "{escape}");
}

#[cfg(unix)]
#[tokio::test]
async fn failed_attachment_fetches_store_nothing_and_object_output_is_decoded() {
    let root = spool_root("fetch-failures");
    let root = fs::canonicalize(&root).unwrap();
    let uri = "signal://attachment/7?recipient=KzEwMDA";

    for (script, expected) in [
        ("exit 2", "exited unsuccessfully (code Some(2))"),
        ("printf '\\377'", "output was invalid UTF-8"),
        ("printf 'not base64!'", "not valid base64"),
    ] {
        let error = signal_media_at("+1000", uri, &root, "sh", &["-c".into(), script.into()])
            .await
            .unwrap_err();

        assert!(error.to_string().contains(expected), "{script}: {error}");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0, "{script}");
    }

    let value = signal_media_at(
        "+1000",
        uri,
        &root,
        "sh",
        &["-c".into(), "printf '%s' '{\"output\":\"aGk=\"}'".into()],
    )
    .await
    .unwrap();

    let path = value["uri"].as_str().unwrap().strip_prefix("file://").unwrap();

    assert_eq!(fs::read(path).unwrap(), b"hi");

    let sticker = signal_media_at(
        "+1000",
        "signal://sticker/ab12/4",
        &root,
        "sh",
        &["-c".into(), "printf '%s' '\"aGV5\"'".into()],
    )
    .await
    .unwrap();

    let path = sticker["uri"].as_str().unwrap().strip_prefix("file://").unwrap();

    assert_eq!(fs::read(path).unwrap(), b"hey");

    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn local_media_larger_than_the_limit_is_refused() {
    let root = spool_root("large-media");
    let path = root.join("large.bin");

    fs::File::create(&path).unwrap().set_len(krabb_core::limits::attachment() as u64 + 1).unwrap();

    let error = media_at(&format!("file://{}", path.display()), &root).await.unwrap_err();

    assert!(error.to_string().contains("Signal media is too large"), "{error}");

    let _ = fs::remove_dir_all(root);
}

#[test]
fn attachment_origins_decode_recipients_and_groups_and_reject_tampering() {
    assert!(matches!(
        attachment_origin("recipient=KzEwMDA").unwrap(),
        AttachmentOrigin::Recipient(value) if value == "+1000"
    ));

    assert!(matches!(
        attachment_origin("group=Z3JvdXA").unwrap(),
        AttachmentOrigin::Group(value) if value == "group"
    ));

    for (query, expected) in [
        ("", "origin is missing"),
        ("recipient", "origin is missing"),
        ("recipient=***", "origin is invalid"),
        ("recipient=_w", "origin is invalid"),
        ("recipient=", "origin is invalid"),
        ("recipient=Bw", "origin is invalid"),
        ("channel=KzEwMDA", "origin is invalid"),
    ] {
        let error = attachment_origin(query).err().unwrap().to_string();

        assert!(error.contains(expected), "{query}: {error}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn sends_pass_markdown_styles_and_refuse_too_many_or_remote_attachments() {
    let script = r#"for a; do [ "$a" = --text-style ] && { printf '{"timestamp":5}'; exit 0; }; done; exit 9"#;

    let sent = send_with(
        "+1000",
        &json!({"chat": "+2000", "text": "**bold** move", "format": "markdown"}),
        "sh",
        &["-c".into(), script.into()],
    )
    .await
    .unwrap();

    assert_eq!(sent["references"][0]["text"], "bold move");

    let many = json!({"chat": "+2000", "text": "hi", "content": vec![json!({"kind": "text"}); 9]});
    let error = send_with("+1000", &many, "false", &[]).await.unwrap_err();

    assert!(error.to_string().contains("attachment count exceeded"), "{error}");

    let remote = json!({
        "chat": "+2000",
        "text": "hi",
        "content": [{"kind": "text", "text": "skipped"}, {"kind": "image", "uri": "https://example.com/a.png"}]
    });

    let error = send_with("+1000", &remote, "false", &[]).await.unwrap_err();

    assert!(error.to_string().contains("must be a local file"), "{error}");
}
