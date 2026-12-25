//! Tells whether one of Krabb's own workflows made a file, from the signed proof beside it.

use krabb_proof::{Keys, Proof, Refusal, Signer, Source};

use crate::archive::download_optional;

/// Where Sigstore publishes its newest keys.
const KEYS: &str = "https://tuf-repo-cdn.sigstore.dev";

/// Why the files do not count.
pub(crate) enum Doubt {
    Refused(Refusal),
    /// The proof needs newer keys, which could not be fetched.
    Offline(String),
}

/// Checks FILES, each with its SHA-256 digest, against one PROOF from SIGNER.
pub(crate) fn check(proof: &[u8], signer: &Signer, files: &[(&str, &str)]) -> Result<(), Doubt> {
    check_with(proof, signer, files, Keys::embedded, newest)
}

/// Checks with the keys that KNOWN has, or with the NEWEST ones when the proof names a key that is
/// not among them.
pub(crate) fn check_with(
    proof: &[u8],
    signer: &Signer,
    files: &[(&str, &str)],
    known: impl FnOnce() -> Result<Keys, Refusal>,
    newest: impl FnOnce() -> Result<Keys, String>,
) -> Result<(), Doubt> {
    let proof = Proof::read(proof).map_err(Doubt::Refused)?;

    let all = |keys: &Keys| {
        files.iter().try_for_each(|(name, sum)| {
            let sum = krabb_proof::digest(sum).ok_or(Refusal::OtherFile)?;

            keys.check(&proof, signer, name, sum)
        })
    };

    match all(&known().map_err(Doubt::Refused)?) {
        Err(Refusal::UnknownKey(_)) => {
            all(&newest().map_err(Doubt::Offline)?).map_err(Doubt::Refused)
        }

        checked => checked.map_err(Doubt::Refused),
    }
}

/// The newest keys that Sigstore publishes.
pub(crate) fn newest() -> Result<Keys, String> {
    Keys::newest(Sigstore)
}

/// Fetches over the same connection as every other download.
struct Sigstore;

impl Source for Sigstore {
    fn get(&self, path: &str, limit: u64) -> Result<Option<Vec<u8>>, String> {
        // A storage server can answer 403 for a file that is not there, and the end of the lists is
        // such a file. Whoever forges one of these answers only gains keys that are still in force.
        download_optional(&format!("{KEYS}/{path}"), limit, &[403, 404])
            .map_err(|error| error.to_string())
    }
}

/// The made-up Sigstore of the library that checks.
#[cfg(test)]
#[path = "../../krabb-libs/proof/tests/authority/mod.rs"]
pub(crate) mod authority;
