#![forbid(unsafe_code)]

use krabb_core::reply::Reply;

mod formatting;

use krabb_core::{
    plugin::serve_with,
    types::{Capability, Hello, Protocol, Request, Response},
};

use futures_util::{Stream, StreamExt};
use serde_json::json;
use std::{path::PathBuf, time::Duration};

/// Pause before registering the command menu again after a failure.
const MENU_RETRY: Duration = Duration::from_secs(300);
const BODY_LIMIT: usize = krabb_core::jsonl::MAX / 2;
const ID_LIMIT: usize = 256;
const TEXT_LIMIT: usize = 256 * 1024;
const MEDIA_CACHE_FILES: usize = 256;

#[tokio::main]
async fn main() -> std::process::ExitCode {
    krabb_log::run_plugin("telegram", plugin_main()).await
}

async fn plugin_main() -> krabb_core::Result<()> {
    let client = client()?;

    serve_with(
        Hello {
            formats: vec!["markdown".into()],
            protocol: Protocol::CURRENT,
            id: "telegram".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            capabilities: vec![Capability::Channel],
            commands: vec![],
        },
        move |request| {
            let client = client.clone();
            async move { call(&client, request).await }
        },
    )
    .await
}

fn client() -> krabb_core::Result<reqwest::Client> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(40))
        .build()
        .map_err(|error| krabb_core::Error::Denied(format!("Telegram client failed: {error}.")))
}

async fn call(client: &reqwest::Client, request: Request) -> krabb_core::Result<Option<Response>> {
    let (id, method, params) = match request {
        Request::Call { id, method, params, .. } => (id, method, params),
        Request::Note { .. } => return Ok(None),
    };

    let token = credential()?;
    let base = format!("https://api.telegram.org/bot{token}");
    let username = if method == "poll" { prepare(client, &base).await } else { None };

    call_as(client, id, method, params, &token, &base, username.as_deref()).await
}

fn credential() -> krabb_core::Result<String> {
    let name = "KRABB_TELEGRAM_TOKEN";

    if let Ok(value) = std::env::var(name)
        && !value.trim().is_empty()
    {
        return Ok(value);
    }

    if let Some(value) = keyring("telegram") {
        return Ok(value);
    }

    let Some(path) = std::env::var_os("KRABB_CREDENTIALS") else {
        return Err(krabb_core::Error::Denied("KRABB_TELEGRAM_TOKEN is not configured.".into()));
    };

    krabb_file::private(&path)?;

    let text = std::fs::read_to_string(path).map_err(|error| {
        krabb_core::Error::Denied(format!("Credentials could not be read: {error}."))
    })?;

    let value: serde_json::Value = serde_json::from_str(&text)
        .map_err(|error| krabb_core::Error::Denied(format!("Credentials are invalid: {error}.")))?;

    value["KRABB_TELEGRAM_TOKEN"]
        .as_str()
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
        .ok_or_else(|| krabb_core::Error::Denied("KRABB_TELEGRAM_TOKEN is not configured.".into()))
}

fn keyring(name: &str) -> Option<String> {
    if std::env::var("KRABB_KEYRING").ok().as_deref() != Some("1") {
        return None;
    }

    keyring::Entry::new("it.airscript.krabb", name)
        .ok()?
        .get_password()
        .ok()
        .filter(|value| !value.trim().is_empty())
}

#[cfg(test)]
async fn call_with(
    client: &reqwest::Client,
    id: u64,
    method: String,
    params: serde_json::Value,
    token: &str,
    base: &str,
) -> krabb_core::Result<Option<Response>> {
    call_as(client, id, method, params, token, base, None).await
}

async fn call_as(
    client: &reqwest::Client,
    id: u64,
    method: String,
    params: serde_json::Value,
    _token: &str,
    base: &str,
    username: Option<&str>,
) -> krabb_core::Result<Option<Response>> {
    let Some(operation) = operation(&method, &params)? else {
        return Ok(None);
    };

    let result = match operation {
        Operation::Info => send(client, &format!("{base}/getMe"), json!({})).await?,

        Operation::Check => {
            let me = send(client, &format!("{base}/getMe"), json!({})).await?;

            match me["username"].as_str() {
                Some(username) => json!({"account": format!("@{username}")}),
                None => json!({}),
            }
        }

        Operation::Poll { offset, wait_seconds } => {
            let updates = send(
                client,
                &format!("{base}/getUpdates"),
                json!({
                    "offset": offset,
                    "timeout": wait_seconds,
                    "allowed_updates": ["message", "callback_query"]
                }),
            )
            .await?;
            normalize_for(updates, username)
        }

        Operation::Typing { chat, thread } => {
            let mut body = json!({"chat_id": chat, "action": "typing"});

            if let Some(thread) = thread {
                body["message_thread_id"] = json!(thread);
            }

            send(client, &format!("{base}/sendChatAction"), body).await?
        }

        Operation::Send { chat, text, thread } => {
            let mut result = serde_json::Value::Null;
            let mut references = Vec::new();

            let parts = if params["format"] == "markdown" {
                formatting::parts(&text, params["draft"] == true)
            } else {
                chunks(&text, 4_096).into_iter().map(|text| json!({"text": text})).collect()
            };

            for mut body in parts {
                body["chat_id"] = json!(chat);

                if let Some(thread) = &thread {
                    body["message_thread_id"] = json!(thread.parse::<i64>().map_err(|_| {
                        krabb_core::Error::Denied("Telegram thread ID was invalid.".into())
                    })?);
                }

                let sent_text = body["text"].as_str().unwrap_or_default().to_owned();
                result = send(client, &format!("{base}/sendMessage"), body).await?;

                if let Some(reply) = Reply::from_parts(
                    &result["message_id"],
                    &serde_json::Value::Null,
                    Some(&sent_text),
                ) {
                    references.push(reply);
                }
            }

            if result.is_object() {
                result["references"] = json!(references);
            }

            result
        }

        Operation::Edit { chat, message, text, thread } => {
            let mut results = Vec::new();
            let requests = if params["format"] == "markdown" {
                formatting::edits(
                    base,
                    chat,
                    message,
                    &text,
                    thread.as_deref(),
                    params["draft"] == true,
                )?
            } else {
                edit_requests(base, chat, message, &text, thread.as_deref())?
            };

            for (url, body) in requests {
                results.push(send(client, &url, body).await?);
            }

            let edited = results.remove(0);
            json!({"edited": edited, "sent": results})
        }

        Operation::Approval { chat, text, approve, deny, always, thread } => {
            let (url, mut body) =
                approval_request(base, chat, &text, &approve, &deny, thread.as_deref())?;

            if let Some(formatted) = params["markdown"].as_str().and_then(formatting::whole) {
                body["text"] = formatted["text"].clone();
                body["entities"] = formatted["entities"].clone();
            }

            if let Some(always) = always {
                let button = json!({"text": "Always allow", "callback_data": always});

                if let Some(row) = body["reply_markup"]["inline_keyboard"][0].as_array_mut() {
                    row.insert(1, button);
                }
            }

            send(client, &url, body).await?
        }

        Operation::Callback { id, text } => {
            let mut body = json!({"callback_query_id": id});

            if let Some(text) = text {
                body["text"] = json!(text);
            }

            send(client, &format!("{base}/answerCallbackQuery"), body).await?
        }

        Operation::Media(uri) => media(client, &uri, _token, base).await?,
    };

    let response = Response::ok(id, result);

    if serde_json::to_vec(&response)?.len().saturating_add(1) > krabb_core::jsonl::MAX {
        return Err(krabb_core::Error::Denied(
            "Telegram response exceeds the protocol frame limit.".into(),
        ));
    }

    Ok(Some(response))
}

enum Operation {
    Info,
    Check,
    Poll {
        offset: i64,
        wait_seconds: u64,
    },
    Typing {
        chat: i64,
        thread: Option<i64>,
    },
    Send {
        chat: i64,
        text: String,
        thread: Option<String>,
    },
    Edit {
        chat: i64,
        message: i64,
        text: String,
        thread: Option<String>,
    },
    Approval {
        chat: i64,
        text: String,
        approve: String,
        deny: String,
        always: Option<String>,
        thread: Option<String>,
    },
    Callback {
        id: String,
        text: Option<String>,
    },
    Media(String),
}

fn edit_request(base: &str, chat: i64, message: i64, text: &str) -> (String, serde_json::Value) {
    (
        format!("{base}/editMessageText"),
        json!({"chat_id": chat, "message_id": message, "text": text}),
    )
}

fn edit_requests(
    base: &str,
    chat: i64,
    message: i64,
    text: &str,
    thread: Option<&str>,
) -> krabb_core::Result<Vec<(String, serde_json::Value)>> {
    let mut parts = chunks(text, 4_096).into_iter();

    let first = parts
        .next()
        .filter(|part| !part.is_empty())
        .ok_or_else(|| krabb_core::Error::Denied("edit.text is required.".into()))?;

    let mut requests = vec![edit_request(base, chat, message, &first)];

    for part in parts {
        let mut body = json!({"chat_id": chat, "text": part});

        if let Some(thread) = thread {
            body["message_thread_id"] = json!(thread.parse::<i64>().map_err(|_| {
                krabb_core::Error::Denied("Telegram thread ID was invalid.".into())
            })?);
        }

        requests.push((format!("{base}/sendMessage"), body));
    }

    Ok(requests)
}

fn approval_request(
    base: &str,
    chat: i64,
    text: &str,
    approve: &str,
    deny: &str,
    thread: Option<&str>,
) -> krabb_core::Result<(String, serde_json::Value)> {
    if text.is_empty() || text.len() > TEXT_LIMIT {
        return Err(krabb_core::Error::Denied(
            "approval.text is empty or exceeds the Telegram limit.".into(),
        ));
    }

    if !callback_data(approve) || !callback_data(deny) || approve == deny {
        return Err(krabb_core::Error::Denied("Approval callback data is invalid.".into()));
    }

    let mut body = json!({
        "chat_id": chat,
        "text": text,
        "link_preview_options": {"is_disabled": true},
        "reply_markup": {
            "inline_keyboard": [[
                {"text": "Approve", "callback_data": approve},
                {"text": "Deny", "callback_data": deny}
            ]]
        }
    });

    if let Some(thread) = thread {
        body["message_thread_id"] = json!(thread.parse::<i64>().map_err(|_| {
            krabb_core::Error::Denied("Telegram thread ID was invalid.".into())
        })?);
    }

    Ok((format!("{base}/sendMessage"), body))
}

fn callback_data(value: &str) -> bool {
    !value.is_empty() && value.len() <= 64
}

fn chunks(text: &str, limit: usize) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut units: usize = 0;

    for character in text.chars() {
        let width = character.len_utf16();

        if !current.is_empty() && units.saturating_add(width) > limit {
            chunks.push(std::mem::take(&mut current));
            units = 0;
        }

        current.push(character);
        units = units.saturating_add(width);
    }

    if !current.is_empty() || chunks.is_empty() {
        chunks.push(current);
    }

    chunks
}

fn operation(method: &str, params: &serde_json::Value) -> krabb_core::Result<Option<Operation>> {
    match method {
        "info" => Ok(Some(Operation::Info)),
        "check" => Ok(Some(Operation::Check)),
        "poll" => Ok(Some(Operation::Poll {
            offset: params["offset"].as_i64().unwrap_or(0),
            wait_seconds: params["wait_seconds"].as_u64().unwrap_or(25).min(25),
        })),

        "typing" => {
            let chat = params["chat"]
                .as_i64()
                .ok_or_else(|| krabb_core::Error::Denied("typing.chat is required.".into()))?;

            let thread = params
                .get("thread")
                .map(|value| {
                    value
                        .as_str()
                        .and_then(|value| value.parse::<i64>().ok())
                        .filter(|value| *value > 0)
                        .ok_or_else(|| {
                            krabb_core::Error::Denied("typing.thread is invalid.".into())
                        })
                })
                .transpose()?;

            Ok(Some(Operation::Typing { chat, thread }))
        }

        "send" => Ok(Some(Operation::Send {
            chat: params["chat"]
                .as_i64()
                .ok_or_else(|| krabb_core::Error::Denied("send.chat is required.".into()))?,
            text: params["text"]
                .as_str()
                .ok_or_else(|| krabb_core::Error::Denied("send.text is required.".into()))?
                .into(),
            thread: params["thread"].as_str().map(str::to_owned),
        })),

        "edit" => {
            let text = params["text"]
                .as_str()
                .filter(|text| !text.is_empty() && text.len() <= TEXT_LIMIT)
                .ok_or_else(|| {
                    krabb_core::Error::Denied(
                        "edit.text is empty or exceeds the Telegram limit.".into(),
                    )
                })?;

            Ok(Some(Operation::Edit {
                chat: params["chat"]
                    .as_i64()
                    .ok_or_else(|| krabb_core::Error::Denied("edit.chat is required.".into()))?,
                message: params["message"].as_i64().filter(|message| *message > 0).ok_or_else(
                    || krabb_core::Error::Denied("edit.message must be positive.".into()),
                )?,
                text: text.into(),
                thread: params["thread"].as_str().map(str::to_owned),
            }))
        }

        "approval" => {
            let text = params["text"]
                .as_str()
                .filter(|text| !text.is_empty() && text.len() <= TEXT_LIMIT)
                .ok_or_else(|| {
                    krabb_core::Error::Denied(
                        "approval.text is empty or exceeds the Telegram limit.".into(),
                    )
                })?;

            Ok(Some(Operation::Approval {
                chat: params["chat"].as_i64().ok_or_else(|| {
                    krabb_core::Error::Denied("approval.chat is required.".into())
                })?,

                text: text.into(),
                approve: params["approve"]
                    .as_str()
                    .filter(|value| callback_data(value))
                    .ok_or_else(|| {
                        krabb_core::Error::Denied("approval.approve is invalid.".into())
                    })?
                    .into(),
                deny: params["deny"]
                    .as_str()
                    .filter(|value| callback_data(value))
                    .ok_or_else(|| krabb_core::Error::Denied("approval.deny is invalid.".into()))?
                    .into(),
                always: match params["always"].as_str() {
                    Some(value) if callback_data(value) => Some(value.into()),

                    Some(_) => {
                        return Err(krabb_core::Error::Denied(
                            "approval.always is invalid.".into(),
                        ));
                    }

                    None => None,
                },
                thread: params["thread"].as_str().map(str::to_owned),
            }))
        }

        "callback" => {
            let id = params["id"]
                .as_str()
                .filter(|value| !value.is_empty() && value.len() <= ID_LIMIT)
                .ok_or_else(|| krabb_core::Error::Denied("callback.id is required.".into()))?;

            let text =
                params["text"].as_str().filter(|value| value.len() <= 200).map(str::to_owned);

            Ok(Some(Operation::Callback { id: id.into(), text }))
        }

        "media" => Ok(Some(Operation::Media(
            params["uri"]
                .as_str()
                .ok_or_else(|| krabb_core::Error::Denied("media.uri is required.".into()))?
                .into(),
        ))),
        _ => Ok(None),
    }
}

async fn media(
    client: &reqwest::Client,
    uri: &str,
    token: &str,
    base: &str,
) -> krabb_core::Result<serde_json::Value> {
    let root = media_root()?;

    media_at(client, uri, token, base, &root).await
}

async fn media_at(
    client: &reqwest::Client,
    uri: &str,
    token: &str,
    base: &str,
    root: &std::path::Path,
) -> krabb_core::Result<serde_json::Value> {
    let file_id = uri
        .strip_prefix("telegram://file/")
        .filter(|value| {
            !value.is_empty() && value.len() <= 1024 && value.bytes().all(valid_file_id)
        })
        .ok_or_else(|| krabb_core::Error::Denied("Telegram media URI is invalid.".into()))?;

    let file = send(client, &format!("{base}/getFile"), json!({"file_id": file_id})).await?;

    let path = file["file_path"]
        .as_str()
        .filter(|value| !value.is_empty() && value.len() <= 1024 && !value.contains(".."))
        .ok_or_else(|| krabb_core::Error::Denied("Telegram media path is invalid.".into()))?;

    let api = base.split_once("/bot").map_or(base, |(value, _)| value);

    let response = client
        .get(format!("{api}/file/bot{token}/{path}"))
        .send()
        .await
        .map_err(|_| krabb_core::Error::Denied("Telegram media download failed.".into()))?;

    let status = response.status();
    let bytes = collect(response.bytes_stream(), krabb_core::limits::attachment()).await?;

    if !status.is_success() {
        return Err(krabb_core::Error::Denied("Telegram media download failed.".into()));
    }

    reserve_media(root, bytes.len() as u64)?;

    std::fs::create_dir_all(root).map_err(|error| {
        krabb_core::Error::Denied(format!("Telegram media directory failed: {error}."))
    })?;

    let name = format!("{file_id}.bin");
    let destination = root.join(name);

    krabb_file::save(&destination, bytes).map_err(|error| {
        krabb_core::Error::Denied(format!("Telegram media storage failed: {error}."))
    })?;

    Ok(json!({"uri": format!("file://{}", destination.display())}))
}

fn valid_file_id(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
}

fn still(media: &serde_json::Value, moving: bool) -> Option<&str> {
    if !moving && let Some(file) = media["file_id"].as_str() {
        return Some(file);
    }

    media["thumbnail"]["file_id"].as_str()
}

fn media_root() -> krabb_core::Result<PathBuf> {
    let root = std::env::var_os("KRABB_MEDIA")
        .or_else(|| {
            std::env::var_os("KRABB_HOME").map(|value| {
                krabb_file::location(&PathBuf::from(value), "data/media", "media").into_os_string()
            })
        })
        .ok_or_else(|| {
            krabb_core::Error::Denied("KRABB_MEDIA or KRABB_HOME is required.".into())
        })?;

    Ok(PathBuf::from(root))
}

fn reserve_media(root: &std::path::Path, incoming: u64) -> krabb_core::Result<()> {
    krabb_file::trim(
        root,
        krabb_core::limits::cache().saturating_sub(incoming),
        MEDIA_CACHE_FILES - 1,
        Duration::from_secs(24 * 60 * 60),
    )
    .map_err(|_| krabb_core::Error::Denied("Telegram media cache is unavailable.".into()))
}

async fn send(
    client: &reqwest::Client,
    url: &str,
    body: serde_json::Value,
) -> krabb_core::Result<serde_json::Value> {
    for attempt in 0..=2 {
        let response = client.post(url).json(&body).send().await.map_err(|_| {
            krabb_core::Error::Denied(
                "Telegram request failed, so delivery may be uncertain.".into(),
            )
        })?;
        let status = response.status();
        let response_text = read(response).await?;
        let value: serde_json::Value = serde_json::from_str(&response_text)
            .map_err(|_| krabb_core::Error::Denied("Telegram response failed.".into()))?;

        if url.ends_with("/editMessageText")
            && status == reqwest::StatusCode::BAD_REQUEST
            && value["ok"] == false
            && value["error_code"] == 400
            && body["message_id"].is_i64()
            && value["description"].as_str().is_some_and(|description| {
                description == "Bad Request: message is not modified"
                    || description.starts_with("Bad Request: message is not modified:")
            })
        {
            return Ok(json!({"message_id": body["message_id"], "unchanged": true}));
        }

        if attempt < 2
            && let Some(delay) = retry_delay(status, &value)
        {
            tokio::time::sleep(delay).await;
            continue;
        }

        return response_body(status, value);
    }

    unreachable!("the final attempt returns its result")
}

fn retry_delay(status: reqwest::StatusCode, value: &serde_json::Value) -> Option<Duration> {
    if value["ok"] == true || (status.as_u16() != 429 && value["error_code"] != 429) {
        return None;
    }

    value["parameters"]["retry_after"]
        .as_u64()
        .filter(|seconds| *seconds <= 5)
        .map(Duration::from_secs)
}

async fn read(response: reqwest::Response) -> krabb_core::Result<String> {
    let bytes = collect(response.bytes_stream(), BODY_LIMIT).await?;

    String::from_utf8(bytes)
        .map_err(|_| krabb_core::Error::Denied("Telegram response failed.".into()))
}

async fn collect<S, C, E>(mut stream: S, limit: usize) -> krabb_core::Result<Vec<u8>>
where
    S: Stream<Item = Result<C, E>> + Unpin,
    C: AsRef<[u8]>,
    E: std::fmt::Display,
{
    let mut bytes = Vec::new();

    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| {
            krabb_core::Error::Denied(format!("Telegram response failed: {error}."))
        })?;

        if chunk.as_ref().len() > limit.saturating_sub(bytes.len()) {
            return Err(krabb_core::Error::Denied("Telegram response was too large.".into()));
        }

        bytes.extend_from_slice(chunk.as_ref());
    }

    Ok(bytes)
}

fn response_body(
    status: reqwest::StatusCode,
    value: serde_json::Value,
) -> krabb_core::Result<serde_json::Value> {
    if !status.is_success() || value["ok"] != true {
        let code = value["error_code"].as_u64().unwrap_or(u64::from(status.as_u16()));
        let wait = value["parameters"]["retry_after"].as_u64();

        return Err(krabb_core::Error::Denied(format!(
            "Telegram rejected the request (code {code}, retry_after={wait:?})."
        )));
    }

    value
        .get("result")
        .filter(|result| !result.is_null())
        .cloned()
        .ok_or_else(|| krabb_core::Error::Denied("Telegram response contained no result.".into()))
}

/// Registers the shared command menu once and learns the bot's username for addressing.
///
/// Failures are logged and retried after a pause; text commands work without the menu.
async fn prepare(client: &reqwest::Client, base: &str) -> Option<String> {
    static USERNAME: tokio::sync::OnceCell<String> = tokio::sync::OnceCell::const_new();

    static RETRY: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

    if USERNAME.get().is_none()
        && RETRY
            .lock()
            .ok()
            .and_then(|retry| *retry)
            .is_some_and(|at| at > std::time::Instant::now())
    {
        return None;
    }

    USERNAME
        .get_or_try_init(|| async {
            send(client, &format!("{base}/setMyCommands"), menu()).await?;

            let me = send(client, &format!("{base}/getMe"), json!({})).await?;

            me["username"].as_str().map(str::to_owned).ok_or_else(|| {
                krabb_core::Error::Denied("Telegram did not report the bot username.".into())
            })
        })
        .await
        .inspect_err(|error| {
            eprintln!("Telegram command menu is not registered yet: {error}");

            if let Ok(mut retry) = RETRY.lock() {
                *retry = Some(std::time::Instant::now() + MENU_RETRY);
            }
        })
        .ok()
        .cloned()
}

fn menu() -> serde_json::Value {
    let commands = krabb_core::slash::SPECS
        .iter()
        .filter(|spec| spec.channel())
        .map(|spec| json!({"command": spec.name, "description": spec.summary}))
        .collect::<Vec<_>>();

    json!({"commands": commands})
}

/// Removes this bot's `@username` from a leading command so the host recognizes it.
///
/// Commands addressed to another bot keep their suffix and are not treated as commands.
fn address(text: &str, username: Option<&str>) -> String {
    let Some(username) = username else {
        return text.to_owned();
    };

    let trimmed = text.trim_start();
    let end = trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
    let (token, rest) = trimmed.split_at(end);

    match token.strip_prefix('/').and_then(|token| token.split_once('@')) {
        Some((name, bot)) if bot.eq_ignore_ascii_case(username) => format!("/{name}{rest}"),
        _ => text.to_owned(),
    }
}

#[cfg(test)]
fn normalize(value: serde_json::Value) -> serde_json::Value {
    normalize_for(value, None)
}

fn normalize_for(value: serde_json::Value, username: Option<&str>) -> serde_json::Value {
    let events = value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(normalize_update)
        .map(|mut event| {
            if let Some(text) = event["text"].as_str() {
                let addressed = address(text, username);

                if addressed != text {
                    event["addressed"] = true.into();
                    event["text"] = addressed.into();
                }
            }

            event
        })
        .collect::<Vec<_>>();

    json!({"events": events})
}

/// Topic messages implicitly reply to the topic's creation message, which is no reply.
fn reply(message: &serde_json::Value) -> Option<Reply> {
    let replied = &message["reply_to_message"];

    let root = message["is_topic_message"] == true
        && replied["message_id"] == message["message_thread_id"]
        && message["quote"].is_null();

    if root || !replied["forum_topic_created"].is_null() {
        return None;
    }

    let text = message["quote"]["text"]
        .as_str()
        .or_else(|| replied["text"].as_str())
        .or_else(|| replied["caption"].as_str());

    Reply::from_parts(&replied["message_id"], &replied["from"]["id"], text)
}

fn normalize_update(update: &serde_json::Value) -> Option<serde_json::Value> {
    if let Some(callback) = update.get("callback_query") {
        let message = callback.get("message")?;
        let chat = message["chat"]["id"].as_i64()?;
        let kind = message["chat"]["type"].as_str().unwrap_or("unknown");

        return Some(json!({
            "id": update["update_id"],
            "kind": "callback",
            "chat": chat,
            "private": kind == "private",
            "thread": message["message_thread_id"],
            "topic": message["message_thread_id"],
            "sender": callback["from"]["id"],
            "roles": [],
            "text": "",
            "content": [],
            "callback_id": callback["id"],
            "data": callback["data"],
        }));
    }

    let message = update.get("message")?;
    let chat = message["chat"]["id"].as_i64()?;
    let kind = message["chat"]["type"].as_str().unwrap_or("unknown");
    let mut content = Vec::new();
    let photo = message["photo"].as_array().and_then(|files| files.last());

    if let Some(text) = message["text"].as_str().filter(|text| !text.is_empty()) {
        content.push(json!({"kind": "text", "text": text}));
    }

    if photo.is_none()
        && let Some(caption) = message["caption"].as_str().filter(|text| !text.is_empty())
    {
        content.push(json!({"kind": "text", "text": caption}));
    }

    if let Some(file) = photo
        && let Some(id) = file["file_id"].as_str()
    {
        content.push(json!({"kind": "image", "uri": format!("telegram://file/{id}"), "alt": message["caption"].as_str()}));
    }

    let animation = &message["animation"];

    let gif = animation["mime_type"].as_str() == Some("image/gif");
    let sticker = &message["sticker"];
    let moving = sticker["is_animated"] == true || sticker["is_video"] == true;

    if let Some(frame) = still(animation, !gif) {
        content.push(json!({"kind": "image", "uri": format!("telegram://file/{frame}"), "alt": "GIF, first frame only"}));
    } else if let Some(file) = message["document"]["file_id"].as_str() {
        content.push(json!({"kind": "file", "uri": format!("telegram://file/{file}"), "name": message["document"]["file_name"].as_str().unwrap_or("document"), "mime": message["document"]["mime_type"].as_str()}));
    }

    if let Some(frame) = still(sticker, moving) {
        let alt = sticker["emoji"]
            .as_str()
            .map_or_else(|| "Sticker".to_owned(), |emoji| format!("Sticker {emoji}"));

        content
            .push(json!({"kind": "image", "uri": format!("telegram://file/{frame}"), "alt": alt}));
    }

    for field in ["voice", "audio"] {
        if let Some(file) = message[field]["file_id"].as_str() {
            content.push(json!({"kind": "audio", "uri": format!("telegram://file/{file}"), "mime": message[field]["mime_type"].as_str()}));
        }
    }

    for field in ["video", "video_note"] {
        if let Some(file) = message[field]["file_id"].as_str() {
            let name = message[field]["file_name"].as_str().unwrap_or("video.mp4");
            let mime = message[field]["mime_type"].as_str().unwrap_or("video/mp4");

            content.push(json!({"kind": "file", "uri": format!("telegram://file/{file}"), "name": name, "mime": mime}));
        }
    }

    let text = message["text"].as_str().or_else(|| message["caption"].as_str());

    let role = &message["from"]["role"];

    let roles = role
        .as_array()
        .cloned()
        .unwrap_or_else(|| role.is_null().then(Vec::new).unwrap_or_else(|| vec![role.clone()]));

    Some(json!({
        "id": update["update_id"],
        "message": message["message_id"],
        "reply": reply(message),
        "chat": chat,
        "kind": kind,
        "private": kind == "private",
        "thread": message["message_thread_id"],
        "topic": message["message_thread_id"],
        "sender": message["from"]["id"],
        "roles": roles,
        "text": text,
        "content": content,
    }))
}

#[cfg(test)]
mod tests {
    mod replies;

    use krabb_test::logging;

    #[test]
    fn commands_addressed_to_this_bot_lose_only_its_username() {
        let bot = Some("krabb_bot");

        assert_eq!(super::address("/status@krabb_bot", bot), "/status");
        assert_eq!(super::address("/model@Krabb_Bot list", bot), "/model list");
        assert_eq!(super::address("/status@other_bot", bot), "/status@other_bot");
        assert_eq!(super::address("hello @krabb_bot", bot), "hello @krabb_bot");
        assert_eq!(super::address("/status@krabb_bot", None), "/status@krabb_bot");

        let events = super::normalize_for(
            serde_json::json!([{"update_id": 1, "message": {"chat": {"id": 8},
                "text": "/help@krabb_bot model"}}]),
            bot,
        );

        assert_eq!(events["events"][0]["text"], "/help model");

        let menu = super::menu();
        let commands = menu["commands"].as_array().unwrap();

        assert_eq!(
            commands.len(),
            krabb_core::slash::SPECS.iter().filter(|spec| spec.channel()).count()
        );

        assert!(commands.iter().all(|command| command["command"] != "schedule"));

        assert!(
            commands.iter().all(|command| command["description"].as_str().unwrap().len() <= 256)
        );
    }

    #[test]
    fn media_cache_reserves_bytes_and_files_preserving_pinned_images() {
        krabb_test::cache::check(super::reserve_media);
    }

    use super::{
        BODY_LIMIT, Operation, approval_request, call, call_with, client, collect, credential,
        keyring, media_at, media_root, normalize, operation, response_body, send, valid_file_id,
    };

    use krabb_core::types::Request;
    use serde_json::json;

    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    async fn logged_request(base: String, key: String) -> Result<(), String> {
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        call_with(&client, 1, "info".into(), json!({}), &key, &format!("{base}/bot{key}"))
            .await
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    #[tokio::test]
    async fn provider_logging_connection_failure() {
        logging::check(
            "tests::provider_logging_connection_failure",
            &["connect"],
            "{}",
            logged_request,
        )
        .await;
    }

    #[tokio::test]
    async fn provider_logging_http_responses() {
        logging::check(
            "tests::provider_logging_http_responses",
            &["success", "rejected", "disconnect"],
            r#"{"ok":true,"result":{"id":1}}"#,
            logged_request,
        )
        .await;
    }

    #[test]
    fn normalizes_messages_and_skips_other_updates() {
        let result = normalize(json!([
            {"update_id": 3, "message": {"chat": {"id": 8}, "from": {"id": 9, "role": "admin"}, "text": "hello"}},
            {"update_id": 4, "edited_message": {"chat": {"id": 8}}}
        ]));

        assert_eq!(result["events"].as_array().unwrap().len(), 1);
        assert_eq!(result["events"][0]["chat"], 8);
        assert_eq!(result["events"][0]["text"], "hello");
        assert_eq!(result["events"][0]["content"][0]["kind"], "text");
        assert_eq!(result["events"][0]["roles"], json!(["admin"]));
        assert!(result["events"][0]["role"].is_null());

        let unsupported = normalize(json!([{
            "update_id": 8,
            "message": {
                "chat": {"id": 8, "type": "private"},
                "sticker": {"file_id": "sticker", "is_animated": true}
            }
        }]));

        assert_eq!(unsupported["events"][0]["id"], 8);
        assert!(unsupported["events"][0]["content"].as_array().unwrap().is_empty());

        let stickers = normalize(json!([
            {"update_id": 10, "message": {
                "chat": {"id": 8, "type": "private"},
                "sticker": {"file_id": "still", "emoji": "🦀"}
            }},
            {"update_id": 11, "message": {
                "chat": {"id": 8, "type": "private"},
                "sticker": {"file_id": "video", "is_video": true, "thumbnail": {"file_id": "frame"}}
            }}
        ]));

        assert_eq!(
            stickers["events"][0]["content"],
            json!([{"kind": "image", "uri": "telegram://file/still", "alt": "Sticker 🦀"}])
        );

        assert_eq!(
            stickers["events"][1]["content"],
            json!([{"kind": "image", "uri": "telegram://file/frame", "alt": "Sticker"}])
        );

        let animations = normalize(json!([
            {"update_id": 12, "message": {
                "chat": {"id": 8, "type": "private"},
                "caption": "so peak",
                "animation": {"file_id": "clip", "mime_type": "video/mp4", "thumbnail": {"file_id": "preview"}},
                "document": {"file_id": "clip", "file_name": "clip.gif.mp4", "mime_type": "video/mp4"}
            }},
            {"update_id": 13, "message": {
                "chat": {"id": 8, "type": "private"},
                "animation": {"file_id": "gif", "mime_type": "image/gif"},
                "document": {"file_id": "gif", "file_name": "funny.gif", "mime_type": "image/gif"}
            }},
            {"update_id": 14, "message": {
                "chat": {"id": 8, "type": "private"},
                "animation": {"file_id": "bare", "mime_type": "video/mp4"},
                "document": {"file_id": "bare", "file_name": "bare.mp4", "mime_type": "video/mp4"}
            }}
        ]));

        assert_eq!(
            animations["events"][0]["content"],
            json!([
                {"kind": "text", "text": "so peak"},
                {"kind": "image", "uri": "telegram://file/preview", "alt": "GIF, first frame only"}
            ])
        );

        assert_eq!(animations["events"][1]["content"][0]["uri"], "telegram://file/gif");
        assert_eq!(animations["events"][2]["content"][0]["kind"], "file");

        let sounds = normalize(json!([{"update_id": 15, "message": {
            "chat": {"id": 8, "type": "private"},
            "audio": {"file_id": "song", "mime_type": "audio/mpeg"},
            "video_note": {"file_id": "round"}
        }}]));

        assert_eq!(
            sounds["events"][0]["content"],
            json!([
                {"kind": "audio", "uri": "telegram://file/song", "mime": "audio/mpeg"},
                {"kind": "file", "uri": "telegram://file/round", "name": "video.mp4", "mime": "video/mp4"}
            ])
        );

        let media = normalize(
            json!([{"update_id": 5, "message": {"chat": {"id": 8, "type": "private"}, "document": {"file_id": "file", "file_name": "note.txt", "mime_type": "text/plain"}}}]),
        );

        assert_eq!(media["events"][0]["private"], true);
        assert_eq!(media["events"][0]["content"][0]["kind"], "file");

        let photo = normalize(
            json!([{"update_id": 6, "message": {"chat": {"id": 8, "type": "group"}, "text": "hello", "caption": "look", "photo": [{"file_id": "image"}]}}]),
        );

        assert_eq!(photo["events"][0]["private"], false);
        assert_eq!(photo["events"][0]["content"][0]["kind"], "text");
        assert_eq!(photo["events"][0]["content"][1]["kind"], "image");
        assert_eq!(photo["events"][0]["content"].as_array().unwrap().len(), 2);

        let caption = normalize(
            json!([{"update_id": 9, "message": {"chat": {"id": 8, "type": "group"}, "caption": "@krabb", "photo": [{"file_id": "image"}]}}]),
        );

        assert_eq!(caption["events"][0]["text"], "@krabb");

        let topic = normalize(
            json!([{"update_id": 7, "message": {"chat": {"id": 8, "type": "supergroup"}, "message_thread_id": 4, "from": {"id": 9}, "text": "topic"}}]),
        );

        assert_eq!(topic["events"][0]["topic"], 4);

        let callback = normalize(json!([{
            "update_id": 10,
            "callback_query": {
                "id": "callback-1",
                "data": "a0123456789abcdef.0123456789abcdef0123456789abcdef",
                "from": {"id": 9},
                "message": {
                    "message_thread_id": 4,
                    "chat": {"id": 8, "type": "supergroup"}
                }
            }
        }]));

        assert_eq!(callback["events"][0]["kind"], "callback");
        assert_eq!(callback["events"][0]["id"], 10);
        assert_eq!(callback["events"][0]["callback_id"], "callback-1");
        assert_eq!(callback["events"][0]["sender"], 9);
        assert_eq!(callback["events"][0]["chat"], 8);
        assert_eq!(callback["events"][0]["thread"], 4);

        assert_eq!(
            callback["events"][0]["data"],
            "a0123456789abcdef.0123456789abcdef0123456789abcdef"
        );

        let voice = normalize(
            json!([{"update_id": 6, "message": {"chat": {"id": 8}, "voice": {"file_id": "voice", "mime_type": "audio/ogg"}}}]),
        );

        assert_eq!(voice["events"][0]["content"][0]["kind"], "audio");
        assert_eq!(normalize(json!({}))["events"].as_array().unwrap().len(), 0);

        assert_eq!(
            normalize(json!([{"message": {"chat": {"id": "wrong"}}}, {"message": {}}]))["events"]
                .as_array()
                .unwrap()
                .len(),
            0
        );
    }

    #[test]
    fn validates_media_requests() {
        assert!(matches!(
            operation("media", &json!({"uri": "telegram://file/abc_1"})).unwrap(),
            Some(Operation::Media(uri)) if uri == "telegram://file/abc_1"
        ));

        assert!(operation("media", &json!({})).is_err());
        assert!(operation("media", &json!({"uri": "file://outside"})).is_ok());
        assert!(valid_file_id(b'a'));
        assert!(valid_file_id(b'_'));
        assert!(!valid_file_id(b'/'));
    }

    #[test]
    fn reports_missing_credentials_and_media_root() {
        assert!(client().is_ok());

        if std::env::var_os("KRABB_KEYRING").is_none() {
            assert!(keyring("telegram").is_none());
        }

        if std::env::var_os("KRABB_TELEGRAM_TOKEN").is_none()
            && std::env::var_os("KRABB_CREDENTIALS").is_none()
        {
            assert!(credential().is_err());
        }

        if std::env::var_os("KRABB_MEDIA").is_none() && std::env::var_os("KRABB_HOME").is_none() {
            assert!(media_root().is_err());
        }
    }

    #[tokio::test]
    async fn downloads_media_into_private_cache() {
        let listener = match TcpListener::bind(("127.0.0.1", 0)).await {
            Ok(listener) => listener,

            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                eprintln!("media-write fixture unavailable: loopback bind denied: {error}");
                return;
            }

            Err(error) => panic!("listener failed: {error}"),
        };

        let port = listener.local_addr().unwrap().port();

        let server = tokio::spawn(async move {
            for index in 0..8 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = [0_u8; 4096];
                let _ = stream.read(&mut request).await.unwrap();
                let body = if index % 2 == 0 {
                    br#"{"ok":true,"result":{"file_path":"photos/p.bin"}}"#.to_vec()
                } else {
                    b"\xff\xd8\x00\xfe".to_vec()
                };

                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all(header.as_bytes()).await.unwrap();
                stream.write_all(&body).await.unwrap();
            }
        });

        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(5))
            .build()
            .unwrap();

        let base = format!("http://127.0.0.1:{port}/botTOKEN");

        for case in ["bytes", "files", "protected-bytes", "protected-files"] {
            let fixture = krabb_test::cache::WriteFixture::new(case);

            let result =
                media_at(&client, "telegram://file/abc_1", "TOKEN", &base, &fixture.root).await;

            fixture.verify(result, "abc_1.bin", b"\xff\xd8\x00\xfe");
        }

        server.await.unwrap();
    }

    #[tokio::test]
    async fn rejects_invalid_media_and_downloads() {
        let client = reqwest::Client::new();

        let root = std::env::temp_dir()
            .join(format!("krabb-telegram-media-invalid-{}", std::process::id()));

        assert!(
            media_at(&client, "file://outside", "TOKEN", "http://127.0.0.1:1", &root)
                .await
                .is_err()
        );

        let listener = match TcpListener::bind(("127.0.0.1", 0)).await {
            Ok(listener) => listener,
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => return,
            Err(error) => panic!("listener failed: {error}"),
        };

        let port = listener.local_addr().unwrap().port();

        let server = tokio::spawn(async move {
            for body in [
                br#"{"ok":true,"result":{"file_path":"../outside"}}"#.to_vec(),
                br#"{"ok":true,"result":{"file_path":"photos/p.bin"}}"#.to_vec(),
            ] {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = [0_u8; 1024];
                let _ = stream.read(&mut request).await.unwrap();
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all(header.as_bytes()).await.unwrap();
                stream.write_all(&body).await.unwrap();
            }
        });

        let base = format!("http://127.0.0.1:{port}/botTOKEN");

        assert!(media_at(&client, "telegram://file/abc", "TOKEN", &base, &root).await.is_err());
        assert!(media_at(&client, "telegram://file/abc", "TOKEN", &base, &root).await.is_err());

        server.await.unwrap();

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cleans_only_old_files() {
        let root =
            std::env::temp_dir().join(format!("krabb-telegram-cleanup-{}", std::process::id()));

        let _ = std::fs::remove_dir_all(&root);

        std::fs::create_dir_all(root.join("nested")).unwrap();
        std::fs::write(root.join("fresh"), "ok").unwrap();
        super::reserve_media(&root, 0).unwrap();

        assert!(root.join("fresh").exists());

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn parses_success_and_failure_responses() {
        assert_eq!(
            response_body(reqwest::StatusCode::OK, json!({"ok":true,"result":{"id":1}})).unwrap()["id"],
            1
        );

        assert!(
            response_body(reqwest::StatusCode::BAD_REQUEST, json!({"ok":false,"description":"no"}))
                .is_err()
        );

        assert!(response_body(reqwest::StatusCode::OK, json!({"ok":true})).is_err());
    }

    #[test]
    fn prepares_channel_operations() {
        assert!(matches!(operation("info", &json!({})).unwrap(), Some(Operation::Info)));

        assert!(matches!(
            operation("poll", &json!({"offset": 3})).unwrap(),
            Some(Operation::Poll { offset: 3, wait_seconds: 25 })
        ));

        assert!(matches!(
            operation("poll", &json!({"offset": 3, "wait_seconds": 1})).unwrap(),
            Some(Operation::Poll { offset: 3, wait_seconds: 1 })
        ));

        assert!(matches!(
            operation("send", &json!({"chat": 8, "text": "hello"})).unwrap(),
            Some(Operation::Send { chat: 8, text, thread: None }) if text == "hello"
        ));

        assert!(matches!(
            operation("send", &json!({"chat": 8, "text": "hello", "thread": "4"})).unwrap(),
            Some(Operation::Send { chat: 8, text, thread: Some(thread) })

                if text == "hello" && thread == "4"
        ));

        assert!(matches!(
            operation("edit", &json!({"chat": 8, "message": 12, "text": "hello"})).unwrap(),
            Some(Operation::Edit { chat: 8, message: 12, text, thread: None }) if text == "hello"
        ));

        assert!(operation("send", &json!({})).is_err());
        assert!(operation("send", &json!({"chat": 8})).is_err());

        assert!(matches!(
            operation(
                "approval",
                &json!({"chat": 8, "text": "Approve write?", "approve": "allow", "deny": "deny"})
            )
            .unwrap(),
            Some(Operation::Approval { chat: 8, text, approve, deny, always: None, thread: None })

                if text == "Approve write?" && approve == "allow" && deny == "deny"
        ));

        let lasting =
            json!({"chat": 8, "text": "Run?", "approve": "a", "deny": "d", "always": "l"});

        assert!(matches!(
            operation("approval", &lasting).unwrap(),
            Some(Operation::Approval { always: Some(always), .. }) if always == "l"
        ));

        let long = json!({"chat": 8, "text": "Run?", "approve": "a", "deny": "d",
            "always": "x".repeat(65)});

        assert!(operation("approval", &long).is_err());

        assert!(matches!(
            operation("callback", &json!({"id": "callback-1", "text": "Denied."})).unwrap(),
            Some(Operation::Callback { id, text: Some(text) })

                if id == "callback-1" && text == "Denied."
        ));

        assert!(
            operation(
                "approval",
                &json!({"chat": 8, "text": "Approve?", "approve": "x".repeat(65), "deny": "deny"})
            )
            .is_err()
        );

        assert!(operation("callback", &json!({})).is_err());
        assert!(operation("edit", &json!({"chat": 8, "message": 12, "text": ""})).is_err());
        assert!(operation("edit", &json!({"chat": 8, "message": 0, "text": "hello"})).is_err());

        assert!(
            operation("edit", &json!({"chat": 8, "message": 12, "text": "x".repeat(4_097)}))
                .is_ok()
        );

        assert!(operation("unknown", &json!({})).unwrap().is_none());
    }

    #[test]
    fn prepares_message_edits() {
        let (url, body) = super::edit_request("https://telegram.test/bot", 8, 12, "hello");

        assert_eq!(url, "https://telegram.test/bot/editMessageText");
        assert_eq!(body, json!({"chat_id": 8, "message_id": 12, "text": "hello"}));

        let requests =
            super::edit_requests("https://telegram.test/bot", 8, 12, &"x".repeat(4_097), Some("4"))
                .unwrap();

        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0].1["text"].as_str().unwrap().len(), 4_096);
        assert!(requests[0].1["message_thread_id"].is_null());
        assert_eq!(requests[1].0, "https://telegram.test/bot/sendMessage");
        assert_eq!(requests[1].1["text"], "x");
        assert_eq!(requests[1].1["message_thread_id"], 4);
        assert!(super::edit_requests("https://telegram.test/bot", 8, 12, "", None).is_err());

        assert!(
            super::edit_requests(
                "https://telegram.test/bot",
                8,
                12,
                &"x".repeat(4097),
                Some("bad")
            )
            .is_err()
        );
    }

    #[test]
    fn an_approval_shows_its_exact_action_in_a_code_block() {
        let source = "Clean the build folder\n\n```\nrm -rf __build__\n```";
        let shown = super::formatting::whole(source).unwrap();

        assert_eq!(shown["text"], "Clean the build folder\n\nrm -rf __build__");
        assert_eq!(shown["entities"].as_array().unwrap().len(), 1);
        assert_eq!(shown["entities"][0]["type"], "pre");

        assert!(super::formatting::whole(&"x".repeat(5_000)).is_none());
    }

    #[test]
    fn prepares_inline_approval_controls() {
        let (url, body) = approval_request(
            "https://telegram.test/bot",
            8,
            "Approve write?",
            "allow-token",
            "deny-token",
            Some("4"),
        )
        .unwrap();

        assert_eq!(url, "https://telegram.test/bot/sendMessage");
        assert_eq!(body["chat_id"], 8);
        assert_eq!(body["message_thread_id"], 4);
        assert_eq!(body["reply_markup"]["inline_keyboard"][0][0]["text"], "Approve");
        assert_eq!(body["reply_markup"]["inline_keyboard"][0][0]["callback_data"], "allow-token");
        assert_eq!(body["reply_markup"]["inline_keyboard"][0][1]["callback_data"], "deny-token");

        assert!(
            approval_request(
                "https://telegram.test/bot",
                8,
                "Approve?",
                &"x".repeat(65),
                "deny",
                None,
            )
            .is_err()
        );

        assert!(
            approval_request("https://telegram.test/bot", 8, "Approve?", "same", "same", None,)
                .is_err()
        );

        assert!(
            approval_request(
                "https://telegram.test/bot",
                8,
                "Approve?",
                "allow",
                "deny",
                Some("invalid"),
            )
            .is_err()
        );
    }

    #[tokio::test]
    async fn validates_channel_calls_and_transport_errors() {
        let client = reqwest::Client::new();

        assert!(
            call_with(&client, 1, "unknown".into(), json!({}), "secret", "http://127.0.0.1:1")
                .await
                .unwrap()
                .is_none()
        );

        assert!(
            call_with(&client, 1, "info".into(), json!({}), "secret", "http://127.0.0.1:1")
                .await
                .is_err()
        );

        assert!(
            call_with(
                &client,
                1,
                "poll".into(),
                json!({"offset": 3}),
                "secret",
                "http://127.0.0.1:1"
            )
            .await
            .is_err()
        );

        assert!(
            call_with(&client, 1, "send".into(), json!({}), "secret", "http://127.0.0.1:1")
                .await
                .is_err()
        );

        assert!(
            call_with(
                &client,
                1,
                "send".into(),
                json!({"chat": 3}),
                "secret",
                "http://127.0.0.1:1"
            )
            .await
            .is_err()
        );

        assert!(
            call_with(
                &client,
                1,
                "media".into(),
                json!({"uri": "telegram://file/abc"}),
                "secret",
                "http://127.0.0.1:1"
            )
            .await
            .is_err()
        );

        assert!(send(&client, "http://127.0.0.1:1", json!({})).await.is_err());

        let note =
            Request::Note { jsonrpc: "2.0".into(), method: "poll".into(), params: json!({}) };

        assert!(call(&client, note).await.unwrap().is_none());

        let request = Request::Call {
            jsonrpc: "2.0".into(),
            id: 2,
            method: "info".into(),
            params: json!({}),
        };

        assert!(call(&client, request).await.is_err());
    }

    #[tokio::test]
    async fn typing_uses_chat_action_and_preserves_topics() {
        for params in [json!({"chat": 8}), json!({"chat": 8, "thread": "4"})] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let expected = params.clone();

            let server = tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                let (end, length) = loop {
                    let mut chunk = [0; 1024];
                    let count = socket.read(&mut chunk).await.unwrap();

                    assert!(count > 0);
                    request.extend_from_slice(&chunk[..count]);

                    assert!(request.len() < 16 * 1024);

                    if let Some(end) = request.windows(4).position(|value| value == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&request[..end]);

                        assert!(headers.starts_with("POST /sendChatAction "));
                        let length = headers
                            .lines()
                            .filter_map(|line| line.split_once(':'))
                            .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                            .unwrap()
                            .1
                            .trim()
                            .parse::<usize>()
                            .unwrap();

                        if request.len() >= end + 4 + length {
                            break (end + 4, length);
                        }
                    }
                };

                let body: serde_json::Value =
                    serde_json::from_slice(&request[end..end + length]).unwrap();
                assert_eq!(body["chat_id"], 8);
                assert_eq!(body["action"], "typing");

                if expected.get("thread").is_some() {
                    assert_eq!(body["message_thread_id"], 4);
                } else {
                    assert!(body.get("message_thread_id").is_none());
                }

                let body = r#"{"ok":true,"result":true}"#;
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
            });

            let client = reqwest::Client::builder()
                .no_proxy()
                .timeout(std::time::Duration::from_secs(3))
                .build()
                .unwrap();

            let response = call_with(&client, 1, "typing".into(), params, "fixture", &base)
                .await
                .unwrap()
                .unwrap();

            assert_eq!(response.result, Some(json!(true)));

            server.await.unwrap();
        }

        for params in [
            json!({}),
            json!({"chat":"bad"}),
            json!({"chat":8,"thread":"bad"}),
            json!({"chat":8,"thread":"0"}),
        ] {
            assert!(operation("typing", &params).is_err());
        }
    }

    #[tokio::test]
    async fn executes_channel_operations_against_a_bounded_api() {
        let listener = match TcpListener::bind(("127.0.0.1", 0)).await {
            Ok(listener) => listener,
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => return,
            Err(error) => panic!("listener failed: {error}"),
        };

        let address = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            for _ in 0..7 {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut reader = tokio::io::BufReader::new(&mut stream);
                let mut header = String::new();
                let mut length = 0;

                loop {
                    let mut line = String::new();
                    tokio::io::AsyncBufReadExt::read_line(&mut reader, &mut line).await.unwrap();

                    if line == "\r\n" {
                        break;
                    }

                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse::<usize>().unwrap();
                    }

                    header.push_str(&line);
                }

                let mut bytes = vec![0; length];
                reader.read_exact(&mut bytes).await.unwrap();
                let payload: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
                drop(reader);

                if (header.contains("sendMessage") || header.contains("editMessageText"))
                    && payload["text"] != "Approve?"
                {
                    assert_eq!(payload["entities"][0]["type"], "bold");
                    assert!(!payload["text"].as_str().unwrap().contains("**"));
                }

                let (status, body) = if header.contains("getUpdates") {
                    assert_eq!(payload["timeout"], 1);
                    assert_eq!(payload["offset"], 42);
                    (200, r#"{"ok":true,"result":[]}"#)
                } else if header.contains("editMessageText") {
                    (
                        400,
                        r#"{"ok":false,"error_code":400,"description":"Bad Request: message is not modified: specified new message content and reply markup are exactly the same"}"#,
                    )
                } else {
                    (200, r#"{"ok":true,"result":{"message_id":1}}"#)
                };

                let header = format!(
                    "HTTP/1.1 {status} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );

                stream.write_all(header.as_bytes()).await.unwrap();
                stream.write_all(body.as_bytes()).await.unwrap();
            }
        });

        let client = reqwest::Client::new();
        let base = format!("http://{address}");

        assert!(
            call_with(&client, 1, "info".into(), json!({}), "token", &base)
                .await
                .unwrap()
                .is_some()
        );

        assert!(
            call_with(
                &client,
                2,
                "send".into(),
                json!({"chat": 8, "text": "**hello**", "format": "markdown", "thread": "4"}),
                "token",
                &base,
            )
            .await
            .unwrap()
            .is_some()
        );

        assert!(
            call_with(
                &client,
                3,
                "edit".into(),
                json!({"chat": 8, "message": 1, "text": format!("**{}**", "x".repeat(5000)), "format": "markdown"}),
                "token",
                &base,
            )
            .await
            .unwrap()
            .is_some()
        );

        assert!(
            call_with(
                &client,
                4,
                "approval".into(),
                json!({"chat": 8, "text": "Approve?", "approve": "allow", "deny": "deny"}),
                "token",
                &base,
            )
            .await
            .unwrap()
            .is_some()
        );

        assert!(
            call_with(
                &client,
                5,
                "callback".into(),
                json!({"id": "callback", "text": "Done"}),
                "token",
                &base,
            )
            .await
            .unwrap()
            .is_some()
        );

        let response = call_with(
            &client,
            6,
            "poll".into(),
            json!({"offset": 42, "wait_seconds": 1}),
            "token",
            &base,
        )
        .await
        .unwrap()
        .unwrap();

        assert_eq!(response.result.unwrap()["events"], json!([]));

        server.await.unwrap();
    }

    #[tokio::test]
    async fn bounds_channel_bodies() {
        use futures_util::stream;

        assert_eq!(
            collect(stream::iter(vec![Ok::<_, std::io::Error>(b"ok".to_vec())]), BODY_LIMIT)
                .await
                .unwrap(),
            b"ok"
        );

        assert_eq!(
            collect(stream::iter(vec![Ok::<_, std::io::Error>(vec![0xff])]), BODY_LIMIT)
                .await
                .unwrap(),
            vec![0xff]
        );

        assert!(
            collect(
                stream::iter(vec![Ok::<_, std::io::Error>(vec![b'x'; BODY_LIMIT + 1])]),
                BODY_LIMIT
            )
            .await
            .is_err()
        );
    }

    #[test]
    fn chunks_long_messages() {
        let parts = super::chunks(&"x".repeat(9), 4);

        assert_eq!(parts, vec!["xxxx", "xxxx", "x"]);
        assert_eq!(super::chunks("𝄞𝄞𝄞", 4), vec!["𝄞𝄞", "𝄞"]);
        assert_eq!(super::chunks("", 4), vec![String::new()]);
    }
}

#[cfg(test)]
#[test]
fn limits_rate_retries_and_rejects_malformed_success() {
    let limited = json!({"ok": false, "error_code": 429, "parameters": {"retry_after": 2}});

    assert_eq!(
        retry_delay(reqwest::StatusCode::TOO_MANY_REQUESTS, &limited),
        Some(Duration::from_secs(2))
    );

    assert_eq!(retry_delay(reqwest::StatusCode::OK, &limited), Some(Duration::from_secs(2)));

    assert!(
        retry_delay(
            reqwest::StatusCode::TOO_MANY_REQUESTS,
            &json!({"parameters": {"retry_after": 600}})
        )
        .is_none()
    );

    assert!(retry_delay(reqwest::StatusCode::INTERNAL_SERVER_ERROR, &json!({})).is_none());
    assert!(response_body(reqwest::StatusCode::OK, json!({"ok": true})).is_err());

    let error = response_body(
        reqwest::StatusCode::UNAUTHORIZED,
        json!({"description": "private fixture detail"}),
    )
    .unwrap_err();

    assert!(!error.to_string().contains("private fixture detail"));
}

#[cfg(test)]
#[tokio::test]
async fn check_names_the_bot_behind_the_saved_token() {
    let (base, requests) = krabb_test::http::responses(vec![
        (200, r#"{"ok":true,"result":{"id":1,"username":"krabb_bot"}}"#.into()),
        (401, r#"{"ok":false,"error_code":401,"description":"Unauthorized"}"#.into()),
    ])
    .await;

    let client =
        reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(3)).build().unwrap();

    let passed =
        call_with(&client, 2, "check".into(), json!({}), "token", &base).await.unwrap().unwrap();

    assert_eq!(passed.result.unwrap(), json!({"account": "@krabb_bot"}));

    let failed = call_with(&client, 3, "check".into(), json!({}), "token", &base).await;

    assert!(failed.unwrap_err().to_string().contains("code 401"));

    for request in requests.await.unwrap() {
        assert!(request.headers.starts_with("POST /getMe"));
    }
}
