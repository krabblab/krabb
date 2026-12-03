//! One HTTP/1.1 exchange per connection: a bounded request in, a JSON reply or an event stream
//! out, then the connection closes.

use super::*;

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

const HEADER_LIMIT: usize = 16 * 1024;

/// How long a closing connection reads what the client still sends.
const LINGER: Duration = Duration::from_millis(250);

/// Large enough for a long chat history in the OpenAI shape; Krabb keeps only its last message.
const BODY_LIMIT: usize = 512 * 1024;

pub(crate) struct Incoming {
    pub method: String,
    pub path: String,
    pub token: Option<String>,
    pub origin: Option<String>,
    pub idempotency: Option<String>,
    pub conversation: Option<String>,
    pub body: Vec<u8>,
}

impl Incoming {
    /// The body as JSON; an empty body reads as an empty object.
    pub fn json(&self) -> Result<Value, Fault> {
        if self.body.is_empty() {
            return Ok(json!({}));
        }

        serde_json::from_slice(&self.body).map_err(|_| Fault::new(400, "The body is not JSON."))
    }

    /// The path's segments after the leading slash, without a query.
    pub fn segments(&self) -> Vec<&str> {
        let path = self.path.split('?').next().unwrap_or_default();

        path.trim_matches('/').split('/').filter(|segment| !segment.is_empty()).collect()
    }
}

/// A request this server refuses, with its status and a reason for the caller.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Fault {
    pub status: u16,
    pub message: String,
}

impl Fault {
    pub fn new(status: u16, message: impl Into<String>) -> Self {
        Self { status, message: message.into() }
    }

    /// The error body every route answers with, in the shape OpenAI clients read.
    pub fn body(&self) -> Value {
        json!({"error": {"message": self.message, "type": kind(self.status), "code": self.status}})
    }
}

fn kind(status: u16) -> &'static str {
    match status {
        401 => "authentication_error",
        403 => "permission_error",
        404 => "not_found_error",
        409 => "conflict_error",
        429 => "rate_limit_error",
        400..=499 => "invalid_request_error",
        _ => "api_error",
    }
}

pub(crate) async fn read(stream: &mut TcpStream) -> Result<Incoming, Fault> {
    let mut bytes = Vec::with_capacity(1024);
    let mut buffer = [0_u8; 4096];

    let header_end = loop {
        let count = stream.read(&mut buffer).await.map_err(|_| ended())?;

        if count == 0 {
            return Err(ended());
        }

        bytes.extend_from_slice(&buffer[..count]);

        if let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            break end + 4;
        }

        if bytes.len() > HEADER_LIMIT {
            return Err(Fault::new(431, "The request headers are too large."));
        }
    };

    let header = String::from_utf8_lossy(&bytes[..header_end]).into_owned();
    let mut lines = header.lines();
    let mut first = lines.next().unwrap_or_default().split_whitespace();

    let mut incoming = Incoming {
        method: first.next().unwrap_or_default().to_owned(),
        path: first.next().unwrap_or_default().to_owned(),
        token: None,
        origin: None,
        idempotency: None,
        conversation: None,
        body: Vec::new(),
    };

    let mut length = None;

    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };

        let name = name.trim().to_ascii_lowercase();
        let value = value.trim();

        match name.as_str() {
            // Two lengths could make a proxy and this server read different bodies.
            "content-length" if length.is_some() => {
                return Err(Fault::new(400, "Send one Content-Length."));
            }

            "content-length" => {
                let parsed = value
                    .parse::<usize>()
                    .map_err(|_| Fault::new(400, "The Content-Length is not a number."))?;

                length = Some(parsed);
            }

            "transfer-encoding" => {
                return Err(Fault::new(411, "Send the body with a Content-Length."));
            }

            "authorization" => incoming.token = bearer(value),
            "origin" => incoming.origin = Some(value.to_owned()),
            "idempotency-key" => incoming.idempotency = Some(value.to_owned()),
            "x-krabb-conversation" => incoming.conversation = Some(value.to_owned()),

            _ => {}
        }
    }

    let length = length.unwrap_or_default();

    if length > BODY_LIMIT {
        return Err(Fault::new(413, format!("Keep the body within {BODY_LIMIT} bytes.")));
    }

    let mut body = bytes[header_end..].to_vec();

    while body.len() < length {
        let count = stream.read(&mut buffer).await.map_err(|_| ended())?;

        if count == 0 {
            return Err(ended());
        }

        body.extend_from_slice(&buffer[..count]);
    }

    body.truncate(length);
    incoming.body = body;

    Ok(incoming)
}

fn ended() -> Fault {
    Fault::new(400, "The request ended early.")
}

/// The token of an `Authorization: Bearer <token>` header; the scheme's case does not matter.
fn bearer(value: &str) -> Option<String> {
    let (scheme, token) = value.split_once(' ')?;
    let token = token.trim();

    (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty()).then(|| token.to_owned())
}

pub(crate) async fn reply(
    stream: &mut TcpStream,
    status: u16,
    body: &Value,
) -> std::io::Result<()> {
    let body = body.to_string();

    let extra = match status {
        401 => "WWW-Authenticate: Bearer\r\n",
        429 => "Retry-After: 60\r\n",
        _ => "",
    };

    let response = format!(
        "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\n\
         Connection: close\r\n\r\n{body}",
        reason(status),
        body.len()
    );

    stream.write_all(response.as_bytes()).await?;
    close(stream).await
}

/// Closes after a reply. Unread request bytes would make the system reset the connection and
/// lose the reply, as when a request is refused before it is read, so they are read and dropped
/// for a moment first.
async fn close(stream: &mut TcpStream) -> std::io::Result<()> {
    stream.shutdown().await?;

    let mut buffer = [0_u8; 4096];
    let until = tokio::time::Instant::now() + LINGER;

    while let Ok(Ok(count)) = tokio::time::timeout_at(until, stream.read(&mut buffer)).await {
        if count == 0 {
            break;
        }
    }

    Ok(())
}

/// Refuses a connection that is never read, without lingering, so a flood of them cannot slow
/// the loop that accepts connections.
pub(crate) async fn refuse(stream: &mut TcpStream, fault: &Fault) -> std::io::Result<()> {
    let body = fault.body().to_string();

    let response = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: \
         close\r\n\r\n{body}",
        fault.status,
        reason(fault.status),
        body.len()
    );

    stream.write_all(response.as_bytes()).await?;
    stream.shutdown().await
}

pub(crate) async fn fault(stream: &mut TcpStream, fault: &Fault) -> std::io::Result<()> {
    reply(stream, fault.status, &fault.body()).await
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        411 => "Length Required",
        413 => "Content Too Large",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        502 => "Bad Gateway",
        504 => "Gateway Timeout",
        _ => "Service Unavailable",
    }
}

/// Server-sent events on one connection. The stream has no length, so it ends when the
/// connection closes.
pub(crate) struct Events<'a> {
    stream: &'a mut TcpStream,
}

impl<'a> Events<'a> {
    pub async fn start(stream: &'a mut TcpStream) -> std::io::Result<Self> {
        let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\
                    \r\nConnection: close\r\n\r\n";

        stream.write_all(head.as_bytes()).await?;

        Ok(Self { stream })
    }

    /// One event; NAME is omitted for the unnamed events OpenAI clients read.
    pub async fn send(&mut self, name: Option<&str>, data: &str) -> std::io::Result<()> {
        let mut event = String::new();

        if let Some(name) = name {
            event.push_str(&format!("event: {name}\n"));
        }

        event.push_str(&format!("data: {data}\n\n"));

        self.stream.write_all(event.as_bytes()).await?;
        self.stream.flush().await
    }

    /// A comment line that keeps proxies and clients from closing an idle stream.
    pub async fn wait(&mut self) -> std::io::Result<()> {
        self.stream.write_all(b": waiting\n\n").await?;
        self.stream.flush().await
    }

    pub async fn finish(self) -> std::io::Result<()> {
        self.stream.shutdown().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_only_a_bearer_token() {
        assert_eq!(bearer("Bearer abc").as_deref(), Some("abc"));
        assert_eq!(bearer("bearer  abc ").as_deref(), Some("abc"));

        assert_eq!(bearer("Basic abc"), None);
        assert_eq!(bearer("Bearer "), None);
    }

    #[test]
    fn faults_answer_in_the_shape_openai_clients_read() {
        let body = Fault::new(429, "Slow down.").body();

        assert_eq!(body["error"]["message"], "Slow down.");
        assert_eq!(body["error"]["type"], "rate_limit_error");
        assert_eq!(Fault::new(502, "x").body()["error"]["type"], "api_error");
    }

    #[test]
    fn splits_the_path_without_its_query() {
        let incoming = Incoming {
            method: "GET".into(),
            path: "/v1/tasks/task-1/?verbose=1".into(),
            token: None,
            origin: None,
            idempotency: None,
            conversation: None,
            body: Vec::new(),
        };

        assert_eq!(incoming.segments(), ["v1", "tasks", "task-1"]);
        assert_eq!(incoming.json().unwrap(), json!({}));
    }
}
