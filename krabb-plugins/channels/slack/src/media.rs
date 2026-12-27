//! Downloads, caches, and validates Slack files and GIF links.

use super::*;

pub(super) async fn media(app: &App, token: &str, params: &Value) -> krabb_core::Result<Value> {
    let uri = params["uri"]
        .as_str()
        .and_then(|value| value.strip_prefix("slack://file/"))
        .filter(|value| safe_id(value))
        .ok_or_else(|| krabb_core::Error::Denied("Slack media URI is invalid.".into()))?;

    let attachment = app
        .attachments
        .lock()
        .await
        .get(uri)
        .cloned()
        .ok_or_else(|| krabb_core::Error::Denied("Slack attachment is unavailable.".into()))?;

    if attachment.size.is_some_and(|size| size > krabb_core::limits::attachment()) {
        return Err(krabb_core::Error::Denied("Slack attachment is too large.".into()));
    }

    let root = std::env::var_os("KRABB_MEDIA")
        .or_else(|| {
            std::env::var_os("KRABB_HOME").map(|value| {
                krabb_file::location(&PathBuf::from(value), "data/media", "media").into_os_string()
            })
        })
        .map(PathBuf::from)
        .ok_or_else(|| {
            krabb_core::Error::Denied("KRABB_MEDIA or KRABB_HOME is required.".into())
        })?;
    media_at(app, token, uri, &attachment, &root).await
}

pub(super) async fn media_at(
    app: &App,
    token: &str,
    uri: &str,
    attachment: &Attachment,
    root: &Path,
) -> krabb_core::Result<Value> {
    cleanup_media(root)?;
    fs::create_dir_all(root).await?;
    let name = safe_name(&attachment.name).unwrap_or_else(|| "attachment.bin".into());
    let path = root.join(format!("slack-{uri}-{name}"));

    if cached_media(&path) {
        return Ok(json!({"uri": format!("file://{}", path.display()), "mime": attachment.mime}));
    }

    let mut request = app.client.get(&attachment.url);

    if allowed_url(&attachment.url) {
        request = request.bearer_auth(token);
    }

    let response = request
        .send()
        .await
        .map_err(|error| krabb_core::Error::Denied(format!("Slack media failed: {error}.")))?;

    if !response.status().is_success() {
        return Err(krabb_core::Error::Denied("Slack media download was rejected.".into()));
    }

    let mut stream = response.bytes_stream();
    let mut bytes = Vec::new();

    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| {
            krabb_core::Error::Denied(format!("Slack media response failed: {error}."))
        })?;

        if chunk.len() > krabb_core::limits::attachment().saturating_sub(bytes.len()) {
            return Err(krabb_core::Error::Denied("Slack attachment is too large.".into()));
        }

        bytes.extend_from_slice(&chunk);
    }

    reserve_media(root, bytes.len() as u64)?;

    krabb_file::save(&path, bytes).map_err(|error| {
        krabb_core::Error::Denied(format!("Slack media storage failed: {error}."))
    })?;

    cleanup_media(root)?;
    Ok(json!({"uri": format!("file://{}", path.display()), "mime": attachment.mime}))
}

fn cached_media(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|metadata| {
        metadata.is_file() && metadata.len() <= krabb_core::limits::attachment() as u64
    })
}

pub(super) fn cleanup_media(root: &Path) -> krabb_core::Result<()> {
    cleanup_media_with_limits(root, krabb_core::limits::cache(), MEDIA_CACHE_FILES)
}

pub(super) fn cleanup_media_with_limits(
    root: &Path,
    limit: u64,
    file_limit: usize,
) -> krabb_core::Result<()> {
    krabb_file::trim(root, limit, file_limit, MEDIA_TTL)
        .map_err(|_| krabb_core::Error::Denied("Slack media cache is unavailable.".into()))
}

pub(super) fn reserve_media(root: &Path, incoming: u64) -> krabb_core::Result<()> {
    cleanup_media_with_limits(
        root,
        krabb_core::limits::cache().saturating_sub(incoming),
        MEDIA_CACHE_FILES - 1,
    )
}

pub(super) fn allowed_url(value: &str) -> bool {
    reqwest::Url::parse(value).ok().is_some_and(|url| {
        url.scheme() == "https"
            && matches!(url.host_str(), Some("files.slack.com" | "slack-files.com"))
    })
}

/// Reads GIPHY images shared as link attachments or image blocks; they are public and get no token.
pub(super) fn gifs(value: &Value) -> Vec<&str> {
    let legacy =
        value["attachments"].as_array().into_iter().flatten().map(|item| &item["image_url"]);
    let blocks = value["blocks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|block| block["type"] == "image")
        .map(|block| &block["image_url"]);

    legacy.chain(blocks).filter_map(Value::as_str).filter(|url| giphy(url)).collect()
}

pub(super) fn giphy(value: &str) -> bool {
    reqwest::Url::parse(value).ok().is_some_and(|url| {
        url.scheme() == "https"
            && url.host_str().is_some_and(|host| {
                host == "i.giphy.com"
                    || host
                        .strip_prefix("media")
                        .and_then(|rest| rest.strip_suffix(".giphy.com"))
                        .is_some_and(|number| number.bytes().all(|byte| byte.is_ascii_digit()))
            })
    })
}

pub(super) fn safe_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

pub(super) fn safe_name(value: &str) -> Option<String> {
    let value = Path::new(value).file_name()?.to_str()?;
    let mut name = value
        .chars()
        .map(|character| {
            if character.is_control()
                || matches!(character, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
            {
                '_'
            } else {
                character
            }
        })
        .collect::<String>();

    while name.ends_with([' ', '.']) {
        name.pop();
    }

    if name.is_empty() || name == "." || name == ".." {
        return None;
    }

    let base = name.split('.').next().unwrap_or_default();
    let bytes = base.as_bytes();
    let device = matches!(base.to_ascii_uppercase().as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (bytes.len() == 4
            && (bytes[..3].eq_ignore_ascii_case(b"COM")
                || bytes[..3].eq_ignore_ascii_case(b"LPT"))
            && bytes[3].is_ascii_digit()
            && bytes[3] != b'0');

    if device {
        name.insert(0, '_');
    }

    while name.len() > 128 {
        name.pop();
    }

    (!name.is_empty()).then_some(name)
}
