//! Sends, downloads, caches, and validates Discord attachments, stickers, and previews.

use super::*;

/// A message of TEXT that pings nobody: the text is a model's or a tool's, and a name in it
/// such as `@everyone` must stay a word.
pub(super) fn quiet(text: &str) -> Value {
    json!({"content": text, "allowed_mentions": {"parse": []}})
}

pub(super) async fn send_content(
    client: &reqwest::Client,
    channel: &str,
    text: &str,
    content: &[Content],
    token: &str,
    base: &str,
) -> krabb_core::Result<Value> {
    let mut result = Value::Null;

    let mut references = Vec::new();

    for part in chunks(text, 2_000) {
        if part.is_empty() {
            continue;
        }

        result = message(
            client,
            reqwest::Method::POST,
            format!("{base}/channels/{channel}/messages"),
            token,
            quiet(&part),
        )
        .await?;

        references.extend(Reply::from_parts(&result["id"], &Value::Null, Some(&part)));
    }

    for item in content {
        match item {
            Content::Text { text } => {
                if !text.is_empty() {
                    for part in chunks(text, 2_000) {
                        result = message(
                            client,
                            reqwest::Method::POST,
                            format!("{base}/channels/{channel}/messages"),
                            token,
                            quiet(&part),
                        )
                        .await?;

                        references.extend(Reply::from_parts(
                            &result["id"],
                            &Value::Null,
                            Some(&part),
                        ));
                    }
                }
            }

            Content::Image { uri, alt } => {
                result = upload(
                    client,
                    channel,
                    uri,
                    "image",
                    alt.as_deref().unwrap_or_default(),
                    token,
                    base,
                )
                .await?;
            }

            Content::File { uri, name, mime } => {
                result = upload(client, channel, uri, name, "", token, base).await?;

                let _ = mime;
            }

            Content::Audio { uri, mime } => {
                result = upload(client, channel, uri, "audio", "", token, base).await?;

                let _ = mime;
            }

            Content::Context { .. } => continue,

            Content::ToolCall { .. } => {
                let text = item.render();

                result = message(
                    client,
                    reqwest::Method::POST,
                    format!("{base}/channels/{channel}/messages"),
                    token,
                    quiet(&text),
                )
                .await?;
            }
        }

        if !matches!(item, Content::Text { .. }) {
            references.extend(Reply::from_parts(&result["id"], &Value::Null, Some(&item.render())));
        }
    }

    if result.is_null() {
        return Err(krabb_core::Error::Denied("send.text or send.content is required.".into()));
    }

    if result.is_object() {
        result["references"] = json!(references);
    }

    Ok(result)
}

async fn upload(
    client: &reqwest::Client,
    channel: &str,
    uri: &str,
    name: &str,
    caption: &str,
    token: &str,
    base: &str,
) -> krabb_core::Result<Value> {
    let path = local_media(uri)?;

    let bytes = fs::read(&path).map_err(|error| {
        krabb_core::Error::Denied(format!("Discord attachment could not be read: {error}."))
    })?;

    if bytes.len() > krabb_core::limits::attachment() {
        return Err(krabb_core::Error::Denied("Discord attachment is too large.".into()));
    }

    let filename = safe_name(name).unwrap_or_else(|| "attachment.bin".into());
    let part = reqwest::multipart::Part::bytes(bytes).file_name(filename);
    let payload = quiet(caption);

    let response = client
        .post(format!("{base}/channels/{channel}/messages"))
        .header(AUTHORIZATION, format!("Bot {token}"))
        .multipart(
            reqwest::multipart::Form::new()
                .text("payload_json", payload.to_string())
                .part("files[0]", part),
        )
        .send()
        .await
        .map_err(|error| krabb_core::Error::Denied(format!("Discord upload failed: {error}.")))?;

    let status = response.status();
    let body = read(response).await?;

    let body = serde_json::from_str(&body)
        .map_err(|error| krabb_core::Error::Denied(format!("Discord response failed: {error}.")))?;

    response_body(status, body)
}

pub(super) async fn media(
    client: &reqwest::Client,
    gateway: &AsyncMutex<GatewayState>,
    uri: &str,
    token: &str,
    base: &str,
) -> krabb_core::Result<Value> {
    let reference = uri
        .strip_prefix("discord://attachment/")
        .ok_or_else(|| krabb_core::Error::Denied("Discord media URI is invalid.".into()))?;

    let parts = reference.split('/').collect::<Vec<_>>();

    let (channel, message, id) = match parts.as_slice() {
        [id] if snowflake(id) => (None, None, (*id).to_owned()),

        [channel, message, id] if snowflake(channel) && snowflake(message) && snowflake(id) => {
            (Some(*channel), Some(*message), (*id).to_owned())
        }

        [channel, message, id] if snowflake(channel) && snowflake(message) && embed(id) => {
            (Some(*channel), Some(*message), format!("{message}-{id}"))
        }

        _ => {
            return Err(krabb_core::Error::Denied("Discord media URI is invalid.".into()));
        }
    };

    let attachment = {
        let mut state = gateway.lock().await;
        state.attachments.retain(|_, value| value.expires > Instant::now());
        state.attachments.get(&id).cloned()
    };

    let attachment = match attachment {
        Some(attachment) => attachment,

        None => match (channel, message) {
            (Some(channel), Some(message)) => {
                refresh_attachment(client, gateway, channel, message, &id, token, base).await?
            }

            _ => {
                return Err(krabb_core::Error::Denied(
                    "Discord attachment is no longer available.".into(),
                ));
            }
        },
    };

    if !discord_media_url(&attachment.url) {
        return Err(krabb_core::Error::Denied("Discord attachment URL is not allowed.".into()));
    }

    if attachment.size.is_some_and(|size| size > krabb_core::limits::attachment()) {
        return Err(krabb_core::Error::Denied("Discord attachment is too large.".into()));
    }

    let bytes = download(client, &attachment.url, token).await?;

    let root = media_root()?;

    cache_media(&root, &id, &attachment, bytes)
}

pub(super) fn cache_media(
    root: &Path,
    id: &str,
    attachment: &Attachment,
    bytes: Vec<u8>,
) -> krabb_core::Result<Value> {
    reserve_media(root, bytes.len() as u64)?;

    fs::create_dir_all(root).map_err(|error| {
        krabb_core::Error::Denied(format!("Discord media directory failed: {error}."))
    })?;

    let destination = root.join(format!("{id}.bin"));

    krabb_file::save(&destination, bytes).map_err(|error| {
        krabb_core::Error::Denied(format!("Discord media storage failed: {error}."))
    })?;

    Ok(json!({
        "uri": format!("file://{}", destination.display()),
        "name": attachment.name,
        "mime": attachment.mime,
    }))
}

pub(super) async fn download(
    client: &reqwest::Client,
    url: &str,
    token: &str,
) -> krabb_core::Result<Vec<u8>> {
    let mut request = client.get(url);

    if !proxied(url) {
        request = request.header(AUTHORIZATION, format!("Bot {token}"));
    }

    let response = request
        .send()
        .await
        .map_err(|error| krabb_core::Error::Denied(format!("Discord media failed: {error}.")))?;

    let status = response.status();
    let bytes = collect(response.bytes_stream(), krabb_core::limits::attachment()).await?;

    if !status.is_success() {
        return Err(krabb_core::Error::Denied("Discord media download failed.".into()));
    }

    Ok(bytes)
}

pub(super) async fn refresh_attachment(
    client: &reqwest::Client,
    gateway: &AsyncMutex<GatewayState>,
    channel: &str,
    message_id: &str,
    id: &str,
    token: &str,
    base: &str,
) -> krabb_core::Result<Attachment> {
    let url = format!("{base}/channels/{channel}/messages/{message_id}");
    let mut value = message(client, reqwest::Method::GET, url.clone(), token, Value::Null).await?;

    // Discord builds link previews after the message arrives, so give a GIF link one more look.
    if id.contains("-e") && previews(&value).is_empty() {
        tokio::time::sleep(PREVIEW_WAIT).await;
        value = message(client, reqwest::Method::GET, url, token, Value::Null).await?;
    }

    if value["id"].as_str() != Some(message_id) || value["channel_id"].as_str() != Some(channel) {
        return Err(krabb_core::Error::Denied(
            "Discord attachment message does not match its reference.".into(),
        ));
    }

    let mut attachments = BTreeMap::new();

    remember_attachments(&value, &mut attachments);

    let attachment = attachments
        .remove(id)
        .ok_or_else(|| krabb_core::Error::Denied("Discord attachment is unavailable.".into()))?;

    gateway.lock().await.attachments.insert(id.into(), attachment.clone());

    Ok(attachment)
}

pub(super) fn local_media(uri: &str) -> krabb_core::Result<PathBuf> {
    let path = uri
        .strip_prefix("file://")
        .map(PathBuf::from)
        .ok_or_else(|| krabb_core::Error::Denied("Discord attachment URI is invalid.".into()))?;

    let root = media_root()?;

    let root = fs::canonicalize(root)
        .map_err(|_| krabb_core::Error::Denied("Discord media root is unavailable.".into()))?;

    let path = fs::canonicalize(path)
        .map_err(|_| krabb_core::Error::Denied("Discord attachment is unavailable.".into()))?;

    if !path.starts_with(root) {
        return Err(krabb_core::Error::Denied("Discord attachment leaves the media root.".into()));
    }

    Ok(path)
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

pub(super) fn reserve_media(root: &Path, incoming: u64) -> krabb_core::Result<()> {
    krabb_file::trim(
        root,
        krabb_core::limits::cache().saturating_sub(incoming),
        ATTACHMENTS - 1,
        ATTACHMENT_TTL,
    )
    .map_err(|_| krabb_core::Error::Denied("Discord media cache is unavailable.".into()))
}

pub(super) fn discord_media_url(value: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(value) else {
        return false;
    };

    if url.scheme() != "https" {
        return false;
    }

    matches!(url.host_str(), Some("cdn.discordapp.com" | "media.discordapp.net")) || proxied(value)
}

/// Discord's proxy for embedded link previews; it serves public images and never gets the token.
pub(super) fn proxied(value: &str) -> bool {
    reqwest::Url::parse(value).is_ok_and(|url| {
        url.scheme() == "https"
            && url.host_str().is_some_and(|host| {
                host.strip_prefix("images-ext-")
                    .and_then(|rest| rest.strip_suffix(".discordapp.net"))
                    .is_some_and(|number| {
                        !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
                    })
            })
    })
}

pub(super) fn embed(value: &str) -> bool {
    value
        .strip_prefix('e')
        .is_some_and(|index| index.len() == 1 && index.as_bytes()[0].is_ascii_digit())
}

pub(super) fn sticker(value: &Value) -> Option<(&str, &str, &'static str)> {
    let id = value["id"].as_str().filter(|id| snowflake(id))?;
    let name = value["name"].as_str().unwrap_or("sticker");

    let extension = match value["format_type"].as_u64() {
        Some(1 | 2) => "png",
        Some(4) => "gif",
        _ => return None,
    };

    Some((id, name, extension))
}

/// Preview images of a message's embeds, numbered in order so `e0` is always the first.
pub(super) fn previews(value: &Value) -> Vec<&str> {
    value["embeds"].as_array().into_iter().flatten().filter_map(preview).take(10).collect()
}

fn preview(value: &Value) -> Option<&str> {
    let image = if value["image"].is_object() { &value["image"] } else { &value["thumbnail"] };

    image["proxy_url"]
        .as_str()
        .or_else(|| image["url"].as_str())
        .filter(|url| discord_media_url(url))
}

pub(super) fn gif_link(text: &str) -> bool {
    text.split_whitespace().any(|word| {
        ["https://tenor.com/", "https://giphy.com/", "https://media.giphy.com/"]
            .iter()
            .any(|prefix| word.starts_with(prefix))
    })
}

pub(super) fn safe_name(value: &str) -> Option<String> {
    let value = Path::new(value).file_name()?.to_str()?;

    if value.is_empty() || value.len() > 255 || value == "." || value == ".." {
        return None;
    }

    Some(value.into())
}
