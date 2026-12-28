//! Downloads, caches, and validates WhatsApp media.

use super::*;

pub(super) async fn media(app: &App, uri: &str) -> krabb_core::Result<Value> {
    let id = uri
        .strip_prefix("whatsapp://media/")
        .filter(|value| {
            !value.is_empty()
                && value.len() <= 256
                && value
                    .bytes()
                    .all(|value| value.is_ascii_alphanumeric() || value == b'-' || value == b'_')
        })
        .ok_or_else(|| krabb_core::Error::Denied("WhatsApp media URI is invalid.".into()))?;

    let token = token()?;
    let base = graph_url()?;
    let root = media_root()?;

    media_at(app, id, &token, &base, &root, allowed_url).await
}

pub(super) async fn media_at(
    app: &App,
    id: &str,
    token: &str,
    base: &str,
    root: &std::path::Path,
    allow: fn(&str) -> bool,
) -> krabb_core::Result<Value> {
    cleanup_media(root)?;

    let lookup = app.client.get(format!("{base}/{id}")).bearer_auth(token).send().await.map_err(
        |error| krabb_core::Error::Denied(format!("WhatsApp media lookup failed: {error}.")),
    )?;

    if !lookup.status().is_success() {
        return Err(krabb_core::Error::Denied("WhatsApp media lookup failed.".into()));
    }

    let body = collect(lookup.bytes_stream(), BODY_LIMIT, "WhatsApp media response").await?;

    let response: Value = serde_json::from_slice(&body).map_err(|error| {
        krabb_core::Error::Denied(format!("WhatsApp media response failed: {error}."))
    })?;

    let url = response["url"]
        .as_str()
        .filter(|value| allow(value))
        .ok_or_else(|| krabb_core::Error::Denied("WhatsApp media URL is invalid.".into()))?;

    let response = app.client.get(url).bearer_auth(token).send().await.map_err(|error| {
        krabb_core::Error::Denied(format!("WhatsApp media download failed: {error}."))
    })?;

    if !response.status().is_success() {
        return Err(krabb_core::Error::Denied("WhatsApp media download failed.".into()));
    }

    let bytes =
        collect(response.bytes_stream(), krabb_core::limits::attachment(), "WhatsApp media")
            .await?;

    fs::create_dir_all(root).map_err(|error| {
        krabb_core::Error::Denied(format!("WhatsApp media directory failed: {error}."))
    })?;

    let path = root.join(format!("{id}.bin"));

    reserve_media(root, bytes.len() as u64)?;

    krabb_file::save(&path, bytes).map_err(|error| {
        krabb_core::Error::Denied(format!("WhatsApp media storage failed: {error}."))
    })?;

    cleanup_media(root)?;

    Ok(json!({"uri":format!("file://{}", path.display())}))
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
        .map_err(|_| krabb_core::Error::Denied("Whatsapp media cache is unavailable.".into()))
}

pub(super) fn reserve_media(root: &Path, incoming: u64) -> krabb_core::Result<()> {
    cleanup_media_with_limits(
        root,
        krabb_core::limits::cache().saturating_sub(incoming),
        MEDIA_CACHE_FILES - 1,
    )
}

pub(super) async fn collect<S, C>(
    mut stream: S,
    limit: usize,
    label: &str,
) -> krabb_core::Result<Vec<u8>>
where
    S: futures_util::Stream<Item = Result<C, reqwest::Error>> + Unpin,
    C: AsRef<[u8]>,
{
    let mut bytes = Vec::new();

    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| {
            krabb_core::Error::Denied(format!("WhatsApp media download failed: {error}."))
        })?;

        if chunk.as_ref().len() > limit.saturating_sub(bytes.len()) {
            return Err(krabb_core::Error::Denied(format!("{label} is too large.")));
        }

        bytes.extend_from_slice(chunk.as_ref());
    }

    Ok(bytes)
}

pub(super) fn local_media_at(uri: &str, root: &std::path::Path) -> krabb_core::Result<PathBuf> {
    let path = uri
        .strip_prefix("file://")
        .map(PathBuf::from)
        .ok_or_else(|| krabb_core::Error::Denied("WhatsApp attachment URI is invalid.".into()))?;

    let root = fs::canonicalize(root)
        .map_err(|_| krabb_core::Error::Denied("WhatsApp media root is unavailable.".into()))?;

    let path = fs::canonicalize(path)
        .map_err(|_| krabb_core::Error::Denied("WhatsApp attachment is unavailable.".into()))?;

    if !path.starts_with(root) {
        return Err(krabb_core::Error::Denied("WhatsApp attachment leaves the media root.".into()));
    }

    Ok(path)
}

pub(super) fn allowed_url(value: &str) -> bool {
    reqwest::Url::parse(value).is_ok_and(|url| {
        url.scheme() == "https"
            && url.host_str().is_some_and(|host| {
                host == "fbcdn.net"
                    || host.ends_with(".fbcdn.net")
                    || host == "fbsbx.com"
                    || host.ends_with(".fbsbx.com")
            })
    })
}

pub(super) fn media_root() -> krabb_core::Result<PathBuf> {
    std::env::var_os("KRABB_MEDIA")
        .or_else(|| {
            std::env::var_os("KRABB_HOME").map(|value| {
                krabb_file::location(&PathBuf::from(value), "data/media", "media").into_os_string()
            })
        })
        .map(PathBuf::from)
        .ok_or_else(|| krabb_core::Error::Denied("KRABB_MEDIA or KRABB_HOME is required.".into()))
}
