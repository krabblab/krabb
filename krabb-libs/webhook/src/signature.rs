//! HMAC-SHA256 request signatures, in the encodings providers use.

use base64::Engine;
use ring::hmac;

/// Checks a hex signature such as Meta's `X-Hub-Signature-256: sha256=<hex>`, where PREFIX is
/// what comes before the digest.
pub fn hex_sha256(
    body: &[u8],
    signature: Option<&str>,
    prefix: &str,
    secret: &str,
) -> Result<(), String> {
    let signature = signature.ok_or("Webhook signature is missing.")?;
    let encoded = signature.strip_prefix(prefix).ok_or("Webhook signature is invalid.")?;
    let expected = hex(digest(body, secret).as_ref());

    if !constant_time(expected.as_bytes(), encoded.as_bytes()) {
        return Err("Webhook signature is invalid.".into());
    }

    Ok(())
}

/// Checks a base64 signature such as LINE's `X-Line-Signature`.
pub fn base64_sha256(body: &[u8], signature: Option<&str>, secret: &str) -> Result<(), String> {
    let signature = signature.ok_or("Webhook signature is missing.")?;
    let expected = base64::engine::general_purpose::STANDARD.encode(digest(body, secret));

    if !constant_time(expected.as_bytes(), signature.trim().as_bytes()) {
        return Err("Webhook signature is invalid.".into());
    }

    Ok(())
}

/// Compares in time that depends only on the lengths, so a forger learns nothing from timing.
pub fn constant_time(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }

    left.iter().zip(right).fold(0_u8, |value, (left, right)| value | (left ^ right)) == 0
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn digest(body: &[u8], secret: &str) -> hmac::Tag {
    hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes()), body)
}
