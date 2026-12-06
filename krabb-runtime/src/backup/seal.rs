//! Seals credentials under a passphrase, so a backup can carry them to a machine whose keyring
//! never held their key.

use base64::{Engine, engine::general_purpose::STANDARD};
use ring::{aead, pbkdf2};
use serde::{Deserialize, Serialize};

use super::Error;

const FORMAT: &str = "krabb.backup.secrets.v1";

/// PBKDF2-HMAC-SHA256 rounds, the OWASP 2023 floor for this function.
const ROUNDS: u32 = 600_000;

const SALT: usize = 16;
const NONCE: usize = 12;

/// Credentials sealed with a key derived from a passphrase.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Sealed {
    format: String,
    rounds: u32,
    salt: String,
    nonce: String,
    ciphertext: String,
}

/// Seals VALUES, the credentials as name and value, under PASSPHRASE.
pub(crate) fn seal(
    values: &crate::credentials::Secrets,
    passphrase: &str,
) -> Result<Sealed, Error> {
    let random = ring::rand::SystemRandom::new();

    let salt: [u8; SALT] =
        ring::rand::generate(&random).map_err(|_| "Could not create a random salt.")?.expose();

    let nonce: [u8; NONCE] =
        ring::rand::generate(&random).map_err(|_| "Could not create a random nonce.")?.expose();

    let key = key(passphrase, &salt, ROUNDS)?;
    let mut sealed = serde_json::to_vec(values)?;

    key.seal_in_place_append_tag(
        aead::Nonce::assume_unique_for_key(nonce),
        aead::Aad::from(FORMAT.as_bytes()),
        &mut sealed,
    )
    .map_err(|_| "Could not seal the credentials.")?;

    Ok(Sealed {
        format: FORMAT.into(),
        rounds: ROUNDS,
        salt: STANDARD.encode(salt),
        nonce: STANDARD.encode(nonce),
        ciphertext: STANDARD.encode(sealed),
    })
}

/// The credentials SEALED holds, when PASSPHRASE is the one they were sealed with.
pub(crate) fn open(
    sealed: &Sealed,
    passphrase: &str,
) -> Result<crate::credentials::Secrets, Error> {
    if sealed.format != FORMAT || !(ROUNDS..=10 * ROUNDS).contains(&sealed.rounds) {
        return Err("The backup's credentials use a format this Krabb cannot read.".into());
    }

    let decode =
        |value: &str| STANDARD.decode(value).map_err(|_| "The backup's credentials are damaged.");

    let salt = decode(&sealed.salt)?;

    if salt.len() != SALT {
        return Err("The backup's credentials are damaged.".into());
    }

    let nonce: [u8; NONCE] =
        decode(&sealed.nonce)?.try_into().map_err(|_| "The backup's credentials are damaged.")?;

    let mut ciphertext = decode(&sealed.ciphertext)?;
    let key = key(passphrase, &salt, sealed.rounds)?;

    let plaintext = key
        .open_in_place(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::from(FORMAT.as_bytes()),
            &mut ciphertext,
        )
        .map_err(|_| "The passphrase is wrong, or the backup's credentials are damaged.")?;

    Ok(serde_json::from_slice(plaintext).map_err(|_| "The backup's credentials are damaged.")?)
}

fn key(passphrase: &str, salt: &[u8], rounds: u32) -> Result<aead::LessSafeKey, Error> {
    let rounds =
        std::num::NonZeroU32::new(rounds).ok_or("The backup's credentials are damaged.")?;
    let mut bytes = [0; 32];

    pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256, rounds, salt, passphrase.as_bytes(), &mut bytes);

    let key = aead::UnboundKey::new(&aead::AES_256_GCM, &bytes)
        .map_err(|_| "Could not prepare the credential key.")?;

    Ok(aead::LessSafeKey::new(key))
}
