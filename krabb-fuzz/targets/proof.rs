#![no_main]

use std::sync::LazyLock;

use krabb_proof::{Keys, Proof, Signer, digest};
use serde_json::Value;

/// The proof that the search starts from, and who made it, so inputs get past the first checks.
const REAL: &str = include_str!("../seeds/proof/real");
const NAME: &str = "gh_2.108.0_linux_arm64.tar.gz";
const SUM: &str = "46bb1b078dc84ce817b6a14dc1eeb3e1d7c7e6c16f61a84b73ed8a2f4466df02";

const GITHUB: Signer = Signer {
    workflow: "https://github.com/cli/cli/.github/workflows/deployment.yml@refs/heads/trunk",
    started_from: "refs/heads/trunk",
    repository: "212613049",
    owner: "59704711",
};

static KEYS: LazyLock<Keys> = LazyLock::new(|| Keys::embedded().unwrap());

/// What was signed, which has to be the real one in everything that is accepted.
static SAID: LazyLock<Value> = LazyLock::new(|| said(REAL.as_bytes()));

fn said(proof: &[u8]) -> Value {
    serde_json::from_slice::<Value>(proof).unwrap()["dsseEnvelope"]["payload"].take()
}

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(proof) = Proof::read(data)
        && KEYS.check(&proof, &GITHUB, NAME, digest(SUM).unwrap()).is_ok()
    {
        assert_eq!(said(data), *SAID, "a changed statement was accepted");
    }
});
