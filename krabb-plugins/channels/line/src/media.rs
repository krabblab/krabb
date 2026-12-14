//! Downloads LINE message content into the shared, bounded media cache.

use std::path::{Path, PathBuf};

use futures_util::StreamExt;
use serde_json::{Value, json};

use super::*;

const MEDIA_LIMIT: usize = 4 * 1024 * 1024;
const CACHE_LIMIT: u64 = 64 * 1024 * 1024;
const CACHE_FILES: usize = 256;
const CACHE_TTL: Duration = Duration::from_secs(24 * 60 * 60);

pub(crate) async fn fetch(
    app: &App,
    uri: &str,
    token: &str,
    root: &Path,
) -> krabb_core::Result<Value> {
    let id = uri
        .strip_prefix("line://content/")
        .and_then(|id| webhook::identifier(&Value::from(id)).map(str::to_owned))
        .ok_or_else(|| krabb_core::Error::Denied("LINE media URI is invalid.".into()))?;

    trim(root, CACHE_LIMIT, CACHE_FILES)?;

    let response = app
        .client
        .get(format!("{}/v2/bot/message/{id}/content", app.api.data))
        .bearer_auth(token)
        .send()
        .await
        .map_err(|error| krabb_http::transport(&error, "LINE"))?;

    // LINE answers 202 while it still prepares a video or audio file.
    if response.status().as_u16() == 202 {
        return Err(krabb_core::Error::Denied("LINE media is not ready yet.".into()));
    }

    if !response.status().is_success() {
        return Err(krabb_http::rejected(response, "LINE").await);
    }

    let bytes = collect(response, MEDIA_LIMIT, "LINE media").await?;
    let path = root.join(format!("line-{id}.bin"));

    std::fs::create_dir_all(root).map_err(|error| {
        krabb_core::Error::Denied(format!("LINE media directory failed: {error}."))
    })?;

    trim(root, CACHE_LIMIT.saturating_sub(bytes.len() as u64), CACHE_FILES - 1)?;

    krabb_file::save(&path, bytes).map_err(|error| {
        krabb_core::Error::Denied(format!("LINE media storage failed: {error}."))
    })?;

    Ok(json!({"uri": format!("file://{}", path.display())}))
}

/// RESPONSE's body, refused once it grows past LIMIT bytes.
pub(crate) async fn collect(
    response: reqwest::Response,
    limit: usize,
    label: &str,
) -> krabb_core::Result<Vec<u8>> {
    let mut stream = response.bytes_stream();
    let mut bytes = Vec::new();

    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| krabb_http::transport(&error, "LINE"))?;

        if chunk.len() > limit.saturating_sub(bytes.len()) {
            return Err(krabb_core::Error::Denied(format!("{label} is too large.")));
        }

        bytes.extend_from_slice(&chunk);
    }

    Ok(bytes)
}

pub(crate) fn root() -> krabb_core::Result<PathBuf> {
    std::env::var_os("KRABB_MEDIA")
        .map(PathBuf::from)
        .or_else(|| {
            let home = PathBuf::from(std::env::var_os("KRABB_HOME")?);

            Some(krabb_file::location(&home, "data/media", "media"))
        })
        .ok_or_else(|| krabb_core::Error::Denied("KRABB_MEDIA or KRABB_HOME is required.".into()))
}

pub(crate) fn trim(root: &Path, limit: u64, files: usize) -> krabb_core::Result<()> {
    krabb_file::trim(root, limit, files, CACHE_TTL)
        .map_err(|_| krabb_core::Error::Denied("LINE media cache is unavailable.".into()))
}
