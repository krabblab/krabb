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
    const ADDRESS: &str =
        "https://github.com/cli/cli/.github/workflows/deployment.yml@refs/heads/trunk";

    const CLI: Signer = Signer {
        workflow: ADDRESS,
        started_from: "refs/heads/trunk",
        repository: "212613049",
        owner: "59704711",
    };

    let name = "gh_2.108.0_linux_arm64.tar.gz";
    let sum = "46bb1b078dc84ce817b6a14dc1eeb3e1d7c7e6c16f61a84b73ed8a2f4466df02";
    let sum = digest(sum).unwrap();
    let proof = Proof::read(REAL.as_bytes()).unwrap();
    let keys = Keys::embedded().unwrap();

    assert_eq!(keys.check(&proof, &CLI, name, sum), Ok(()));

    assert_eq!(keys.check(&proof, &CLI, name, sha256(b"changed")), Err(Refusal::OtherFile));

    let foreign = keys.check(&proof, &Signer::RELEASE, name, sum).unwrap_err();

    assert_eq!(
        foreign,
        Refusal::Foreign {
            what: "workflow",
            wanted: Signer::RELEASE.workflow.into(),
            found: Some(ADDRESS.into()),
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

    assert!(matches!(signed(late), Err(Refusal::Broken(_) | Refusal::UnknownKey(_))));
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

/// Everything in a proof is signed or compared, so no change to it goes unnoticed.
#[test]
fn every_change_to_a_proof_is_noticed() {
    let authority = Authority::new();
    let keys = Keys::read(&authority.keys()).unwrap();
    let proof = authority.sign(&Run::of(NAME, CONTENT));
    let mut texts = Vec::new();

    collect(&proof, String::new(), &mut texts);

    assert!(texts.len() > 12, "{texts:?}");

    for path in texts {
        let mut changed = proof.clone();
        let place = changed.pointer_mut(&path).unwrap();
        let text = place.as_str().unwrap();

        // In the middle, where base64 has no spare bits.
        let middle = text.len() / 2;
        let other = if text.as_bytes()[middle] == b'1' { "2" } else { "1" };

        *place = json!(format!("{}{other}{}", &text[..middle], &text[middle + 1..]));

        assert!(check(&keys, &changed).is_err(), "{path}");
    }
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

/// What fuzzing starts from, with everything that it once found.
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
