//! Reads one HTTP/1.1 request within header, body, and time limits.

use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt};

/// How much a request may hold, and how long it may take to arrive.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub header: usize,
    pub body: usize,
    pub time: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self { header: 16 * 1024, body: krabb_core::jsonl::MAX / 2, time: Duration::from_secs(10) }
    }
}

/// Why a request was refused: invalid, so the provider should not retry it, or retryable,
/// such as a full inbox.
#[derive(Debug, PartialEq, Eq)]
pub enum Rejection {
    Invalid(String),
    Retryable(String),
}

impl Rejection {
    pub fn reply(self) -> crate::Answer {
        match self {
            Self::Invalid(reason) => (400, reason),
            Self::Retryable(reason) => (503, reason),
        }
    }

    pub fn reason(&self) -> &str {
        match self {
            Self::Invalid(reason) | Self::Retryable(reason) => reason,
        }
    }
}

impl From<&str> for Rejection {
    fn from(reason: &str) -> Self {
        Self::Invalid(reason.into())
    }
}

impl From<String> for Rejection {
    fn from(reason: String) -> Self {
        Self::Invalid(reason)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Request {
    pub method: String,
    /// The request target, such as `/hook?hub.mode=subscribe`.
    pub target: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(header, _)| header.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// The decoded query pairs of the target.
    pub fn query(&self) -> Vec<(String, String)> {
        let Some((_, query)) = self.target.split_once('?') else {
            return Vec::new();
        };

        query
            .split('&')
            .filter(|pair| !pair.is_empty())
            .map(|pair| {
                let (key, value) = pair.split_once('=').unwrap_or((pair, ""));

                (decoded(key), decoded(value))
            })
            .collect()
    }
}

/// Reads one request from STREAM within LIMITS.
pub async fn read(
    stream: &mut (impl AsyncRead + Unpin),
    limits: Limits,
) -> Result<Request, Rejection> {
    tokio::time::timeout(limits.time, unbounded(stream, limits))
        .await
        .map_err(|_| Rejection::from("Webhook request timed out."))?
}

async fn unbounded(
    stream: &mut (impl AsyncRead + Unpin),
    limits: Limits,
) -> Result<Request, Rejection> {
    let mut bytes = Vec::new();

    let mut buffer = [0_u8; 4096];

    let header_end = loop {
        let count = stream.read(&mut buffer).await.map_err(|error| error.to_string())?;

        if count == 0 {
            return Err("Webhook request was incomplete.".into());
        }

        bytes.extend_from_slice(&buffer[..count]);

        if let Some(position) = bytes.windows(4).position(|value| value == b"\r\n\r\n") {
            let end = position + 4;

            if end > limits.header {
                return Err("Webhook headers were too large.".into());
            }

            break end;
        }

        if bytes.len() > limits.header {
            return Err("Webhook headers were too large.".into());
        }
    };

    let header =
        std::str::from_utf8(&bytes[..header_end]).map_err(|_| "Webhook headers were invalid.")?;

    let mut lines = header.split("\r\n");
    let line = lines.next().ok_or("Webhook request was invalid.")?;
    let mut parts = line.split_whitespace();
    let method = parts.next().ok_or("Webhook request was invalid.")?.to_owned();
    let target = parts.next().ok_or("Webhook path was invalid.")?.to_owned();

    let headers = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_owned(), value.trim().to_owned()))
        .collect::<Vec<_>>();

    let length = match headers.iter().find(|(name, _)| name.eq_ignore_ascii_case("Content-Length"))
    {
        Some((_, value)) => value.parse::<usize>().map_err(|_| "Webhook length was invalid.")?,
        None => 0,
    };

    let request_end = header_end.checked_add(length).ok_or("Webhook request was too large.")?;

    if request_end > limits.body {
        return Err("Webhook request was too large.".into());
    }

    while bytes.len() < request_end {
        let wanted = (request_end - bytes.len()).min(buffer.len());
        let count = stream.read(&mut buffer[..wanted]).await.map_err(|error| error.to_string())?;

        if count == 0 {
            return Err("Webhook body was incomplete.".into());
        }

        bytes.extend_from_slice(&buffer[..count]);
    }

    let body = bytes[header_end..request_end].to_vec();

    Ok(Request { method, target, headers, body })
}

/// TEXT with `+` and percent escapes decoded, as form-encoded query values are.
fn decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;

    while index < bytes.len() {
        let escaped = bytes.get(index + 1..index + 3).and_then(|hex| {
            std::str::from_utf8(hex).ok().and_then(|hex| u8::from_str_radix(hex, 16).ok())
        });

        match (bytes[index], escaped) {
            (b'%', Some(byte)) => {
                output.push(byte);
                index += 3;
            }

            (b'+', _) => {
                output.push(b' ');
                index += 1;
            }

            (byte, _) => {
                output.push(byte);
                index += 1;
            }
        }
    }

    String::from_utf8_lossy(&output).into_owned()
}
