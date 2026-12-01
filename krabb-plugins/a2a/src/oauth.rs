//! OAuth 2.0 client credentials for remote A2A agents.
//!
//! The client secret goes only to the configured token URL, never to the agent, and the
//! access token is kept in memory until shortly before it expires.

use super::*;

use std::{
    collections::BTreeMap,
    sync::OnceLock,
    time::{Duration, Instant},
};

/// Renews a token this long before the server says it expires, so a request never races it.
const MARGIN: Duration = Duration::from_secs(60);

/// How long a token without `expires_in` is kept.
const FALLBACK: Duration = Duration::from_secs(300);

/// The longest access token kept, which also bounds what a token server can make Krabb hold.
const TOKEN_LIMIT: usize = 8 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OAuth {
    pub(crate) token_url: String,
    pub(crate) client_id: String,
    pub(crate) client_secret: String,
    pub(crate) scope: Option<String>,
}

struct Cached {
    token: String,
    renew: Instant,
}

type Key = (String, String, Option<String>);

fn cache() -> &'static tokio::sync::Mutex<BTreeMap<Key, Cached>> {
    static CACHE: OnceLock<tokio::sync::Mutex<BTreeMap<Key, Cached>>> = OnceLock::new();

    CACHE.get_or_init(|| tokio::sync::Mutex::new(BTreeMap::new()))
}

impl OAuth {
    fn key(&self) -> Key {
        (self.token_url.clone(), self.client_id.clone(), self.scope.clone())
    }

    /// A valid access token, from memory or a new client credentials grant.
    pub(crate) async fn token(&self, client: &reqwest::Client) -> krabb_core::Result<String> {
        // Holding the lock while fetching keeps concurrent requests to one grant.
        let mut cached = cache().lock().await;

        if let Some(entry) = cached.get(&self.key())
            && Instant::now() < entry.renew
        {
            return Ok(entry.token.clone());
        }

        let (token, lifetime) = self.grant(client).await?;
        let renew = Instant::now() + lifetime.saturating_sub(MARGIN);

        cached.insert(self.key(), Cached { token: token.clone(), renew });

        Ok(token)
    }

    /// Drops the kept token after the agent rejected it, so the next request asks again.
    pub(crate) async fn forget(&self) {
        cache().lock().await.remove(&self.key());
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
            .basic_auth(encode(&self.client_id), Some(encode(&self.client_secret)))
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("Accept", "application/json")
            .body(body)
            .send()
            .await
            .map_err(|error| {
                krabb_core::Error::Denied(format!("The A2A token request failed: {error}."))
            })?;

        let status = response.status();
        let value = read_body(response, "A2A token response").await?;

        if !status.is_success() {
            // The server's error code names the problem without echoing anything secret.
            let code = value["error"].as_str().filter(|code| code.len() <= 64).unwrap_or("none");

            return Err(krabb_core::Error::Denied(format!(
                "The A2A token server refused the client credentials with {status} (error \
                 {code}). Check the client ID, secret, and scope."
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
            krabb_core::Error::Protocol("The A2A token response had no usable access token.".into())
        })?;

    let bearer =
        value["token_type"].as_str().is_some_and(|kind| kind.eq_ignore_ascii_case("bearer"));

    if !bearer {
        return Err(krabb_core::Error::Protocol(
            "The A2A token server returned a token that is not a bearer token.".into(),
        ));
    }

    let lifetime = value["expires_in"].as_u64().map_or(FALLBACK, Duration::from_secs);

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

        for value in [
            json!({"access_token":"abc","token_type":"mac"}),
            json!({"token_type":"Bearer"}),
            json!({"access_token":"  ","token_type":"Bearer"}),
            json!({"access_token":"x".repeat(TOKEN_LIMIT + 1),"token_type":"Bearer"}),
        ] {
            assert!(parse(&value).is_err(), "{value}");
        }
    }
}
