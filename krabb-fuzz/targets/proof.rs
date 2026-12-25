#![no_main]

use std::sync::LazyLock;

use krabb_proof::{Keys, Proof, Signer};

static KEYS: LazyLock<Keys> = LazyLock::new(|| Keys::embedded().unwrap());

/// Who made the seed, so that inputs get past the checks of the signer.
const GITHUB: Signer = Signer {
    workflow: "https://github.com/cli/cli/.github/workflows/deployment.yml@refs/heads/trunk",
    started_from: "refs/heads/trunk",
    repository: "212613049",
    owner: "59704711",
};

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    if let Ok(proof) = Proof::read(data) {
        let accepted = KEYS.check(&proof, &GITHUB, "gh_2.108.0_linux_arm64.tar.gz", [0; 32]);

        assert!(accepted.is_err(), "a proof was accepted for a file it does not name");
    }
});
