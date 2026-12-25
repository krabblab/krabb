use krabb_proof::Keys;

use super::*;

use crate::provenance::authority::{Authority, Run};

fn index(signed: u64) -> Vec<u8> {
    serde_json::json!({"schema": 1, "signed": signed, "plugins": {}}).to_string().into_bytes()
}

/// Checks an index that somebody signed after CHANGE, by who that was.
fn told_about(
    index: &[u8],
    seen: Option<&[u8]>,
    change: impl FnOnce(&mut Run),
) -> Result<(), String> {
    let authority = Authority::new();
    let mut run = Run::of(NAME, index);

    run.address = Signer::INDEX.workflow.into();
    run.workflow = Some(Signer::INDEX.workflow.into());
    change(&mut run);

    let proof = authority.sign(&run).to_string();
    let keys = || Ok(Keys::read(&authority.keys()).unwrap());

    check_with(index, Some(proof.as_bytes()), seen, |proof, files| {
        provenance::check_with(proof, &Signer::INDEX, files, keys, || Err("no network".into()))
    })
    .map_err(|error| error.to_string())
}

#[test]
fn only_the_index_that_our_workflow_signed_counts() {
    assert_eq!(told_about(&index(5), None, |_| {}), Ok(()));

    let release = told_about(&index(5), None, |run| {
        run.address = Signer::RELEASE.workflow.into();
        run.workflow = Some(Signer::RELEASE.workflow.into());
    });

    assert!(release.unwrap_err().starts_with("The plugin index was not made by Krabb's own"));

    let other = told_about(&index(5), None, |run| {
        run.files = Run::of(NAME, b"another index").files;
    });

    assert!(other.unwrap_err().contains("is not about this file"));

    let missing = check(&index(5), None, None).unwrap_err().to_string();

    assert!(missing.starts_with("The plugin index has no proof of origin"), "{missing}");

    let unreadable = check(&index(5), Some(b"{}"), None).unwrap_err().to_string();

    assert!(unreadable.contains("run `krabb update`"), "{unreadable}");
}

#[test]
fn an_older_index_than_the_last_one_does_not_count() {
    for (signed, seen, counts) in [(5, 4, true), (5, 5, true), (5, 6, false)] {
        let checked = told_about(&index(signed), Some(&index(seen)), |_| {});

        assert_eq!(checked.is_ok(), counts, "{signed} after {seen}: {checked:?}");
    }

    // What cannot be read says nothing about its time.

    assert_eq!(told_about(&index(5), Some(b"broken"), |_| {}), Ok(()));

    let undated = told_about(b"{\"schema\": 1}", None, |_| {}).unwrap_err();

    assert!(undated.contains("does not say when it was signed"), "{undated}");
}
