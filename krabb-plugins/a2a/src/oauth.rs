//! OAuth 2.0 client credentials for remote A2A agents.
//!
//! The client secret goes only to the configured token URL, never to the agent, and the
//! access token is kept in memory until shortly before it expires.

use super::*;

use std::{
    collections::BTreeMap,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

/// Renews a token this long before the server says it expires, so a request never races it.
const MARGIN: Duration = Duration::from_secs(60);

/// How long a grant may take, kept short because requests for this configuration wait on it.
const GRANT_TIMEOUT: Duration = Duration::from_secs(30);

/// How long a token without `expires_in` is kept.
const FALLBACK: Duration = Duration::from_secs(300);

/// The longest access token kept, which also bounds what a token server can make Krabb hold.
const TOKEN_LIMIT: usize = 8 * 1024;

/// The longest a token is kept, whatever `expires_in` says, which also keeps the renewal time
/// representable.
const LIFETIME_LIMIT: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct OAuth {
    pub(crate) token_url: String,
    pub(crate) client_id: String,
    pub(crate) client_secret: String,
    pub(crate) scope: Option<String>,
}

/// Shows the settings without the secret, so a logged configuration never leaks it.
impl std::fmt::Debug for OAuth {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OAuth")
            .field("token_url", &self.token_url)
            .field("client_id", &self.client_id)
            .field("scope", &self.scope)
            .finish_non_exhaustive()
    }
}

struct Cached {
    token: String,
    renew: Instant,
}

/// The secret is part of the key, so a rotated secret never reuses the old one's token.
type Key = (String, String, String, Option<String>);

type Slot = Arc<tokio::sync::Mutex<Option<Cached>>>;

/// One slot per configuration, so a slow token server holds up only its own requests.
fn slot(key: Key) -> Slot {
    static SLOTS: OnceLock<std::sync::Mutex<BTreeMap<Key, Slot>>> = OnceLock::new();

    let mut slots = SLOTS
        .get_or_init(|| std::sync::Mutex::new(BTreeMap::new()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    Arc::clone(slots.entry(key).or_default())
}

impl OAuth {
    fn key(&self) -> Key {
        (
            self.token_url.clone(),
            self.client_id.clone(),
            self.client_secret.clone(),
            self.scope.clone(),
        )
    }

    /// A valid access token, from memory or a new client credentials grant.
    pub(crate) async fn token(&self, client: &reqwest::Client) -> krabb_core::Result<String> {
        let slot = slot(self.key());

        // Holding the slot while fetching keeps concurrent requests to one grant.
        let mut cached = slot.lock().await;

        if let Some(entry) = cached.as_ref()
            && Instant::now() < entry.renew
        {
            return Ok(entry.token.clone());
        }

        let (token, lifetime) = self.grant(client).await?;

        // A short-lived token is still kept for half its life rather than asked for each time.
        let renew = Instant::now() + lifetime.saturating_sub(MARGIN.min(lifetime / 2));

        *cached = Some(Cached { token: token.clone(), renew });

        Ok(token)
    }

    /// Drops TOKEN after the agent rejected it, so the next request asks again. A newer token
    /// another request already fetched stays.
    pub(crate) async fn forget(&self, token: &str) {
        let slot = slot(self.key());
        let mut cached = slot.lock().await;

        if cached.as_ref().is_some_and(|entry| entry.token == token) {
            *cached = None;
        }
    }

    async fn grant(&self, client: &reqwest::Client) -> krabb_core::Result<(String, Duration)> {
        let url = validate_url(&self.token_url)?;

        let mut body = String::from("grant_type=client_credentials");

        if let Some(scope) = self.scope.as_deref().filter(|scope| !scope.trim().is_empty()) {
            body.push_str("&scope=");
            body.push_str(&encode(scope));
        }

        let response = client
            .post(url)
            .timeout(GRANT_TIMEOUT)
            .basic_auth(encode(&self.client_id), Some(encode(&self.client_secret)))
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("Accept", "application/json")
            .body(body)
            .send()
            .await
            .map_err(|error| {
                krabb_core::Error::Denied(format!(
                    "The A2A token request failed: {error}.\nCheck the OAuth token URL."
                ))
            })?;

        let status = response.status();
        let value = read_body(response, "A2A token response").await?;

        if !status.is_success() {
            // The server's error code names the problem without echoing anything secret.
            let code = value["error"].as_str().filter(|code| code.len() <= 64).unwrap_or("none");

            return Err(krabb_core::Error::Denied(format!(
                "The A2A token server refused the client credentials with {status} (error \
                 {code}).\nCheck the client ID, secret, and scope."
            )));
        }

        parse(&value)
    }
}

fn parse(value: &Value) -> krabb_core::Result<(String, Duration)> {
    let token = value["access_token"]
        .as_str()
        .filter(|token| !token.trim().is_empty() && token.len() <= TOKEN_LIMIT)
        .ok_or_else(|| {
            krabb_core::Error::Protocol(
                "The A2A token response had no usable access token.\nCheck the OAuth token URL."
                    .into(),
            )
        })?;

    let bearer =
        value["token_type"].as_str().is_some_and(|kind| kind.eq_ignore_ascii_case("bearer"));

    if !bearer {
        return Err(krabb_core::Error::Protocol(
            "The A2A token server returned a token that is not a bearer token.\nUse a token \
             server that issues bearer tokens."
                .into(),
        ));
    }

    // Some servers send `expires_in` as a string. One that is present but unusable, such as
    // a negative number, counts as expired, so that token is used once and not kept.
    let expiry = &value["expires_in"];

    let seconds = if expiry.is_null() {
        None
    } else {
        Some(
            expiry
                .as_u64()
                .or_else(|| expiry.as_str().and_then(|text| text.trim().parse().ok()))
                .unwrap_or(0),
        )
    };

    let lifetime = seconds.map_or(FALLBACK, Duration::from_secs).min(LIFETIME_LIMIT);

    Ok((token.to_owned(), lifetime))
}

/// Form encoding, as OAuth asks for the body and for client credentials in Basic auth.
fn encode(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());

    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                encoded.push(byte as char);
            }

            b' ' => encoded.push('+'),
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }

    encoded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn form_encoding_keeps_unreserved_characters_and_escapes_the_rest() {
        assert_eq!(encode("read write"), "read+write");
        assert_eq!(encode("a:b/c&d=é"), "a%3Ab%2Fc%26d%3D%C3%A9");
        assert_eq!(encode("Az09-._~"), "Az09-._~");
    }

    #[test]
    fn only_a_bounded_bearer_token_is_accepted() {
        let parsed = parse(&json!({"access_token":"abc","token_type":"Bearer","expires_in":120}));

        assert_eq!(parsed.unwrap(), ("abc".to_owned(), Duration::from_secs(120)));

        let lasting = parse(&json!({"access_token":"abc","token_type":"bearer"})).unwrap();

        assert_eq!(lasting.1, FALLBACK);

        let forever =
            parse(&json!({"access_token":"abc","token_type":"Bearer","expires_in":u64::MAX}));

        assert_eq!(forever.unwrap().1, LIFETIME_LIMIT);

        let text = parse(&json!({"access_token":"abc","token_type":"Bearer","expires_in":"90"}));

        assert_eq!(text.unwrap().1, Duration::from_secs(90));

        let negative = parse(&json!({"access_token":"abc","token_type":"Bearer","expires_in":-5}));

        assert_eq!(negative.unwrap().1, Duration::ZERO);

        for value in [
            json!({"access_token":"abc","token_type":"mac"}),
            json!({"token_type":"Bearer"}),
            json!({"access_token":"  ","token_type":"Bearer"}),
            json!({"access_token":"x".repeat(TOKEN_LIMIT + 1),"token_type":"Bearer"}),
        ] {
            assert!(parse(&value).is_err(), "{value}");
        }
    }

    #[test]
    fn the_secret_never_shows_in_debug_output() {
        let oauth = OAuth {
            token_url: "https://auth.example/token".into(),
            client_id: "krabb".into(),
            client_secret: "s3cret".into(),
            scope: None,
        };

        let shown = format!("{oauth:?}");

        assert!(shown.contains("krabb") && !shown.contains("s3cret"));
    }
}
