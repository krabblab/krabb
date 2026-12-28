//! Fetches, caches, and validates Signal attachments and stickers.

use super::*;

pub(super) async fn media(account: &str, params: &Value) -> krabb_core::Result<Value> {
    let uri = params["uri"]
        .as_str()
        .ok_or_else(|| krabb_core::Error::Denied("media.uri is required.".into()))?;

    let root = media_root()?;
    let command = std::env::var("KRABB_SIGNAL_COMMAND").unwrap_or_else(|_| "signal-cli".into());

    signal_media_at(account, uri, &root, &command, &[]).await
}

pub(super) async fn media_at(uri: &str, root: &Path) -> krabb_core::Result<Value> {
    let path = local_media_at(uri, root)?;
    let metadata = tokio::fs::metadata(&path).await?;

    if metadata.len() as usize > krabb_core::limits::attachment() {
        return Err(krabb_core::Error::Denied("Signal media is too large.".into()));
    }

    Ok(json!({"uri": format!("file://{}", path.display())}))
}

pub(super) async fn signal_media_at(
    account: &str,
    uri: &str,
    root: &Path,
    command: &str,
    prefix: &[String],
) -> krabb_core::Result<Value> {
    if uri.starts_with("file://") {
        return media_at(uri, root).await;
    }

    if let Some(reference) = uri.strip_prefix("signal://sticker/") {
        return sticker_at(account, reference, root, command, prefix).await;
    }

    let attachment = uri
        .strip_prefix("signal://attachment/")
        .ok_or_else(|| krabb_core::Error::Denied("Signal media URI is invalid.".into()))?;

    let (id, query) = attachment.split_once('?').unwrap_or((attachment, ""));

    if id.is_empty()
        || id.len() > 128
        || id.chars().any(|character| character.is_control() || matches!(character, '?' | '#'))
    {
        return Err(krabb_core::Error::Denied("Signal media URI is invalid.".into()));
    }

    std::fs::create_dir_all(root).map_err(|error| {
        krabb_core::Error::Denied(format!("Signal media directory failed: {error}."))
    })?;

    trim_media(root, krabb_core::limits::cache(), MEDIA_CACHE_FILES)?;

    let name =
        format!("signal-{}.bin", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(id));

    let destination = root.join(name);

    if let Ok(value) = media_at(&format!("file://{}", destination.display()), root).await {
        return Ok(value);
    }

    let origin = attachment_origin(query)?;
    let bytes = get_attachment(account, id, &origin, command, prefix).await?;

    if bytes.len() > krabb_core::limits::attachment() {
        return Err(krabb_core::Error::Denied("Signal media is too large.".into()));
    }

    reserve_media(root, bytes.len() as u64)?;

    krabb_file::save(&destination, bytes).map_err(|error| {
        krabb_core::Error::Denied(format!("Signal media storage failed: {error}."))
    })?;

    media_at(&format!("file://{}", destination.display()), root).await
}

async fn sticker_at(
    account: &str,
    reference: &str,
    root: &Path,
    command: &str,
    prefix: &[String],
) -> krabb_core::Result<Value> {
    let invalid = || krabb_core::Error::Denied("Signal sticker URI is invalid.".into());
    let (pack, id) = reference.split_once('/').ok_or_else(invalid)?;
    let id = id.parse::<u64>().map_err(|_| invalid())?;

    if !valid_sticker(pack, id) {
        return Err(invalid());
    }

    std::fs::create_dir_all(root).map_err(|error| {
        krabb_core::Error::Denied(format!("Signal media directory failed: {error}."))
    })?;

    trim_media(root, krabb_core::limits::cache(), MEDIA_CACHE_FILES)?;

    let destination = root.join(format!("signal-sticker-{pack}-{id}.bin"));

    if let Ok(value) = media_at(&format!("file://{}", destination.display()), root).await {
        return Ok(value);
    }

    let mut args = prefix.to_vec();

    args.extend(["-a".into(), account.into(), "getSticker".into()]);
    args.extend(["--pack-id".into(), pack.into(), "--sticker-id".into(), id.to_string()]);

    let bytes = fetch(command, &args).await?;

    reserve_media(root, bytes.len() as u64)?;

    krabb_file::save(&destination, bytes).map_err(|error| {
        krabb_core::Error::Denied(format!("Signal media storage failed: {error}."))
    })?;

    media_at(&format!("file://{}", destination.display()), root).await
}

pub(super) fn trim_media(root: &Path, bytes: u64, files: usize) -> krabb_core::Result<()> {
    krabb_file::trim(root, bytes, files, MEDIA_TTL)
        .map_err(|_| krabb_core::Error::Denied("Signal media cache is unavailable.".into()))
}

pub(super) fn reserve_media(root: &Path, incoming: u64) -> krabb_core::Result<()> {
    trim_media(root, krabb_core::limits::cache().saturating_sub(incoming), MEDIA_CACHE_FILES - 1)
}

async fn get_attachment(
    account: &str,
    id: &str,
    origin: &AttachmentOrigin,
    command: &str,
    prefix: &[String],
) -> krabb_core::Result<Vec<u8>> {
    let args = attachment_args(account, id, origin, prefix);

    fetch(command, &args).await
}

async fn fetch(command: &str, args: &[String]) -> krabb_core::Result<Vec<u8>> {
    let encoded_limit = krabb_core::limits::attachment().saturating_add(2) / 3 * 4;

    let output = command_output(command, args, None, encoded_limit, OUTPUT_LIMIT)
        .await
        .map_err(signal_error)?;

    if output.stdout.len() > encoded_limit || output.stderr.len() > OUTPUT_LIMIT {
        return Err(krabb_core::Error::Denied("signal-cli output exceeded the limit.".into()));
    }

    if !output.status.success() {
        return Err(krabb_core::Error::Denied(format!(
            "signal-cli exited unsuccessfully (code {:?}).",
            output.status.code()
        )));
    }

    let text = String::from_utf8(output.stdout)
        .map_err(|_| krabb_core::Error::Denied("signal-cli output was invalid UTF-8.".into()))?;

    let encoded = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|value| match value {
            Value::String(value) => Some(value),
            Value::Object(value) => value.get("output").and_then(Value::as_str).map(str::to_owned),
            _ => None,
        })
        .unwrap_or_else(|| text.trim().to_owned());

    let encoded =
        encoded.chars().filter(|character| !character.is_whitespace()).collect::<String>();

    STANDARD.decode(encoded).map_err(|_| {
        krabb_core::Error::Denied("signal-cli attachment was not valid base64.".into())
    })
}

pub(super) fn attachment_args(
    account: &str,
    id: &str,
    origin: &AttachmentOrigin,
    prefix: &[String],
) -> Vec<String> {
    let mut args = prefix.to_vec();

    args.extend(["-a".into(), account.into(), "getAttachment".into(), "--id".into(), id.into()]);

    match origin {
        AttachmentOrigin::Recipient(value) => args.extend(["--recipient".into(), value.clone()]),
        AttachmentOrigin::Group(value) => args.extend(["--group-id".into(), value.clone()]),
    }

    args
}

pub(super) fn local_media(uri: &str) -> krabb_core::Result<std::path::PathBuf> {
    let path = uri
        .strip_prefix("file://")
        .ok_or_else(|| krabb_core::Error::Denied("Signal media must be a local file.".into()))?;

    let path = Path::new(path);

    if path.components().any(|component| component == std::path::Component::ParentDir) {
        return Err(krabb_core::Error::Denied("Signal media path is invalid.".into()));
    }

    let root = std::env::var_os("KRABB_MEDIA")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("KRABB_HOME")
                .map(|value| krabb_file::location(&PathBuf::from(value), "data/media", "media"))
        })
        .ok_or_else(|| {
            krabb_core::Error::Denied("KRABB_MEDIA or KRABB_HOME is required.".into())
        })?;

    local_media_at(uri, &root)
}

fn media_root() -> krabb_core::Result<PathBuf> {
    std::env::var_os("KRABB_MEDIA")
        .or_else(|| {
            std::env::var_os("KRABB_HOME").map(|value| {
                krabb_file::location(&PathBuf::from(value), "data/media", "media").into_os_string()
            })
        })
        .map(PathBuf::from)
        .ok_or_else(|| krabb_core::Error::Denied("KRABB_MEDIA or KRABB_HOME is required.".into()))
}

fn local_media_at(uri: &str, root: &Path) -> krabb_core::Result<std::path::PathBuf> {
    let path = uri
        .strip_prefix("file://")
        .map(PathBuf::from)
        .ok_or_else(|| krabb_core::Error::Denied("Signal media must be a local file.".into()))?;

    let root = std::fs::canonicalize(root)
        .map_err(|_| krabb_core::Error::Denied("Signal media root is unavailable.".into()))?;

    let path = std::fs::canonicalize(path)
        .map_err(|_| krabb_core::Error::Denied("Signal media file is unavailable.".into()))?;

    if !path.starts_with(&root) {
        return Err(krabb_core::Error::Denied("Signal media leaves the media root.".into()));
    }

    Ok(path)
}
