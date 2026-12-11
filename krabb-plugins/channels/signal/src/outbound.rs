//! Sends Signal messages with their text styles and attachments.

use super::*;

pub(super) async fn send(account: &str, params: &Value) -> krabb_core::Result<Value> {
    let command = std::env::var("KRABB_SIGNAL_COMMAND").unwrap_or_else(|_| "signal-cli".into());

    send_with(account, params, &command, &[]).await
}

pub(super) async fn send_with(
    account: &str,
    params: &Value,
    command: &str,
    prefix: &[String],
) -> krabb_core::Result<Value> {
    let chat = params["chat"]
        .as_str()
        .ok_or_else(|| krabb_core::Error::Denied("Signal send requires a chat.".into()))?;

    let text = params["text"]
        .as_str()
        .ok_or_else(|| krabb_core::Error::Denied("Signal send requires text.".into()))?;

    let formatted =
        (params["format"] == "markdown").then(|| krabb_text::Document::parse(text, false));

    let text = formatted.as_ref().map_or(text, |doc| doc.text.as_str());

    if chat.is_empty()
        || chat.len() > 256
        || chat.starts_with('-')
        || chat.chars().any(char::is_control)
        || text.len() > 256 * 1024
    {
        return Err(krabb_core::Error::Denied("Signal recipient or message is invalid.".into()));
    }

    let mut args = prefix.to_vec();

    // The text goes on standard input: Windows refuses line breaks in a `.bat` program's
    // arguments, and signal-cli is one there.
    args.extend(["-a".into(), account.into(), "send".into(), "--message-from-stdin".into()]);

    if let Some(doc) = &formatted {
        let styles = text_styles(doc);

        if !styles.is_empty() {
            args.push("--text-style".into());
            args.extend(styles);
        }
    }

    if let Some(values) = params["content"].as_array() {
        if values.len() > 8 {
            return Err(krabb_core::Error::Denied(
                "Signal attachment count exceeded the limit.".into(),
            ));
        }

        for value in values {
            let Some(uri) = value["uri"].as_str() else { continue };

            let path = local_media(uri)?;

            args.extend(["-a".into(), path.display().to_string()]);
        }
    }

    if params["private"] == false {
        args.extend(["--group-id".into(), chat.into()]);
    } else {
        args.extend(["--".into(), chat.into()]);
    }

    let mut result = run_input(command, &args, Some(text)).await?;

    if let Some(reply) = Reply::from_parts(&result["timestamp"], &Value::Null, Some(text)) {
        result["references"] = json!([reply]);
    }

    Ok(result)
}

fn text_styles(doc: &krabb_text::Document) -> Vec<String> {
    use krabb_text::Style;

    doc.spans
        .iter()
        .filter_map(|span| {
            let style = match span.style {
                Style::Bold | Style::Heading(_) => "BOLD",
                Style::Italic => "ITALIC",
                Style::Strike => "STRIKETHROUGH",
                Style::Code | Style::Pre(_) => "MONOSPACE",
                _ => return None,
            };

            let (start, length) = doc.utf16(span);

            Some(format!("{start}:{length}:{style}"))
        })
        .collect()
}
