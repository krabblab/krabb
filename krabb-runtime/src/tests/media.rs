use super::*;

#[cfg(unix)]
#[tokio::test]
async fn resolves_telegram_media_references() {
    let script = r#"while IFS= read -r line; do case "$line" in *hello*) printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocol":{"major":0,"minor":1},"id":"telegram","version":"0.1.0","capabilities":["channel"]}}' ;; *media*) printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"uri":"file:///tmp/media.bin"}}' ;; *shutdown*) printf '%s\n' '{"jsonrpc":"2.0","id":9999,"result":{"ok":true}}'; exit 0 ;; esac; done"#;
    let channel = Process::start_with("sh", ["-c", script]).await.unwrap();
    let channel = Live::new(channel);

    let content = super::super::resolve_media(
        "telegram",
        &channel,
        vec![Content::Image { uri: "telegram://file/id".into(), alt: None }],
        &mut 2,
    )
    .await;

    assert_eq!(content[0], Content::Image { uri: "file:///tmp/media.bin".into(), alt: None });

    channel.stop().await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn transcribes_voice_with_the_speech_plugin_and_removes_raw_audio() {
    let root = test_root("voice");
    let media = root.join("media");

    fs::create_dir_all(&media).unwrap();

    let voice = media.join("voice.ogg");

    fs::write(&voice, b"voice").unwrap();

    let script = r#"while IFS= read -r line; do request_id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p'); case "$line" in *hello*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"protocol":{"major":0,"minor":1},"id":"whisper","version":"0.1.0","capabilities":["speech"]}}' ;; *transcribe*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"text":"recognized words"}}' ;; *shutdown*) printf '%s\n' '{"jsonrpc":"2.0","id":'"$request_id"',"result":{"ok":true}}'; exit 0 ;; esac; done"#;
    let plugin = Process::start_with("sh", ["-c", script]).await.unwrap();
    let plugins = Plugins::default();

    plugins.insert(Live::new(plugin)).await;

    let mut call = 2;

    for (index, channel) in ["telegram", "signal", "slack"].into_iter().enumerate() {
        if index > 0 {
            fs::write(&voice, b"voice").unwrap();
        }

        let content = super::super::transcribe_media(
            &plugins,
            channel,
            vec![Content::Audio {
                uri: format!("file://{}", voice.display()),
                mime: Some("audio/ogg".into()),
            }],
            &media,
            &mut call,
        )
        .await;

        assert_eq!(content, vec![Content::Text { text: "recognized words".into() }]);
    }

    assert!(!voice.exists());

    plugins.all().await.into_iter().next().unwrap().1.stop().await.unwrap();

    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn omits_unsafe_voice_files_without_leaking_their_paths() {
    let root = test_root("voice-unsafe");

    fs::create_dir_all(&root).unwrap();

    let outside = root.join("outside.ogg");

    fs::write(&outside, b"voice").unwrap();

    let plugins = Plugins::default();
    let mut call = 2;

    let content = super::super::transcribe_media(
        &plugins,
        "telegram",
        vec![Content::Audio { uri: format!("file://{}", outside.display()), mime: None }],
        &root.join("media"),
        &mut call,
    )
    .await;

    assert_eq!(content, vec![super::super::unavailable_voice()]);
    assert!(!content[0].render().contains(&outside.display().to_string()));
    assert_eq!(call, 2);

    let _ = fs::remove_dir_all(root);
}

#[test]
fn bounds_cached_media_files() {
    let root = test_root("media-size");

    fs::create_dir_all(&root).unwrap();

    let large = root.join("large.bin");

    fs::File::create(&large).unwrap().set_len(super::super::MEDIA_LIMIT + 1).unwrap();

    assert!(super::super::media_file(&format!("file://{}", large.display()), &root).is_none());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn pins_image_media_outside_the_expiring_cache() {
    let root = test_root("media-pin");

    fs::create_dir_all(&root).unwrap();

    let source = root.join("photo.bin");

    fs::write(&source, b"\x89PNG\r\n\x1a\nimage").unwrap();

    let content = super::super::media::pin(
        vec![Content::Image {
            uri: format!("file://{}", source.display()),
            alt: Some("photo".into()),
        }],
        &root,
    );

    let Content::Image { uri, alt } = &content[0] else {
        panic!("expected pinned image");
    };

    let uri = uri.clone();
    let alt = alt.clone();

    assert_eq!(alt.as_deref(), Some("photo"));

    let pinned = PathBuf::from(uri.strip_prefix("file://").unwrap());

    assert_eq!(pinned.parent(), Some(fs::canonicalize(root.join("pinned")).unwrap().as_path()));
    assert!(pinned.is_file());

    let again = super::super::media::pin(content, &root);

    assert_eq!(again[0], Content::Image { uri, alt: Some("photo".into()) });

    let _ = fs::remove_dir_all(root);
}

#[test]
fn prepares_only_bounded_confined_images() {
    let root = test_root("image-media");

    fs::create_dir_all(&root).unwrap();

    let first = root.join("first.png");
    let second = root.join("second.png");
    let mut first_bytes = b"\x89PNG\r\n\x1a\n".to_vec();

    first_bytes.resize(3 * 1024 * 1024, 7);

    let second_bytes = first_bytes.clone();

    fs::write(&first, &first_bytes).unwrap();
    fs::write(&second, &second_bytes).unwrap();

    let mut messages = vec![Message {
        id: "image-message".into(),
        session: "image-session".into(),
        role: Role::User,
        sender: None,
        content: vec![
            Content::Image { uri: format!("file://{}", first.display()), alt: None },
            Content::Image { uri: format!("file://{}", second.display()), alt: None },
            Content::Image { uri: "file:///outside/photo.png".into(), alt: None },
            Content::Image { uri: "file://unsupported".into(), alt: Some("description".into()) },
        ],
    }];

    super::super::prepare_images(&mut messages, &root);

    let Content::Image { uri, .. } = &messages[0].content[0] else {
        panic!("The confined image should remain an image.");
    };

    let (header, encoded) = uri.split_once(',').unwrap();

    assert_eq!(header, "data:image/png;base64");
    assert_eq!(super::super::STANDARD.decode(encoded).unwrap(), first_bytes);
    assert!(messages[0].content[1].render().contains("omitted"));
    assert!(messages[0].content[2].render().contains("omitted"));

    assert_eq!(
        messages[0].content[3],
        Content::Text { text: "[Image attachment unavailable. Description: description]".into() }
    );

    assert!(
        !messages[0]
            .content
            .iter()
            .any(|content| content.render().contains(&root.display().to_string()))
    );

    let _ = fs::remove_dir_all(root);
}

#[test]
fn newer_images_spend_the_image_budget_first() {
    let root = test_root("image-budget");

    fs::create_dir_all(&root).unwrap();

    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();

    bytes.resize(3 * 1024 * 1024, 7);

    let message = |id: &str, name: &str| {
        let path = root.join(name);
        fs::write(&path, &bytes).unwrap();

        Message {
            id: id.into(),
            session: "image-session".into(),
            role: Role::User,
            sender: None,
            content: vec![Content::Image { uri: format!("file://{}", path.display()), alt: None }],
        }
    };

    let mut messages = vec![message("older", "older.png"), message("newer", "newer.png")];

    super::super::prepare_images(&mut messages, &root);

    assert!(messages[0].content[0].render().contains("omitted"));

    assert!(
        matches!(&messages[1].content[0], Content::Image { uri, .. } if uri.starts_with("data:"))
    );

    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_saved_picture_above_the_image_limit_is_shrunk_to_fit() {
    let root = test_root("image-large");

    fs::create_dir_all(&root).unwrap();

    // Noise does not compress, so the file stays as large as its pixels.
    let mut seed = 1_u32;

    let picture = image::RgbImage::from_fn(1_400, 1_400, |_, _| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        image::Rgb([(seed >> 8) as u8, (seed >> 16) as u8, (seed >> 24) as u8])
    });

    let path = root.join("large.jpg");
    let file = fs::File::create(&path).unwrap();

    // The format of phones, which `frame` can read only with a feature of the image library.
    image::codecs::jpeg::JpegEncoder::new_with_quality(file, 95).encode_image(&picture).unwrap();

    let size = fs::metadata(&path).unwrap().len();

    assert!((4 * 1024 * 1024..super::super::MEDIA_LIMIT).contains(&size), "{size}");

    let mut messages = vec![Message {
        id: "large".into(),
        session: "image-session".into(),
        role: Role::User,
        sender: None,
        content: vec![Content::Image { uri: format!("file://{}", path.display()), alt: None }],
    }];

    super::super::prepare_images(&mut messages, &root);

    assert!(
        matches!(&messages[0].content[0], Content::Image { uri, .. } if uri.starts_with("data:"))
    );

    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn handles_discord_audio_without_speech_plugin() {
    let content = vec![Content::Audio { uri: "file://voice.ogg".into(), mime: None }];
    let plugins = Plugins::default();
    let mut call = 2;

    let result = super::super::transcribe_media(
        &plugins,
        "discord",
        content.clone(),
        Path::new("."),
        &mut call,
    )
    .await;

    assert_eq!(result[0].render(), "[Voice message omitted because transcription is unavailable.]");

    assert_eq!(call, 2);
}

#[tokio::test]
async fn expands_readable_file_attachments() {
    let root = test_root("text-media");

    fs::create_dir_all(&root).unwrap();

    let note = root.join("note.md");
    let secret = root.join("secret.pem");
    let large = root.join("large.txt");
    let wide = root.join("wide.txt");
    let cut = root.join("cut.txt");
    let photo = root.join("photo.bin");
    let broken = root.join("broken.bin");
    let huge = root.join("huge.bin");

    let mut straddle = "a".repeat(super::super::FILE_LIMIT as usize - 1);

    straddle.push('é');

    fs::write(&note, "A short note.").unwrap();
    fs::write(&secret, "PRIVATE KEY").unwrap();
    fs::write(&large, "a".repeat(super::super::FILE_LIMIT as usize + 10)).unwrap();
    fs::write(&wide, &straddle).unwrap();
    fs::write(&cut, b"caf\xc3").unwrap();
    fs::write(&photo, b"GIF89a\x01\x00\x01\x00").unwrap();
    fs::write(&broken, b"%PDF-1.7\nbroken").unwrap();
    fs::File::create(&huge).unwrap().set_len(super::super::MEDIA_LIMIT + 1).unwrap();

    let file = |path: &Path, name: &str, mime: &str| Content::File {
        uri: format!("file://{}", path.display()),
        name: name.into(),
        mime: Some(mime.into()),
    };

    let content = vec![
        file(&note, "note.md", "text/markdown"),
        file(&secret, "secret.pem", "application/octet-stream"),
        file(&large, "large.txt", "text/plain"),
        file(&wide, "wide.txt", "text/plain"),
        file(&cut, "cut.txt", "text/plain"),
        file(&photo, "funny.gif", "application/octet-stream"),
        file(&broken, "broken.pdf", "application/pdf"),
        file(&huge, "huge.log", "text/plain"),
        file(&root.join("missing.txt"), "missing.txt", "text/plain"),
    ];

    let result = super::super::expand_media_files(content.clone(), &root).await;
    let rendered = result.iter().map(Content::render).collect::<Vec<_>>();

    assert_eq!(result.len(), 9);
    assert_eq!(rendered[0], "[File: note.md]\nA short note.");
    assert_eq!(rendered[1], "[File secret.pem omitted because its file type is not supported.]");

    assert!(rendered[2].starts_with("[File: large.txt, first 64 KiB only]\naaa"));
    assert_eq!(rendered[2].matches('a').count(), super::super::FILE_LIMIT as usize + 1);

    assert!(rendered[3].starts_with("[File: wide.txt, first 64 KiB only]\naaa"));
    assert!(!rendered[3].contains('é'));

    assert_eq!(rendered[4], "[File cut.txt omitted because it is not valid text.]");

    assert_eq!(
        result[5],
        Content::Image {
            uri: format!("file://{}", photo.display()),
            alt: Some("funny.gif".into())
        }
    );

    // The test binary is not a PDF reader, so this pins how unframed child output is reported.

    assert_eq!(rendered[6], "[File broken.pdf omitted because the PDF could not be read.]");
    assert_eq!(rendered[7], "[File huge.log omitted because it is too large.]");
    assert_eq!(rendered[8], "[File missing.txt omitted because it is unavailable.]");

    assert!(!rendered.iter().any(|item| item.contains(&root.display().to_string())));

    let outside = test_root("text-media-outside");

    fs::create_dir_all(&outside).unwrap();
    fs::File::create(outside.join("huge.log"))
        .unwrap()
        .set_len(super::super::MEDIA_LIMIT + 1)
        .unwrap();

    let probe = vec![file(&outside.join("huge.log"), "huge.log", "text/plain")];
    let result = super::super::expand_media_files(probe, &root).await;

    assert_eq!(result[0].render(), "[File huge.log omitted because it is unavailable.]");

    let clip = vec![Content::File {
        uri: "telegram://file/clip".into(),
        name: "clip.mp4".into(),
        mime: Some("video/mp4".into()),
    }];

    let result = super::super::expand_media_files(clip, &root).await;

    assert_eq!(result[0].render(), "[File clip.mp4 omitted because video is not read yet.]");

    let _ = fs::remove_dir_all(root);
    let _ = fs::remove_dir_all(outside);
}
