use super::*;
use krabb_core::types::Role;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);

        let root = std::env::temp_dir().join(format!(
            "krabb-retained-media-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));

        fs::create_dir_all(root.join("media")).unwrap();
        Self(root)
    }

    fn media(&self) -> PathBuf {
        self.0.join("media")
    }

    fn image(&self, name: &str, byte: u8) -> Content {
        let path = self.media().join(name);
        let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();

        bytes.push(byte);
        fs::write(&path, bytes).unwrap();
        Content::Image { uri: format!("file://{}", path.display()), alt: Some("fixture".into()) }
    }

    fn catalog(&self) -> PathBuf {
        self.0.join("data/sessions/index.json")
    }

    fn files(&self) -> usize {
        fs::read_dir(self.media().join("pinned")).map_or(0, |entries| entries.count())
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn path(content: &Content) -> PathBuf {
    let Content::Image { uri, .. } = content else {
        panic!("expected retained image: {content:?}");
    };

    PathBuf::from(uri.strip_prefix("file://").unwrap())
}

fn message(id: &str, content: Content) -> Message {
    Message {
        id: id.into(),
        session: "main".into(),
        role: Role::User,
        sender: None,
        content: vec![content],
    }
}

#[test]
fn retained_media_bounds_bytes_and_files_across_restarts_and_deduplicates() {
    for (bytes, files) in [(18, 100), (1000, 2)] {
        let fixture = Fixture::new();
        let mut store = Store::load(fixture.catalog()).unwrap();
        store.create("main", "local").unwrap();

        for index in 0..2 {
            let image = fixture.image(&format!("{index}.png"), index);
            let pinned = pin_bounded(vec![image], &fixture.media(), bytes, files).remove(0);
            store.push("main", message(&format!("{index}"), pinned)).unwrap();
        }

        drop(store);
        let mut store = Store::load(fixture.catalog()).unwrap();
        let duplicate = fixture.image("different-url.png", 0);
        let duplicate = pin_bounded(vec![duplicate], &fixture.media(), bytes, files).remove(0);

        assert_eq!(duplicate, store.sessions["main"].messages[0].content[0]);

        for index in 2..10 {
            let image = fixture.image("incoming.png", index);
            let rejected = pin_bounded(vec![image], &fixture.media(), bytes, files).remove(0);

            assert!(
                matches!(&rejected, Content::Text { text } if text.contains("storage is full"))
            );
            store.push("main", message(&format!("{index}"), rejected)).unwrap();

            assert_eq!(fixture.files(), 2);
        }

        assert_eq!(fs::read(path(&duplicate)).unwrap().len(), 9);
        store.queue_delivery("notice", "local", "main", true, None, "still writable").unwrap();
        let reopened = Store::load(fixture.catalog()).unwrap();

        assert_eq!(reopened.outbox[0].text, "still writable");
        assert_eq!(reopened.sessions["main"].messages.len(), 10);
    }
}

#[test]
fn retained_media_reclaims_only_after_last_durable_reference() {
    let fixture = Fixture::new();

    let mut store = Store::load(fixture.catalog()).unwrap();

    store.create("main", "local").unwrap();

    let image = pin(vec![fixture.image("image.png", 1)], &fixture.media()).remove(0);
    let pinned = path(&image);

    store.push("main", message("one", image.clone())).unwrap();
    store.fork("main", "fork").unwrap();
    store.clear_history("main").unwrap();

    assert!(pinned.is_file(), "Fork still references the image");

    store.queue("main", message("queued", image.clone())).unwrap();
    store.remove_deep("fork").unwrap();

    assert!(pinned.is_file(), "Queue still references the image");

    let queued = store.sessions["main"].queued[0].clone();

    store.begin("main", queued).unwrap();
    store.clear_history("main").unwrap();

    assert!(pinned.is_file(), "Inflight message still references the image");

    store.sessions.get_mut("main").unwrap().compacted_context =
        Some(vec![message("context", image)]);

    store.clear("main", "idle").unwrap();

    assert!(pinned.is_file(), "Compacted context still references the image");

    drop(store);

    let mut store = Store::load(fixture.catalog()).unwrap();

    assert!(pinned.is_file());

    store.clear_history("main").unwrap();

    assert!(!pinned.exists());
}

#[test]
fn retained_media_compaction_deletion_and_orphan_recovery() {
    let fixture = Fixture::new();
    let mut store = Store::load(fixture.catalog()).unwrap();

    store.create("main", "local").unwrap();

    let image = pin(vec![fixture.image("old.png", 1)], &fixture.media()).remove(0);
    let old = path(&image);

    store.push("main", message("old", image)).unwrap();

    for index in 0..krabb_core::session::MESSAGE_HISTORY_LIMIT {
        store
            .push("main", message(&index.to_string(), Content::Text { text: "local".into() }))
            .unwrap();
    }

    assert!(!old.exists());

    let image = pin(vec![fixture.image("retained.png", 2)], &fixture.media()).remove(0);
    let retained = path(&image);

    store.push("main", message("retained", image)).unwrap();

    let orphan = pin(vec![fixture.image("orphan.png", 3)], &fixture.media()).remove(0);
    let orphan = path(&orphan);

    drop(store);

    let mut store = Store::load(fixture.catalog()).unwrap();

    store.save().unwrap();

    assert!(!orphan.exists(), "Crash orphan is reclaimed on the next durable save");
    assert!(retained.is_file());

    store.remove_deep("main").unwrap();

    assert!(!retained.exists());
}

#[test]
fn retained_media_failed_save_preserves_previous_snapshot_images() {
    let fixture = Fixture::new();
    let catalog = fixture.0.join("sessions.json");
    let mut store = Store::load(&catalog).unwrap();

    store.media_root = Some(fixture.media());
    store.create("main", "local").unwrap();

    let image = pin(vec![fixture.image("image.png", 1)], &fixture.media()).remove(0);
    let pinned = path(&image);

    store.push("main", message("one", image)).unwrap();

    let saved = fixture.0.join("saved.json");

    fs::rename(&catalog, &saved).unwrap();
    fs::create_dir(&catalog).unwrap();

    assert!(store.clear_history("main").is_err());
    assert!(pinned.is_file());
    assert_eq!(store.sessions["main"].messages.len(), 1);

    fs::remove_dir(&catalog).unwrap();
    fs::rename(saved, &catalog).unwrap();

    let reopened = Store::load(catalog).unwrap();

    assert_eq!(path(&reopened.sessions["main"].messages[0].content[0]), pinned);

    store.clear_history("main").unwrap();

    assert!(!pinned.exists());
}

#[test]
fn retained_media_admission_rejects_cancelled_full_and_duplicate_messages() {
    let fixture = Fixture::new();
    let mut store = Store::load(fixture.catalog()).unwrap();
    let mut incoming = message("incoming", fixture.image("incoming.png", 1));

    assert!(!admitted(&store, &incoming, false), "No session capacity was admitted");

    store.create("main", "local").unwrap();
    store.cancel("main").unwrap();

    assert!(!admitted(&store, &incoming, false));

    let session = store.sessions.get_mut("main").unwrap();

    session.status = "working".into();
    session.queued = vec![message("queued", Content::Text { text: "queued".into() }); 100];

    assert!(!admitted(&store, &incoming, false));
    assert!(!admitted(&store, &incoming, true));
    assert_eq!(fixture.files(), 0);

    store.sessions.get_mut("main").unwrap().queued.pop();

    assert!(admitted(&store, &incoming, false));

    incoming.content = pin(incoming.content, &fixture.media());
    store.queue("main", incoming.clone()).unwrap();

    assert_eq!(fixture.files(), 1);
    assert!(!admitted(&store, &incoming, false));

    store.sessions.get_mut("main").unwrap().status = "idle".into();

    assert!(admitted(&store, &incoming, true));

    store.begin("main", incoming.clone()).unwrap();

    assert!(!admitted(&store, &incoming, true));
}

#[test]
fn retained_media_preserves_deferred_references_and_ignores_unmanaged_files() {
    let fixture = Fixture::new();
    let image = pin(vec![fixture.image("image.png", 1)], &fixture.media()).remove(0);
    let pinned = path(&image);
    let unrelated = fixture.media().join("pinned/notes.txt");

    fs::write(&unrelated, "local").unwrap();

    let deferred = serde_json::json!({"items": [image, null, 1]});
    let store = Store::default();

    reclaim(None, &fixture.media(), &store, std::iter::once(&deferred)).unwrap();

    assert!(pinned.is_file());

    reclaim(None, &fixture.media(), &store, std::iter::empty()).unwrap();

    assert!(!pinned.exists());
    assert!(unrelated.is_file());
}

#[test]
fn original_task_input_keeps_its_media_after_messages_are_trimmed() {
    let fixture = Fixture::new();
    let image = pin(vec![fixture.image("image.png", 1)], &fixture.media()).remove(0);
    let pinned = path(&image);
    let mut store = Store::default();

    store.ensure("main", "model").unwrap();
    store.sessions.get_mut("main").unwrap().original = Some(message("original", image));

    reclaim(None, &fixture.media(), &store, std::iter::empty()).unwrap();

    assert!(pinned.is_file());

    store.sessions.get_mut("main").unwrap().original = None;
    reclaim(None, &fixture.media(), &store, std::iter::empty()).unwrap();

    assert!(!pinned.exists());
}

#[test]
fn retained_media_counts_legacy_storage_and_preserves_non_image_content() {
    let fixture = Fixture::new();
    let image = fixture.image("image.png", 1);

    fs::create_dir(fixture.media().join("pinned")).unwrap();

    let legacy = fixture.media().join("pinned/legacy.bin");

    fs::write(&legacy, [0; 20]).unwrap();

    let rejected = pin_bounded(vec![image.clone()], &fixture.media(), 19, 10);

    assert!(matches!(&rejected[0], Content::Text { text } if text.contains("storage is full")));
    assert_eq!(fs::read(&legacy).unwrap().len(), 20);

    fs::remove_file(&legacy).unwrap();
    fs::write(&legacy, b"\x89PNG\r\n\x1a\nold").unwrap();

    let retained = Content::Image { uri: format!("file://{}", legacy.display()), alt: None };

    assert_eq!(
        pin_bounded(vec![retained.clone()], &fixture.media(), 0, 0),
        vec![retained],
        "Already retained legacy images remain usable even when the budget is full"
    );

    fs::remove_file(&legacy).unwrap();
    fs::create_dir(&legacy).unwrap();

    let rejected = pin(vec![image], &fixture.media());

    assert!(matches!(&rejected[0], Content::Text { text } if text.contains("unavailable")));

    let invalid = fixture.media().join("invalid.png");

    fs::write(&invalid, "invalid").unwrap();

    let content = vec![
        Content::Text { text: "keep text".into() },
        Content::Image { uri: "file:///unavailable/image.png".into(), alt: None },
        Content::Image { uri: format!("file://{}", invalid.display()), alt: None },
    ];

    assert_eq!(pin(content.clone(), &fixture.media()), content);
}

#[cfg(unix)]
#[test]
fn retained_media_rejects_symlinked_storage_without_touching_target() {
    let fixture = Fixture::new();
    let outside = fixture.0.join("outside");

    fs::create_dir(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, fixture.media().join("pinned")).unwrap();

    let image = fixture.image("image.png", 1);
    let result = pin(vec![image], &fixture.media());

    assert!(matches!(&result[0], Content::Text { text } if text.contains("unavailable")));
    assert!(reclaim(None, &fixture.media(), &Store::default(), std::iter::empty()).is_err());
    assert_eq!(fs::read_dir(outside).unwrap().count(), 0);
}

#[cfg(unix)]
#[tokio::test]
async fn retained_media_bridge_pins_only_admitted_messages_with_local_plugins() {
    use crate::{ApprovalMode, AsyncMutex, Live, Plugins, Stop, approval, process::Process};
    use std::{collections::BTreeMap, sync::Arc, sync::Mutex, time::Duration};

    for mode in ["accepted", "cancelled", "capacity", "queue"] {
        let fixture = Fixture::new();
        let image = fixture.image("incoming.png", 1);

        let event = serde_json::json!({
            "id": 42, "chat": 7, "sender": 8, "private": true,
            "content": [image, {"kind": "text", "text": "describe"}]
        });

        let channel_script = r#"
import json, sys
event = json.loads(sys.argv[1])
sent = False
for line in sys.stdin:
    request = json.loads(line)
    method = request['method']
    result = {}
    if method == 'hello':
        result = {'protocol': {'major': 0, 'minor': 1}, 'id': 'telegram',
                  'version': '0.1.0', 'capabilities': ['channel']}
    elif method == 'poll':
        result = {'events': [] if sent else [event]}
        sent = True
    elif method == 'send':
        result = {'message_id': 1}
    print(json.dumps({'jsonrpc': '2.0', 'id': request['id'], 'result': result}), flush=True)
    if method == 'shutdown':
        break
"#;

        let model_script = r#"
import json, sys
for line in sys.stdin:
    request = json.loads(line)
    method = request['method']
    result = {}
    if method == 'hello':
        result = {'protocol': {'major': 0, 'minor': 1}, 'id': 'local',
                  'version': '0.1.0', 'capabilities': ['model', 'vision']}
    elif method == 'generate':
        with open(sys.argv[1], 'w') as output:
            json.dump(request, output)
        result = {'text': 'local image accepted', 'stop': 'stop'}
    print(json.dumps({'jsonrpc': '2.0', 'id': request['id'], 'result': result}), flush=True)
    if method == 'shutdown':
        break
"#;

        let captured = fixture.0.join("model.json");

        let channel =
            Process::start_with("python3", ["-u", "-c", channel_script, &event.to_string()])
                .await
                .unwrap();

        let model =
            Process::start_with("python3", ["-u", "-c", model_script, captured.to_str().unwrap()])
                .await
                .unwrap();

        let plugins = Plugins::default();

        plugins.insert(Live::new(channel)).await;
        plugins.insert(Live::new(model)).await;

        let mut store = Store::load(fixture.catalog()).unwrap();

        if mode == "capacity" {
            for index in 0..crate::state::LIMIT {
                store.create(format!("session-{index}"), "local").unwrap();
            }
        } else {
            store.create("telegram-7", "local").unwrap();

            if mode == "cancelled" {
                store.cancel("telegram-7").unwrap();
            } else if mode == "queue" {
                let session = store.sessions.get_mut("telegram-7").unwrap();

                session.status = "working".into();

                session.queued =
                    vec![message("queued", Content::Text { text: "queued".into() }); 100];

                store.save().unwrap();
            }
        }

        let sessions = Arc::new(Mutex::new(store));
        let stop = Arc::new(Stop::new());

        let monitor = async {
            let completed = tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let done = {
                        let store = sessions.lock().unwrap();

                        if mode == "accepted" {
                            store.sessions["telegram-7"]
                                .messages
                                .iter()
                                .any(|message| message.role == Role::Assistant)
                        } else {
                            store.known("telegram", "42")
                        }
                    };

                    if done {
                        break;
                    }

                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await;
            stop.signal();
            completed
        };

        let bridge = crate::bridge_with_media(
            &plugins,
            "telegram",
            "local",
            "local",
            Arc::clone(&sessions),
            Arc::clone(&stop),
            Arc::new(Mutex::new(BTreeMap::new())),
            crate::tests::configured("telegram"),
            ApprovalMode::Off,
            false,
            fixture.0.clone(),
            fixture.0.join("workspace"),
            fixture.media(),
            Arc::new(AsyncMutex::new(approval::Gate::new().unwrap())),
            10,
        );

        let (result, completed) = tokio::join!(bridge, monitor);

        for (_, plugin) in plugins.all().await {
            plugin.stop().await.unwrap();
        }

        result.unwrap();
        completed.unwrap();

        if mode == "accepted" {
            assert_eq!(
                fs::read_dir(fixture.0.join("workspace/attachments/channels.telegram/pinned"))
                    .map_or(0, |entries| entries.count()),
                1
            );

            let request = fs::read_to_string(&captured).unwrap();

            assert!(request.contains("data:image/png;base64,"));
            assert!(request.contains("describe"));
            assert!(!request.contains("file://"));
        } else {
            assert_eq!(
                fs::read_dir(fixture.0.join("workspace/attachments/channels.telegram/pinned"))
                    .map_or(0, |entries| entries.count()),
                0,
                "Rejected {mode} message must not pin images"
            );

            assert!(!captured.exists());
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn retained_voice_uses_owned_storage_without_deleting_the_attachment() {
    use crate::{Live, Plugins, Process};
    let fixture = Fixture::new();

    fs::create_dir(fixture.0.join("real")).unwrap();
    std::os::unix::fs::symlink(fixture.0.join("real"), fixture.0.join("alias")).unwrap();

    let workspace = fixture.0.join("alias/workspace");
    let media = workspace.join("attachments/channels.telegram");

    fs::create_dir_all(media.join("pinned")).unwrap();

    let voice = media.join("pinned/voice.ogg");

    fs::write(&voice, "fixture").unwrap();

    let script = r#"
import json, sys
for line in sys.stdin:
    request = json.loads(line)
    method = request['method']
    if method == 'hello':
        result = {'protocol': {'major': 0, 'minor': 1}, 'id': 'whisper', 'version': '0.1.0', 'capabilities': ['speech']}
    elif method == 'shutdown':
        break
    else:
        assert method == 'retained'
        assert request['params']['owner'] == 'channels.telegram'
        assert request['params']['workspace'] == sys.argv[1]
        result = {'text': 'retained words'}
    print(json.dumps({'jsonrpc': '2.0', 'id': request['id'], 'result': result}), flush=True)
"#;

    let process = Process::start_with("python3", ["-u", "-c", script, workspace.to_str().unwrap()])
        .await
        .unwrap();

    let plugins = Plugins::default();

    plugins.insert(Live::new(process)).await;

    let content = crate::transcribe_media(
        &plugins,
        "telegram",
        vec![Content::Audio { uri: format!("file://{}", voice.display()), mime: None }],
        &media,
        &mut 2,
    )
    .await;

    assert_eq!(content, vec![Content::Text { text: "retained words".into() }]);
    assert!(voice.is_file());

    let transient = media.join("transient.ogg");

    fs::write(&transient, "fixture").unwrap();

    let content = crate::transcribe_media(
        &plugins,
        "telegram",
        vec![Content::Audio { uri: format!("file://{}", transient.display()), mime: None }],
        &media,
        &mut 3,
    )
    .await;

    assert_eq!(content, vec![Content::Text { text: "retained words".into() }]);
    assert!(!transient.exists());
    assert!(voice.is_file());

    plugins.all().await.into_iter().next().unwrap().1.stop().await.unwrap();
}

#[test]
fn a_full_conversation_store_omits_the_attachment_and_keeps_the_message() {
    let fixture = Fixture::new();
    let destination = fixture.0.join("workspace/attachments/channel");

    fs::create_dir_all(destination.join("pinned")).unwrap();

    for index in 0..FILE_LIMIT {
        fs::write(destination.join("pinned").join(format!("{index}.bin")), b"x").unwrap();
    }

    let content = vec![Content::Text { text: "look".into() }, fixture.image("late.png", 1)];
    let archived = admit(content.clone(), &fixture.media(), &destination).unwrap();

    assert_eq!(archived[0], Content::Text { text: "look".into() });
    assert!(matches!(&archived[1], Content::Text { text } if text.contains("omitted")));

    // Moving stored media refuses instead, so a file that does not fit is never dropped.

    assert!(archive(content, &fixture.media(), &destination).is_err());
}

/// Writes a retained file named after BYTE's digest into FOLDER's `pinned` folder.
fn retained(folder: &Path, byte: u8) -> PathBuf {
    let pinned = folder.join("pinned");
    let path = pinned.join(format!("{}.bin", crate::hex_digest(Sha256::digest([byte]))));

    fs::create_dir_all(&pinned).unwrap();
    fs::write(&path, [byte]).unwrap();

    path
}

#[cfg(unix)]
fn naming(path: &Path) -> Message {
    message(
        "named",
        Content::File {
            uri: format!("file://{}", path.display()),
            name: "notes.pdf".into(),
            mime: None,
        },
    )
}

#[cfg(unix)]
#[test]
fn conversation_attachments_no_message_names_are_reclaimed() {
    let fixture = Fixture::new();

    let workspace = fixture.0.join("workspace");
    let telegram = workspace.join("attachments/telegram");
    let named = retained(&telegram, 1);
    let unnamed = retained(&telegram, 2);
    let unmanaged = telegram.join("pinned/notes.txt");
    let outside = fixture.0.join("outside");
    let linked = retained(&outside, 3);
    let worktree = fixture.0.join("worktrees/side");
    let isolated = retained(&worktree.join("attachments"), 4);

    fs::write(&unmanaged, "mine").unwrap();
    std::os::unix::fs::symlink(&outside, workspace.join("attachments/linked")).unwrap();

    let mut store = Store::default();

    for (id, directory) in [("main", &workspace), ("side", &worktree)] {
        store.ensure(id, "model").unwrap();
        store.sessions.get_mut(id).unwrap().directory = Some(directory.clone());
    }

    store.sessions.get_mut("main").unwrap().messages.push(naming(&named));

    let admission = store.admissions.begin();

    reclaim(None, &fixture.media(), &store, std::iter::empty()).unwrap();

    assert!(unnamed.is_file() && isolated.is_file(), "an admission on its way waits");

    drop(admission);
    reclaim(None, &fixture.media(), &store, std::iter::empty()).unwrap();

    assert!(named.is_file());
    assert!(!unnamed.exists() && !isolated.exists());
    assert!(unmanaged.is_file(), "files Krabb did not name stay");
    assert!(linked.is_file(), "a linked folder is never reached through");
}

#[cfg(unix)]
#[test]
fn a_linked_conversation_pinned_folder_is_refused() {
    let fixture = Fixture::new();
    let workspace = fixture.0.join("workspace");
    let outside = fixture.0.join("outside");
    let linked = retained(&outside, 1);
    let telegram = workspace.join("attachments/telegram");

    fs::create_dir_all(&telegram).unwrap();
    std::os::unix::fs::symlink(outside.join("pinned"), telegram.join("pinned")).unwrap();

    let mut store = Store::default();

    store.ensure("main", "model").unwrap();
    store.sessions.get_mut("main").unwrap().directory = Some(workspace);

    reclaim(None, &fixture.media(), &store, std::iter::empty()).unwrap();

    assert!(linked.is_file());
}

#[cfg(unix)]
#[test]
fn a_removed_conversations_attachments_go_once_no_conversation_names_them() {
    let fixture = Fixture::new();
    let removed = fixture.0.join("removed");
    let kept = fixture.0.join("kept");
    let orphan = retained(&removed.join("attachments/telegram"), 1);
    let named = retained(&kept.join("attachments/telegram"), 2);

    // Only the catalog still knows the workspace whose last conversation was removed.
    for file in [&orphan, &named] {
        let workspace = file.ancestors().nth(4).unwrap();
        let mut catalog = krabb_file::Ownership::open(&fixture.0, workspace).unwrap();

        catalog.assign(file.strip_prefix(workspace).unwrap(), "telegram").unwrap();
    }

    let mut store = Store::default();

    store.ensure("main", "model").unwrap();
    store.sessions.get_mut("main").unwrap().directory = Some(kept.clone());
    store.sessions.get_mut("main").unwrap().messages.push(naming(&named));

    // Another process holding the catalog, such as the tools plugin, neither blocks the sweep
    // nor is blocked by it.
    let held = krabb_file::Ownership::open(&fixture.0, &kept).unwrap();

    reclaim(Some(&fixture.0), &fixture.media(), &store, std::iter::empty()).unwrap();
    drop(held);

    assert!(!orphan.exists(), "no conversation names it any more");
    assert!(named.is_file(), "a remaining conversation still names it");
}

#[test]
fn saving_sweeps_the_central_media_folder_where_krabb_keeps_it() {
    let fixture = Fixture::new();
    let central = fixture.0.join("data/media");
    let unnamed = retained(&central, 3);

    let mut store = Store::load(fixture.catalog()).unwrap();

    store.create("main", "local").unwrap();
    store.save().unwrap();

    assert!(!unnamed.exists(), "the save swept data/media, not the legacy media folder");
}

#[cfg(unix)]
#[test]
fn a_catalogued_workspace_replaced_by_a_link_is_never_swept_through_it() {
    let fixture = Fixture::new();
    let workspace = fixture.0.join("workspace");
    let outside = fixture.0.join("outside");
    let moved = fixture.0.join("moved");
    let catalogued = retained(&workspace.join("attachments/telegram"), 4);
    let reached = retained(&outside.join("attachments/telegram"), 5);

    let mut catalog = krabb_file::Ownership::open(&fixture.0, &workspace).unwrap();

    catalog.assign(catalogued.strip_prefix(&workspace).unwrap(), "telegram").unwrap();
    drop(catalog);

    fs::rename(&workspace, &moved).unwrap();
    std::os::unix::fs::symlink(&outside, &workspace).unwrap();

    reclaim(Some(&fixture.0), &fixture.media(), &Store::default(), std::iter::empty()).unwrap();

    assert!(reached.is_file());
}

#[test]
fn an_unreadable_catalog_skips_only_the_catalogued_workspaces() {
    let fixture = Fixture::new();
    let catalog = fixture.0.join("data/workspaces/files.json");
    let central = retained(&fixture.media(), 6);

    fs::create_dir_all(catalog.parent().unwrap()).unwrap();
    fs::write(&catalog, "not json").unwrap();

    reclaim(Some(&fixture.0), &fixture.media(), &Store::default(), std::iter::empty()).unwrap();

    assert!(!central.exists(), "the central folder is still swept");
}
