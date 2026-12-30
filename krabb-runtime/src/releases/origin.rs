//! Refuses a release that Krabb's own release workflow did not build, before anything of it runs.

use krabb_proof::{Keys, MAX_BYTES, Refusal, Signer};

use super::{Error, PAGE, SUMS, local};
use crate::provenance::{self, Doubt};
use crate::upgrade::ISSUES;

/// Lets our own tests install a release that nobody signed, and only from a folder.
const UNVERIFIED: &str = "KRABB_UNVERIFIED";

/// The releases from before there were proofs, with the checksum of the list of their files.
const FIRST: [(&str, &str); 7] = [
    ("0.1.0", "65b06fd566b5e69adf0c1e47fdb8f9a97be39458ad33854e79ae9314a59847ec"),
    ("0.1.1", "7638ca1b1fb5d9bbfeaa0b30dcfeacf4cf84fcca5ef9b7477cc7efcf3efc136b"),
    ("0.1.2", "ee62ebb9cc8f09ac5173e5b185953d34beb1b5650c6df6fbc88b56a38d18e327"),
    ("0.1.3", "ddb1f5350e9bca579d6c5efdd1db226313d653f788ac10f38bb6e3c8e27698d2"),
    ("0.1.4", "8f3f0fd092edeee4863e12a2a422793677bdf468a1fb1aa7e898b7afa63d6e29"),
    ("0.1.5", "545e44d65403d8c28545f2529c4bebee8386a91034d7db0e7c0aba9dcaf9b3bf"),
    ("0.1.6", "65d9667edea3cbc01484bef4b3de2909ef777a67ca666ca7ef051b83700f73d5"),
];

/// Checks FILES of release VERSION at BASE, each with its checksum from the list SUMS.
///
/// # Errors
///
/// Fails unless Krabb's release workflow built every one of them.
pub(super) fn check(
    version: &str,
    base: &str,
    sums: &str,
    files: &[(String, String)],
) -> Result<(), Error> {
    if local(base).is_some() && is_unverified() {
        tracing::warn!(version, base, "Used a release without checking who built it.");

        return Ok(());
    }

    check_with(version, base, sums, files, Keys::embedded, provenance::newest)
}

/// Checks FILES with the keys that KNOWN has, or with the NEWEST ones when the proof names a key
/// that is not among them.
fn check_with(
    version: &str,
    base: &str,
    sums: &str,
    files: &[(String, String)],
    known: impl FnOnce() -> Result<Keys, Refusal>,
    newest: impl FnOnce() -> Result<Keys, String>,
) -> Result<(), Error> {
    if let Some((_, known)) = FIRST.iter().find(|(first, _)| *first == version) {
        return if crate::digest::sha256(sums) == *known {
            Ok(())
        } else {
            Err(foreign(version, &format!("{SUMS} is not the one that was published")))
        };
    }

    let proof = fetch(version, base)?.ok_or_else(|| {
        format!(
            "Krabb {version} has no proof of origin.\nSee which releases there are at {PAGE}, and \
             report it at {ISSUES}."
        )
    })?;

    verify(version, &proof, files, known, newest)
}

/// Unit tests make their own releases.
fn is_unverified() -> bool {
    cfg!(test) || std::env::var(UNVERIFIED).is_ok_and(|value| value == "1")
}

/// The proof of a release, or none when it has none.
fn fetch(version: &str, base: &str) -> Result<Option<Vec<u8>>, Error> {
    let name = format!("krabb-v{version}.sigstore.json");
    let limit = MAX_BYTES as u64;

    let found = match local(base) {
        Some(folder) => {
            let path = folder.join(&name);

            if path.symlink_metadata().is_err() {
                return Ok(None);
            }

            crate::read_bounded(&path, limit).map(Some).map_err(Error::from)
        }

        None => crate::archive::download_optional(&format!("{base}/{name}"), limit, &[404]),
    };

    found.map_err(|error| {
        format!(
            "The proof of origin of Krabb {version} is unavailable: {}",
            crate::sentence(error.to_string())
        )
        .into()
    })
}

fn verify(
    version: &str,
    proof: &[u8],
    files: &[(String, String)],
    known: impl FnOnce() -> Result<Keys, Refusal>,
    newest: impl FnOnce() -> Result<Keys, String>,
) -> Result<(), Error> {
    let files: Vec<_> = files.iter().map(|(name, sum)| (name.as_str(), sum.as_str())).collect();

    let refusal = match provenance::check_with(proof, &Signer::RELEASE, &files, known, newest) {
        Ok(()) => return Ok(()),
        Err(Doubt::Refused(refusal)) => refusal,

        Err(Doubt::Offline(why)) => {
            return Err(format!(
                "The proof of origin of Krabb {version} needs newer keys, and they are \
                 unavailable: {}",
                crate::sentence(why)
            )
            .into());
        }
    };

    Err(match refusal {
        Refusal::Clock { signed, now } => format!(
            "The clock of this computer says {}, but Krabb {version} was signed on {}.\nSet the \
             clock, then try again.",
            now.strftime("%Y-%m-%d %H:%M UTC"),
            signed.strftime("%Y-%m-%d %H:%M UTC"),
        )
        .into(),

        // Sigstore and GitHub change how they sign over the years, which is nobody's attack. A forged
        // proof can look like this, too, and gets no further.
        other @ (Refusal::Unreadable(_) | Refusal::UnknownKey(_)) => {
            too_old(version, &other.to_string())
        }

        other => foreign(version, &other.to_string()),
    })
}

/// The installer at krabb.sh installs only releases whose proof was checked before, so whoever forged
/// this one gains nothing by sending people there.
fn too_old(version: &str, why: &str) -> Error {
    format!(
        "This Krabb cannot check the proof of origin of Krabb {version}: {}\n{}",
        crate::sentence(why.to_owned()),
        crate::channel::reinstall(&[("KRABB_VERSION", version)])
    )
    .into()
}

fn foreign(version: &str, why: &str) -> Error {
    format!(
        "Krabb {version} was not built by Krabb's release workflow: {}\nDo not use its files, and \
         report it at {ISSUES}.",
        crate::sentence(why.to_owned())
    )
    .into()
}

#[cfg(test)]
mod tests;
