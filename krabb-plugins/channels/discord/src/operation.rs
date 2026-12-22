//! Parses channel calls into typed Discord operations and send content.

use super::*;

pub(super) enum Operation {
    Check,
    Typing(String),
    Send {
        channel: String,
        text: String,
        content: Vec<Content>,
    },
    Edit {
        channel: String,
        message_id: String,
        text: String,
    },
    Approval {
        channel: String,
        text: String,
        approve: String,
        deny: String,
        always: Option<String>,
    },
    Callback {
        id: String,
        text: String,
    },
    Poll(u64),
    Ack(u64),
    Media(String),
}

pub(super) fn operation(
    method: &str,
    params: &serde_json::Value,
) -> krabb_core::Result<Option<Operation>> {
    match method {
        "check" => Ok(Some(Operation::Check)),
        "typing" => Ok(Some(Operation::Typing(
            params["channel"]
                .as_str()
                .filter(|value| snowflake(value))
                .ok_or_else(|| krabb_core::Error::Denied("typing.channel is invalid.".into()))?
                .into(),
        ))),

        "send" => {
            let channel: String = params["channel"]
                .as_str()
                .filter(|value| snowflake(value))
                .ok_or_else(|| krabb_core::Error::Denied("send.channel is invalid.".into()))?
                .into();

            let text: String = params["text"].as_str().unwrap_or_default().into();
            let content = parse_content(&params["content"])?;

            if text.is_empty() && content.is_empty() {
                return Err(krabb_core::Error::Denied(
                    "send.text or send.content is required.".into(),
                ));
            }

            Ok(Some(Operation::Send { channel, text, content }))
        }

        "edit" => Ok(Some(Operation::Edit {
            channel: params["channel"]
                .as_str()
                .filter(|value| snowflake(value))
                .ok_or_else(|| krabb_core::Error::Denied("edit.channel is invalid.".into()))?
                .into(),
            message_id: params["message"]
                .as_str()
                .filter(|value| snowflake(value))
                .ok_or_else(|| krabb_core::Error::Denied("edit.message is invalid.".into()))?
                .into(),
            text: params["text"]
                .as_str()
                .filter(|value| !value.is_empty() && value.len() <= TEXT_LIMIT)
                .ok_or_else(|| {
                    krabb_core::Error::Denied(
                        "edit.text is empty or exceeds the Discord limit.".into(),
                    )
                })?
                .into(),
        })),

        "approval" => Ok(Some(Operation::Approval {
            channel: params["channel"]
                .as_str()
                .filter(|value| snowflake(value))
                .ok_or_else(|| krabb_core::Error::Denied("approval.channel is invalid.".into()))?
                .into(),
            text: params["text"]
                .as_str()
                // Discord's limit counts characters, and `markdown` may fit when this does not, so
                // the finished message decides.
                .filter(|value| !value.is_empty() && value.len() <= APPROVAL_LIMIT)
                .ok_or_else(|| {
                    krabb_core::Error::Denied(
                        "approval.text is empty or exceeds the Discord limit.".into(),
                    )
                })?
                .into(),
            approve: params["approve"]
                .as_str()
                .filter(|value| custom_id(value))
                .ok_or_else(|| krabb_core::Error::Denied("approval.approve is invalid.".into()))?
                .into(),
            deny: params["deny"]
                .as_str()
                .filter(|value| custom_id(value))
                .ok_or_else(|| krabb_core::Error::Denied("approval.deny is invalid.".into()))?
                .into(),
            always: match params["always"].as_str() {
                Some(value) if custom_id(value) => Some(value.into()),

                Some(_) => {
                    return Err(krabb_core::Error::Denied("approval.always is invalid.".into()));
                }

                None => None,
            },
        })),

        "callback" => Ok(Some(Operation::Callback {
            id: params["id"]
                .as_str()
                .filter(|value| snowflake(value))
                .ok_or_else(|| krabb_core::Error::Denied("callback.id is invalid.".into()))?
                .into(),
            text: params["text"]
                .as_str()
                .filter(|value| value.len() <= 2_000)
                .unwrap_or_default()
                .into(),
        })),

        "poll" => {
            let wait = params["wait_seconds"].as_u64().or_else(|| params["timeout"].as_u64());

            Ok(Some(Operation::Poll(wait.unwrap_or(25).min(25))))
        }

        "ack" => Ok(Some(Operation::Ack(
            params["sequence"]
                .as_u64()
                .ok_or_else(|| krabb_core::Error::Denied("ack.sequence is required.".into()))?,
        ))),
        "media" => Ok(Some(Operation::Media(
            params["uri"]
                .as_str()
                .ok_or_else(|| krabb_core::Error::Denied("media.uri is required.".into()))?
                .into(),
        ))),
        _ => Ok(None),
    }
}

pub(super) fn parse_content(value: &serde_json::Value) -> krabb_core::Result<Vec<Content>> {
    let Some(items) = value.as_array() else {
        return Ok(Vec::new());
    };

    if items.len() > 8 {
        return Err(krabb_core::Error::Denied("send.content has too many items.".into()));
    }

    items
        .iter()
        .cloned()
        .map(|value| {
            serde_json::from_value(value).map_err(|_| {
                krabb_core::Error::Denied("send.content contains an invalid item.".into())
            })
        })
        .collect()
}
