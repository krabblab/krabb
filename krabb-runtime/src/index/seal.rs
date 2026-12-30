//! Accepts the official index only when Krabb's own workflow made it, and never an older one than
//! this Krabb has seen. Its digests decide which plugins run here.

use krabb_proof::{Refusal, Signer};

use super::Error;
use crate::provenance::{self, Doubt};
use crate::upgrade::ISSUES;

/// The name under which the workflow signs the index.
const NAME: &str = "index.json";

/// Checks INDEX with the PROOF that the registry has for it, and that it is not older than the
/// one SEEN before.
pub(super) fn check(index: &[u8], proof: Option<&[u8]>, seen: Option<&[u8]>) -> Result<(), Error> {
    check_with(index, proof, seen, |proof, files| provenance::check(proof, &Signer::INDEX, files))
}

pub(super) fn check_with(
    index: &[u8],
    proof: Option<&[u8]>,
    seen: Option<&[u8]>,
    is_ours: impl FnOnce(&[u8], &[(&str, &str)]) -> Result<(), Doubt>,
) -> Result<(), Error> {
    let proof = proof.ok_or_else(|| {
        format!("The plugin index has no proof of origin, so report it at {ISSUES}.")
    })?;

    is_ours(proof, &[(NAME, &crate::digest::sha256(index))]).map_err(told)?;

    let signed = signed(index).ok_or("The plugin index does not say when it was signed.")?;

    // Somebody can still offer an old index that we signed, and hide a withdrawal with it.
    if let Some(seen) = seen.and_then(self::signed)
        && signed < seen
    {
        return Err("The plugin index is older than the last one, so it was not used.".into());
    }

    Ok(())
}

fn told(doubt: Doubt) -> Error {
    match doubt {
        Doubt::Offline(why) => format!(
            "The proof of origin of the plugin index needs newer keys, and they are unavailable: \
             {}",
            crate::sentence(why)
        ),

        Doubt::Refused(Refusal::Clock { signed, now }) => format!(
            "The clock of this computer says {}, but the plugin index was signed on {}, so set \
             the clock.",
            now.strftime("%Y-%m-%d %H:%M UTC"),
            signed.strftime("%Y-%m-%d %H:%M UTC"),
        ),

        Doubt::Refused(why @ (Refusal::Unreadable(_) | Refusal::UnknownKey(_))) => format!(
            "This Krabb cannot check the proof of origin of the plugin index: {} A newer Krabb \
             may, so run `krabb update`.",
            crate::sentence(why.to_string())
        ),

        Doubt::Refused(why) => format!(
            "The plugin index was not made by Krabb's own workflow: {} Report it at {ISSUES}.",
            crate::sentence(why.to_string())
        ),
    }
    .into()
}

/// When the index was signed, in seconds since 1970.
fn signed(index: &[u8]) -> Option<u64> {
    serde_json::from_slice::<serde_json::Value>(index).ok()?["signed"].as_u64()
}

#[cfg(test)]
mod tests;
