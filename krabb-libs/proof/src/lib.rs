//! Decides whether a file was built by Krabb's own release workflow, from the proof beside it.
//!
//! The proof is a Sigstore bundle: GitHub vouches for the run that built the file in a
//! certificate that lives for minutes, and a public log says when it was used. Everything here
//! works offline. Whoever calls this downloads the proof, and new keys when these are too old.

mod newer;
mod provider;

use std::fmt;

use jiff::Timestamp;
use sigstore_trust_root::{SigstoreInstance, TrustedRoot};
use sigstore_types::bundle::MediaType;
use sigstore_types::{ArtifactDigest, Bundle, Sha256Hash, SignatureContent, Statement};

use sigstore_verify::{
    CertificateError, Error as Cause, IdentityMatcher, TimestampError, TransparencyLogError,
    VerificationPolicy, Verifier,
};

pub use newer::Source;

/// A proof of a whole release has about 15 KB. Reading one can take a hundred times its size.
pub const MAX_BYTES: usize = 256 * 1024;

/// How much of a text from a proof gets into a message.
const MAX_SHOWN: usize = 200;

/// Whoever vouches for the runs of GitHub Actions.
const ISSUER: &str = "https://token.actions.githubusercontent.com";

/// Machines of others can say anything about what they built.
const RUNNER: &str = "github-hosted";

const PREDICATE: &str = "https://slsa.dev/provenance/v1";

/// Who has to have built a file.
///
/// The address alone is not enough, because every repository can call a workflow of ours at
/// `main`. The numbers stay when a repository is renamed, and nobody else can get them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Signer {
    /// The workflow file that signed, with its branch.
    pub workflow: &'static str,
    /// The branch from which the run started.
    pub started_from: &'static str,
    /// The number of the repository of that run.
    pub repository: &'static str,
    /// The number of its owner.
    pub owner: &'static str,
}

impl Signer {
    /// Releases of Krabb and archives of its plugins.
    pub const RELEASE: Self = Self::krabb(
        "https://github.com/krabblab/krabb/.github/workflows/publish.yml@refs/heads/main",
    );

    /// The index of the official plugins.
    pub const INDEX: Self = Self::krabb(
        "https://github.com/krabblab/krabb/.github/workflows/index.yml@refs/heads/main",
    );

    const fn krabb(workflow: &'static str) -> Self {
        Self {
            workflow,
            started_from: "refs/heads/main",
            repository: "1368468117",
            owner: "347915873",
        }
    }
}

/// Why a file is not accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Refusal {
    /// This is no proof that Krabb can read.
    Unreadable(String),
    /// The clock of this computer is before the time in the log of signatures. A proof that only has
    /// the time of a timestamp authority cannot tell this apart, and does not reach here.
    Clock { signed: Timestamp, now: Timestamp },
    /// No key that is known here made it. A newer list of keys can know it. Somebody who changes a
    /// proof can cause this, too, so with the newest list it is no better than a broken one.
    UnknownKey(String),
    /// It names somebody else. Whether that is true was not looked at any more.
    Foreign { what: &'static str, wanted: String, found: Option<String> },
    /// It is not about this file.
    OtherFile,
    /// Somebody changed it.
    Broken(String),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable(why) => write!(f, "the proof cannot be read: {why}"),

            Self::Clock { signed, now } => {
                write!(f, "the proof is from {signed}, and the clock here says {now}")
            }

            Self::UnknownKey(why) => write!(f, "no known key made the proof: {why}"),

            Self::Foreign { what, wanted, found } => {
                let found = found.as_deref().unwrap_or("nothing");

                write!(f, "the proof names another {what}: {found} instead of {wanted}")
            }

            Self::OtherFile => f.write_str("the proof is not about this file"),
            Self::Broken(why) => write!(f, "the proof does not hold: {why}"),
        }
    }
}

impl std::error::Error for Refusal {}

/// A proof as it was downloaded. Nothing in it is true yet.
#[derive(Debug, Clone)]
pub struct Proof {
    bundle: Bundle,
    statement: Statement,
}

impl Proof {
    /// Reads a proof without checking it.
    ///
    /// # Errors
    ///
    /// Fails when it is no Sigstore bundle with a build statement, or too large.
    pub fn read(bytes: &[u8]) -> Result<Self, Refusal> {
        let unreadable = |why: &dyn fmt::Display| Refusal::Unreadable(shown(&why.to_string()));

        if bytes.len() > MAX_BYTES {
            return Err(unreadable(&"it is too large"));
        }

        let bundle: Bundle = serde_json::from_slice(bytes).map_err(|error| unreadable(&error))?;

        // Older versions prove less about the log.
        if bundle.media_type() != MediaType::Bundle0_3 {
            return Err(unreadable(&"it has another version"));
        }

        let SignatureContent::DsseEnvelope(envelope) = &bundle.content else {
            return Err(unreadable(&"it has no statement"));
        };

        let statement: Statement = serde_json::from_slice(envelope.payload.as_bytes())
            .map_err(|error| unreadable(&error))?;

        if statement.type_ != Statement::TYPE_V1 || statement.predicate_type != PREDICATE {
            return Err(unreadable(&"it does not say how something was built"));
        }

        Ok(Self { bundle, statement })
    }

    fn is_about(&self, name: &str, sha256: &Sha256Hash) -> bool {
        let mut subjects = self.statement.subject.iter();

        subjects.any(|one| one.name == name && one.digest.sha256.as_ref() == Some(sha256))
    }

    /// Whether the log says about each entry where it is. The library accepts one that only
    /// promises it, next to another one that proves it.
    fn is_logged(&self) -> bool {
        let entries = &self.bundle.verification_material.tlog_entries;

        !entries.is_empty() && entries.iter().all(|entry| entry.inclusion_proof.is_some())
    }
}

/// The public keys of Sigstore, which everything rests on.
pub struct Keys(Verifier);

impl fmt::Debug for Keys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Keys")
    }
}

impl Keys {
    /// The keys that came with this Krabb.
    ///
    /// # Errors
    ///
    /// Fails only when the build is wrong.
    pub fn embedded() -> Result<Self, Refusal> {
        Self::read(SigstoreInstance::PublicGood.embedded_trusted_root_json())
    }

    /// Reads a list of keys. Whoever calls this has to know that it is from Sigstore.
    ///
    /// A key of a kind that is newer than this Krabb is left out, because the others still count.
    ///
    /// # Errors
    ///
    /// Fails when it is no such list, or when a kind of key is missing.
    pub fn read(json: &str) -> Result<Self, Refusal> {
        provider::install();

        let wrong = |why: &dyn fmt::Display| {
            Refusal::Unreadable(shown(&format!("the list of keys is wrong: {why}")))
        };

        let mut list: serde_json::Value =
            serde_json::from_str(json).map_err(|error| wrong(&error))?;

        for part in ["tlogs", "ctlogs", "certificateAuthorities", "timestampAuthorities"] {
            let is_needed = part != "timestampAuthorities";

            let keys = list.get_mut(part).and_then(serde_json::Value::as_array_mut);

            let count = keys.map_or(0, |keys| {
                keys.retain(|key| is_known(part, key));
                keys.len()
            });

            if is_needed && count == 0 {
                return Err(wrong(&format!("it has no {part} that Krabb knows")));
            }
        }

        let root = TrustedRoot::from_json(&list.to_string()).map_err(|error| wrong(&error))?;

        Verifier::new(&root).map(Self).map_err(|error| wrong(&error))
    }

    /// Checks that a signer built the file with this name and content.
    ///
    /// # Errors
    ///
    /// Fails with the first reason not to trust the file.
    pub fn check(
        &self,
        proof: &Proof,
        signer: &Signer,
        name: &str,
        sha256: [u8; 32],
    ) -> Result<(), Refusal> {
        let sha256 = Sha256Hash::new(sha256);

        if !proof.is_logged() {
            return Err(Refusal::Broken("it has no entry in the public log".into()));
        }

        let workflow = IdentityMatcher::Uri(signer.workflow.to_owned());
        let policy = VerificationPolicy::new(workflow, ISSUER);

        let checked = self
            .0
            .verify(ArtifactDigest::sha256(sha256), &proof.bundle, &policy)
            .map_err(refusal)?;

        // The policy above asks for all of this already. Should that ever change, nothing gets
        // through.
        let is_complete = checked.certificate_verified()
            && checked.sct_verified()
            && checked.tlog_verified()
            && checked.identity_policy_checked();

        let claims = checked.certificate().filter(|_| is_complete).map(|found| &found.ci_claims);

        let Some(claims) = claims else {
            return Err(Refusal::Broken("not all of it could be checked".into()));
        };

        for (what, wanted, found) in [
            ("workflow", signer.workflow, &claims.build_signer_uri),
            ("branch", signer.started_from, &claims.source_repository_ref),
            ("repository", signer.repository, &claims.source_repository_identifier),
            ("owner", signer.owner, &claims.source_repository_owner_identifier),
            ("kind of machine", RUNNER, &claims.runner_environment),
        ] {
            if found.as_deref() != Some(wanted) {
                return Err(foreign(what, wanted, found.clone()));
            }
        }

        // The library only looks for the content, under any name.
        if proof.is_about(name, &sha256) { Ok(()) } else { Err(Refusal::OtherFile) }
    }
}

/// Reads a checksum as a file of checksums has it.
pub fn digest(hex: &str) -> Option<[u8; 32]> {
    Sha256Hash::from_hex(hex).ok().map(|hash| *hash.as_bytes())
}

/// Whether the library can use a key of this part of a list. It refuses a whole list for one that
/// it does not know.
fn is_known(part: &str, key: &serde_json::Value) -> bool {
    let mut alone = serde_json::json!({
        "mediaType": "application/vnd.dev.sigstore.trustedroot+json;version=0.1",
    });

    alone[part] = serde_json::json!([key]);

    TrustedRoot::from_json(&alone.to_string()).is_ok_and(|root| Verifier::new(&root).is_ok())
}

/// A text that somebody else wrote, as a terminal can show it.
fn shown(text: &str) -> String {
    let is_hidden = |letter: char| {
        letter.is_control()
            || matches!(letter, '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
    };

    let mut letters = text.chars();

    let mut shown: String = letters
        .by_ref()
        .take(MAX_SHOWN)
        .map(|letter| if is_hidden(letter) { '?' } else { letter })
        .collect();

    if letters.next().is_some() {
        shown.push_str("...");
    }

    shown
}

fn foreign(what: &'static str, wanted: &str, found: Option<String>) -> Refusal {
    Refusal::Foreign { what, wanted: wanted.to_owned(), found: found.as_deref().map(shown) }
}

fn refusal(cause: Cause) -> Refusal {
    match &cause {
        Cause::TransparencyLog(TransparencyLogError::IntegratedTimeInFuture { time, now }) => {
            Refusal::Clock { signed: *time, now: *now }
        }

        Cause::IdentityMismatch { expected, actual } => foreign(
            "workflow",
            &match expected {
                IdentityMatcher::Uri(uri) => uri.clone(),
                other => other.to_string(),
            },
            actual.as_ref().map(ToString::to_string),
        ),

        Cause::IssuerMismatch { expected, actual } => foreign("issuer", expected, actual.clone()),

        Cause::ArtifactMismatch { .. } => Refusal::OtherFile,

        // Each of these can come from a key that is newer than the list, or from a forged one.
        Cause::Certificate(
            CertificateError::ChainInvalid(_)
            | CertificateError::NoValidAuthority { .. }
            | CertificateError::Sct(_),
        )
        | Cause::Timestamp(
            TimestampError::Invalid(_) | TimestampError::OutsideAuthorityValidity { .. },
        )
        | Cause::TransparencyLog(
            TransparencyLogError::UnknownLog { .. } | TransparencyLogError::LogKeyNotValidAt { .. },
        )
        | Cause::InvalidTrustRoot(_) => Refusal::UnknownKey(shown(&cause.to_string())),

        _ => Refusal::Broken(shown(&cause.to_string())),
    }
}
