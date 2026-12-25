//! Which files get through, against a real proof and against proofs of a made-up Sigstore.

mod authority;

use authority::{Authority, Run, hex, sha256};
use krabb_proof::{Keys, MAX_BYTES, Proof, Refusal, Signer, digest};
use serde_json::{Value, json};
use time::{Duration, OffsetDateTime};

const NAME: &str = "krabb-core-v0.2.0-aarch64-apple-darwin.tar.gz";
const CONTENT: &[u8] = b"a new Krabb";

/// The proof that GitHub made for its own command line tool, version 2.108.0.
const REAL: &str = include_str!("../../../krabb-fuzz/seeds/proof/real");

const CLI: Signer = Signer {
    workflow: "https://github.com/cli/cli/.github/workflows/deployment.yml@refs/heads/trunk",
    started_from: "refs/heads/trunk",
    repository: "212613049",
    owner: "59704711",
};

const CLI_NAME: &str = "gh_2.108.0_linux_arm64.tar.gz";
const CLI_SUM: &str = "46bb1b078dc84ce817b6a14dc1eeb3e1d7c7e6c16f61a84b73ed8a2f4466df02";

fn check(keys: &Keys, proof: &Value) -> Result<(), Refusal> {
    let proof = Proof::read(proof.to_string().as_bytes())?;

    keys.check(&proof, &Signer::RELEASE, NAME, sha256(CONTENT))
}

fn signed(change: impl FnOnce(&mut Run)) -> Result<(), Refusal> {
    let authority = Authority::new();
    let mut run = Run::of(NAME, CONTENT);

    change(&mut run);

    check(&Keys::read(&authority.keys()).unwrap(), &authority.sign(&run))
}

#[test]
fn a_real_proof_holds_with_the_keys_in_krabb() {
    let sum = digest(CLI_SUM).unwrap();
    let proof = Proof::read(REAL.as_bytes()).unwrap();
    let keys = Keys::embedded().unwrap();

    assert_eq!(keys.check(&proof, &CLI, CLI_NAME, sum), Ok(()));

    assert_eq!(keys.check(&proof, &CLI, CLI_NAME, sha256(b"changed")), Err(Refusal::OtherFile));

    let foreign = keys.check(&proof, &Signer::RELEASE, CLI_NAME, sum).unwrap_err();

    assert_eq!(
        foreign,
        Refusal::Foreign {
            what: "workflow",
            wanted: Signer::RELEASE.workflow.into(),
            found: Some(CLI.workflow.into()),
        }
    );
}

#[test]
fn a_release_of_krabb_gets_through() {
    assert_eq!(signed(|_| {}), Ok(()));
}

#[test]
fn each_claim_about_the_run_counts() {
    type Change = fn(&mut Run);

    let cases: [(&str, Change); 14] = [
        ("issuer", |run| run.issuer = "https://token.actions.githubusercontent.com.evil".into()),
        ("workflow", |run| run.address = run.address.replace("publish", "ci")),
        ("workflow", |run| run.address = run.address.replace("heads/main", "heads/next")),
        ("workflow", |run| run.address = run.address.replace("krabblab", "Krabblab")),
        ("workflow", |run| run.workflow = Some(run.address.replace("publish", "ci"))),
        ("workflow", |run| run.workflow = None),
        ("branch", |run| run.branch = Some("refs/heads/evil".into())),
        ("branch", |run| run.branch = None),
        ("repository", |run| run.repository = Some("1".into())),
        ("repository", |run| run.repository = None),
        ("owner", |run| run.owner = Some("1".into())),
        ("owner", |run| run.owner = None),
        ("kind of machine", |run| run.machine = Some("self-hosted".into())),
        ("kind of machine", |run| run.machine = None),
    ];

    for (number, (wanted, change)) in cases.into_iter().enumerate() {
        match signed(change) {
            Err(Refusal::Foreign { what, .. }) => assert_eq!(what, wanted, "case {number}"),
            other => panic!("case {number}: {other:?}"),
        }
    }
}

#[test]
fn a_proof_is_about_one_name_with_one_content() {
    let other = |run: &mut Run| run.files[1].0 = NAME.replace("0.2.0", "0.1.9");

    assert_eq!(signed(other), Err(Refusal::OtherFile));
    assert_eq!(signed(|run| run.files[1].1 = sha256(b"older")), Err(Refusal::OtherFile));

    // The name of one file and the content of another one do not make a third.
    let mixed = |run: &mut Run| {
        run.files = vec![(NAME.into(), sha256(b"other")), ("other.txt".into(), sha256(CONTENT))];
    };

    assert_eq!(signed(mixed), Err(Refusal::OtherFile));
}

#[test]
fn only_a_statement_about_a_build_counts() {
    let changes: [fn(&mut Run); 2] = [
        |run| run.predicate = "https://in-toto.io/attestation/release/v0.2".into(),
        |run| run.statement = "https://in-toto.io/Statement/v0.1".into(),
    ];

    for change in changes {
        assert!(matches!(signed(change), Err(Refusal::Unreadable(_))));
    }
}

#[test]
fn a_clock_that_is_behind_is_named() {
    let later = |run: &mut Run| {
        run.certified = OffsetDateTime::now_utc() + Duration::days(400);
        run.signed = run.certified + Duration::minutes(1);
    };

    let Err(Refusal::Clock { signed, now }) = signed(later) else {
        panic!("not named");
    };

    assert!(signed > now);
}

#[test]
fn a_signature_from_after_the_certificate_does_not_count() {
    let late = |run: &mut Run| run.certified = run.signed - Duration::minutes(30);

    assert!(matches!(signed(late), Err(Refusal::Broken(_))));
}

#[test]
fn keys_that_krabb_does_not_know_are_told_apart() {
    let (known, other) = (Authority::new(), Authority::new());
    let proof = other.sign(&Run::of(NAME, CONTENT));

    for keys in [Keys::read(&known.keys()), Keys::embedded()] {
        assert!(matches!(check(&keys.unwrap(), &proof), Err(Refusal::UnknownKey(_))));
    }

    // Each kind of key alone is not enough.
    for part in ["tlogs", "ctlogs", "certificateAuthorities"] {
        let mut keys: Value = serde_json::from_str(&other.keys()).unwrap();
        let strange: Value = serde_json::from_str(&known.keys()).unwrap();

        keys[part] = strange[part].clone();

        let refused = check(&Keys::read(&keys.to_string()).unwrap(), &proof);

        assert!(matches!(refused, Err(Refusal::UnknownKey(_))), "{part}: {refused:?}");
    }
}

/// In a log with a single entry, everything in a proof is signed or compared.
#[test]
fn every_change_to_a_small_proof_is_noticed() {
    let authority = Authority::new();
    let keys = Keys::read(&authority.keys()).unwrap();
    let proof = authority.sign(&Run::of(NAME, CONTENT));
    let mut texts = Vec::new();

    collect(&proof, String::new(), &mut texts);

    assert!(texts.len() > 12, "{texts:?}");

    for path in texts {
        // In the middle, where base64 has no spare bits.
        let middle = proof.pointer(&path).unwrap().as_str().unwrap().len() / 2;

        assert!(check(&keys, &changed(&proof, &path, middle)).is_err(), "{path}");
    }
}

/// PROOF with one letter changed, at AT in the text at PATH.
fn changed(proof: &Value, path: &str, at: usize) -> Value {
    let mut proof = proof.clone();
    let place = proof.pointer_mut(path).unwrap();
    let text = place.as_str().unwrap();
    let other = if text.as_bytes()[at] == b'1' { "2" } else { "1" };

    *place = json!(format!("{}{other}{}", &text[..at], &text[at + 1..]));

    proof
}

/// A real proof says a few things twice, such as the size of the log. A change there can go
/// unnoticed, but never one to what it says about the files, or to who says it.
#[test]
fn no_change_to_a_real_proof_changes_what_it_says() {
    let keys = Keys::embedded().unwrap();
    let real: Value = serde_json::from_str(REAL).unwrap();
    let mut texts = Vec::new();
    let mut accepted = 0;

    collect(&real, String::new(), &mut texts);

    for path in texts {
        let text = real.pointer(&path).unwrap().as_str().unwrap();

        // Sixty places in each text, since every check of a signature takes its time.
        for at in
            (0..text.len()).step_by(text.len() / 60 + 1).filter(|at| text.is_char_boundary(*at))
        {
            if !text.is_char_boundary(at + 1) {
                continue;
            }

            let changed = changed(&real, &path, at);
            let Ok(proof) = Proof::read(changed.to_string().as_bytes()) else { continue };

            if keys.check(&proof, &CLI, CLI_NAME, digest(CLI_SUM).unwrap()).is_ok() {
                let certificate = "/verificationMaterial/certificate";

                assert_eq!(changed["dsseEnvelope"], real["dsseEnvelope"], "{path}");
                assert_eq!(changed.pointer(certificate), real.pointer(certificate), "{path}");

                accepted += 1;
            }
        }
    }

    println!("{accepted} harmless changes");
}

/// Sigstore adds keys while old versions of Krabb are still around.
#[test]
fn a_key_of_a_new_kind_does_not_spoil_the_others() {
    let authority = Authority::new();
    let proof = authority.sign(&Run::of(NAME, CONTENT));
    let keys: Value = serde_json::from_str(&authority.keys()).unwrap();

    // The key of a curve that nothing here knows.
    let strange = "MFYwEAYHKoZIzj0CAQYFK4EEAAoDQgAEeb5mfvncu6xVoGKVzocLBwKb/NstzijZWfKBWxb4F5hIOtp3JqPEZV2k+/wOEQio/Re0SKaFVBmcR9CP+xDUuA==";

    for part in ["tlogs", "ctlogs"] {
        // One at a time, because one of them would hide the others.
        for (place, value) in [
            ("/publicKey/rawBytes", strange),
            ("/publicKey/keyDetails", "OF_THE_FUTURE"),
            ("/hashAlgorithm", "SHA9"),
        ] {
            let mut keys = keys.clone();
            let mut newer = keys[part][0].clone();

            newer["logId"]["keyId"] = json!("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=");
            *newer.pointer_mut(place).unwrap() = json!(value);

            keys[part].as_array_mut().unwrap().insert(0, newer);

            assert_eq!(
                check(&Keys::read(&keys.to_string()).unwrap(), &proof),
                Ok(()),
                "{part}{place}"
            );
        }

        // One kind of key alone proves too little.
        let mut keys = keys.clone();

        keys[part] = json!([]);

        assert!(Keys::read(&keys.to_string()).is_err(), "{part}");
    }
}

#[test]
fn a_message_never_writes_to_the_terminal_what_a_proof_says() {
    let mut strange: Value = serde_json::from_str(REAL).unwrap();

    strange["mediaType"] = json!(format!("\u{1b}]0;owned\u{7}\u{202e}{}", "x".repeat(10_000)));

    let why = Proof::read(strange.to_string().as_bytes()).unwrap_err().to_string();

    assert!(why.len() < 300 && !why.contains(['\u{1b}', '\u{7}', '\u{202e}']), "{why:?}");
}

fn collect(value: &Value, path: String, texts: &mut Vec<String>) {
    match value {
        Value::String(_) => texts.push(path),

        Value::Array(all) => {
            for (number, one) in all.iter().enumerate() {
                collect(one, format!("{path}/{number}"), texts);
            }
        }

        Value::Object(all) => {
            for (name, one) in all {
                collect(one, format!("{path}/{name}"), texts);
            }
        }

        _ => {}
    }
}

#[test]
fn nothing_that_proves_the_time_can_be_left_out() {
    let authority = Authority::new();
    let keys = Keys::read(&authority.keys()).unwrap();
    let proof = authority.sign(&Run::of(NAME, CONTENT));
    let entry = "/verificationMaterial/tlogEntries/0";

    for part in ["inclusionProof", "inclusionPromise", "integratedTime"] {
        let mut less = proof.clone();

        less.pointer_mut(entry).unwrap().as_object_mut().unwrap().remove(part);

        assert!(check(&keys, &less).is_err(), "{part}");
    }

    let mut none = proof.clone();

    none["verificationMaterial"]["tlogEntries"] = json!([]);

    assert!(matches!(check(&keys, &none), Err(Refusal::Broken(_))));

    // An entry that only promises to be in the log hides beside one that proves it.
    let mut two = proof.clone();
    let mut promised = proof.pointer(entry).unwrap().clone();

    promised.as_object_mut().unwrap().remove("inclusionProof");
    two["verificationMaterial"]["tlogEntries"].as_array_mut().unwrap().push(promised);

    assert!(matches!(check(&keys, &two), Err(Refusal::Broken(_))));
}

/// Sigstore also changes the keys of whoever says the time, and older Krabbs have to notice.
#[test]
fn a_time_from_somebody_unknown_is_a_reason_for_newer_keys() {
    let authority = Authority::new();
    let keys = Keys::read(&authority.keys()).unwrap();
    let mut proof = authority.sign(&Run::of(NAME, CONTENT));

    proof["verificationMaterial"]["timestampVerificationData"] =
        json!({"rfc3161Timestamps": [{"signedTimestamp": "MAMCAQA="}]});

    let refused = check(&keys, &proof);

    assert!(matches!(refused, Err(Refusal::UnknownKey(_))), "{refused:?}");
}

#[test]
fn what_is_no_proof_is_refused_before_anything_is_checked() {
    let old = REAL.replace("sigstore.bundle.v0.3+json", "sigstore.bundle+json;version=0.2");

    for text in ["", "{}", "[]", "null", &old, &" ".repeat(MAX_BYTES + 1), &"[".repeat(100_000)] {
        assert!(matches!(Proof::read(text.as_bytes()), Err(Refusal::Unreadable(_))));
    }

    assert!(Keys::read("{}").is_err());
    assert_eq!(digest(&hex(&sha256(CONTENT))), Some(sha256(CONTENT)));
    assert_eq!(digest("12"), None);
}

/// What fuzzing starts from, with everything that it once found, is never from Krabb.
#[test]
fn no_seed_of_the_fuzzer_gets_through() {
    let keys = Keys::embedded().unwrap();

    for seed in std::fs::read_dir("../../krabb-fuzz/seeds/proof").unwrap() {
        let path = seed.unwrap().path();

        if let Ok(proof) = Proof::read(&std::fs::read(&path).unwrap()) {
            let refused = keys.check(&proof, &Signer::RELEASE, NAME, sha256(CONTENT));

            assert!(refused.is_err(), "{}", path.display());
        }
    }
}
