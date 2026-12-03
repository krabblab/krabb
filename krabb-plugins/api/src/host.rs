//! Calls to Krabb's remote-client methods with the caller's bearer token, which this plugin
//! passes on unread: Krabb decides which client it is and what it may reach.

use super::*;

use crate::http::Fault;

const HOST_TIMEOUT: Duration = Duration::from_secs(30);

/// Krabb's JSON-RPC codes for its remote-client refusals.
const UNAUTHORIZED: i64 = -32001;
const ENDED: i64 = -32002;
const UNGRANTED: i64 = -32003;
const MISSING: i64 = -32004;
const UNPERMITTED: i64 = -32005;
const INVALID: i64 = -32602;

/// Runs OPERATION for the client TOKEN names. ID makes a repeated mutation replay instead of
/// running twice.
pub(crate) async fn operation(
    emitter: &Emitter,
    token: &str,
    operation: &str,
    arguments: Value,
    id: Option<&str>,
) -> Result<Value, Fault> {
    let mut params = json!({"token": token, "operation": operation, "arguments": arguments});

    if let Some(id) = id {
        params["id"] = json!(id);
    }

    call(emitter, "host/remote.call", params).await
}

/// Proves TOKEN before any other work, so a wrong one is refused whatever it asks.
pub(crate) async fn authenticate(emitter: &Emitter, token: &str) -> Result<(), Fault> {
    call(emitter, "host/remote.catalog", json!({"token": token})).await.map(|_| ())
}

async fn call(emitter: &Emitter, method: &str, params: Value) -> Result<Value, Fault> {
    let response = tokio::time::timeout(HOST_TIMEOUT, emitter.call(method, params))
        .await
        .map_err(|_| Fault::new(504, "Krabb took too long to answer."))?
        .map_err(|error| Fault::new(503, format!("Krabb could not answer: {error}.")))?;

    match response.error {
        Some(error) => Err(Fault::new(status(error.code), error.message)),
        None => Ok(response.result.unwrap_or(Value::Null)),
    }
}

fn status(code: i64) -> u16 {
    match code {
        UNAUTHORIZED => 401,
        UNGRANTED | UNPERMITTED => 403,
        MISSING => 404,
        ENDED => 409,
        INVALID => 400,
        _ => 502,
    }
}

/// A request ID no earlier request from this server used, for callers that send none.
pub(crate) fn unique() -> String {
    static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or_default();

    let count = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);

    format!("api-{now}-{}-{count}", std::process::id())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_each_krabb_refusal_to_an_http_status() {
        assert_eq!(status(UNAUTHORIZED), 401);
        assert_eq!(status(UNGRANTED), 403);
        assert_eq!(status(UNPERMITTED), 403);
        assert_eq!(status(MISSING), 404);
        assert_eq!(status(ENDED), 409);
        assert_eq!(status(INVALID), 400);
        assert_eq!(status(-32000), 502);
    }

    #[test]
    fn request_ids_never_repeat() {
        assert_ne!(unique(), unique());
    }
}
